//! The `.sixm` archive: one file that holds a package, and its signature if it has one.
//!
//! It is a ZIP any tool can open, with every file stored as it is: `resource.toml`, then
//! `resource.sig`, then the others sorted by path. The comment of the archive is the package digest.
//! A package gives the same bytes on every machine, and [`load_archive`] takes nothing else than
//! the bytes [`pack`] gives, so there is no second way to read an archive.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use camino::{Utf8Path, Utf8PathBuf};
use sixm_security::SigningKey;

use crate::config::Config;
use crate::error::{Error, Result};
use crate::package::digest::{self, Entry, MANIFEST_ENTRY_PATH, hex_encode};
use crate::package::{PackageRoot, ResourcePackage, loader};
use crate::signature::{MAX_SIGNATURE_FILE_BYTES, PackageSignature, SIGNATURE_FILE};
use crate::store::Installed;

/// What the name of an archive ends with.
pub const ARCHIVE_EXTENSION: &str = "sixm";

const LOCAL_HEADER: [u8; 4] = *b"PK\x03\x04";
const CENTRAL_HEADER: [u8; 4] = *b"PK\x01\x02";
const END_OF_ARCHIVE: [u8; 4] = *b"PK\x05\x06";
/// The bytes of a local header before the path.
const LOCAL_HEADER_BYTES: usize = 30;
/// ZIP 2.0, paths in UTF-8, stored, 1980-01-01 00:00: the same for every file of every archive.
const COMMON: [u8; 10] = [20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0];
const COMMENT_PREFIX: &str = "sha256:";
const COMMENT_BYTES: usize = COMMENT_PREFIX.len() + 64;
/// Room for the headers and paths of the most files a package may have.
const HEADERS_BYTES: u64 = 2 * 1024 * 1024;

/// The archive of a package. Its files are read again, and have to be those of its digest.
pub fn pack(package: &ResourcePackage, signature: Option<&PackageSignature>) -> Result<Vec<u8>> {
    let signature = signature.map(PackageSignature::to_toml);
    let mut files = Vec::with_capacity(package.files.len());
    for file in &package.files {
        let path = file.path.as_str();
        if path == SIGNATURE_FILE {
            // It would be read as the signature.
            return Err(Error::InvalidPath {
                path: path.to_owned(),
                reason: "it is the name of the signature".to_owned(),
            });
        }
        let contents = package.read(path).ok_or_else(|| Error::NotAFile {
            path: path.to_owned(),
        })??;
        files.push((path, contents));
    }
    let head = [
        Some((MANIFEST_ENTRY_PATH, package.manifest_raw.as_slice())),
        signature
            .as_deref()
            .map(|text| (SIGNATURE_FILE, text.as_bytes())),
    ];
    let files = files.iter().map(|(path, bytes)| (*path, bytes.as_slice()));
    write(head.into_iter().flatten().chain(files), &package.digest)
}

/// Reads an archive that is at `path`. The package has the contents of its files in memory.
///
/// The bytes are checked against the digest of the archive before anything reads the manifest.
/// Whether the package may run is for the [`Policy`](crate::Policy) to say, signed or not.
pub fn load_archive(path: &Path, bytes: &[u8], config: &Config) -> Result<Installed> {
    let mut files = read(bytes, config)?;
    let signature = files.remove(Utf8Path::new(SIGNATURE_FILE));
    let entries = files
        .iter()
        .map(|(path, bytes)| Entry::from_bytes(path.as_str(), bytes))
        .collect::<Result<Vec<_>>>()?;
    let actual = hex_encode(&digest::digest_entries(&entries)?);
    let expected = comment(bytes)?;
    if actual != expected {
        return Err(Error::Signature {
            reason: "the files are not those the archive was made of".to_owned(),
            expected: expected.to_owned(),
            actual,
        });
    }

    let manifest = files
        .remove(Utf8Path::new(MANIFEST_ENTRY_PATH))
        .ok_or_else(|| malformed("there is no resource.toml"))?;
    let root = PackageRoot::from_canonical(path.to_owned());
    let package = loader::from_memory(root, manifest.to_vec(), files, config)?;
    let signature = match signature {
        Some(text) => {
            let text = std::str::from_utf8(text).map_err(|_| malformed("resource.sig is no text"));
            Some(PackageSignature::parse(text?)?)
        }
        None => None,
    };
    // Catches everything the digest does not cover, such as headers that say something else than
    // the files, or bytes between them.
    if pack(&package, signature.as_ref())? != bytes {
        return Err(malformed("it is not as `sixm pack` writes it"));
    }
    Ok(Installed {
        package: package.into(),
        signature,
    })
}

/// Reads the archive in a file.
pub fn read_archive(path: &Path, config: &Config) -> Result<Installed> {
    let failed = |source| Error::ReadFile {
        path: path.to_owned(),
        source,
    };
    let max = config
        .max_package_bytes
        .saturating_add(MAX_SIGNATURE_FILE_BYTES + HEADERS_BYTES);
    let size = std::fs::metadata(path).map_err(failed)?.len();
    if size > max {
        return Err(Error::PackageTooLarge { size, max });
    }
    let full: PathBuf = std::fs::canonicalize(path).map_err(failed)?;
    load_archive(&full, &std::fs::read(&full).map_err(failed)?, config)
}

