//! Shared ids and the server tick counter.
//!
//! [`EntityId`] is the server world's 20-bit index plus 12-bit generation; it is not the wire's
//! per-client entity handle, which lives in `sixm-proto`. [`ClientId`] and [`SessionId`] are
//! small plain newtypes, and [`Tick`] is the absolute 30 Hz server tick with wrap-aware
//! arithmetic and ordering.

use std::cmp::Ordering;
use std::ops::{Add, AddAssign, Sub, SubAssign};

/// A server-world entity identity: a 20-bit slot index and a 12-bit generation.
///
/// The split is fixed by networking.md §5.1 and is asserted as `20 + 12 = 32` bits because
/// `sixm-world` and the position log derive their storage widths from it. It is deliberately
/// distinct from the per-client wire handle (`sixm-proto`'s `EntityHandle`); confusing the two
/// corrupts state.
///
/// Generations are bumped when a world slot is reused, so a stale id for a dead entity cannot
/// name a live one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityId(u32);

impl EntityId {
    /// Bits in the slot index (20): at most 1 048 576 world entities.
    pub const INDEX_BITS: u32 = 20;

    /// Bits in the generation (12).
    pub const GENERATION_BITS: u32 = 12;

    const INDEX_MASK: u32 = (1u32 << Self::INDEX_BITS) - 1;
    const GENERATION_MASK: u16 = (1u16 << Self::GENERATION_BITS) - 1;

    /// Builds a checked entity id.
    ///
    /// Returns `None` when `index` does not fit in 20 bits or `generation` does not fit in
    /// 12 bits; a wrapped value is never accepted silently.
    pub const fn new(index: u32, generation: u16) -> Option<Self> {
        if index > Self::INDEX_MASK || generation > Self::GENERATION_MASK {
            return None;
        }
        Some(Self((generation as u32) << Self::INDEX_BITS | index))
    }

    /// The id as a control message carries it. Every bit pattern is an id, though maybe of no
    /// entity.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    /// The bits a control message carries.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// The 20-bit slot index.
    pub const fn index(self) -> u32 {
        self.0 & Self::INDEX_MASK
    }

    /// The 12-bit generation.
    pub const fn generation(self) -> u16 {
        (self.0 >> Self::INDEX_BITS) as u16
    }
}

/// A per-server client identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u16);

/// A per-server session identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u32);

/// The absolute server tick counter.
///
/// One tick is 1/30 s (networking.md §4). A `u32` tick wraps after `2^32 / 30` seconds, about
/// 4.5 years at 30 Hz; additions and comparisons wrap across that boundary with serial-number
/// arithmetic: a tick is newer when it lies less than half the 32-bit range ahead. Exactly half
/// the range apart is ambiguous, so the order falls back to the raw value to stay deterministic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tick(pub u32);

impl Tick {
    /// Wrapping addition across the 32-bit boundary.
    pub const fn wrapping_add(self, ticks: u32) -> Self {
        Self(self.0.wrapping_add(ticks))
    }

    /// Wrapping subtraction across the 32-bit boundary.
    pub const fn wrapping_sub(self, ticks: u32) -> Self {
        Self(self.0.wrapping_sub(ticks))
    }
}

impl Add<u32> for Tick {
    type Output = Self;

    fn add(self, rhs: u32) -> Self {
        self.wrapping_add(rhs)
    }
}

impl AddAssign<u32> for Tick {
    fn add_assign(&mut self, rhs: u32) {
        *self = self.wrapping_add(rhs);
    }
}

impl Sub<u32> for Tick {
    type Output = Self;

    fn sub(self, rhs: u32) -> Self {
        self.wrapping_sub(rhs)
    }
}

impl SubAssign<u32> for Tick {
    fn sub_assign(&mut self, rhs: u32) {
        *self = self.wrapping_sub(rhs);
    }
}

impl Ord for Tick {
    fn cmp(&self, other: &Self) -> Ordering {
        const HALF: u32 = 1u32 << 31;

        match self.0.wrapping_sub(other.0) {
            0 => Ordering::Equal,
            distance if distance < HALF => Ordering::Greater,
            distance if distance > HALF => Ordering::Less,
            // Exactly half the range apart: ambiguous in serial arithmetic. Fall back to the raw
            // value so the order stays antisymmetric and deterministic.
            _ => self.0.cmp(&other.0),
        }
    }
}

impl PartialOrd for Tick {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::{ClientId, EntityId, SessionId, Tick};
    use std::cmp::Ordering;

    #[test]
    fn entity_id_bit_split_is_twenty_plus_twelve() {
        assert_eq!(EntityId::INDEX_BITS, 20);
        assert_eq!(EntityId::GENERATION_BITS, 12);
        assert_eq!(EntityId::INDEX_BITS + EntityId::GENERATION_BITS, 32);
        assert_eq!(std::mem::size_of::<EntityId>(), 4);
    }

    #[test]
    fn entity_id_checked_constructor_rejects_out_of_range_fields() {
        let max_index = (1u32 << 20) - 1;
        let max_generation = (1u16 << 12) - 1;

        let boundary = EntityId::new(max_index, max_generation).expect("boundary values are valid");
        assert_eq!(boundary.index(), max_index);
        assert_eq!(boundary.generation(), max_generation);

        let zero = EntityId::new(0, 0).expect("zero is valid");
        assert_eq!(zero.index(), 0);
        assert_eq!(zero.generation(), 0);

        assert!(EntityId::new(max_index + 1, 0).is_none());
        assert!(EntityId::new(u32::MAX, 0).is_none());
        assert!(EntityId::new(0, max_generation + 1).is_none());
        assert!(EntityId::new(0, u16::MAX).is_none());
    }

    #[test]
    fn tick_addition_wraps_across_the_u32_boundary() {
        assert_eq!(Tick(u32::MAX) + 1, Tick(0));
        assert_eq!(Tick(u32::MAX).wrapping_add(2), Tick(1));
        assert_eq!(Tick(0) - 1, Tick(u32::MAX));
        assert_eq!(Tick(0).wrapping_sub(2), Tick(u32::MAX - 1));

        let mut tick = Tick(u32::MAX - 1);
        tick += 3;
        assert_eq!(tick, Tick(1));
        tick -= 2;
        assert_eq!(tick, Tick(u32::MAX));
    }

    #[test]
    fn tick_comparison_orders_across_the_wrap() {
        assert!(Tick(u32::MAX) < Tick(0));
        assert!(Tick(0) > Tick(u32::MAX));
        assert!(Tick(u32::MAX - 5) < Tick(2));
        assert!(Tick(2) > Tick(u32::MAX - 5));
        assert!(Tick(10) < Tick(11));
        assert_eq!(Tick(42).cmp(&Tick(42)), Ordering::Equal);
        assert_eq!(Tick(42).partial_cmp(&Tick(42)), Some(Ordering::Equal));
    }

    #[test]
    fn plain_ids_are_distinct_newtypes() {
        assert_eq!(ClientId(7).0, 7);
        assert_eq!(SessionId(7).0, 7);
    }
}
