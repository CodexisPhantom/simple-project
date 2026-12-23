//! A round through everything the client can do to the world, for a look at it in the game: it creates
//! a ped and a vehicle before the player, moves them, seats the ped, and deletes both. Each step is a
//! line in the log.
//!
//! `SIXM_TOUR=<ped model>,<vehicle model>` starts it once the player is there. The models are 64-bit
//! keys such as `0x6B13B6B43F959856`.

use sixm_game_api::{
    Entity, EntityHandle, Heading, ModelKey, Ped, PedRequest, Player, Result, Seat, SpawnId,
    SpawnStatus, Vec3, VehicleRequest, World,
};

/// The environment variable with the two models.
pub const ENV: &str = "SIXM_TOUR";
/// Time to look at the result of a step.
const PAUSE_US: i64 = 2_000_000;

/// The two models of a value of [`ENV`].
pub fn parse(value: &str) -> Option<[ModelKey; 2]> {
    let key = |text: &str| {
        let digits = text.trim().strip_prefix("0x")?;
        u64::from_str_radix(digits, 16).ok().map(ModelKey)
    };
    let (ped, vehicle) = value.split_once(',')?;
    Some([key(ped)?, key(vehicle)?])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Create,
    Arrive([SpawnId; 2]),
    Move,
    Drive,
    Ride,
    Carry,
    GetOut,
    Delete,
    LookAround,
    Over,
}

/// The round.
pub struct Tour {
    models: [ModelKey; 2],
    stop: Stop,
    next_us: i64,
    start: Vec3,
    ped: EntityHandle,
    vehicle: EntityHandle,
}

impl Tour {
    /// One with these models of a ped and a vehicle.
    pub fn new([ped, vehicle]: [ModelKey; 2]) -> Self {
        Self {
            models: [ped, vehicle],
            stop: Stop::Create,
            next_us: 0,
            start: Vec3::default(),
            ped: EntityHandle::default(),
            vehicle: EntityHandle::default(),
        }
    }

    /// Whether there is nothing left to do.
    pub fn is_over(&self) -> bool {
        self.stop == Stop::Over
    }

    /// Goes on, if it is time. Only during a tick.
    pub fn step(&mut self, world: &dyn World, player: &dyn Player, now_us: i64) {
        if self.is_over() || now_us < self.next_us {
            return;
        }
        let stop = self.stop;
        match self.visit(world, player) {
            Ok(next) if next == stop => {}
            Ok(next) => {
                tracing::info!(?stop, "tour");
                (self.stop, self.next_us) = (next, now_us + PAUSE_US);
            }
            // The player is not there yet.
            Err(_) if stop == Stop::Create => self.next_us = now_us + PAUSE_US,
            Err(error) => {
                tracing::error!(?stop, %error, "tour ended");
                self.stop = Stop::Over;
            }
        }
    }

    /// Does what there is to do at this stop, and gives the next one.
    fn visit(&mut self, world: &dyn World, player: &dyn Player) -> Result<Stop> {
        Ok(match self.stop {
            Stop::Create => {
                let state = player.state()?;
                let (sin, cos) = state.heading.0.to_radians().sin_cos();
                let Vec3 { x, y, z } = state.position;
                let ahead = |metres: f32| Vec3 {
                    x: x - sin * metres,
                    y: y + cos * metres,
                    z,
                };
                self.start = ahead(3.0);
                let ped = world.spawn_ped(PedRequest {
                    model: self.models[0],
                    position: self.start,
                    heading: state.heading,
                })?;
                let vehicle = world.spawn_vehicle(VehicleRequest {
                    model: self.models[1],
                    position: ahead(8.0),
                    heading: state.heading,
                })?;
                Stop::Arrive([ped, vehicle])
            }
            Stop::Arrive(spawns) => match spawns.map(|id| world.spawn_status(id)) {
                [SpawnStatus::Done(ped), SpawnStatus::Done(vehicle)] => {
                    (self.ped, self.vehicle) = (ped, vehicle);
                    Stop::Move
                }
                [SpawnStatus::Pending, _] | [_, SpawnStatus::Pending] => self.stop,
                [ped, vehicle] => {
                    tracing::error!(?ped, ?vehicle, "tour ended: not created");
                    // What is there after all goes again.
                    for status in [ped, vehicle] {
                        if let SpawnStatus::Done(entity) = status {
                            world.delete(entity)?;
                        }
                    }
                    Stop::Over
                }
            },
            Stop::Move => {
                shift("ped", world.ped(self.ped)?)?;
                shift("vehicle", world.vehicle(self.vehicle)?)?;
                Stop::Drive
            }
            Stop::Drive => {
                sit(world.ped(self.ped)?, self.vehicle, Seat::Driver)?;
                Stop::Ride
            }
            Stop::Ride => {
                sit(world.ped(self.ped)?, self.vehicle, Seat::FrontRight)?;
                Stop::Carry
            }
            Stop::Carry => {
                shift("vehicle with the ped", world.vehicle(self.vehicle)?)?;
                let at = world.ped(self.ped)?.position()?;
                tracing::info!(?at, "tour: the ped in it");
                Stop::GetOut
            }
            Stop::GetOut => {
                let ped = world.ped(self.ped)?;
                ped.set_position(self.start)?;
                let is_in_vehicle = ped.is_in_vehicle()?;
                tracing::info!(is_in_vehicle, "tour: the ped is out");
                Stop::Delete
            }
            Stop::Delete => {
                world.delete(self.ped)?;
                world.delete(self.vehicle)?;
                Stop::LookAround
            }
            Stop::LookAround => {
                let left = [self.ped, self.vehicle].map(|it| world.entity(it).is_some());
                tracing::info!(?left, "tour: what is left of the ped and the vehicle");
                Stop::Over
            }
            Stop::Over => Stop::Over,
        })
    }
}

