//! Release keys that a root key took back before their end (ADR-0027).
//!
//! `revoked.sig` lies beside the manifest of a channel once a release key leaked. In base64:
//!
//! | Bytes | Field |
//! |---|---|
//! | 1 | version of this layout, `2` |
//! | 8 | [`KeyId`] of the root key |
//! | 32 each | the release keys |
//! | 64 | signature of the root key over everything before it |
//!
//! With whole keys the signed part never has the 57 bytes of a certificate, so neither can pass for
//! the other. An old list may come again, because a launcher never forgets a key that was on one.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use semver::Version;
use sixm_security::{KeyId, SIGNATURE_LEN, verify_detached};

use crate::manifest::{ManifestError, TrustAnchor};

const LAYOUT: u8 = 2;

/// What a root key signs to take release keys back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revocations {
    /// The root key that signs it.
    pub root: KeyId,
    /// The Ed25519 keys that sign no manifest any more.
    pub keys: Vec<[u8; 32]>,
}

impl Revocations {
    /// The exact bytes that the root key signs.
    pub fn to_bytes(&self) -> Vec<u8> {
        [
            &[LAYOUT][..],
            self.root.as_bytes(),
            self.keys.as_flattened(),
        ]
        .concat()
    }

    /// The text of the file: what [`Self::to_bytes`] gave, and the signature of the root key over it.
    pub fn to_text(signed: &[u8], by_root: &[u8; SIGNATURE_LEN]) -> String {
        STANDARD.encode([signed, by_root].concat()) + "\n"
    }

    /// Reads the file, if one of `anchors` vouches for it. `own` is the version of the launcher.
    pub fn verify(
        file: &[u8],
        anchors: &[TrustAnchor],
        own: &Version,
    ) -> Result<Self, ManifestError> {
        let bytes = STANDARD.decode(file.trim_ascii()).unwrap_or_default();
        let read = || {
            let (signed, by_root) = bytes.split_last_chunk::<SIGNATURE_LEN>()?;
            let (&[LAYOUT], rest) = signed.split_first_chunk()? else {
                return None;
            };
            let (root, rest) = rest.split_first_chunk()?;
            Some((signed, by_root, KeyId::from_bytes(*root), rest.as_chunks()))
        };
        let Some((signed, by_root, root, (keys, []))) = read() else {
            return Err(ManifestError::RevocationFile);
        };
        let anchor = TrustAnchor::find(anchors, root, own)?;
        verify_detached(&anchor.key, signed, by_root)
            .map_err(|_| ManifestError::Revocation(root))?;
        let keys = keys.to_vec();
        Ok(Self { root, keys })
    }
}
