//! `resource.sig`: who published a package, and what was in it (security.md §10).
//!
//! The signature covers the package digest and nothing else. The list of files next to it is not
//! covered: it only helps to say which file changed, and the digest is always computed from the
//! files themselves.

use std::fmt::Write as _;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sixm_security::{KeyId, PublicKey, SIGNATURE_LEN, SigningKey, verify_detached};

use crate::error::{Error, Result};
use crate::manifest::table::{invalid_key, reject_unknown_keys, required_string, required_u32};
use crate::package::ResourcePackage;
use crate::package::digest::{self, Digest, Entry, hex_encode};

/// Name of the signature file, beside `resource.toml`.
pub const SIGNATURE_FILE: &str = "resource.sig";
/// The version of its format.
const VERSION: u32 = 1;
/// Far above what a package within the file limits needs.
pub(crate) const MAX_SIGNATURE_FILE_BYTES: u64 = 512 * 1024;
const BASE64_PREFIX: &str = "base64:";

/// Reads the key of a publisher: the 32 bytes of an Ed25519 seed in base64, as
/// `openssl rand -base64 32` writes them. No error shows what is in the file.
pub fn read_signing_key(path: &Path) -> Result<SigningKey> {
    let text = std::fs::read_to_string(path).map_err(|source| Error::ReadFile {
        path: path.to_owned(),
        source,
    })?;
    let seed = parse_base64("signing key", text.trim())?;
    Ok(SigningKey::from_seed(&seed))
}

/// The contents of a `resource.sig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSignature {
    /// The key it was made with.
    pub key_id: KeyId,
    /// Ed25519 over the 32 bytes of the package digest.
    pub signature: [u8; SIGNATURE_LEN],
    /// The files that were signed, `resource.toml` included, sorted by path.
    pub files: Vec<Entry>,
}

impl PackageSignature {
    /// Signs `package`.
    pub fn sign(package: &ResourcePackage, key: &SigningKey) -> Result<Self> {
        Ok(Self {
            key_id: key.public_key().key_id(),
            signature: key.sign(&package.digest),
            files: digest::canonical_entry_list(&package.manifest_raw, &package.files)?,
        })
    }

    /// Checks that `package` is what was signed, and that `key` signed it.
    ///
    /// The files come first, since "this file changed" says more than "bad signature".
    pub fn verify(&self, package: &ResourcePackage, key: &PublicKey) -> Result<()> {
        self.check_files(package)?;
        verify_detached(key.as_bytes(), &package.digest, &self.signature).map_err(|_| {
            let reason = format!("the signature is not one of key {}", self.key_id);
            self.mismatch(package, reason)
        })
    }

    /// Checks that `package` has the files that were signed. It says nothing about who signed them.
    pub(crate) fn check_files(&self, package: &ResourcePackage) -> Result<()> {
        let actual = digest::canonical_entry_list(&package.manifest_raw, &package.files)?;
        match first_difference(&self.files, &actual) {
            Some(path) => {
                let reason = format!("{path} is not the file that was signed");
                Err(self.mismatch(package, reason))
            }
            None => Ok(()),
        }
    }

    fn mismatch(&self, package: &ResourcePackage, reason: String) -> Error {
        match digest::digest_entries(&self.files) {
            Ok(expected) => Error::Signature {
                reason,
                expected: hex_encode(&expected),
                actual: hex_encode(&package.digest),
            },
            Err(error) => error,
        }
    }

    /// Reads the text of a `resource.sig`.
    pub fn parse(text: &str) -> Result<Self> {
        let table: toml::Table = text.parse().map_err(|error: toml::de::Error| {
            invalid_key(SIGNATURE_FILE, error.message().to_owned())
        })?;
        reject_unknown_keys(
            &table,
            &["version", "key_id", "signature", "file"],
            SIGNATURE_FILE,
        )?;
        let version = required_u32(&table, "version")?;
        if version != VERSION {
            return Err(invalid_key(
                "version",
                format!("{version} is not {VERSION}"),
            ));
        }
        let files = match table.get("file") {
            Some(toml::Value::Array(files)) => files.iter().map(parse_file).collect(),
            _ => Err(invalid_key("file", "there is no [[file]]")),
        }?;
        Ok(Self {
            key_id: parse_key_id(required_string(&table, "key_id")?)?,
            signature: parse_base64("signature", required_string(&table, "signature")?)?,
            files,
        })
    }

