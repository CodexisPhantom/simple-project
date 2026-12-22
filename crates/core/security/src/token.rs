//! The signed envelope shared by the session token, the join ticket and the
//! license certificate.
//!
//! All three are fixed-width and little-endian: a version byte, the signing
//! `kid`, type-specific fields, a validity window and a trailing Ed25519
//! signature over everything before it (services.md §3.1). An
//! [`EnvelopeLayout`] captures what differs, the total length and where the
//! window sits, so each concrete format only reads and writes its own fields.

pub mod license;
pub mod session;
pub mod ticket;

use crate::error::{Error, Result};
use crate::key::{KeyPurpose, KeySet, RegisteredKid};
use crate::signature::{SIGNATURE_LEN, SigningKey};

/// The version byte of every current envelope.
pub const ENVELOPE_VERSION: u8 = 1;

/// Bytes of the version and `kid` that start every envelope.
pub const ENVELOPE_PREFIX_LEN: usize = 3;

/// Bytes of the validity window: `issued_at` then `expires_at`.
pub const VALIDITY_LEN: usize = 16;

/// Upper bound of the clock-skew allowance for every signed artifact.
pub const MAX_CLOCK_SKEW_SECS: u64 = 60;

/// Clock-skew allowance for an artifact that lives `lifetime_secs`:
/// `min(60 s, lifetime / 6)`, so a short-lived ticket is not kept alive for a
/// multiple of its lifetime (security.md §7.1).
pub const fn clock_skew_secs(lifetime_secs: u64) -> u64 {
    let share = lifetime_secs / 6;
    if share < MAX_CLOCK_SKEW_SECS {
        share
    } else {
        MAX_CLOCK_SKEW_SECS
    }
}

/// The window in which a signed artifact is accepted, in Unix seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Validity {
    /// When the artifact was signed.
    pub issued_at: u64,
    /// When the artifact stops being valid, before the skew allowance.
    pub expires_at: u64,
}

impl Validity {
    /// Checks the window at `now`, tolerating clocks that differ by less than
    /// `skew_secs`. A larger allowance than [`MAX_CLOCK_SKEW_SECS`] is capped.
    pub fn check(self, now: u64, skew_secs: u64) -> Result<()> {
        let skew = skew_secs.min(MAX_CLOCK_SKEW_SECS);
        if self.issued_at > now.saturating_add(skew) {
            return Err(Error::NotYetValid {
                issued_at: self.issued_at,
                now,
            });
        }
        if now >= self.expires_at.saturating_add(skew) {
            return Err(Error::Expired {
                expires_at: self.expires_at,
                now,
            });
        }
        Ok(())
    }
}

/// The byte layout of one envelope type of `LEN` bytes, signature included.
#[derive(Debug, Clone, Copy)]
pub struct EnvelopeLayout<const LEN: usize> {
    validity_at: usize,
}

impl<const LEN: usize> EnvelopeLayout<LEN> {
    /// Bytes the signature covers: everything before it.
    pub const SIGNED_LEN: usize = LEN - SIGNATURE_LEN;

    /// A layout whose validity window starts at byte `validity_at`.
    ///
    /// # Panics
    /// If the window overlaps the prefix or the signature. Layouts are
    /// constants, so this is a compile error rather than a runtime one.
    pub const fn new(validity_at: usize) -> Self {
        assert!(
            validity_at >= ENVELOPE_PREFIX_LEN,
            "validity window overlaps the version and kid"
        );
        assert!(
            validity_at + VALIDITY_LEN <= Self::SIGNED_LEN,
            "validity window overlaps the signature"
        );
        Self { validity_at }
    }

    /// Writes the version, `kid` and validity window into `bytes`, then signs.
    ///
    /// The caller fills its own fields first: they are covered by the
    /// signature.
    pub fn seal(
        &self,
        bytes: &mut [u8; LEN],
        kid: RegisteredKid,
        validity: Validity,
        key: &SigningKey,
    ) {
        bytes[0] = ENVELOPE_VERSION;
        bytes[1..ENVELOPE_PREFIX_LEN].copy_from_slice(&kid.0.to_le_bytes());
        let window = &mut bytes[self.validity_at..self.validity_at + VALIDITY_LEN];
        window[..8].copy_from_slice(&validity.issued_at.to_le_bytes());
        window[8..].copy_from_slice(&validity.expires_at.to_le_bytes());

        let (signed, signature) = bytes.split_at_mut(Self::SIGNED_LEN);
        signature.copy_from_slice(&key.sign(signed));
    }

