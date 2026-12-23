//! The license file of a server: its certificate and the identity key it made for itself
//! (services.md §5).
//!
//! The services never see the private key, so whoever breaks into them still cannot pass for a
//! server. It is written in one place, [`LicenseFile::save`], and only the owner of that file may
//! read it. Without a certificate that verifies, the server runs in developer mode, and a
//! [`DeveloperReason`] says why.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use crate::error::Error;
use crate::key::{KeySet, PublicKey, RegisteredKid};
use crate::signature::{SIGNATURE_LEN, SigningKey};
use crate::token::license::{LICENSE_CERTIFICATE_LEN, LicenseClaims};

const CERTIFICATE: &str = "certificate";
const IDENTITY_KEY: &str = "identity_key";
/// DER of an Ed25519 `PrivateKeyInfo` up to the seed (RFC 8410 §7). Every field before it is constant.
const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// The key pair a server is known by. It is made on the machine of the server.
#[derive(Debug, Clone)]
pub struct ServerIdentity(SigningKey);

impl ServerIdentity {
    /// Makes a new key pair from the random source of the system.
    pub fn generate() -> io::Result<Self> {
        let mut seed = Zeroizing::new([0; 32]);
        getrandom::fill(seed.as_mut_slice()).map_err(io::Error::other)?;
        Ok(Self(SigningKey::from_seed(&seed)))
    }

    /// The public half: what a certificate names.
    pub fn public_key(&self) -> PublicKey {
        self.0.public_key()
    }

    /// The key pair itself.
    pub fn signing_key(&self) -> &SigningKey {
        &self.0
    }

    /// The key pair as PKCS #8, for the certificate of the transport (RFC 8410).
    pub fn to_pkcs8(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new([PKCS8_PREFIX.as_slice(), self.0.seed().as_slice()].concat())
    }

    /// Signs exactly `message`.
    pub fn sign(&self, message: &[u8]) -> [u8; SIGNATURE_LEN] {
        self.0.sign(message)
    }
}

/// Why a server runs in developer mode. The text is its log line.
///
/// No variant quotes the file: the private key is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeveloperReason {
    /// There is no license file.
    #[error("there is no license file")]
    MissingFile,
    /// The file cannot be read, or a part of it is missing.
    #[error("the license file cannot be read or is not complete")]
    Unreadable,
    /// The file has a field this version does not know.
    #[error("the license file has a field that this version does not know")]
    UnknownField,
    /// `identity_key` is not a key.
    #[error("the identity key in the license file is malformed")]
    MalformedIdentity,
    /// `certificate` is not a certificate of this version.
    #[error("the certificate in the license file is malformed")]
    MalformedCertificate,
    /// The certificate has expired.
    #[error("the license certificate has expired")]
    Expired,
    /// The certificate starts in the future.
    #[error("the license certificate is not valid yet; check the clock of this machine")]
    NotYetValid,
    /// This build does not trust the key that signed the certificate.
    #[error("the license certificate is signed with a key that this version does not trust")]
    ForeignKey,
    /// The signature does not match the certificate.
    #[error("the signature of the license certificate is wrong")]
    BadSignature,
    /// The certificate names the identity key of another server.
    #[error("the license certificate is for another server key")]
    ServerKeyMismatch,
}

impl From<Error> for DeveloperReason {
    fn from(error: Error) -> Self {
        match error {
            Error::Expired { .. } => Self::Expired,
            Error::NotYetValid { .. } => Self::NotYetValid,
            Error::UnknownKid(_) | Error::WrongKeyPurpose { .. } | Error::InvalidKid(_) => {
                Self::ForeignKey
            }
            Error::InvalidSignature => Self::BadSignature,
            Error::WrongServer => Self::ServerKeyMismatch,
            _ => Self::MalformedCertificate,
        }
    }
}

/// What `sixm-license.toml` holds.
///
/// [`Display`](fmt::Display) writes the public part as TOML; the private key is only in what
/// [`save`](Self::save) writes.
#[derive(Clone)]
pub struct LicenseFile {
    /// The certificate as the services sent it. [`verify`](Self::verify) says if it is good.
    pub certificate: [u8; LICENSE_CERTIFICATE_LEN],
    /// The key pair the certificate is for.
    pub identity: ServerIdentity,
}

