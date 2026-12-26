//! The update manifest: what a channel offers, and who says so (launcher.md §7.1, ADR-0027).
//!
//! `manifest.toml.sig` holds everything the check needs, in base64 and with fixed widths:
//!
//! | Bytes | Field |
//! |---|---|
//! | 1 | version of this layout, `1` |
//! | 8 | [`KeyId`] of the root key |
//! | 32 | the release key |
//! | 8, 8 | from when and until when it may sign, in Unix seconds, little-endian |
//! | 64 | signature of the root key over the 57 bytes before it |
//! | 64 | signature of the release key over the exact bytes of `manifest.toml` |
//!
//! So nothing is parsed before its signature was checked. Whatever else a root key signs one day has
//! another length than those 57 bytes.

use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use semver::Version;
use serde::Deserialize;
use sixm_security::{
    KeyId, MAX_CLOCK_SKEW_SECS, PublicKey, SIGNATURE_LEN, Validity, verify_detached,
};
use thiserror::Error;
use time::{Date, OffsetDateTime};

use crate::channel::Channel;
use crate::digest::FileDigest;

/// The schema of the manifest that this launcher reads.
pub const MANIFEST_SCHEMA: u32 = 1;
const LAYOUT: u8 = 1;
/// The keys at the top of a manifest.
const KEYS: [&str; 10] = [
    "schema",
    "channel",
    "sequence",
    "published",
    "expires_at",
    "notes_url",
    "client",
    "cef",
    "pengvin",
    "launcher",
];

/// The root keys of SixM.
///
/// Empty until the maintainers have made theirs on hardware tokens (ADR-0027), and until then every
/// manifest is refused.
pub const TRUST_ANCHORS: &[TrustAnchor] = &[];

/// Why a manifest is refused. What is installed stays as it is.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// The signature file has another shape.
    #[error("the signature of the manifest cannot be read")]
    SignatureFile,
    /// This launcher does not trust the root key.
    #[error("the manifest comes from the root key {0}, which this launcher does not trust")]
    UnknownRoot(KeyId),
    /// The root key did not sign the release key.
    #[error("the root key {0} did not sign the release key")]
    Certificate(KeyId),
    /// The release key may not sign yet.
    #[error("the release key is valid from {0}: is the clock of this computer right?")]
    ReleaseKeyTooNew(Date),
    /// The release key may not sign any more.
    #[error("the release key expired on {0}: update the launcher, or wait for a new manifest")]
    ReleaseKeyExpired(Date),
    /// A root key took the release key back.
    #[error("the release key {0} was revoked: wait for a new manifest")]
    ReleaseKeyRevoked(KeyId),
    /// The list of revoked release keys has another shape.
    #[error("the list of revoked release keys cannot be read")]
    RevocationFile,
    /// The root key did not sign that list.
    #[error("the root key {0} did not sign the list of revoked release keys")]
    Revocation(KeyId),
    /// The manifest is not what the release key signed.
    #[error("the manifest is not the one that was signed")]
    Signature,
    /// The manifest is not UTF-8.
    #[error("the manifest is not a text")]
    NotText,
    /// The manifest does not fit the schema.
    #[error("invalid manifest: {0}")]
    Parse(#[from] toml::de::Error),
    /// The manifest is for other launchers.
    #[error("the manifest has schema {0:?}, this launcher reads {MANIFEST_SCHEMA}")]
    Schema(Option<i64>),
    /// The name of a file leads somewhere else.
    #[error("`{0}` is not the name of a file")]
    FileName(String),
    /// The manifest is the one of another channel.
    #[error("the manifest is for {found:?}, not for {wanted:?}")]
    Channel {
        /// The one the user chose.
        wanted: Channel,
        /// The one in the manifest.
        found: Channel,
    },
    /// A newer manifest was accepted before.
    #[error("the manifest is number {found}, and number {last} was here before")]
    Replayed {
        /// The number of the newest one.
        last: u64,
        /// The number of this one.
        found: u64,
    },
    /// Another manifest with the same number was accepted before.
    #[error("there are two manifests with number {0}")]
    Rewritten(u64),
    /// The manifest is too old for a new install.
    #[error("the manifest expired on {0}: is the clock of this computer right?")]
    Expired(Date),
    /// The client needs a newer launcher.
    #[error("the client needs launcher {0} or newer")]
    LauncherTooOld(Version),
}

