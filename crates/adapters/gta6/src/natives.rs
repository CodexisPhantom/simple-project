//! The natives the client calls: from their names through the build data to the code the scan found.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::build_data::{BuildData, NativeData, Slot, SlotArg};
use crate::error::{Error, Result};
use crate::saves::SaveWay;
use crate::scan::Bindings;

macro_rules! natives {
    ($($native:ident = $name:literal,)*) => {
        /// A native the client calls. A new one goes here and in the build data.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[expect(missing_docs, reason = "each is the native with its name")]
        pub enum Native {
            $($native,)*
        }

        impl Native {
            /// Every one, in the order of their numbers.
            pub const ALL: &[Self] = &[$(Self::$native,)*];

            /// Its name in the build data.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$native => $name,)*
                }
            }
        }
    };
}

natives! {
    PlayerPedId = "PLAYER_PED_ID",
    DoesEntityExist = "DOES_ENTITY_EXIST",
    DeleteEntity = "DELETE_ENTITY",
    IsEntityDead = "IS_ENTITY_DEAD",
    GetEntityHealth = "GET_ENTITY_HEALTH",
    SetEntityHealth = "SET_ENTITY_HEALTH",
    GetEntityCoords = "GET_ENTITY_COORDS",
    GetEntityHeading = "GET_ENTITY_HEADING",
    GetEntitySpeed = "GET_ENTITY_SPEED",
    GetEntityForwardVector = "GET_ENTITY_FORWARD_VECTOR",
    SetEntityCoordsNoOffset = "SET_ENTITY_COORDS_NO_OFFSET",
    SetEntityHeading = "SET_ENTITY_HEADING",
    GetVehiclePedIsUsing = "GET_VEHICLE_PED_IS_USING",
    GetVehiclePedIsEntering = "GET_VEHICLE_PED_IS_ENTERING",
    IsPedInAnyVehicle = "IS_PED_IN_ANY_VEHICLE",
    GetPedInVehicleSeat = "GET_PED_IN_VEHICLE_SEAT",
    SetPedIntoVehicle = "SET_PED_INTO_VEHICLE",
    GetVehicleMaxNumberOfPassengers = "GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS",
    GetPedDesiredMoveBlendRatio = "GET_PED_DESIRED_MOVE_BLEND_RATIO",
    IsEntityPlayingAnim = "IS_ENTITY_PLAYING_ANIM",
    GetEntityAnimCurrentTime = "GET_ENTITY_ANIM_CURRENT_TIME",
    GetFinalRenderedCamCoord = "GET_FINAL_RENDERED_CAM_COORD",
    GetFinalRenderedCamRot = "GET_FINAL_RENDERED_CAM_ROT",
    RequestModel = "REQUEST_MODEL",
    HasModelLoaded = "HAS_MODEL_LOADED",
    SetModelAsNoLongerNeeded = "SET_MODEL_AS_NO_LONGER_NEEDED",
    GetMaxWantedLevel = "GET_MAX_WANTED_LEVEL",
    GetClockHours = "GET_CLOCK_HOURS",
    GetClockMinutes = "GET_CLOCK_MINUTES",
    FreezeEntityPosition = "FREEZE_ENTITY_POSITION",
    HasCollisionLoadedAroundEntity = "HAS_COLLISION_LOADED_AROUND_ENTITY",
    RequestCollisionAtCoord = "REQUEST_COLLISION_AT_COORD",
    QueueSavegameOperation = "_QUEUE_SAVEGAME_OPERATION",
    FreeRoamAutosave = "_0xC558FB942845F764",
}

/// The code of a native and the cells it takes and returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handler {
    /// Address of its code. A number, so that whoever holds it can be sent to the script thread.
    pub address: usize,
    /// Argument cells.
    pub args_cells: usize,
    /// Return cells.
    pub returns_cells: usize,
}

/// A call of a slot, ready to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotStep {
    /// The native that is called.
    pub handler: Handler,
    /// Its arguments.
    pub args: Vec<SlotArg>,
    /// While the world is held it is made every so many frames. 0: not for that.
    pub every_frames: u64,
    /// Made once when the world is not held any more, and at no other time.
    pub at_end: bool,
}

/// The handlers of one running game.
#[derive(Debug)]
pub struct Natives {
    handlers: Vec<Option<Handler>>,
    slots: BTreeMap<Slot, Arc<Vec<SlotStep>>>,
    /// What the weather native takes for each index of the wire, `None` until measured.
    pub weather: BTreeMap<u16, Option<u64>>,
    /// The native whose code carries the tick.
    pub carrier: Handler,
    /// The native that counts the frames.
    pub frame_gate: Handler,
    /// The native that names the running script thread.
    pub thread_probe: Handler,
    /// Creates a ped.
    pub create_ped: Handler,
    /// Creates a vehicle.
    pub create_vehicle: Handler,
}