/// Moves something by two metres and turns it by a quarter.
fn shift<E: Entity + ?Sized>(what: &str, entity: &E) -> Result<()> {
    let (from, heading) = (entity.position()?, entity.heading()?);
    let to = Vec3 {
        x: from.x + 2.0,
        ..from
    };
    entity.set_position(to)?;
    entity.set_heading(Heading((heading.0 + 90.0) % 360.0))?;
    let at = entity.position()?;
    tracing::info!(what, ?from, ?to, ?at, "tour: moved");
    Ok(())
}

fn sit(ped: &dyn Ped, vehicle: EntityHandle, seat: Seat) -> Result<()> {
    ped.put_in_vehicle(vehicle, seat)?;
    let found = ped.seat()?;
    tracing::info!(?seat, ?found, "tour: seated");
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sixm_game_api::Game;
    use sixm_game_api::fake::FakeGame;
    use sixm_telemetry::{Clock, MonotonicUs};

    use super::*;

    struct Still;

    impl Clock for Still {
        fn monotonic_us(&self) -> MonotonicUs {
            MonotonicUs(0)
        }

        fn unix_ms(&self) -> i64 {
            0
        }
    }

    fn game() -> FakeGame {
        FakeGame::new(Arc::new(Still), ModelKey(1), Vec3::default())
    }

    #[test]
    fn it_stops_everywhere_and_leaves_nothing_behind() {
        let game = game();
        let mut tour = Tour::new([ModelKey(1), ModelKey(2)]);
        let (mut stops, mut most) = (vec![tour.stop], 0);
        for second in 0..60 {
            game.advance();
            let player = game.player().expect("a player");
            tour.step(game.world(), player, second * 1_000_000);
            if stops.last() != Some(&tour.stop) {
                stops.push(tour.stop);
            }
            if tour.stop == Stop::Carry {
                let ped = game.world().ped(tour.ped).expect("it is there");
                assert_eq!(ped.seat(), Ok(Some(Seat::FrontRight)));
            }
            most = most.max(game.entity_count());
        }
        assert!(tour.is_over());
        assert_eq!((stops.len(), most, game.entity_count()), (10, 3, 1));
    }

    #[test]
    fn it_ends_when_the_game_says_no() {
        let game = game();
        let mut tour = Tour::new([ModelKey(1), ModelKey(2)]);
        let mut step = |now| {
            game.advance();
            tour.step(game.world(), game.player().expect("a player"), now);
            (tour.stop, tour.vehicle)
        };
        step(0);
        let (_, vehicle) = step(PAUSE_US);
        game.world().delete(vehicle).expect("it is there");
        assert_eq!(step(2 * PAUSE_US).0, Stop::Over);
    }

    #[test]
    fn two_keys_are_what_it_takes() {
        let keys = parse("0x6B13B6B43F959856, 0xff");
        assert_eq!(
            keys,
            Some([ModelKey(0x6b13_b6b4_3f95_9856), ModelKey(0xff)])
        );
        for wrong in ["", "0x1", "1,2", "0x1,sultan"] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }
}
