//! Which packages the operator lets start (security.md §10).
//!
//! A signature says who published a package, not that it is safe, so the operator decides twice:
//! whose signatures count, and which exact package may run under a name and version. A new
//! version, or the same one with other contents, is a new decision.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use semver::Version;
use sixm_security::admission::AdmissionMode;
use sixm_security::{KeyId, PublicKey};

use crate::config::server_cfg::TrustedKey;
use crate::error::{Error, Result};
use crate::manifest::ResourceName;
use crate::manifest::table::{
    invalid_key, optional_array_tables, optional_bool, optional_string, reject_unknown_keys,
    required_string,
};
use crate::package::ResourcePackage;
use crate::package::digest::{Digest, hex_encode};
use crate::signature::{PackageSignature, parse_base64, parse_digest, parse_key_id};

pub(crate) mod client;

pub use client::{ClientTrust, Tier};

/// Whom the operator trusts, and what may run.
#[derive(Debug, Clone, Default)]
pub struct TrustPolicy {
    publishers: BTreeMap<KeyId, Publisher>,
    enabled: BTreeMap<(ResourceName, Version), Enabled>,
}

#[derive(Debug, Clone)]
struct Publisher {
    key: PublicKey,
    revoked: bool,
}

/// The package that may run under one name and version.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Enabled {
    key_id: KeyId,
    digest: Digest,
}

/// Why a package may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "an unsigned package starts with a warning"]
pub enum Trusted {
    /// This publisher signed it and the operator enabled it.
    Signed(KeyId),
    /// It is not signed, which developer mode allows. Printing this gives the warning.
    Unsigned,
}

impl fmt::Display for Trusted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Signed(key_id) => write!(f, "signed by {key_id}"),
            Self::Unsigned => f.write_str("not signed: only developer mode starts it"),
        }
    }
}

/// What an operator writes to start a package that `key` signed, for the publisher to pass on.
pub fn lines_for_operator(package: &ResourcePackage, key: &PublicKey) -> String {
    let (id, name) = (key.key_id(), &package.manifest.name);
    format!(
        "# server.cfg\nsv_trusted_key {id} {}\n\n# trust.toml\n[[enabled]]\nname = \"{name}\"\n\
         version = \"{}\"\nkey_id = \"{id}\"\ndigest = \"sha256:{}\"\n",
        STANDARD.encode(key.as_bytes()),
        package.manifest.version,
        hex_encode(&package.digest)
    )
}

impl TrustPolicy {
    /// Reads the text of a `trust.toml`.
    pub fn parse(text: &str) -> Result<Self> {
        let table: toml::Table = text.parse().map_err(|error: toml::de::Error| {
            invalid_key("trust.toml", error.message().to_owned())
        })?;
        reject_unknown_keys(&table, &["publisher", "enabled"], "trust.toml")?;
        let mut policy = Self::default();
        for publisher in optional_array_tables(&table, "publisher")? {
            read_publisher(&mut policy.publishers, publisher, &[])?;
        }
        for enabled in optional_array_tables(&table, "enabled")? {
            policy.add_enabled(enabled)?;
        }
        Ok(policy)
    }

    /// Trusts the publisher of a `sv_trusted_key` line of `server.cfg`.
    pub fn trust(&mut self, key: &TrustedKey) -> Result<()> {
        let key = read_key(&key.key_id, &key.public_key)?;
        add_publisher(&mut self.publishers, key, false);
        Ok(())
    }

    /// The key of a publisher the operator trusts.
    pub(crate) fn publisher(&self, key_id: KeyId) -> Option<&PublicKey> {
        let publisher = self.publishers.get(&key_id)?;
        (!publisher.revoked).then_some(&publisher.key)
    }

