//! From the columns of the world to the states a record carries (networking.md §5.3–§5.4).

use sixm_common::{ClientId, EntityId};
use sixm_proto::control::Seat;
use sixm_proto::state::SEAT_COUNT;
use sixm_proto::{
    HandleTable, MovementState, Occupancy, PedCodes, PedFlags, PedState, VehicleCodes,
    VehicleFlags, VehicleState,
};
use sixm_world::{EntityKind, Ownership, StateClaim, World};

use crate::ownership::simulator;
use crate::snapshot::is_encodable;

/// The replicated state of one entity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EntityState {
    /// Of a ped.
    Ped(PedState),
    /// Of a vehicle.
    Vehicle(VehicleState),
}

impl EntityState {
    /// Reads `entity` from the world as the client that owns `handles` will see it. `None` when
    /// it is gone.
    pub fn read(
        world: &World,
        occupants: &Occupants,
        handles: &HandleTable,
        entity: EntityId,
    ) -> Option<Self> {
        Some(match Self::read_unseated(world, entity)? {
            Self::Vehicle(vehicle) => Self::Vehicle(VehicleState {
                occupancy: occupants.occupancy(entity, handles),
                ..vehicle
            }),
            ped => ped,
        })
    }

    /// The same with nobody in the seats, which is all of it that every client sees alike.
    fn read_unseated(world: &World, entity: EntityId) -> Option<Self> {
        if !world.is_live(entity) {
            return None;
        }
        let slot = entity.index() as usize;
        Some(match world.kind_column()[slot] {
            EntityKind::Ped => Self::Ped(PedState {
                position: world.position_column()[slot],
                yaw: world.rotation_column()[slot][0],
                movement: movement(world.movement_column()[slot]),
                speed: world.speed_column()[slot],
                health: world.health_column()[slot],
                flags: ped_flags(world, entity),
            }),
            EntityKind::Vehicle => Self::Vehicle(VehicleState {
                position: world.position_column()[slot],
                rotation: world.rotation_column()[slot],
                velocity: world.velocity_column()[slot],
                flags: VehicleFlags::from_wire(world.flags_column()[slot]),
                occupancy: Occupancy::EMPTY,
            }),
        })
    }
}

/// An [`EntityState`] in the codes of the wire.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Codes {
    Ped(PedCodes),
    Vehicle(VehicleCodes),
}

impl Codes {
    pub(crate) fn state(&self) -> EntityState {
        match self {
            Self::Ped(ped) => EntityState::Ped(ped.state()),
            Self::Vehicle(vehicle) => EntityState::Vehicle(vehicle.state()),
        }
    }
}

/// One entity, as every client is told of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    entity: EntityId,
    /// The client that simulates it, which hears of it in the echo.
    simulator: Option<ClientId>,
    /// A vehicle has nobody in it here: who sits in it has a name of its own for every client.
    pub state: Codes,
    /// Whether the wire can carry its position.
    pub in_range: bool,
}

/// The state of every entity, packed once per tick: every client that sees one is sent the same,
/// and reading and quantizing it again for each of them was most of the cost of a snapshot.
#[derive(Debug, Default)]
pub struct States {
    /// By slot.
    rows: Vec<Option<Row>>,
}

impl States {
    /// Reads `world` again. Allocates only when the world has more slots than ever before.
    pub fn refresh(&mut self, world: &World) {
        self.rows.clear();
        self.rows.resize(world.slot_count(), None);
        for entity in world.entities() {
            let Some(state) = EntityState::read_unseated(world, entity) else {
                continue;
            };
            let (position, state) = match state {
                EntityState::Ped(ped) => (ped.position, Codes::Ped(PedCodes::of(&ped))),
                EntityState::Vehicle(vehicle) => {
                    let codes = VehicleCodes::of(&vehicle);
                    (vehicle.position, Codes::Vehicle(codes))
                }
            };
            self.rows[entity.index() as usize] = Some(Row {
                entity,
                simulator: simulator(world, entity),
                state,
                in_range: is_encodable(position),
            });
        }
    }

