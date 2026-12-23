//! The key pair a server makes for itself, and the file it keeps it in (services.md §5).
//!
//! Players know a server by this key, and nobody else ever sees the private half: neither the
//! services nor we can pass for a server or take its identity away. The file is written in one place,
//! [`ServerIdentity::load_or_create`], and only its owner may read it.

use std::fs;
use std::io;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use crate::key::PublicKey;
use crate::private_file;
use crate::signature::{SIGNATURE_LEN, SigningKey};

const IDENTITY_KEY: &str = "identity_key";
/// DER of an Ed25519 `PrivateKeyInfo` up to the seed (RFC 8410 §7). Every field before it is constant.
const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// Why there is no identity. No variant quotes the file: the private key is in it.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// The file cannot be read or written.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// There is a file, and no key in it. It may be the damaged only copy, so it stays.
    #[error("there is no key in it; restore it, or move it away for a new one")]
    Malformed,
}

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

    /// Reads the key pair from the file at `path`, or makes one and writes it there.
    pub fn load_or_create(path: &Path) -> Result<Self, IdentityError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&Zeroizing::new(text)).ok_or(IdentityError::Malformed),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let identity = Self::generate()?;
                identity.save(path)?;
                Ok(identity)
            }
            Err(error) => Err(error.into()),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let table: toml::Table = text.parse().ok()?;
        let seed = Zeroizing::new(STANDARD.decode(table.get(IDENTITY_KEY)?.as_str()?).ok()?);
        let seed: Zeroizing<[u8; 32]> = Zeroizing::new(seed.as_slice().try_into().ok()?);
        Some(Self(SigningKey::from_seed(&seed)))
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        let seed = Zeroizing::new(STANDARD.encode(self.0.seed().as_slice()));
        let text = Zeroizing::new(format!(
            "# Keep this file secret and keep a copy: whoever has it can pass for this server, and\n\
             # without it players are warned that this is another server.\n\
             {IDENTITY_KEY} = \"{}\"\n",
            *seed,
        ));
        private_file::save(path, &text)
    }

    /// The public half: what players and the services know the server by.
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

#[cfg(test)]
mod tests;