/// A root key that this launcher trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustAnchor {
    /// The Ed25519 key.
    pub key: [u8; 32],
    /// The last launcher that trusts it, once its successor is pinned too.
    pub retires_after: Option<Version>,
}

impl TrustAnchor {
    /// The one with this id that the launcher `own` trusts.
    pub(crate) fn find<'a>(
        anchors: &'a [Self],
        id: KeyId,
        own: &Version,
    ) -> Result<&'a Self, ManifestError> {
        let anchor = anchors.iter().find(|it| it.is(id, own));
        anchor.ok_or(ManifestError::UnknownRoot(id))
    }

    fn is(&self, id: KeyId, own: &Version) -> bool {
        let is_retired = self.retires_after.as_ref().is_some_and(|last| own > last);
        !is_retired && PublicKey::from_bytes(&self.key).is_ok_and(|key| key.key_id() == id)
    }
}

/// What a root key signs: that a release key may sign manifests for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReleaseKeyCert {
    /// The root key that signs it.
    pub root: KeyId,
    /// The Ed25519 key that signs manifests.
    pub key: [u8; 32],
    /// When it may.
    pub validity: Validity,
}

impl ReleaseKeyCert {
    /// The exact bytes that the root key signs.
    pub fn to_bytes(&self) -> Vec<u8> {
        [
            &[LAYOUT][..],
            self.root.as_bytes(),
            &self.key,
            &self.validity.issued_at.to_le_bytes(),
            &self.validity.expires_at.to_le_bytes(),
        ]
        .concat()
    }
}

/// The contents of a `manifest.toml.sig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestSignature {
    /// Who may sign the manifest.
    pub certificate: ReleaseKeyCert,
    /// The root key over [`ReleaseKeyCert::to_bytes`].
    pub by_root: [u8; SIGNATURE_LEN],
    /// The release key over the manifest.
    pub by_release_key: [u8; SIGNATURE_LEN],
}

impl ManifestSignature {
    /// Reads the file. It says nothing about who signed.
    pub fn parse(file: &[u8]) -> Result<Self, ManifestError> {
        let bytes = STANDARD.decode(file.trim_ascii());
        Self::from_bytes(&bytes.map_err(|_| ManifestError::SignatureFile)?)
    }

    /// Reads what the file holds in base64.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ManifestError> {
        let read = || {
            let rest = &mut &bytes[..];
            let [LAYOUT] = take(rest)? else {
                return None;
            };
            let signature = Self {
                certificate: ReleaseKeyCert {
                    root: KeyId::from_bytes(take(rest)?),
                    key: take(rest)?,
                    validity: Validity {
                        issued_at: u64::from_le_bytes(take(rest)?),
                        expires_at: u64::from_le_bytes(take(rest)?),
                    },
                },
                by_root: take(rest)?,
                by_release_key: take(rest)?,
            };
            rest.is_empty().then_some(signature)
        };
        read().ok_or(ManifestError::SignatureFile)
    }

    /// The text of the file.
    pub fn to_text(&self) -> String {
        let certificate = self.certificate.to_bytes();
        let bytes = [&certificate[..], &self.by_root, &self.by_release_key].concat();
        STANDARD.encode(bytes) + "\n"
    }

    /// From a trusted root key to the bytes of the manifest. Every step fails closed.
    fn check(
        &self,
        manifest: &[u8],
        anchors: &[TrustAnchor],
        revoked: &[[u8; 32]],
        own: &Version,
        now: OffsetDateTime,
    ) -> Result<(), ManifestError> {
        let ReleaseKeyCert {
            root,
            key,
            validity,
        } = self.certificate;
        let anchor = TrustAnchor::find(anchors, root, own)?;
        verify_detached(&anchor.key, &self.certificate.to_bytes(), &self.by_root)
            .map_err(|_| ManifestError::Certificate(root))?;
        if revoked.contains(&key) {
            let id = PublicKey::from_bytes(&key).map_err(|_| ManifestError::Signature)?;
            return Err(ManifestError::ReleaseKeyRevoked(id.key_id()));
        }
        // A clock before 1970 is wrong, and no key is that old.
        let now = u64::try_from(now.unix_timestamp()).unwrap_or(0);
        validity.check(now, MAX_CLOCK_SKEW_SECS).map_err(|_| {
            if now < validity.issued_at {
                ManifestError::ReleaseKeyTooNew(date(validity.issued_at))
            } else {
                ManifestError::ReleaseKeyExpired(date(validity.expires_at))
            }
        })?;
        verify_detached(&key, manifest, &self.by_release_key).map_err(|_| ManifestError::Signature)
    }
}

fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
    let (field, after) = rest.split_first_chunk()?;
    *rest = after;
    Some(*field)
}

fn date(unix_seconds: u64) -> Date {
    let seconds = i64::try_from(unix_seconds).unwrap_or(i64::MAX);
    OffsetDateTime::from_unix_timestamp(seconds).map_or(Date::MAX, OffsetDateTime::date)
}

/// A file that a channel offers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    /// Its version.
    pub version: Version,
    /// Its name beside the manifest, without a folder.
    pub file: String,
    /// What it must hash to.
    pub sha256: FileDigest,
    /// Its length in bytes.
    pub size: u64,
    /// The oldest layer that loads it, such as `larp/1.1.0`.
    #[serde(default)]
    pub min_layer: Option<String>,
    /// The layers it was tested with.
    #[serde(default)]
    pub tested_layers: Vec<String>,
}

/// The client for PengVIn: three files that move together, so a channel has all of them or none.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PengvinClient {
    /// Their version.
    pub version: Version,
    /// The oldest PengVIn that loads them.
    #[serde(default)]
    pub min_layer: Option<String>,
    /// The layers they were tested with.
    #[serde(default)]
    pub tested_layers: Vec<String>,
    /// The library that PengVIn loads.
    pub library: ClientFile,
    /// The program beside it.
    pub helper: ClientFile,
    /// The `mod.toml` of the package.
    #[serde(rename = "mod")]
    pub manifest: ClientFile,
}

/// One file of a client.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientFile {
    /// Its name beside the manifest, without a folder.
    pub file: String,
    /// What it must hash to.
    pub sha256: FileDigest,
    /// Its length in bytes.
    pub size: u64,
}

/// The launcher for one system.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformFile {
    /// The target triple.
    pub target: String,
    /// Its name beside the manifest, without a folder.
    pub file: String,
    /// What it must hash to.
    pub sha256: FileDigest,
    /// Its length in bytes.
    pub size: u64,
}

/// What the manifest says about launchers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LauncherRelease {
    /// The oldest one that can start the client of this manifest.
    pub min_version: Version,
    /// The newest one, for each system.
    #[serde(default)]
    pub platform: Vec<PlatformFile>,
}

/// What a channel offers.
///
/// A key at the top that a launcher does not know is skipped, so that a channel can offer more later.
/// What an old launcher must not skip gets another `schema` (launcher.md §7.1).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    /// Version of the schema.
    pub schema: u32,
    /// The channel it is for.
    pub channel: Channel,
    /// Higher in every manifest of the channel.
    pub sequence: u64,
    /// When it was made.
    #[serde(with = "time::serde::rfc3339")]
    pub published: OffsetDateTime,
    /// After this nothing new is installed from it.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// The page of the release.
    #[serde(default)]
    pub notes_url: Option<String>,
    /// The client DLL.
    pub client: Artifact,
    /// The browser for the pages of resources.
    #[serde(default)]
    pub cef: Option<Artifact>,
    /// The client for PengVIn.
    #[serde(default)]
    pub pengvin: Option<PengvinClient>,
    /// The launchers.
    pub launcher: LauncherRelease,
}