    /// `None` when `entity` was gone at the last [`refresh`](Self::refresh).
    pub(crate) fn get(&self, entity: EntityId) -> Option<&Row> {
        let row = self.rows.get(entity.index() as usize)?.as_ref()?;
        (row.entity == entity).then_some(row)
    }

    /// The client that simulates `entity`.
    pub(crate) fn simulator(&self, entity: EntityId) -> Option<ClientId> {
        self.get(entity)?.simulator
    }
}

/// Who sits in what and who simulates what, as the server decided. Built once per tick: a ped knows
/// its vehicle and an entity its owner, and looking through the world the other way round for every
/// client would cost the square of the players.
#[derive(Debug, Default)]
pub struct Occupants {
    /// By vehicle slot, then by seat.
    seats: Vec<[Option<EntityId>; SEAT_COUNT]>,
    /// What each client simulates, by client and then by slot.
    simulated: Vec<(ClientId, EntityId)>,
}

impl Occupants {
    /// Reads the seats and the owners of `world` again. Allocates only when the world has more
    /// slots than ever before.
    pub fn refresh(&mut self, world: &World) {
        self.seats.clear();
        self.seats.resize(world.slot_count(), [None; SEAT_COUNT]);
        self.simulated.clear();
        // Room for every slot at once, so that a client taking over more does not allocate.
        self.simulated.reserve(world.slot_count());
        for entity in world.entities() {
            if let Some(client) = simulator(world, entity) {
                self.simulated.push((client, entity));
            }
            if let Some(vehicle) = world.attached_to(entity)
                && let Some(seat) = world.seat(entity)
            {
                self.seats[vehicle.index() as usize][seat as usize] = Some(entity);
            }
        }
        self.simulated
            .sort_unstable_by_key(|&(client, entity)| (client, entity.index()));
    }

    /// The entities `client` simulates, by slot.
    pub(crate) fn simulated_by(&self, client: ClientId) -> impl Iterator<Item = EntityId> + '_ {
        let from = self.simulated.partition_point(|&(other, _)| other < client);
        self.simulated[from..]
            .iter()
            .take_while(move |&&(other, _)| other == client)
            .map(|&(_, entity)| entity)
    }

    /// The peds in `vehicle`.
    pub fn aboard(&self, vehicle: EntityId) -> impl Iterator<Item = EntityId> + '_ {
        let seats = self.seats.get(vehicle.index() as usize);
        seats.into_iter().flatten().flatten().copied()
    }

    /// The occupants of `vehicle` that the client knows. One it was not told about yet cannot be
    /// named; the seat is sent when it can.
    pub(crate) fn occupancy(&self, vehicle: EntityId, handles: &HandleTable) -> Occupancy {
        const SEATS: [Seat; SEAT_COUNT] = [
            Seat::Driver,
            Seat::FrontRight,
            Seat::RearLeft,
            Seat::RearRight,
        ];
        let Some(occupants) = self.seats.get(vehicle.index() as usize) else {
            return Occupancy::EMPTY;
        };
        SEATS
            .into_iter()
            .zip(occupants)
            .fold(
                Occupancy::EMPTY,
                |occupancy, (seat, occupant)| match occupant.and_then(|ped| handles.lookup(ped)) {
                    Some(handle) => occupancy.with(seat, handle),
                    None => occupancy,
                },
            )
    }
}

/// The owner reports its flags, but only the server knows who is attached or held in place.
fn ped_flags(world: &World, ped: EntityId) -> PedFlags {
    let slot = ped.index() as usize;
    let mut flags = PedFlags::from_wire(world.flags_column()[slot] & !PedFlags::ATTACHED.wire());
    if world.attached_to(ped).is_some() {
        flags = flags.with(PedFlags::ATTACHED);
    }
    if matches!(world.ownership_column()[slot], Ownership::Frozen { .. }) {
        flags = flags.with(PedFlags::FROZEN);
    }
    flags
}

