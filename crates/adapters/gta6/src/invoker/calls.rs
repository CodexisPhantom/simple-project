//! The natives with the types of their arguments (`natives.h` of the reference). An entity has to
//! exist when it is named here; `exists` is the only one that may be asked about any.

use sixm_game_api::{EntityHandle, Heading, ModelKey, Vec3};

use super::Invoker;
use crate::build_data::{Slot, SlotArg};
use crate::cell::{
    Cell, MAX_CELLS, as_bool, as_entity, as_float, as_int, as_vector, float, int, vector,
};
use crate::error::{Error, Result};
use crate::natives::Native;
use crate::raw::Process;
use crate::saves::ScriptSave;

const FALSE: Cell = 0;

/// Which calls of a slot are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// The slot is asked for.
    Asked,
    /// This frame of holding the world, counted from 0.
    Held(u64),
    /// The world is not held any more.
    Released,
}

/// What the names in the arguments of a slot stand for.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotValues {
    /// `@hour`.
    pub hour: Cell,
    /// `@minute`.
    pub minute: Cell,
    /// `@weather`.
    pub weather: Cell,
    /// `@max_wanted`.
    pub max_wanted: Cell,
}

impl<P: Process> Invoker<P> {
    /// Calls a native that returns `N` cells.
    ///
    /// # Safety
    /// As for [`Self::call`].
    unsafe fn cells<const N: usize>(&mut self, native: Native, args: &[Cell]) -> Result<[Cell; N]> {
        // SAFETY: the caller vouches for the arguments.
        let ret = unsafe { self.call(native, args) }?;
        ret.try_into().map_err(|_| Error::ReturnCells {
            native: native.name(),
            expected: N,
            found: ret.len(),
        })
    }

    /// The most stars the police give at the moment.
    pub fn max_wanted_level(&mut self) -> Result<i32> {
        // SAFETY: it takes nothing.
        unsafe { self.cells(Native::GetMaxWantedLevel, &[]) }.map(|[ret]| as_int(ret))
    }

    /// Hour and minute of the game's clock.
    pub fn clock(&mut self) -> Result<(i32, i32)> {
        // SAFETY: they take nothing.
        let [hour] = unsafe { self.cells(Native::GetClockHours, &[]) }?;
        // SAFETY: as above.
        let [minute] = unsafe { self.cells(Native::GetClockMinutes, &[]) }?;
        Ok((as_int(hour), as_int(minute)))
    }

    /// Asks the game for `save`, as its scripts do. False when it takes none now.
    pub fn ask_for_save(&mut self, save: ScriptSave) -> Result<bool> {
        let ret = match save {
            // SAFETY: the number of an operation.
            ScriptSave::Operation(operation) => unsafe {
                self.cells(Native::QueueSavegameOperation, &[operation])
            },
            // SAFETY: it takes nothing.
            ScriptSave::Autosave => unsafe { self.cells(Native::FreeRoamAutosave, &[]) },
        };
        ret.map(|[ret]| as_bool(ret))
    }

    /// Makes the calls of `slot` that are due `when`, in the order of the build data.
    pub fn fill_slot(&mut self, slot: Slot, values: SlotValues, when: When) -> Result<()> {
        for step in self.natives.slot(slot)?.iter() {
            let is_due = match when {
                When::Asked => !step.at_end,
                When::Held(frame) => {
                    step.every_frames > 0 && frame.is_multiple_of(step.every_frames)
                }
                When::Released => step.at_end,
            };
            if !is_due {
                continue;
            }
            let mut ped = EntityHandle::default();
            if step.args.contains(&SlotArg::Player) {
                // There is nobody to do it to while the game loads.
                let Some(player) = self.player_ped()? else {
                    continue;
                };
                ped = player;
            }
            // Made in every frame, so nothing is allocated. The loader counted the cells.
            let (mut args, mut len) = ([0; MAX_CELLS], 0);
            for arg in &step.args {
                let (cells, count) = match *arg {
                    SlotArg::Literal(bits) => ([bits, 0], 1),
                    SlotArg::Hour => ([values.hour, 0], 1),
                    SlotArg::Minute => ([values.minute, 0], 1),
                    SlotArg::Weather => ([values.weather, 0], 1),
                    SlotArg::MaxWanted => ([values.max_wanted, 0], 1),
                    SlotArg::Player => ([ped.a, ped.b], 2),
                };
                args[len..len + count].copy_from_slice(&cells[..count]);
                len += count;
            }
            // SAFETY: the build data has the arguments of this native, from the source it names.
            unsafe { self.call_handler(slot.name(), step.handler, &args[..len]) }?;
        }
        Ok(())
    }