/// Reads the package at `path`, a folder or an archive, and gives it with its archive.
pub fn archive_of(path: &Path, config: &Config) -> Result<(Installed, Vec<u8>)> {
    let installed = Installed::read(path, config)?;
    if let Some(signature) = &installed.signature {
        // Nobody could start it, and only the operator who tries would learn why.
        signature.check_files(&installed.package)?;
    }
    let archive = pack(&installed.package, installed.signature.as_ref())?;
    Ok((installed, archive))
}

/// Signs the package at `path` in place: a folder gets a `resource.sig`, an archive is written
/// again with one in it.
pub fn sign(path: &Path, key: &SigningKey, config: &Config) -> Result<Installed> {
    let mut installed = Installed::read(path, config)?;
    let signature = PackageSignature::sign(&installed.package, key)?;
    if path.is_file() {
        let archive = pack(&installed.package, Some(&signature))?;
        // The unsigned one stays whole until the other is.
        let next = path.with_extension("sixm.tmp");
        std::fs::write(&next, archive)?;
        std::fs::rename(&next, path)?;
    } else {
        signature.write(path)?;
    }
    installed.signature = Some(signature);
    Ok(installed)
}

fn malformed(reason: &str) -> Error {
    Error::Archive {
        reason: reason.to_owned(),
    }
}

fn write<'a>(
    files: impl Iterator<Item = (&'a str, &'a [u8])>,
    digest: &digest::Digest,
) -> Result<Vec<u8>> {
    let too_large = |_| malformed("it is too large for a ZIP");
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    let mut count: u16 = 0;
    for (path, bytes) in files {
        let offset = u32::try_from(archive.len()).map_err(too_large)?;
        let size = u32::try_from(bytes.len()).map_err(too_large)?;
        let path_bytes = u16::try_from(path.len()).map_err(too_large)?;
        // The part that both headers of a file have.
        let mut header = COMMON.to_vec();
        header.extend(crc32(bytes).to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(size.to_le_bytes());
        header.extend(path_bytes.to_le_bytes());
        header.extend([0; 2]);

        archive.extend(LOCAL_HEADER);
        archive.extend(&header);
        archive.extend(path.as_bytes());
        archive.extend(bytes);

        directory.extend(CENTRAL_HEADER);
        directory.extend([20, 0]);
        directory.extend(&header);
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(path.as_bytes());
        count = count
            .checked_add(1)
            .ok_or_else(|| malformed("too many files"))?;
    }
    let offset = u32::try_from(archive.len()).map_err(too_large)?;
    let size = u32::try_from(directory.len()).map_err(too_large)?;
    archive.extend(directory);
    archive.extend(END_OF_ARCHIVE);
    archive.extend([0; 4]);
    archive.extend(count.to_le_bytes());
    archive.extend(count.to_le_bytes());
    archive.extend(size.to_le_bytes());
    archive.extend(offset.to_le_bytes());
    archive.extend((COMMENT_BYTES as u16).to_le_bytes());
    archive.extend(format!("{COMMENT_PREFIX}{}", hex_encode(digest)).bytes());
    Ok(archive)
}

/// The files of an archive, by the headers in front of them.
fn read<'a>(archive: &'a [u8], config: &Config) -> Result<BTreeMap<Utf8PathBuf, &'a [u8]>> {
    if !archive.starts_with(&LOCAL_HEADER) {
        return Err(malformed("it does not start like one"));
    }
    let cut = || malformed("it ends too early");
    let mut files = BTreeMap::new();
    let mut rest = archive;
    while rest.starts_with(&LOCAL_HEADER) {
        // The manifest and the signature come on top.
        if files.len() > config.max_package_files + 1 {
            return Err(Error::TooManyFiles {
                count: files.len(),
                max: config.max_package_files,
            });
        }
        let (header, after) = rest
            .split_first_chunk::<LOCAL_HEADER_BYTES>()
            .ok_or_else(cut)?;
        let size = u32::from_le_bytes([header[22], header[23], header[24], header[25]]);
        let path_bytes = u16::from_le_bytes([header[26], header[27]]);
        let (path, after) = after
            .split_at_checked(usize::from(path_bytes))
            .ok_or_else(cut)?;
        let (bytes, after) = after.split_at_checked(size as usize).ok_or_else(cut)?;
        let path = std::str::from_utf8(path).map_err(|_| malformed("a path is not UTF-8"))?;
        let entry_path = digest::canonicalize_path(path).map_err(|reason| Error::InvalidPath {
            path: path.to_owned(),
            reason,
        })?;
        if files.insert(entry_path, bytes).is_some() {
            return Err(Error::DuplicateEntry {
                path: path.to_owned(),
            });
        }
        rest = after;
    }
    Ok(files)
}

/// The digest at the end of an archive.
fn comment(archive: &[u8]) -> Result<&str> {
    let comment = archive
        .split_last_chunk::<COMMENT_BYTES>()
        .and_then(|(_, comment)| std::str::from_utf8(comment).ok());
    comment
        .and_then(|comment| comment.strip_prefix(COMMENT_PREFIX))
        .ok_or_else(|| malformed("it does not end with a digest"))
}

/// The checksum of ZIP. Nothing here relies on it: the digest covers the files.
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut index = 0;
        while index < 256 {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 {
                    value >> 1 ^ 0xEDB8_8320
                } else {
                    value >> 1
                };
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    let step = |crc: u32, byte: &u8| crc >> 8 ^ TABLE[usize::from(crc as u8 ^ byte)];
    !bytes.iter().fold(!0, step)
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn the_checksum_is_the_one_of_zip() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }
}