/// What the owner of an entity says of it. Its flags and occupants are for the server to decide,
/// see [`ped_flags`]; a vehicle has no occupants in a claim.
pub(crate) fn claim(state: &EntityState) -> StateClaim {
    match state {
        EntityState::Ped(ped) => StateClaim {
            position: Some(ped.position),
            rotation: Some([ped.yaw, 0.0, 0.0]),
            speed: Some(ped.speed),
            movement: Some(sixm_world::MovementState::ALL[ped.movement as usize]),
            health: Some(ped.health),
            flags: Some(ped.flags.wire()),
            ..StateClaim::default()
        },
        EntityState::Vehicle(vehicle) => {
            let square: f32 = vehicle.velocity.iter().map(|axis| axis * axis).sum();
            StateClaim {
                position: Some(vehicle.position),
                rotation: Some(vehicle.rotation),
                velocity: Some(vehicle.velocity),
                speed: Some(square.sqrt()),
                flags: Some(vehicle.flags.wire()),
                ..StateClaim::default()
            }
        }
    }
}

/// The seat of the world a control message names.
pub(crate) fn seat(seat: Seat) -> sixm_world::Seat {
    match seat {
        Seat::Driver => sixm_world::Seat::Driver,
        Seat::FrontRight => sixm_world::Seat::FrontRight,
        Seat::RearLeft => sixm_world::Seat::RearLeft,
        Seat::RearRight => sixm_world::Seat::RearRight,
    }
}