    /// Verifies `bytes` and returns the opened envelope.
    ///
    /// The checks run cheapest first and each fails closed: length before any
    /// field is read, version, `kid` lookup, purpose, signature, and only then
    /// the validity window, so an expiry is never reported for forged bytes.
    pub fn open<'a>(
        &self,
        bytes: &'a [u8],
        keys: &KeySet<RegisteredKid>,
        purpose: KeyPurpose,
        now: u64,
        skew_secs: u64,
    ) -> Result<Envelope<'a, LEN>> {
        let bytes: &[u8; LEN] = bytes.try_into().map_err(|_| Error::WrongLength {
            expected: LEN,
            actual: bytes.len(),
        })?;
        if bytes[0] != ENVELOPE_VERSION {
            return Err(Error::UnsupportedVersion {
                expected: ENVELOPE_VERSION,
                actual: bytes[0],
            });
        }

        let kid = RegisteredKid(u16::from_le_bytes(read(bytes, 1)));
        keys.verify_for(
            purpose,
            kid,
            &bytes[..Self::SIGNED_LEN],
            &read(bytes, Self::SIGNED_LEN),
        )?;

        let validity = Validity {
            issued_at: u64::from_le_bytes(read(bytes, self.validity_at)),
            expires_at: u64::from_le_bytes(read(bytes, self.validity_at + 8)),
        };
        validity.check(now, skew_secs)?;
        Ok(Envelope {
            bytes,
            kid,
            validity,
        })
    }
}

/// An envelope whose signature and validity window were both checked.
#[derive(Debug, Clone, Copy)]
pub struct Envelope<'a, const LEN: usize> {
    bytes: &'a [u8; LEN],
    kid: RegisteredKid,
    validity: Validity,
}

impl<const LEN: usize> Envelope<'_, LEN> {
    /// The key that verified the signature.
    pub const fn kid(&self) -> RegisteredKid {
        self.kid
    }

    /// The signed validity window.
    pub const fn validity(&self) -> Validity {
        self.validity
    }

    /// The `N` bytes of a type-specific field at `offset`.
    ///
    /// # Panics
    /// If the field runs past the envelope; offsets are layout constants.
    pub fn field<const N: usize>(&self, offset: usize) -> [u8; N] {
        read(self.bytes, offset)
    }
}

fn read<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    let mut field = [0; N];
    field.copy_from_slice(&bytes[offset..offset + N]);
    field
}

#[cfg(test)]
mod tests {
    use super::{Validity, clock_skew_secs};
    use crate::error::Error;

    const WINDOW: Validity = Validity {
        issued_at: 1_000,
        expires_at: 1_900,
    };

    #[test]
    fn skew_is_a_sixth_of_the_lifetime_capped_at_a_minute() {
        assert_eq!(clock_skew_secs(60), 10); // join ticket
        assert_eq!(clock_skew_secs(900), 60); // session token: 150, capped
        assert_eq!(clock_skew_secs(365 * 24 * 3600), 60); // license certificate
    }

    #[test]
    fn expiry_boundary_sits_at_the_skew_allowance() {
        let expired = |now| {
            Err(Error::Expired {
                expires_at: 1_900,
                now,
            })
        };
        assert_eq!(WINDOW.check(1_959, 60), Ok(()));
        assert_eq!(WINDOW.check(1_960, 60), expired(1_960));
        assert_eq!(WINDOW.check(1_961, 60), expired(1_961));
        // The same instants under the ticket's 10 s allowance.
        assert_eq!(WINDOW.check(1_909, 10), Ok(()));
        assert_eq!(WINDOW.check(1_911, 10), expired(1_911));
    }

    #[test]
    fn an_artifact_from_the_future_is_refused_past_the_allowance() {
        assert_eq!(WINDOW.check(940, 60), Ok(()));
        assert_eq!(
            WINDOW.check(939, 60),
            Err(Error::NotYetValid {
                issued_at: 1_000,
                now: 939
            })
        );
    }

    #[test]
    fn a_configured_allowance_cannot_exceed_the_cap() {
        assert!(WINDOW.check(1_961, u64::MAX).is_err());
    }
}