/// The file [`dump`] belongs into, for the build with this id.
pub fn dump_name(build_id: &str) -> String {
    format!("natives-{build_id}.txt")
}

/// Every native the scan found in the image at `base`, for `cargo xtask build-diff`: a line with its
/// name or `-`, its id and its RVA.
pub fn dump(data: &BuildData, bindings: &Bindings, base: usize) -> String {
    let names: BTreeMap<u64, &str> = data
        .natives
        .iter()
        .map(|(name, native)| (native.id, name.as_str()))
        .collect();
    let mut found: Vec<_> = bindings.iter().collect();
    found.sort_unstable();
    let lines = found.into_iter().map(|(id, handler)| {
        let name = names.get(&id).unwrap_or(&"-");
        let rva = (handler as usize).wrapping_sub(base);
        format!("{name} {id:#018x} {rva:#x}\n")
    });
    lines.collect()
}

impl Natives {
    /// Finds the code of every native the client calls. Too few natives in the image, or a missing
    /// one without which there is no tick or no entity, is an error: then nothing may be detoured.
    pub fn resolve(data: &BuildData, bindings: &Bindings) -> Result<Self> {
        let (bound, minimum) = (bindings.len(), data.scan.min_bound_natives);
        if bound < minimum {
            return Err(Error::ScanIncomplete { bound, minimum });
        }
        let find = |name: &str| {
            let NativeData {
                id,
                args_cells,
                returns_cells,
                ..
            } = *data.natives.get(name)?;
            Some(Handler {
                address: bindings.get(id)? as usize,
                args_cells,
                returns_cells,
            })
        };
        let require = |name: &str| {
            find(name).ok_or_else(|| Error::RequiredNativeMissing {
                native: name.to_owned(),
            })
        };
        let slots = data.slots.iter();
        Ok(Self {
            handlers: Native::ALL.iter().map(|it| find(it.name())).collect(),
            // A slot of which one native is missing is not there at all.
            slots: slots
                .filter_map(|(slot, calls)| {
                    let steps = calls.iter().map(|call| {
                        let handler = find(&call.native)?;
                        let args = call.args.clone();
                        let (every_frames, at_end) = (call.every_frames, call.at_end);
                        Some(SlotStep {
                            handler,
                            args,
                            every_frames,
                            at_end,
                        })
                    });
                    Some((*slot, Arc::new(steps.collect::<Option<_>>()?)))
                })
                .collect(),
            weather: data.weather.clone(),
            carrier: require(&data.tick.carrier)?,
            frame_gate: require(&data.tick.frame_gate)?,
            thread_probe: require(&data.tick.thread_probe)?,
            create_ped: require(&data.spawn.ped.native)?,
            create_vehicle: require(&data.spawn.vehicle.native)?,
        })
    }

    /// The handler of `native`, if this build has it.
    pub fn get(&self, native: Native) -> Result<Handler> {
        let handler = self.handlers[native as usize];
        handler.ok_or(Error::NotInBuild {
            native: native.name(),
        })
    }

    /// The calls of `slot`, if they were measured.
    pub fn slot(&self, slot: Slot) -> Result<Arc<Vec<SlotStep>>> {
        let steps = self.slots.get(&slot).cloned();
        steps.ok_or(Error::NotInBuild {
            native: slot.name(),
        })
    }

    /// From now on every call of the carrier goes to `trampoline`, past the detour that is on its
    /// code: a call of ours is not another tick.
    pub fn skip_detour(&mut self, trampoline: usize) {
        self.reroute(self.carrier.address, trampoline);
        self.carrier.address = trampoline;
    }

    /// The code of the natives the game's scripts save with, where this build has them.
    pub fn save_natives(&self) -> [(SaveWay, Option<usize>); 2] {
        let code = |native| self.get(native).ok().map(|handler| handler.address);
        [
            (SaveWay::Queue, code(Native::QueueSavegameOperation)),
            (SaveWay::Autosave, code(Native::FreeRoamAutosave)),
        ]
    }

    /// From now on what would call the code at `detoured` calls `trampoline`: a call of ours goes
    /// past our own detour.
    pub fn reroute(&mut self, detoured: usize, trampoline: usize) {
        let others = self.handlers.iter_mut().flatten();
        let slots = self.slots.values_mut().flat_map(Arc::make_mut);
        for handler in others.chain(slots.map(|step| &mut step.handler)) {
            if handler.address == detoured {
                handler.address = trampoline;
            }
        }
    }