impl Manifest {
    /// The client, if the launcher with the version `own` can start it.
    pub fn client_for(&self, own: &Version) -> Result<&Artifact, ManifestError> {
        let needed = &self.launcher.min_version;
        if own < needed {
            return Err(ManifestError::LauncherTooOld(needed.clone()));
        }
        Ok(&self.client)
    }

    /// Reads a manifest. It says nothing about who made it: see [`verify`].
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::NotText)?;
        let table: toml::Table = text.parse()?;
        // First, because another schema has other keys.
        let schema = table.get("schema").and_then(toml::Value::as_integer);
        if schema != Some(MANIFEST_SCHEMA.into()) {
            return Err(ManifestError::Schema(schema));
        }
        for key in table.keys().filter(|it| !KEYS.contains(&it.as_str())) {
            tracing::warn!(
                key,
                "a part of the manifest that this launcher does not know"
            );
        }
        let manifest: Self = table.try_into()?;
        let artifacts = [Some(&manifest.client), manifest.cef.as_ref()];
        let files = artifacts.into_iter().flatten().map(|it| &it.file);
        let pengvin = manifest.pengvin.iter();
        let pengvin = pengvin.flat_map(|it| [&it.library, &it.helper, &it.manifest]);
        let files = files.chain(pengvin.map(|it| &it.file));
        let launchers = manifest.launcher.platform.iter().map(|it| &it.file);
        let bad = files.chain(launchers).find(|it| !is_file_name(it)).cloned();
        match bad {
            Some(name) => Err(ManifestError::FileName(name)),
            None => Ok(manifest),
        }
    }
}

/// The launcher writes a file with this name, so it may not lead out of a folder on any system.
pub(crate) fn is_file_name(name: &str) -> bool {
    let is_plain = |it: u8| it.is_ascii_alphanumeric() || b"._-+".contains(&it);
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(is_plain)
}

/// The newest manifest of a channel that was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accepted {
    /// Its number.
    pub sequence: u64,
    /// The digest of its bytes.
    pub sha256: FileDigest,
}

/// Who asks for a manifest.
#[derive(Clone, Debug)]
pub struct Request<'a> {
    /// The channel the user chose.
    pub channel: Channel,
    /// The version of the launcher.
    pub own: &'a Version,
    /// The time.
    pub now: SystemTime,
    /// What was accepted before on this channel.
    pub last: Option<Accepted>,
}

/// Reads a manifest that one of `anchors` vouches for, if it may be installed from now.
///
/// `bytes` is `manifest.toml` and `signature` is `manifest.toml.sig`, both as they were served.
/// `revoked` are the release keys that sign nothing any more.
pub fn verify(
    bytes: &[u8],
    signature: &[u8],
    anchors: &[TrustAnchor],
    revoked: &[[u8; 32]],
    request: &Request<'_>,
) -> Result<Manifest, ManifestError> {
    let now = OffsetDateTime::from(request.now);
    ManifestSignature::parse(signature)?.check(bytes, anchors, revoked, request.own, now)?;
    let manifest = Manifest::parse(bytes)?;
    if manifest.channel != request.channel {
        return Err(ManifestError::Channel {
            wanted: request.channel,
            found: manifest.channel,
        });
    }
    let found = manifest.sequence;
    match request.last {
        Some(last) if found < last.sequence => {
            return Err(ManifestError::Replayed {
                last: last.sequence,
                found,
            });
        }
        Some(last) if found == last.sequence && FileDigest::of(bytes) != last.sha256 => {
            return Err(ManifestError::Rewritten(found));
        }
        _ => {}
    }
    if now > manifest.expires_at {
        return Err(ManifestError::Expired(manifest.expires_at.date()));
    }
    Ok(manifest)
}