    /// Decides whether `package` may start. `signature` is its `resource.sig`, if it has one.
    ///
    /// Developer mode only makes up for a missing signature. One that is there has to be right.
    pub fn check(
        &self,
        package: &ResourcePackage,
        signature: Option<&PackageSignature>,
        mode: AdmissionMode,
    ) -> Result<Trusted> {
        let (name, version) = (&package.manifest.name, &package.manifest.version);
        let refused = |reason: String| Error::NotTrusted {
            package: format!("{name} {version}"),
            reason,
        };
        let Some(signature) = signature else {
            if mode == AdmissionMode::Developer {
                return Ok(Trusted::Unsigned);
            }
            return Err(refused("it is not signed".to_owned()));
        };
        let key_id = signature.key_id;
        let Some(publisher) = self.publishers.get(&key_id) else {
            return Err(refused(format!("its key {key_id} is not a trusted one")));
        };
        if publisher.revoked {
            return Err(refused(format!("its key {key_id} is revoked")));
        }
        signature.verify(package, &publisher.key)?;

        let digest = hex_encode(&package.digest);
        let Some(enabled) = self.enabled.get(&(name.clone(), version.clone())) else {
            return Err(refused(format!(
                "this version is not enabled; its digest is sha256:{digest}"
            )));
        };
        if enabled.key_id != key_id {
            return Err(refused(format!(
                "it is enabled for key {}, not for {key_id}",
                enabled.key_id
            )));
        }
        if enabled.digest != package.digest {
            return Err(refused(format!(
                "it is enabled with digest sha256:{}, not with sha256:{digest}",
                hex_encode(&enabled.digest)
            )));
        }
        Ok(Trusted::Signed(key_id))
    }

    fn add_enabled(&mut self, table: &toml::Table) -> Result<()> {
        reject_unknown_keys(table, &["name", "version", "key_id", "digest"], "enabled")?;
        let name = ResourceName::parse(required_string(table, "name")?)?;
        let version = required_string(table, "version")?;
        let version = Version::parse(version)
            .map_err(|error| invalid_key("version", format!("`{version}`: {error}")))?;
        let digest = required_string(table, "digest")?;
        let hex = digest
            .strip_prefix("sha256:")
            .ok_or_else(|| invalid_key("digest", "expected sha256:<64 hexadecimal digits>"))?;
        let enabled = Enabled {
            key_id: parse_key_id(required_string(table, "key_id")?)?,
            digest: parse_digest("digest", hex)?,
        };
        let twice = format!("{name} {version} is there twice");
        if self.enabled.insert((name, version), enabled).is_some() {
            return Err(invalid_key("enabled", twice));
        }
        Ok(())
    }
}

/// Adds what a `[[publisher]]` says, which may have the keys `more` too.
fn read_publisher(
    publishers: &mut BTreeMap<KeyId, Publisher>,
    table: &toml::Table,
    more: &[&str],
) -> Result<KeyId> {
    let known = ["key_id", "public_key", "name", "revoked"];
    reject_unknown_keys(table, &[&known, more].concat(), "publisher")?;
    // For the reader of the file only.
    optional_string(table, "name")?;
    let key = read_key(
        required_string(table, "key_id")?,
        required_string(table, "public_key")?,
    )?;
    let key_id = key.key_id();
    add_publisher(publishers, key, optional_bool(table, "revoked", false)?);
    Ok(key_id)
}

fn read_key(key_id: &str, public_key: &str) -> Result<PublicKey> {
    let key_id = parse_key_id(key_id)?;
    let key = PublicKey::from_bytes(&parse_base64("public_key", public_key)?)
        .map_err(|error| invalid_key("public_key", error.to_string()))?;
    if key.key_id() != key_id {
        let reason = format!("{key_id} is not the id of this key, {} is", key.key_id());
        return Err(invalid_key("key_id", reason));
    }
    Ok(key)
}

/// The same key again changes nothing, except that a revocation stays.
fn add_publisher(publishers: &mut BTreeMap<KeyId, Publisher>, key: PublicKey, revoked: bool) {
    let publisher = publishers.entry(key.key_id());
    publisher.or_insert(Publisher { key, revoked }).revoked |= revoked;
}