fn movement(state: sixm_world::MovementState) -> MovementState {
    use sixm_world::MovementState as World;
    match state {
        World::Idle => MovementState::Idle,
        World::Walk => MovementState::Walk,
        World::Run => MovementState::Run,
        World::Sprint => MovementState::Sprint,
        World::Jump => MovementState::Jump,
        World::Fall => MovementState::Fall,
        World::Land => MovementState::Land,
        World::Climb => MovementState::Climb,
        World::Swim => MovementState::Swim,
        World::EnterVehicle => MovementState::EnterVehicle,
        World::InVehicle => MovementState::InVehicle,
        World::Dead => MovementState::Dead,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_common::Tick;
    use sixm_world::Owner;

    fn spawn(world: &mut World, kind: EntityKind) -> EntityId {
        world.spawn(kind, 1, [1.0, 2.0, 3.0], 0.5, 0).expect("room")
    }

    /// Every column reaches its field.
    #[test]
    fn mapping_covers_every_column() {
        let mut world = World::new();
        let (ped, vehicle) = (
            spawn(&mut world, EntityKind::Ped),
            spawn(&mut world, EntityKind::Vehicle),
        );
        let claim = StateClaim {
            position: Some([4.0, 5.0, 6.0]),
            rotation: Some([1.0, 0.1, 0.2]),
            velocity: Some([7.0, 8.0, 9.0]),
            speed: Some(3.0),
            movement: Some(sixm_world::MovementState::Sprint),
            health: Some(77),
            flags: Some(PedFlags::ON_FOOT.wire()),
        };
        world.apply(ped, &claim, Tick(1)).expect("ped");
        world.apply(vehicle, &claim, Tick(1)).expect("vehicle");
        let (occupants, handles) = (Occupants::default(), HandleTable::new());
        let read = |id| EntityState::read(&world, &occupants, &handles, id);
        assert_eq!(
            read(ped),
            Some(EntityState::Ped(PedState {
                position: [4.0, 5.0, 6.0],
                yaw: 1.0,
                movement: MovementState::Sprint,
                speed: 3.0,
                health: 77,
                flags: PedFlags::ON_FOOT,
            }))
        );
        assert_eq!(
            read(vehicle),
            Some(EntityState::Vehicle(VehicleState {
                position: [4.0, 5.0, 6.0],
                rotation: [1.0, 0.1, 0.2],
                velocity: [7.0, 8.0, 9.0],
                flags: VehicleFlags::ENGINE_ON,
                occupancy: Occupancy::EMPTY,
            }))
        );
    }

    /// Both enums list the states of networking.md §5.3 in the same order.
    #[test]
    fn movement_states_keep_their_wire_value() {
        assert_eq!(
            sixm_world::MovementState::ALL.map(movement),
            MovementState::ALL
        );
    }

    /// What an owner reads from the world and sends back changes nothing.
    #[test]
    fn a_claim_covers_what_the_owner_sends() {
        let mut world = World::new();
        let owned = [EntityKind::Ped, EntityKind::Vehicle].map(|kind| spawn(&mut world, kind));
        let (occupants, handles) = (Occupants::default(), HandleTable::new());
        for entity in owned {
            let sent = StateClaim {
                position: Some([4.0, 5.0, 6.0]),
                rotation: Some([1.0, 0.0, 0.0]),
                velocity: Some([3.0, 4.0, 0.0]),
                speed: Some(5.0),
                movement: Some(sixm_world::MovementState::Run),
                health: Some(77),
                flags: Some(1),
            };
            world.apply(entity, &sent, Tick(1)).expect("live");
            let read = |world: &World| EntityState::read(world, &occupants, &handles, entity);
            let before = read(&world).expect("live");
            let kind = world.kind(entity).expect("live");
            let other = spawn(&mut world, kind);
            world.apply(other, &claim(&before), Tick(2)).expect("live");
            let copy = EntityState::read(&world, &occupants, &handles, other);
            assert_eq!(copy, Some(before));
            assert_eq!(world.speed(other), Some(5.0));
        }
    }

    #[test]
    fn the_server_decides_who_is_attached_or_frozen() {
        let mut world = World::new();
        let ped = spawn(&mut world, EntityKind::Ped);
        let vehicle = spawn(&mut world, EntityKind::Vehicle);
        let claim = StateClaim {
            flags: Some(PedFlags::ATTACHED.with(PedFlags::DEAD).wire()),
            ..StateClaim::default()
        };
        world.apply(ped, &claim, Tick(1)).expect("claim");
        assert_eq!(ped_flags(&world, ped), PedFlags::DEAD, "claimed only");

        world
            .attach(ped, vehicle, sixm_world::Seat::RearLeft)
            .expect("attach");
        let frozen = Ownership::Frozen {
            until: Tick(9),
            wronged: true,
        };
        world
            .set_ownership(ped, Owner::Server, frozen)
            .expect("freeze");
        let expected = PedFlags::DEAD
            .with(PedFlags::ATTACHED)
            .with(PedFlags::FROZEN);
        assert_eq!(ped_flags(&world, ped), expected);
    }

    #[test]
    fn occupants_are_named_by_the_handles_of_the_client() {
        let mut world = World::new();
        let driver = spawn(&mut world, EntityKind::Ped);
        let passenger = spawn(&mut world, EntityKind::Ped);
        let vehicle = spawn(&mut world, EntityKind::Vehicle);
        world
            .attach(driver, vehicle, sixm_world::Seat::Driver)
            .expect("driver");
        world
            .attach(passenger, vehicle, sixm_world::Seat::RearRight)
            .expect("passenger");
        let mut occupants = Occupants::default();
        occupants.refresh(&world);

        let mut handles = HandleTable::new();
        assert_eq!(occupants.occupancy(vehicle, &handles), Occupancy::EMPTY);
        let handle = handles.handle_for(passenger).expect("handle");
        assert_eq!(
            occupants.occupancy(vehicle, &handles),
            Occupancy::EMPTY.with(Seat::RearRight, handle)
        );

        world.detach(passenger).expect("detach");
        world.despawn(driver);
        occupants.refresh(&world);
        handles.handle_for(driver).expect("handle");
        assert_eq!(occupants.occupancy(vehicle, &handles), Occupancy::EMPTY);
    }
}
