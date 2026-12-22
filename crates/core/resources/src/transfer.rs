//! How a client gets the packages of a server: what the server says of each ([`Advert`]), what it
//! sends ([`Offer`], [`Uploads`]) and why a client does without one ([`Failure`]). The client side
//! is [`fetch`](crate::fetch). (scripting.md §4.6, networking.md §4.2)
//!
//! `server_scripts` have no way out: an [`Advert`] is made of the client-side paths of the manifest,
//! and only what an advert names can be asked for.

use std::fmt;

use sixm_proto::{CapKind, TransferFailReason};

use crate::package::digest::{Digest, hex_encode};

mod advert;
mod offer;

pub use advert::{Advert, Signed};
pub(crate) use advert::{Assembler, Page};
pub use offer::{NotOffered, Offer, Uploads};

/// Files of a package that travel at the same time (scripting.md §4.6).
pub const MAX_FILE_STREAMS: usize = sixm_net::config::MAX_FILE_STREAMS as usize;
/// What is read from or written to the disk at once.
pub(crate) const CHUNK_BYTES: usize = 64 * 1024;

/// A package a client does not run, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The resource.
    pub resource: String,
    /// The package the server advertised.
    pub digest: Digest,
    /// The file, when it is about one.
    pub file: Option<String>,
    /// What is wrong.
    pub reason: Reason,
}

/// Why a client does not run a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A whole file is not the one that was advertised.
    HashMismatch {
        /// The hash in the advertisement.
        expected: Digest,
        /// The hash of what came.
        actual: Digest,
    },
    /// Nobody the player trusts vouches for it.
    Signature(String),
    /// It is larger than a client takes.
    OverCap(CapKind),
    /// A file stopped coming, twice.
    Truncated,
    /// The advertisement or the manifest breaks a rule.
    Invalid(String),
    /// It could not be written to the cache.
    NotStored(String),
    /// A resource it depends on failed.
    Dependency(String),
}

impl Reason {
    /// A name for it that does not change, for the launcher.
    pub fn code(&self) -> &'static str {
        match self {
            Self::HashMismatch { .. } => "hash-mismatch",
            Self::Signature(_) => "signature-failed",
            Self::OverCap(_) => "over-cap",
            Self::Truncated => "truncated",
            Self::Invalid(_) => "invalid-package",
            Self::NotStored(_) => "not-stored",
            Self::Dependency(_) => "dependency-failed",
        }
    }

    /// What the server is told. It knows by itself what depends on a resource that failed.
    pub(crate) fn wire(&self) -> Option<TransferFailReason> {
        Some(match self {
            Self::HashMismatch { expected, actual } => TransferFailReason::HashMismatch {
                expected: *expected,
                actual: *actual,
            },
            Self::Signature(_) => TransferFailReason::SignatureFailed,
            Self::OverCap(cap) => TransferFailReason::OverCap(*cap),
            Self::Truncated => TransferFailReason::Truncated,
            Self::Invalid(_) => TransferFailReason::Invalid,
            Self::NotStored(_) => TransferFailReason::NotStored,
            Self::Dependency(_) => return None,
        })
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HashMismatch { expected, actual } => write!(
                f,
                "it is not the file that was advertised (expected sha256:{}, actual sha256:{})",
                hex_encode(expected),
                hex_encode(actual)
            ),
            Self::Signature(why) | Self::Invalid(why) => f.write_str(why),
            Self::OverCap(cap) => f.write_str(match cap {
                CapKind::File => "a file is over the cap for one file",
                CapKind::PackageFiles => "it has more files than the cap for one package",
                CapKind::PackageBytes => "its files are over the cap for one package",
                CapKind::ServerTotal => "the packages of this server are over the cap for a server",
            }),
            Self::Truncated => f.write_str("it stopped coming before it was complete"),
            Self::NotStored(why) => write!(f, "it could not be stored: {why}"),
            Self::Dependency(name) => write!(f, "it needs `{name}`, which failed"),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "resource `{}` does not start: ", self.resource)?;
        if let Some(file) = &self.file {
            write!(f, "{file}: ")?;
        }
        self.reason.fmt(f)
    }
}
