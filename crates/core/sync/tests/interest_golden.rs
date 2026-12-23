//! The sets of a fixed session are the ones the first selection made (M9-001): whatever makes the
//! query faster may not change who sees whom.

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_sync::{InterestConfig, InterestSet, Occupants, SnapshotConfig, spawn_ped};
use sixm_world::{EntityKind, Focus, PlayerRecord, Seat, StateClaim, WorldTick};

const TICKS: u32 = 200;
const PLAYERS: u16 = 6;
const CROWD: u32 = 900;

/// Numbers that look random and are the same on every machine.
struct Dice(u32);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 16) % sides
    }

    /// Within `half` metres of zero, in steps of 0.25 m.
    fn metres(&mut self, half: u32) -> f32 {
        self.roll(8 * half) as f32 * 0.25 - half as f32
    }
}

struct Session {
    dice: Dice,
    clock: WorldTick,
    crowd: Vec<EntityId>,
    players: Vec<(PlayerRecord, InterestSet)>,
}

impl Session {
    fn new() -> Self {
        let mut session = Self {
            dice: Dice(181),
            clock: WorldTick::default(),
            crowd: Vec::new(),
            players: Vec::new(),
        };
        for client in 1..=PLAYERS {
            let at = [f32::from(client) * 40.0 - 140.0, 0.0, 0.0];
            let mut record = PlayerRecord::new(ClientId(client), SessionId(client.into()), at);
            // Everybody else is in a bucket with a third of the crowd.
            record.bucket = client % 2;
            spawn_ped(session.clock.world_mut(), &mut record, 1).expect("room");
            let set = InterestSet::new(&SnapshotConfig::default(), InterestConfig::default());
            session.players.push((record, set));
        }
        for _ in 0..CROWD {
            session.join();
        }
        // One rides, one looks through a camera.
        let car = session.crowd.iter().copied().find(|&entity| {
            session.clock.world().kind(entity) == Some(EntityKind::Vehicle)
                && session.clock.world().bucket(entity) == Some(0)
        });
        let rider = session.players[1].0.ped.expect("spawned");
        let car = car.expect("a car");
        session
            .clock
            .world_mut()
            .attach(rider, car, Seat::Driver)
            .expect("free");
        session.players[2].0.focus = Focus::Camera([150.0, -90.0, 20.0]);
        session
    }

    fn join(&mut self) {
        let kind = match self.dice.roll(5) {
            0 => EntityKind::Vehicle,
            _ => EntityKind::Ped,
        };
        let bucket = u16::from(self.dice.roll(3) == 0);
        let position = [self.dice.metres(170), self.dice.metres(170), 0.0];
        let spawned = self.clock.world_mut().spawn(kind, 1, position, 0.0, bucket);
        self.crowd.push(spawned.expect("room"));
    }

    /// Everybody takes a step, and one of the crowd is replaced by somebody else.
    fn step(&mut self, tick: Tick) {
        self.clock.advance(tick, []);
        let peds = self.players.iter().filter_map(|(record, _)| record.ped);
        let all: Vec<_> = self.crowd.iter().copied().chain(peds).collect();
        for entity in all {
            let [x, y, z] = self.clock.world().position(entity).expect("live");
            let claim = StateClaim {
                position: Some([x + self.dice.metres(2), y + self.dice.metres(2), z]),
                ..StateClaim::default()
            };
            self.clock
                .world_mut()
                .apply(entity, &claim, tick)
                .expect("live");
        }
        let gone = self.dice.roll(CROWD) as usize;
        let gone = self.crowd.swap_remove(gone);
        // The car somebody drives stays.
        let is_empty = (self.players.iter()).all(|(record, _)| {
            record
                .ped
                .and_then(|ped| self.clock.world().attached_to(ped))
                != Some(gone)
        });
        if is_empty {
            self.clock.world_mut().despawn(gone);
            self.join();
        } else {
            self.crowd.push(gone);
        }
    }
}

/// FNV-1a.
fn mix(digest: &mut u64, value: u64) {
    for byte in value.to_le_bytes() {
        *digest = (*digest ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
    }
}

#[test]
fn interest_set_golden() {
    let mut session = Session::new();
    let mut occupants = Occupants::default();
    let mut digest = 0xCBF2_9CE4_8422_2325_u64;
    let (mut selections, mut entered, mut left, mut fullest) = (0, 0, 0, 0);
    for tick in (1..=TICKS).map(Tick) {
        session.step(tick);
        occupants.refresh(session.clock.world());
        for (record, set) in &mut session.players {
            if !set.is_due(record.client, tick) {
                continue;
            }
            let diff = set.select(session.clock.world(), &occupants, record);
            selections += 1;
            entered += diff.entered.len();
            left += diff.left.len();
            fullest = fullest.max(set.members().len());
            mix(&mut digest, set.members().len() as u64);
            for entity in set.members() {
                mix(&mut digest, entity.bits().into());
            }
            // A client that cannot show its farthest entity, now and then.
            if selections % 7 == 0
                && let Some(&farthest) = set.members().last()
            {
                set.exclude(farthest, tick);
            }
        }
    }
    // Taken from the selection of M4-005. A change of the rules changes them; a faster query does not.
    let seen = (selections, entered, left, fullest);
    assert_eq!(seen, (200, 674, 224, 80));
    assert_eq!(digest, 0x279A_E41F_F4EB_AD82, "{digest:#x}");
}