    /// The names of the natives this build does not have.
    pub fn missing(&self) -> impl Iterator<Item = &'static str> {
        let natives = Native::ALL.iter().zip(&self.handlers);
        let missing = natives.filter(|(_, handler)| handler.is_none());
        missing.map(|(native, _)| native.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::RAW;

    /// The committed data, for an image that has only what it names.
    fn data() -> BuildData {
        let mut data = BuildData::parse(RAW).expect("the committed file");
        data.scan.min_bound_natives = data.natives.len() - 1;
        data
    }

    /// Every native of `data` but `without`, each at its own address.
    fn bindings(data: &BuildData, without: &str) -> Bindings {
        let mut bindings = Bindings::new();
        for (index, (name, native)) in data.natives.iter().enumerate() {
            if name != without {
                bindings.bind(native.id, (0x1000 + index * 16) as *const ());
            }
        }
        bindings
    }

    #[test]
    fn every_native_of_the_client_is_in_the_committed_file() {
        let data = data();
        let bindings = bindings(&data, "");
        let natives = Natives::resolve(&data, &bindings).expect("all there");
        assert_eq!(natives.missing().count(), 0);
        for native in Native::ALL {
            let handler = natives.get(*native).expect("bound");
            let expected = &data.natives[native.name()];
            let address = bindings.get(expected.id).expect("bound") as usize;
            assert_eq!(handler.address, address, "{}", native.name());
            assert_eq!(handler.args_cells, expected.args_cells);
            assert_eq!(handler.returns_cells, expected.returns_cells);
        }
        assert_eq!(natives.carrier.address, {
            let carrier = natives.get(Native::PlayerPedId);
            carrier.expect("the carrier").address
        });
    }

    #[test]
    fn the_dump_has_every_bound_native_with_the_name_we_know() {
        let data = data();
        let mut bindings = bindings(&data, "PLAYER_PED_ID");
        bindings.bind(1, 0x1234_usize as *const ());
        let dump = dump(&data, &bindings, 0x1000);
        assert_eq!(dump.lines().count(), data.natives.len());
        // In the order of the ids, so that two dumps can be compared by any tool.
        assert!(dump.starts_with("- 0x0000000000000001 0x234\n"), "{dump}");
        assert!(dump.contains("DOES_ENTITY_EXIST 0xd1f0e9882bd42914 0x"));
        assert!(!dump.contains("PLAYER_PED_ID"));
        assert_eq!(dump_name(&data.id), format!("natives-{}.txt", data.id));
    }

    #[test]
    fn a_scan_that_found_too_little_is_refused() {
        let mut data = data();
        data.scan.min_bound_natives = 49;
        let error = Natives::resolve(&data, &bindings(&data, "")).expect_err("one short");
        assert_eq!(
            error.to_string(),
            "the scan bound 48 natives, fewer than the 49 this build needs"
        );
    }

    #[test]
    fn a_missing_required_native_is_named() {
        let data = data();
        for name in [
            "PLAYER_PED_ID",
            "GET_FRAME_COUNT",
            "GET_ID_OF_THIS_THREAD",
            "VI_CREATE_PED_ASYNC",
            "VI_CREATE_VEHICLE_ASYNC",
        ] {
            let error = Natives::resolve(&data, &bindings(&data, name)).expect_err(name);
            assert!(
                matches!(&error, Error::RequiredNativeMissing { native } if native == name),
                "{error}"
            );
        }
    }

    /// The client runs without one of the others, and says which when it is asked for it.
    #[test]
    fn another_missing_native_is_an_error_of_its_calls_only() {
        let data = data();
        let bindings = bindings(&data, "GET_ENTITY_SPEED");
        let natives = Natives::resolve(&data, &bindings).expect("enough");
        assert_eq!(natives.missing().collect::<Vec<_>>(), ["GET_ENTITY_SPEED"]);
        let error = natives.get(Native::GetEntitySpeed).expect_err("missing");
        assert_eq!(error.to_string(), "not in this build: GET_ENTITY_SPEED");
        let error = natives.slot(Slot::Autosave).expect_err("to measure");
        assert_eq!(error.to_string(), "not in this build: autosave");
    }

    #[test]
    fn a_measured_slot_has_the_handlers_of_its_natives() {
        let data = data();
        let all = bindings(&data, "");
        let natives = Natives::resolve(&data, &all).expect("all there");
        let steps = natives.slot(Slot::SetTimeOfDay).expect("measured");
        let native = &data.natives["SET_CLOCK_TIME"];
        assert_eq!(
            steps[0].handler.address,
            all.get(native.id).expect("bound") as usize
        );

        let without = bindings(&data, "SET_CLOCK_TIME");
        let natives = Natives::resolve(&data, &without).expect("enough");
        let error = natives.slot(Slot::SetTimeOfDay).expect_err("unbound");
        assert_eq!(error.to_string(), "not in this build: set_time_of_day");
    }
}