impl LicenseFile {
    /// Reads the file at `path`.
    pub fn load(path: &Path) -> Result<Self, DeveloperReason> {
        let text = fs::read_to_string(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => DeveloperReason::MissingFile,
            _ => DeveloperReason::Unreadable,
        })?;
        Self::parse(&Zeroizing::new(text))
    }

    fn parse(text: &str) -> Result<Self, DeveloperReason> {
        let table: toml::Table = text.parse().map_err(|_| DeveloperReason::Unreadable)?;
        if table
            .keys()
            .any(|key| key != CERTIFICATE && key != IDENTITY_KEY)
        {
            return Err(DeveloperReason::UnknownField);
        }
        let field = |name| table.get(name).ok_or(DeveloperReason::Unreadable);
        let (certificate, seed) = (field(CERTIFICATE)?, field(IDENTITY_KEY)?);
        let seed = Zeroizing::new(bytes(seed).ok_or(DeveloperReason::MalformedIdentity)?);
        Ok(Self {
            certificate: bytes(certificate).ok_or(DeveloperReason::MalformedCertificate)?,
            identity: ServerIdentity(SigningKey::from_seed(&seed)),
        })
    }

    /// Reads the certificate, if `keys` signed it for this identity and it is valid at `now`
    /// (Unix seconds). A server passes [`PublicKeySet::embedded`](crate::PublicKeySet::embedded).
    pub fn verify(
        &self,
        keys: &KeySet<RegisteredKid>,
        now: u64,
    ) -> Result<LicenseClaims, DeveloperReason> {
        let server_key = self.identity.public_key();
        Ok(LicenseClaims::verify(
            &self.certificate,
            keys,
            server_key.as_bytes(),
            now,
        )?)
    }

    /// Writes the file, private key included, so that only its owner may read it.
    ///
    /// The old file stays until the new one is complete: the key in it exists nowhere else.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut new = path.as_os_str().to_owned();
        new.push(".new");
        let new = Path::new(&new);
        // One that an interrupted save left.
        match fs::remove_file(new) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let written = self.write_new(new).and_then(|()| fs::rename(new, path));
        if written.is_err() {
            let _ = fs::remove_file(new);
        }
        written
    }

    fn write_new(&self, path: &Path) -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(path)?;
        #[cfg(windows)]
        owner_only(path)?;
        let seed = Zeroizing::new(STANDARD.encode(self.identity.0.seed().as_slice()));
        let text = Zeroizing::new(format!(
            "# Keep this file secret: with `{IDENTITY_KEY}`, others can pass for this server.\n\
             {CERTIFICATE} = \"{}\"\n{IDENTITY_KEY} = \"{}\"\n",
            STANDARD.encode(self.certificate),
            *seed,
        ));
        file.write_all(text.as_bytes())?;
        file.sync_all()
    }
}

impl fmt::Display for LicenseFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let server_key = self.identity.public_key();
        writeln!(
            f,
            "{CERTIFICATE} = \"{}\"",
            STANDARD.encode(self.certificate)
        )?;
        writeln!(
            f,
            "server_key = \"{}\"",
            STANDARD.encode(server_key.as_bytes())
        )
    }
}

impl fmt::Debug for LicenseFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LicenseFile")
            .field("server_key", &self.identity.public_key())
            .finish_non_exhaustive()
    }
}

fn bytes<const N: usize>(value: &toml::Value) -> Option<[u8; N]> {
    let decoded = Zeroizing::new(STANDARD.decode(value.as_str()?).ok()?);
    decoded.as_slice().try_into().ok()
}

/// Leaves one entry in the access list of the file: all rights for its owner.
///
/// The Windows call for this needs `unsafe`, which a core crate does not have; `icacls` is a part
/// of Windows. `S-1-3-4` is the number of "owner rights": names depend on the language.
#[cfg(windows)]
fn owner_only(path: &Path) -> io::Result<()> {
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::other("SystemRoot is not set, so icacls cannot be found"))?;
    let done = std::process::Command::new(Path::new(&system).join("System32").join("icacls.exe"))
        .arg(path)
        .args(["/inheritance:r", "/grant:r", "*S-1-3-4:F"])
        .output()?;
    if done.status.success() {
        return Ok(());
    }
    Err(io::Error::other(
        "icacls could not make the license file private",
    ))
}

#[cfg(test)]
mod tests;
