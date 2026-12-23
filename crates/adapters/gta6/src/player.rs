//! Reading the local player (game-adapter.md §12): one call for each field.

use sixm_game_api::{EntityHandle, MovementState, PlayerState, Seat, Vec3};

use crate::error::Result;
use crate::invoker::Invoker;
use crate::raw::Process;

/// The seats there are names for, in the order of their numbers.
const SEATS: [Seat; 4] = [
    Seat::Driver,
    Seat::FrontRight,
    Seat::RearLeft,
    Seat::RearRight,
];

/// The number the game has for `seat`: the driver is -1, and the others count from 0.
pub fn seat_number(seat: Seat) -> i32 {
    seat as i32 - 1
}

impl<P: Process> Invoker<P> {
    /// The vehicle `ped` sits in, and where. `None` also for someone who is still getting in, and
    /// for a seat that has no name in SixM.
    pub fn seat_of(&mut self, ped: EntityHandle) -> Result<Option<(EntityHandle, Seat)>> {
        let Some(vehicle) = self.vehicle_of(ped)? else {
            return Ok(None);
        };
        for seat in SEATS {
            if self.ped_in_seat(vehicle, seat_number(seat))? == Some(ped) {
                return Ok(Some((vehicle, seat)));
            }
        }
        Ok(None)
    }

    /// Everything the server wants to know of `ped`. Seven calls on foot, eleven at most.
    ///
    /// The animation stays empty: which clips to ask for is open (question 4 of the design).
    pub fn player_state(&mut self, ped: EntityHandle) -> Result<PlayerState> {
        let position = self.coords(ped)?;
        let heading = self.heading(ped)?;
        let speed = self.speed(ped)?;
        let forward = self.forward(ped)?;
        let movement = MovementState(self.move_blend_ratio(ped)?);
        let seat = self.seat_of(ped)?;
        Ok(PlayerState {
            position,
            heading,
            velocity: velocity(speed, forward),
            movement,
            vehicle: seat.map_or(EntityHandle::default(), |(vehicle, _)| vehicle),
            seat: seat.map(|(_, seat)| seat),
            ..PlayerState::default()
        })
    }
}

/// The velocity, as far as the game tells. It has no native for it, so whoever slides sideways or goes
/// backwards seems to go forward.
pub fn velocity(speed: f32, forward: Vec3) -> Vec3 {
    Vec3 {
        x: forward.x * speed,
        y: forward.y * speed,
        z: forward.z * speed,
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use sixm_game_api::Heading;

    use super::*;
    use crate::cell::{float, int, vector};
    use crate::test_support::{PlainNative, game};

    const PED: EntityHandle = EntityHandle { a: 0x11, b: 0x12 };
    const CAR: EntityHandle = EntityHandle { a: 0x21, b: 0x22 };
    const FORWARD: Vec3 = Vec3 {
        x: 0.6,
        y: 0.8,
        z: 0.0,
    };

    const ON_FOOT: [(&str, PlainNative); 6] = [
        ("PLAYER_PED_ID", |_, ret| {
            ret[..2].copy_from_slice(&[0x11, 0x12]);
        }),
        ("GET_ENTITY_COORDS", |_, ret| {
            ret[..2].copy_from_slice(&vector(Vec3 {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            }));
        }),
        ("GET_ENTITY_HEADING", |_, ret| ret[0] = float(90.0)),
        ("GET_ENTITY_FORWARD_VECTOR", |_, ret| {
            ret[..2].copy_from_slice(&vector(FORWARD));
        }),
        ("GET_PED_DESIRED_MOVE_BLEND_RATIO", |_, ret| {
            ret[0] = float(2.0);
        }),
        ("GET_VEHICLE_PED_IS_USING", |_, _| {}),
    ];
    const SPEED: (&str, PlainNative) = ("GET_ENTITY_SPEED", |_, ret| ret[0] = float(5.0));

    fn on_foot() -> Vec<(&'static str, PlainNative)> {
        ON_FOOT.into_iter().chain([SPEED]).collect()
    }

    /// The same player in the back of a vehicle, behind the driver.
    fn seated() -> Vec<(&'static str, PlainNative)> {
        let mut natives = on_foot();
        natives.retain(|(name, _)| *name != "GET_VEHICLE_PED_IS_USING");
        natives.push(("GET_VEHICLE_PED_IS_USING", |_, ret| {
            ret[..2].copy_from_slice(&[0x21, 0x22]);
        }));
        natives.push(("GET_PED_IN_VEHICLE_SEAT", |args, ret| {
            assert_eq!(args[..2], [0x21, 0x22]);
            if args[2] == int(1) {
                ret[..2].copy_from_slice(&[0x11, 0x12]);
            }
        }));
        natives
    }

    #[test]
    fn player_state_maps_seven_calls_to_64_bytes() {
        let mut game = game(&on_foot());
        let ped = game.player_ped().expect("it runs").expect("a ped");
        assert_eq!(ped, PED);
        let state = game.player_state(ped).expect("all are in the build");
        assert_eq!(game.process().native_calls(), 7);
        assert_eq!(size_of::<PlayerState>(), 64);
        assert_eq!(
            (
                offset_of!(PlayerState, heading),
                offset_of!(PlayerState, velocity),
                offset_of!(PlayerState, movement),
                offset_of!(PlayerState, vehicle),
                offset_of!(PlayerState, seat),
            ),
            (12, 16, 28, 40, 56)
        );
        assert_eq!(
            state,
            PlayerState {
                position: Vec3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0
                },
                heading: Heading(90.0),
                velocity: velocity(5.0, FORWARD),
                movement: MovementState(2.0),
                ..PlayerState::default()
            }
        );
    }

    #[test]
    fn velocity_is_speed_times_forward_vector() {
        assert_eq!(
            velocity(5.0, FORWARD),
            Vec3 {
                x: 3.0,
                y: 4.0,
                z: 0.0
            }
        );
        // Sliding along +x at 5 m/s while looking along +y: the direction is lost.
        let ahead = Vec3 {
            y: 1.0,
            ..Vec3::default()
        };
        assert_eq!(velocity(5.0, ahead), Vec3 { y: 5.0, ..ahead });
    }

    #[test]
    fn the_seat_is_the_one_the_ped_sits_in() {
        let mut game = game(&seated());
        let state = game.player_state(PED).expect("all are in the build");
        assert_eq!((state.vehicle, state.seat), (CAR, Some(Seat::RearLeft)));
        assert_eq!(SEATS.map(seat_number), [-1, 0, 1, 2]);
    }

    #[test]
    fn seat_is_absent_when_not_in_a_vehicle() {
        let state = game(&on_foot()).player_state(PED).expect("on foot");
        assert_eq!((state.vehicle, state.seat), (EntityHandle::default(), None));
        // Someone who opens the door uses the vehicle and sits nowhere.
        let mut natives = seated();
        natives.pop();
        natives.push(("GET_PED_IN_VEHICLE_SEAT", |_, _| {}));
        let state = game(&natives).player_state(PED).expect("getting in");
        assert_eq!((state.vehicle, state.seat), (EntityHandle::default(), None));
    }

    #[test]
    fn missing_field_native_returns_not_in_build_with_the_name() {
        let error = game(&ON_FOOT).player_state(PED).expect_err("no speed");
        assert_eq!(
            sixm_game_api::Error::from(error),
            sixm_game_api::Error::NotInBuild {
                native: "GET_ENTITY_SPEED"
            }
        );
    }
}
