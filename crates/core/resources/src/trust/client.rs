//! Whom a player trusts with the packages a server sends (scripting.md §4.6).
//!
//! A signature counts when its key is one of the player's own list, or when the operator vouches
//! for it: the server signs a [`statement`] with the key the player pinned. The statement and the
//! signature of the publisher are both checked, so neither a server nor a publisher can make up a
//! package of the other.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sixm_net::Fingerprint;
use sixm_proto::OperatorStatement;
use sixm_security::admission::AdmissionMode;
use sixm_security::{KeyId, PublicKey, SigningKey, verify_detached};

use super::{Publisher, add_publisher, read_publisher};
use crate::error::Result;
use crate::manifest::ResourceName;
use crate::manifest::table::{invalid_key, optional_array_tables, reject_unknown_keys};
use crate::transfer::{Advert, Signed};

/// Keeps a signature of the server's key for this from being one for anything else.
const STATEMENT: &[u8] = b"sixm operator statement 1\0";

/// The player's own list, `trust/publishers.toml`. No server can write it.
#[derive(Debug, Clone, Default)]
pub struct ClientTrust {
    publishers: BTreeMap<KeyId, Publisher>,
    /// Resources that only these keys may sign.
    owners: BTreeMap<ResourceName, BTreeSet<KeyId>>,
}

/// Why a client runs a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "it belongs in the log"]
pub enum Tier {
    /// The player trusts this publisher.
    Publisher(KeyId),
    /// The operator trusts this publisher.
    Operator(KeyId),
    /// The server the player chose sent it, and checked it before.
    Server,
    /// Only developer mode takes it.
    Developer,
}

impl fmt::Display for Tier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Publisher(key_id) => write!(f, "signed by {key_id}, which you trust"),
            Self::Operator(key_id) => write!(f, "signed by {key_id}, which the operator trusts"),
            Self::Server => f.write_str("not signed: the server vouches for it"),
            Self::Developer => f.write_str("nobody vouches for it: only developer mode takes it"),
        }
    }
}

impl ClientTrust {
    /// Reads the text of a `publishers.toml`: `[[publisher]]` as in `trust.toml`, with the
    /// `resources` that nobody else may sign.
    pub fn parse(text: &str) -> Result<Self> {
        let table: toml::Table = text.parse().map_err(|error: toml::de::Error| {
            invalid_key("publishers.toml", error.message().to_owned())
        })?;
        reject_unknown_keys(&table, &["publisher"], "publishers.toml")?;
        let mut trust = Self::default();
        for publisher in optional_array_tables(&table, "publisher")? {
            let key_id = read_publisher(&mut trust.publishers, publisher, &["resources"])?;
            let names = match publisher.get("resources") {
                Some(toml::Value::Array(names)) => names.as_slice(),
                Some(_) => return Err(invalid_key("resources", "expected a list of names")),
                None => &[],
            };
            for name in names {
                let name = name.as_str().unwrap_or_default();
                let owners = trust.owners.entry(ResourceName::parse(name)?);
                owners.or_default().insert(key_id);
            }
        }
        Ok(trust)
    }

    /// Trusts a publisher.
    pub fn trust(&mut self, key: &PublicKey) {
        add_publisher(&mut self.publishers, *key, false);
    }

    /// Decides whether a package may run. `server` is the key the player pinned. The error says
    /// what is wrong.
    ///
    /// Developer mode makes up for a signature nobody knows, not for one that is wrong.
    pub(crate) fn check(
        &self,
        advert: &Advert,
        server: Fingerprint,
        mode: AdmissionMode,
    ) -> std::result::Result<Tier, String> {
        let is_developer = mode == AdmissionMode::Developer;
        let owners = self.owners.get(&advert.name);
        let Some(signed) = advert.signed else {
            return match owners {
                _ if is_developer => Ok(Tier::Developer),
                Some(_) => Err("it is not signed, and you trust only its publisher".to_owned()),
                None => Ok(Tier::Server),
            };
        };
        let key_id = signed.key_id;
        if owners.is_some_and(|owners| !owners.contains(&key_id)) {
            return Err(format!("{key_id} is not the publisher you trust for it"));
        }
        if let Some(publisher) = self.publishers.get(&key_id) {
            if publisher.revoked {
                return Err(format!("its key {key_id} is revoked"));
            }
            verify(advert, signed, &publisher.key)?;
            return Ok(Tier::Publisher(key_id));
        }
        if let Some(statement) = &advert.statement {
            verify(advert, signed, &accepted(advert, statement, server)?)?;
            return Ok(Tier::Operator(key_id));
        }
        if is_developer {
            return Ok(Tier::Developer);
        }
        Err(format!(
            "neither you nor the operator trusts its key {key_id}"
        ))
    }
}

fn verify(advert: &Advert, signed: Signed, key: &PublicKey) -> std::result::Result<(), String> {
    verify_detached(key.as_bytes(), &advert.digest, &signed.signature)
        .map_err(|_| format!("the signature is not one of key {}", signed.key_id))
}

/// The key the operator vouches for, once it is certain that it was the operator.
fn accepted(
    advert: &Advert,
    statement: &OperatorStatement,
    server: Fingerprint,
) -> std::result::Result<PublicKey, String> {
    let refused = |why: &str| format!("the statement of the operator {why}");
    let of_server = PublicKey::from_bytes(&statement.server_key).ok();
    if of_server.is_none_or(|key| key.fingerprint() != server) {
        return Err(refused("is not of this server"));
    }
    let signature = statement.signature[..].try_into();
    let signature = signature.map_err(|_| refused("has no whole signature"))?;
    let said = said(advert, &statement.publisher_key);
    verify_detached(&statement.server_key, &said, &signature)
        .map_err(|_| refused("has a wrong signature"))?;
    let publisher = PublicKey::from_bytes(&statement.publisher_key);
    let publisher = publisher.map_err(|_| refused("names no key"))?;
    match advert.signed {
        Some(signed) if publisher.key_id() == signed.key_id => Ok(publisher),
        _ => Err(refused("is about another key")),
    }
}

/// Says with the identity key of a server that its operator accepts `publisher` for a package.
pub(crate) fn statement(
    advert: &Advert,
    publisher: &PublicKey,
    server: &SigningKey,
) -> OperatorStatement {
    let signature = server.sign(&said(advert, publisher.as_bytes()));
    OperatorStatement {
        server_key: *server.public_key().as_bytes(),
        publisher_key: *publisher.as_bytes(),
        signature: signature.to_vec(),
    }
}

/// The bytes the server signs. Both texts have no zero in them, so they cannot run into each other.
fn said(advert: &Advert, publisher: &[u8; 32]) -> Vec<u8> {
    let mut said = STATEMENT.to_vec();
    said.extend(advert.digest);
    said.extend(publisher);
    said.extend(advert.name.as_str().bytes().chain([0]));
    said.extend(advert.version.to_string().bytes());
    said
}