    /// The character of the player, once there is one.
    pub fn player_ped(&mut self) -> Result<Option<EntityHandle>> {
        // SAFETY: it takes nothing.
        unsafe { self.cells(Native::PlayerPedId, &[]) }.map(as_entity)
    }

    /// Whether `entity` is in the world.
    pub fn exists(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<bool> {
        // SAFETY: an entity.
        unsafe { self.cells(Native::DoesEntityExist, &[a, b]) }.map(|[ret]| as_bool(ret))
    }

    /// Holds `entity` where it is, or lets it go.
    pub fn set_frozen(&mut self, EntityHandle { a, b }: EntityHandle, frozen: bool) -> Result<()> {
        let args = [a, b, Cell::from(frozen)];
        // SAFETY: an entity and a switch.
        unsafe { self.cells(Native::FreezeEntityPosition, &args) }.map(|[]| ())
    }

    /// Whether the ground around `entity` is loaded.
    pub fn is_collision_loaded(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<bool> {
        // SAFETY: an entity.
        let ret = unsafe { self.cells(Native::HasCollisionLoadedAroundEntity, &[a, b]) };
        ret.map(|[ret]| as_bool(ret))
    }

    /// Asks for the ground at `position`.
    pub fn request_collision(&mut self, position: Vec3) -> Result<()> {
        let args = vector(position);
        // SAFETY: a position.
        unsafe { self.cells(Native::RequestCollisionAtCoord, &args) }.map(|[]| ())
    }

    /// Whether `entity` is dead.
    pub fn is_dead(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<bool> {
        // SAFETY: an entity.
        unsafe { self.cells(Native::IsEntityDead, &[a, b]) }.map(|[ret]| as_bool(ret))
    }

    /// The health of `entity`, as the game counts it.
    pub fn health(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<f32> {
        // SAFETY: an entity.
        let ret = unsafe { self.cells(Native::GetEntityHealth, &[a, b]) };
        ret.map(|[ret]| as_int(ret) as f32)
    }

    /// Sets the health of `entity`, which the game counts in whole numbers.
    pub fn set_health(&mut self, EntityHandle { a, b }: EntityHandle, health: f32) -> Result<()> {
        let args = [a, b, int(health.round() as i32), 0, 0, FALSE, FALSE];
        // SAFETY: an entity, a number, no entity that did it, and two switches.
        unsafe { self.cells(Native::SetEntityHealth, &args) }.map(|[]| ())
    }

    /// Where `entity` is.
    pub fn coords(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<Vec3> {
        // SAFETY: an entity and whether a dead one counts as alive.
        unsafe { self.cells(Native::GetEntityCoords, &[a, b, FALSE]) }.map(as_vector)
    }

    /// Where `entity` looks.
    pub fn heading(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<Heading> {
        // SAFETY: an entity.
        let ret = unsafe { self.cells(Native::GetEntityHeading, &[a, b]) };
        ret.map(|[ret]| Heading(as_float(ret)))
    }

    /// How fast `entity` is, in metres per second.
    pub fn speed(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<f32> {
        // SAFETY: an entity.
        unsafe { self.cells(Native::GetEntitySpeed, &[a, b]) }.map(|[ret]| as_float(ret))
    }

    /// The direction `entity` looks in.
    pub fn forward(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<Vec3> {
        // SAFETY: an entity.
        unsafe { self.cells(Native::GetEntityForwardVector, &[a, b]) }.map(as_vector)
    }

    /// Puts `entity` at `position`.
    pub fn set_coords(
        &mut self,
        EntityHandle { a, b }: EntityHandle,
        position: Vec3,
    ) -> Result<()> {
        let [xy, z] = vector(position);
        let args = [a, b, xy, z, FALSE, FALSE, FALSE, float(-1.0)];
        // SAFETY: an entity, a position, three switches, and the number the reference passes to the
        // sister of this native.
        unsafe { self.cells(Native::SetEntityCoordsNoOffset, &args) }.map(|[]| ())
    }

    /// Turns `entity`.
    pub fn set_heading(
        &mut self,
        EntityHandle { a, b }: EntityHandle,
        heading: Heading,
    ) -> Result<()> {
        // SAFETY: an entity and an angle.
        unsafe { self.cells(Native::SetEntityHeading, &[a, b, float(heading.0)]) }.map(|[]| ())
    }

    /// Removes `entity` from the world. Whether that worked, [`Self::exists`] tells some frames later.
    pub fn delete(&mut self, mut entity: EntityHandle) -> Result<()> {
        // The native takes one cell where an entity has two, so it is the address of the entity, as
        // in the earlier games. It may write "no entity" there. Not yet seen in the game.
        let address = &raw mut entity as usize as Cell;
        // SAFETY: the address of an entity that lives until the call is over.
        unsafe { self.cells(Native::DeleteEntity, &[address]) }.map(|[]| ())
    }

    /// The vehicle `ped` is in.
    pub fn vehicle_of(
        &mut self,
        EntityHandle { a, b }: EntityHandle,
    ) -> Result<Option<EntityHandle>> {
        // SAFETY: a ped and whether entering counts.
        unsafe { self.cells(Native::GetVehiclePedIsUsing, &[a, b, FALSE]) }.map(as_entity)
    }

    /// The vehicle `ped` is getting into.
    pub fn vehicle_entered_by(
        &mut self,
        EntityHandle { a, b }: EntityHandle,
    ) -> Result<Option<EntityHandle>> {
        // SAFETY: a ped and a switch.
        unsafe { self.cells(Native::GetVehiclePedIsEntering, &[a, b, FALSE]) }.map(as_entity)
    }

    /// Whether `ped` is in a vehicle.
    pub fn is_in_vehicle(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<bool> {
        // SAFETY: a ped and three switches.
        let ret = unsafe { self.cells(Native::IsPedInAnyVehicle, &[a, b, FALSE, FALSE, FALSE]) };
        ret.map(|[ret]| as_bool(ret))
    }

    /// The ped in seat number `seat` of `vehicle`; -1 is the driver.
    pub fn ped_in_seat(
        &mut self,
        EntityHandle { a, b }: EntityHandle,
        seat: i32,
    ) -> Result<Option<EntityHandle>> {
        // SAFETY: a vehicle and the number of a seat.
        unsafe { self.cells(Native::GetPedInVehicleSeat, &[a, b, int(seat)]) }.map(as_entity)
    }

    /// Puts `ped` in seat number `seat` of `vehicle`; -1 is the driver.
    pub fn set_into_vehicle(
        &mut self,
        ped: EntityHandle,
        vehicle: EntityHandle,
        seat: i32,
    ) -> Result<()> {
        let args = [ped.a, ped.b, vehicle.a, vehicle.b, int(seat)];
        // SAFETY: a ped, a vehicle and the number of a seat.
        unsafe { self.cells(Native::SetPedIntoVehicle, &args) }.map(|[]| ())
    }

    /// How many seats `vehicle` has, with the one of the driver.
    pub fn seat_count(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<u8> {
        // SAFETY: a vehicle.
        let ret = unsafe { self.cells(Native::GetVehicleMaxNumberOfPassengers, &[a, b]) };
        ret.map(|[ret]| u8::try_from(as_int(ret).saturating_add(1)).unwrap_or(0))
    }

    /// How fast `ped` wants to move.
    pub fn move_blend_ratio(&mut self, EntityHandle { a, b }: EntityHandle) -> Result<f32> {
        // SAFETY: a ped.
        let ret = unsafe { self.cells(Native::GetPedDesiredMoveBlendRatio, &[a, b]) };
        ret.map(|[ret]| as_float(ret))
    }

    /// Where the camera is that the player looks through.
    pub fn camera_coords(&mut self) -> Result<Vec3> {
        // SAFETY: it takes nothing.
        unsafe { self.cells(Native::GetFinalRenderedCamCoord, &[]) }.map(as_vector)
    }

    /// How that camera is turned about each axis, in degrees.
    pub fn camera_rotation(&mut self) -> Result<Vec3> {
        // SAFETY: the order of the turns. 2 is the one of the earlier games, in which `z` is the
        // heading and `x` the pitch.
        unsafe { self.cells(Native::GetFinalRenderedCamRot, &[int(2)]) }.map(as_vector)
    }

    /// Asks the game to load `model`.
    pub fn request_model(&mut self, model: ModelKey) -> Result<()> {
        // SAFETY: a model and a switch.
        unsafe { self.cells(Native::RequestModel, &[model.0, FALSE]) }.map(|[]| ())
    }

    /// Whether `model` is loaded.
    pub fn has_model_loaded(&mut self, model: ModelKey) -> Result<bool> {
        // SAFETY: a model.
        unsafe { self.cells(Native::HasModelLoaded, &[model.0]) }.map(|[ret]| as_bool(ret))
    }

    /// Lets the game unload `model`.
    pub fn release_model(&mut self, model: ModelKey) -> Result<()> {
        // SAFETY: a model.
        unsafe { self.cells(Native::SetModelAsNoLongerNeeded, &[model.0]) }.map(|[]| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::int;
    use crate::test_support::game;

    const PED: EntityHandle = EntityHandle { a: 0x11, b: 0x12 };
    const CAR: EntityHandle = EntityHandle { a: 0x21, b: 0x22 };

    #[test]
    fn a_position_goes_in_and_out_as_two_cells() {
        let mut game = game(&[
            ("GET_ENTITY_COORDS", |args, ret| {
                assert_eq!(args, [0x11, 0x12, 0]);
                ret[..2].copy_from_slice(&vector(Vec3 {
                    x: 1.0,
                    y: 2.0,
                    z: 3.0,
                }));
            }),
            ("SET_ENTITY_COORDS_NO_OFFSET", |args, _| {
                let xy = u64::from(1.0_f32.to_bits()) | u64::from(2.0_f32.to_bits()) << 32;
                let z = u64::from(3.0_f32.to_bits());
                assert_eq!(args, [0x11, 0x12, xy, z, 0, 0, 0, 0xbf80_0000]);
            }),
        ]);
        let position = game.coords(PED).expect("it runs");
        assert_eq!((position.x, position.y, position.z), (1.0, 2.0, 3.0));
        game.set_coords(PED, position).expect("it runs");
    }

    #[test]
    fn a_seat_and_who_sits_in_it() {
        let mut game = game(&[
            ("SET_PED_INTO_VEHICLE", |args, _| {
                assert_eq!(args, [0x11, 0x12, 0x21, 0x22, 0xffff_ffff]);
            }),
            ("GET_PED_IN_VEHICLE_SEAT", |args, ret| {
                assert_eq!(args[..2], [0x21, 0x22]);
                if args[2] == int(-1) {
                    ret[..2].copy_from_slice(&[0x11, 0x12]);
                }
            }),
        ]);
        game.set_into_vehicle(PED, CAR, -1).expect("it runs");
        assert_eq!(game.ped_in_seat(CAR, -1).expect("it runs"), Some(PED));
        assert_eq!(game.ped_in_seat(CAR, 0).expect("it runs"), None);
    }

    #[test]
    fn a_model_keeps_all_64_bits() {
        let mut game = game(&[
            ("REQUEST_MODEL", |args, _| {
                assert_eq!(args, [0x8637_1234_5678_9abc, 0]);
            }),
            ("HAS_MODEL_LOADED", |args, ret| {
                ret[0] = u64::from(args == [0x8637_1234_5678_9abc]);
            }),
        ]);
        let model = ModelKey(0x8637_1234_5678_9abc);
        game.request_model(model).expect("it runs");
        assert!(game.has_model_loaded(model).expect("it runs"));
    }

    #[test]
    fn delete_gives_the_address_of_the_entity() {
        let mut game = game(&[("DELETE_ENTITY", |args, _| {
            // SAFETY: what `delete` promises.
            let entity = unsafe { *(args[0] as usize as *const EntityHandle) };
            assert_eq!(entity, PED);
        })]);
        game.delete(PED).expect("it runs");
    }

    /// Build data that disagrees with the client is an error, and no wrong value.
    #[test]
    fn a_wrong_number_of_return_cells_is_refused() {
        let mut game = game(&[("PLAYER_PED_ID", |_, _| {})]);
        // SAFETY: a native of the test.
        let error = unsafe { game.cells::<1>(Native::PlayerPedId, &[]) }.expect_err("it has two");
        assert_eq!(
            error.to_string(),
            "the client reads 1 return cells of PLAYER_PED_ID, which has 2"
        );
    }
}
