//! Shared ids: the values every other crate agrees on (networking.md §2).
//!
//! Two id spaces exist and must never be confused: the server's [`EntityId`]
//! here, stable for an entity's life in `sixm-world`, and the wire's
//! client-local entity handle in `sixm-proto`, which is per client.

use std::ops::{Add, AddAssign};

/// A server-side entity id: a 20-bit index plus a 12-bit generation, packed
/// into a `u32` with the index in the low 20 bits and the generation in the
/// high 12 bits.
///
/// The index selects the entity's slot in `sixm-world`; the generation bumps
/// each time the slot is reused, so a stale id never matches the new occupant.
/// `sixm-world` and the position log derive their storage widths from
/// [`EntityId::INDEX_BITS`] and [`EntityId::GENERATION_BITS`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityId(u32);

impl EntityId {
    /// Bits reserved for the entity index.
    pub const INDEX_BITS: u32 = 20;
    /// Bits reserved for the entity generation.
    pub const GENERATION_BITS: u32 = 12;
    /// Largest valid index: 20 bits, all set.
    pub const MAX_INDEX: u32 = (1 << Self::INDEX_BITS) - 1;
    /// Largest valid generation: 12 bits, all set.
    pub const MAX_GENERATION: u16 = ((1 << Self::GENERATION_BITS) - 1) as u16;

    /// Checked constructor: `None` when `index` exceeds 20 bits or
    /// `generation` exceeds 12 bits.
    pub const fn new(index: u32, generation: u16) -> Option<Self> {
        if index > Self::MAX_INDEX || generation > Self::MAX_GENERATION {
            return None;
        }
        Some(Self((generation as u32) << Self::INDEX_BITS | index))
    }

    /// The 20-bit index: the entity's slot in `sixm-world`.
    pub const fn index(self) -> u32 {
        self.0 & Self::MAX_INDEX
    }

    /// The 12-bit generation, bumped each time the slot is reused.
    pub const fn generation(self) -> u16 {
        (self.0 >> Self::INDEX_BITS) as u16
    }

    /// The packed bits: generation in the high 12 bits, index in the low 20.
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A connected client. Assigned by the server at admission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClientId(pub u16);

/// A session: one admitted connection's lifetime (networking.md §3).
/// A rejoin always gets a new session id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u32);

/// The server simulation tick: an absolute `u32` counter from server start
/// at 30 Hz. It wraps after 2^32 ticks, about 4.5 years at 30 Hz.
///
/// Wrapping makes a total order impossible, so `Tick` deliberately has no
/// `Ord`/`PartialOrd`. Use [`Tick::is_before`] and [`Tick::is_after`] for
/// serial-number comparison (RFC 1982 style): they order two ticks
/// correctly across the wrap as long as the true distance between them is
/// less than half the range (2^31 ticks, about 2.3 years at 30 Hz), far
/// beyond any in-flight comparison window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Tick(pub u32);

impl Tick {
    /// `self`, advanced by `delta` ticks, wrapping at 2^32.
    pub const fn wrapping_add(self, delta: u32) -> Self {
        Self(self.0.wrapping_add(delta))
    }

    /// Ticks from `earlier` to `self`, wrapping: the distance travelled if
    /// `self` is at or after `earlier` within the half-range window.
    pub const fn wrapping_sub(self, earlier: Self) -> u32 {
        self.0.wrapping_sub(earlier.0)
    }

    /// True when `self` is strictly after `other` in serial-number order,
    /// including across the wrap.
    pub const fn is_after(self, other: Self) -> bool {
        (self.0.wrapping_sub(other.0) as i32) > 0
    }

    /// True when `self` is strictly before `other` in serial-number order,
    /// including across the wrap.
    pub const fn is_before(self, other: Self) -> bool {
        (self.0.wrapping_sub(other.0) as i32) < 0
    }
}

impl Add<u32> for Tick {
    type Output = Self;

    fn add(self, delta: u32) -> Self {
        self.wrapping_add(delta)
    }
}

impl AddAssign<u32> for Tick {
    fn add_assign(&mut self, delta: u32) {
        *self = self.wrapping_add(delta);
    }
}

#[cfg(test)]
mod tests {
    use super::{ClientId, EntityId, SessionId, Tick};

    #[test]
    fn entity_id_bit_split_is_20_plus_12() {
        assert_eq!(EntityId::INDEX_BITS + EntityId::GENERATION_BITS, 32);
        assert_eq!(EntityId::INDEX_BITS, 20);
        assert_eq!(EntityId::GENERATION_BITS, 12);
        assert_eq!(EntityId::MAX_INDEX, (1 << 20) - 1);
        assert_eq!(EntityId::MAX_GENERATION, (1 << 12) - 1);
    }

    #[test]
    fn entity_id_constructor_rejects_index_over_20_bits() {
        assert_eq!(EntityId::new(1 << 20, 0), None);
        assert_eq!(EntityId::new(u32::MAX, 0), None);
        assert!(EntityId::new(EntityId::MAX_INDEX, 0).is_some());
    }

    #[test]
    fn entity_id_constructor_rejects_generation_over_12_bits() {
        assert_eq!(EntityId::new(0, (1 << 12) as u16), None);
        assert_eq!(EntityId::new(0, u16::MAX), None);
        assert!(EntityId::new(0, EntityId::MAX_GENERATION).is_some());
    }

    #[test]
    fn entity_id_round_trips_index_and_generation() {
        let id = EntityId::new(123_456, 789).unwrap();
        assert_eq!(id.index(), 123_456);
        assert_eq!(id.generation(), 789);
        // Generation in the high 12 bits, index in the low 20.
        assert_eq!(id.get(), (789 << EntityId::INDEX_BITS) | 123_456);
        assert_eq!(
            EntityId::new(EntityId::MAX_INDEX, EntityId::MAX_GENERATION)
                .unwrap()
                .get(),
            u32::MAX
        );
    }

    #[test]
    fn tick_addition_wraps() {
        assert_eq!(Tick(u32::MAX - 1) + 3, Tick(1));
        assert_eq!(Tick(u32::MAX - 1).wrapping_add(3), Tick(1));
        let mut tick = Tick(u32::MAX);
        tick += 1;
        assert_eq!(tick, Tick(0));
    }

    #[test]
    fn tick_wrapped_comparison_orders_across_the_wrap() {
        let before_wrap = Tick(u32::MAX - 1);
        let after_wrap = Tick(1);
        assert!(before_wrap.is_before(after_wrap));
        assert!(after_wrap.is_after(before_wrap));
        assert!(!after_wrap.is_before(before_wrap));
        assert!(!before_wrap.is_after(after_wrap));

        // Ordinary (non-wrapping) order still holds.
        assert!(Tick(5).is_before(Tick(9)));
        assert!(Tick(9).is_after(Tick(5)));

        // Equal ticks are neither before nor after.
        assert!(!Tick(7).is_before(Tick(7)));
        assert!(!Tick(7).is_after(Tick(7)));

        // Distance across the wrap.
        assert_eq!(after_wrap.wrapping_sub(before_wrap), 3);
    }

    #[test]
    fn client_and_session_ids_carry_their_value() {
        assert_eq!(ClientId(7).0, 7);
        assert_eq!(SessionId(42).0, 42);
        assert_eq!(Tick(30).0, 30);
    }
}
