//! A hash of the world, to compare two runs tick by tick (observability.md §7.5).
//!
//! A digest file has one line every [`DIGEST_PERIOD_TICKS`]: the tick, the hash of the world, and
//! for each entity its slot and its own hash, which is what names the entity that differs.
//!
//! ```text
//! 30 91c7f0a35d2e4b18 0:5be1c07a 1:c40d9e13
//! ```

use std::fmt;

use sixm_common::{EntityId, Tick};

use crate::store::World;

/// Ticks between two digests of a run.
pub const DIGEST_PERIOD_TICKS: u32 = 30;

/// The hash of a world on one tick. Its `Display` is one line of a digest file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldDigest {
    tick: Tick,
    hash: u64,
    /// Slot and hash of each live entity, by slot.
    entities: Vec<(u32, u32)>,
}

impl WorldDigest {
    /// Hashes slot, generation, position, heading and velocity of every live entity.
    pub fn of(world: &World) -> Self {
        let entities = world.entities().map(|id| {
            let slot = id.index() as usize;
            let [heading, ..] = world.rotations[slot];
            (id, world.positions[slot], heading, world.velocities[slot])
        });
        Self::new(world.now(), entities)
    }

    /// Like [`of`](Self::of), for a side that holds no [`World`]: id, position, heading and
    /// velocity of each entity, by slot.
    pub fn new(
        tick: Tick,
        entities: impl IntoIterator<Item = (EntityId, [f32; 3], f32, [f32; 3])>,
    ) -> Self {
        let mut hash = Fnv1a::default();
        let entities = entities
            .into_iter()
            .map(|(id, position, heading, velocity)| {
                let mut entity = Fnv1a::default();
                let mut add = |bytes: &[u8]| {
                    hash.add(bytes);
                    entity.add(bytes);
                };
                add(&id.index().to_le_bytes());
                add(&id.generation().to_le_bytes());
                for value in position.into_iter().chain([heading]).chain(velocity) {
                    // The bits, so that the smallest change counts.
                    add(&value.to_bits().to_le_bytes());
                }
                // Half of it is enough to tell which entity differs.
                (id.index(), (entity.0 ^ (entity.0 >> 32)) as u32)
            });
        let entities = entities.collect();
        Self {
            tick,
            hash: hash.0,
            entities,
        }
    }

    /// The hash of the whole world.
    pub fn hash(&self) -> u64 {
        self.hash
    }
}

impl fmt::Display for WorldDigest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:016x}", self.tick.0, self.hash)?;
        for (slot, hash) in &self.entities {
            write!(f, " {slot}:{hash:08x}")?;
        }
        Ok(())
    }
}

/// Where two digest files first differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Divergence<'a> {
    /// The tick of the line that differs, or that only one file has.
    pub tick: &'a str,
    /// The slot of the first entity that differs, if one does.
    pub entity: Option<&'a str>,
}

impl fmt::Display for Divergence<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the runs differ at tick {}", self.tick)?;
        match self.entity {
            Some(entity) => write!(f, ", first in entity {entity}"),
            None => Ok(()),
        }
    }
}

/// Compares two digest files.
pub fn first_divergence<'a>(expected: &'a str, actual: &'a str) -> Option<Divergence<'a>> {
    let (mut expected, mut actual) = (expected.lines(), actual.lines());
    loop {
        let (left, right) = match (expected.next(), actual.next()) {
            (None, None) => return None,
            (Some(left), Some(right)) if left == right => continue,
            (left, right) => (left.unwrap_or_default(), right.unwrap_or_default()),
        };
        let tick = |line: &'a str| line.split(' ').next().filter(|tick| !tick.is_empty());
        let mut differing = entities(left)
            .filter(|entity| !entities(right).any(|other| other == *entity))
            .chain(entities(right).filter(|entity| !entities(left).any(|other| other == *entity)))
            .filter_map(|entity| entity.split(':').next());
        // With a line on one side only, the run ended early: no entity is to blame.
        let both = !left.is_empty() && !right.is_empty();
        return Some(Divergence {
            tick: tick(left).or(tick(right)).unwrap_or_default(),
            entity: both.then(|| differing.next()).flatten(),
        });
    }
}

fn entities(line: &str) -> impl Iterator<Item = &str> {
    line.split(' ').skip(2)
}

/// The 64-bit FNV-1a hash. It has to notice a changed byte, not to resist an attacker.
struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }
}

impl Fnv1a {
    fn add(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_fnv_1a() {
        // From the reference test vectors.
        for (text, expected) in [
            ("", 0xCBF2_9CE4_8422_2325),
            ("a", 0xAF63_DC4C_8601_EC8C),
            ("foobar", 0x8594_4171_F739_67E8),
        ] {
            let mut hash = Fnv1a::default();
            hash.add(text.as_bytes());
            assert_eq!(hash.0, expected, "{text}");
        }
    }

    #[test]
    fn a_divergence_names_the_first_tick_and_entity() {
        let expected = "30 aa 0:1 1:2 2:3\n60 bb 0:4 1:5 2:6\n90 cc 0:7\n";
        let differs = |actual: &str| first_divergence(expected, actual).map(|it| it.to_string());
        let at = |place: &str| Some(format!("the runs differ at tick {place}"));
        assert_eq!(differs(expected), None);
        assert_eq!(differs(&expected.replace('\n', "\r\n")), None);
        assert_eq!(
            differs("30 aa 0:1 1:2 2:3\n60 bd 0:4 1:9 2:9\n90 cd 0:9\n"),
            at("60, first in entity 1")
        );
        // An entity that only one run has.
        assert_eq!(
            differs("30 ab 0:1 1:2 2:3 7:8\n"),
            at("30, first in entity 7")
        );
        // The hash of the world differs and no entity does.
        assert_eq!(differs("30 ab 0:1 1:2 2:3\n"), at("30"));
        assert_eq!(differs("30 aa 0:1 1:2 2:3\n60 bb 0:4 1:5 2:6\n"), at("90"));
        assert_eq!(differs(&format!("{expected}120 dd 0:1\n")), at("120"));
    }
}