    /// The text of the `resource.sig`.
    pub fn to_toml(&self) -> String {
        let signature = STANDARD.encode(self.signature);
        let mut text = format!(
            "version = {VERSION}\nkey_id = \"{}\"\nsignature = \"{BASE64_PREFIX}{signature}\"\n",
            self.key_id
        );
        for file in &self.files {
            let path = escape(file.path.as_str());
            let hash = hex_encode(&file.sha256);
            let _ = write!(
                text,
                "\n[[file]]\npath = \"{path}\"\nsize = {}\nsha256 = \"{hash}\"\n",
                file.size
            );
        }
        text
    }

    /// Reads the signature in a package folder, `None` when the package is not signed.
    pub fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(SIGNATURE_FILE);
        let failed = |source| Error::ReadFile {
            path: path.clone(),
            source,
        };
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        if !metadata.is_file() {
            return Err(Error::NotAFile {
                path: SIGNATURE_FILE.to_owned(),
            });
        }
        if metadata.len() > MAX_SIGNATURE_FILE_BYTES {
            return Err(Error::FileTooLarge {
                path: SIGNATURE_FILE.to_owned(),
                size: metadata.len(),
                max: MAX_SIGNATURE_FILE_BYTES,
            });
        }
        Self::parse(&std::fs::read_to_string(&path).map_err(failed)?).map(Some)
    }

    /// Writes it into a package folder.
    pub fn write(&self, root: &Path) -> Result<()> {
        Ok(std::fs::write(root.join(SIGNATURE_FILE), self.to_toml())?)
    }
}

/// Escapes what a TOML string may not hold. The path rules already exclude backslashes.
fn escape(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for character in path.chars() {
        if character == '"' || character.is_control() {
            let _ = write!(escaped, "\\u{:04X}", u32::from(character));
        } else {
            escaped.push(character);
        }
    }
    escaped
}

/// The path of the first file that was changed, added or removed.
fn first_difference<'a>(signed: &'a [Entry], actual: &'a [Entry]) -> Option<&'a str> {
    let missing_in = |entries: &[Entry], entry: &Entry| !entries.contains(entry);
    let changed = signed.iter().find(|entry| missing_in(actual, entry));
    let added = || actual.iter().find(|entry| missing_in(signed, entry));
    changed.or_else(added).map(|entry| entry.path.as_str())
}

fn parse_file(value: &toml::Value) -> Result<Entry> {
    let table = value
        .as_table()
        .ok_or_else(|| invalid_key("file", "expected a table"))?;
    reject_unknown_keys(table, &["path", "size", "sha256"], "file")?;
    let size = table.get("size").and_then(toml::Value::as_integer);
    let size = size
        .and_then(|size| u64::try_from(size).ok())
        .ok_or_else(|| invalid_key("size", "expected a number of bytes"))?;
    let hash = parse_digest("sha256", required_string(table, "sha256")?)?;
    Entry::new(required_string(table, "path")?, hash, size)
}

pub(crate) fn parse_digest(key: &str, text: &str) -> Result<Digest> {
    parse_hex(text).ok_or_else(|| invalid_key(key, "expected 64 hexadecimal digits"))
}

pub(crate) fn parse_key_id(text: &str) -> Result<KeyId> {
    let id = parse_hex(text).map(KeyId::from_bytes);
    id.ok_or_else(|| invalid_key("key_id", "expected 16 hexadecimal digits"))
}

/// Reads `N` bytes in base64, with or without the `base64:` the plan writes in TOML files.
pub(crate) fn parse_base64<const N: usize>(key: &str, text: &str) -> Result<[u8; N]> {
    let encoded = text.strip_prefix(BASE64_PREFIX).unwrap_or(text);
    let bytes = STANDARD.decode(encoded).ok();
    bytes
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| invalid_key(key, format!("expected {N} bytes in base64")))
}

fn parse_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if pairs.len() != N || !rest.is_empty() {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        let digit = |digit: &u8| char::from(*digit).to_digit(16);
        *byte = (digit(high)? << 4 | digit(low)?) as u8;
    }
    Some(bytes)
}
