//! Seats: entering a vehicle, leaving it, and riding in it (networking.md §7.2).

use sixm_common::{ClientId, EntityId, Tick};
use sixm_proto::ControlMessage;
use sixm_proto::control::{DenyReason, Owner as WireOwner, Seat};
use sixm_world::{EntityKind, Owner, Ownership, StateClaim, World};

use super::{Notice, OwnershipTable, live_at, set_ownership, simulator, within, write};
use crate::state;

/// One `SeatRequest`.
#[derive(Clone, Copy, Debug)]
pub(super) struct SeatClaim {
    pub(super) client: ClientId,
    vehicle: EntityId,
    seat: Seat,
}

impl OwnershipTable {
    /// Receives a `SeatRequest`. It is answered by the next [`tick`](Self::tick), with all the
    /// others of the same tick, so the order in which the network delivered them decides nothing.
    ///
    /// A client has one request at a time: a second one is denied at once.
    pub fn request_seat(
        &mut self,
        client: ClientId,
        vehicle: EntityId,
        seat: Seat,
        out: &mut Vec<Notice>,
    ) {
        let claim = SeatClaim {
            client,
            vehicle,
            seat,
        };
        if self.claims.iter().any(|claim| claim.client == client) {
            out.push(answer(&claim, Err(DenyReason::Occupied)));
        } else {
            self.claims.push(claim);
        }
    }

    /// Receives a `SeatRelease`. One for a seat the client is not in changes nothing.
    pub fn release_seat(
        &mut self,
        world: &mut World,
        client: ClientId,
        vehicle: EntityId,
        seat: Seat,
    ) {
        let Some(ped) = ped_of(world, client) else {
            return;
        };
        if world.attached_to(ped) != Some(vehicle) || world.seat(ped) != Some(state::seat(seat)) {
            return;
        }
        detach(world, ped);
        if seat == Seat::Driver && simulator(world, vehicle) == Some(client) {
            let still = StateClaim {
                velocity: Some([0.0; 3]),
                speed: Some(0.0),
                ..StateClaim::default()
            };
            write(world, vehicle, &still);
            set_ownership(world, vehicle, Owner::Server, Ownership::Free);
        }
    }

    /// Answers the requests of this tick, the lowest client id first.
    pub(super) fn resolve_claims(&mut self, world: &mut World, now: Tick, out: &mut Vec<Notice>) {
        let mut claims = std::mem::take(&mut self.claims);
        claims.sort_unstable_by_key(|claim| claim.client);
        for claim in claims.drain(..) {
            let granted = self.grant(world, &claim, now);
            out.push(answer(&claim, granted));
        }
        self.claims = claims;
    }

    /// Seats the client, or says why not. Everything is read from the world: a request carries no
    /// position to believe.
    fn grant(
        &mut self,
        world: &mut World,
        claim: &SeatClaim,
        now: Tick,
    ) -> Result<ClientId, DenyReason> {
        let &SeatClaim {
            client,
            vehicle,
            seat,
        } = claim;
        let ped = ped_of(world, client).ok_or(DenyReason::TooFar)?;
        if world.kind(vehicle) != Some(EntityKind::Vehicle) {
            return Err(DenyReason::TooFar);
        }
        if world.bucket(ped) != world.bucket(vehicle) {
            return Err(DenyReason::WrongBucket);
        }
        if !self.near_a_door(world, ped, vehicle) {
            return Err(DenyReason::TooFar);
        }
        // One that sits somewhere must leave first, and one that was taken back stays put.
        if world.attached_to(ped).is_some() || simulator(world, ped) != Some(client) {
            return Err(DenyReason::Occupied);
        }
        let taken = occupant(world, vehicle, seat);
        // A ped nobody simulates any more does not keep its seat.
        if taken.is_some_and(|occupant| simulator(world, occupant).is_some()) {
            return Err(DenyReason::Occupied);
        }

        let owner = if seat == Seat::Driver {
            let available = match world.ownership(vehicle) {
                Some(Ownership::Free) => true,
                Some(Ownership::Held) => world.owner(vehicle) == Some(Owner::Server),
                // Its owner went silent or left, and was told.
                Some(Ownership::Frozen { wronged, .. }) => !wronged,
                Some(Ownership::Transferring { .. }) | None => false,
            };
            if !available {
                return Err(DenyReason::Occupied);
            }
            let transfer = Ownership::Transferring {
                to: client,
                tick: now,
            };
            set_ownership(world, vehicle, Owner::Server, transfer);
            // The former owner has no claim to it any more.
            if let Some(revoked) = self.revoked.get_mut(vehicle.index() as usize) {
                *revoked = None;
            }
            client
        } else {
            match world.ownership(vehicle) {
                Some(Ownership::Transferring { .. }) => return Err(DenyReason::Occupied),
                _ => simulator(world, vehicle).ok_or(DenyReason::NoDriver)?,
            }
        };
        if let Some(gone) = taken {
            detach(world, gone);
        }
        let attached = world.attach(ped, vehicle, state::seat(seat));
        debug_assert!(attached.is_ok(), "{attached:?}");
        Ok(owner)
    }

    fn near_a_door(&self, world: &World, ped: EntityId, vehicle: EntityId) -> bool {
        let Some(position) = world.position(ped) else {
            return false;
        };
        self.config.seat_offsets.iter().any(|&offset| {
            seat_in_world(world, vehicle, offset)
                .is_some_and(|door| within(position, door, self.config.door_radius_m))
        })
    }

    /// Moves every attached ped with its vehicle: its client sends no position while it sits.
    pub(super) fn carry_occupants(&self, world: &mut World) {
        for slot in 0..world.slot_count() {
            let Some(ped) = live_at(world, slot) else {
                continue;
            };
            let Some((vehicle, seat)) = world.attached_to(ped).zip(world.seat(ped)) else {
                continue;
            };
            let offset = self.config.seat_offsets[seat as usize];
            let ride = StateClaim {
                position: seat_in_world(world, vehicle, offset),
                rotation: world.rotation(vehicle),
                ..StateClaim::default()
            };
            write(world, ped, &ride);
        }
    }
}

fn seat_in_world(world: &World, vehicle: EntityId, offset: [f32; 3]) -> Option<[f32; 3]> {
    let yaw = world.rotation(vehicle)?[0];
    Some(seat_position(world.position(vehicle)?, yaw, offset))
}

/// Where a seat of a vehicle at `position` is in the world: on the server and on every client that
/// shows who sits in it. `offset` is to the right, forward and up, in metres.
///
/// Only the heading turns the offset: a seat is so close to the origin that pitch and roll move it
/// by centimetres.
pub fn seat_position(position: [f32; 3], yaw: f32, offset: [f32; 3]) -> [f32; 3] {
    let ([x, y, z], [right, forward, up]) = (position, offset);
    let (sin, cos) = yaw.sin_cos();
    [
        x + right * cos - forward * sin,
        y + right * sin + forward * cos,
        z + up,
    ]
}

fn ped_of(world: &World, client: ClientId) -> Option<EntityId> {
    let mut slots = world.player_column().iter().enumerate();
    slots.find_map(|(slot, &player)| (player == Some(client)).then(|| live_at(world, slot))?)
}

fn occupant(world: &World, vehicle: EntityId, seat: Seat) -> Option<EntityId> {
    let seat = Some(state::seat(seat));
    let mut slots = world.attached_to_column().iter().enumerate();
    slots.find_map(|(slot, &attached)| {
        if attached != Some(vehicle) || world.seat_column()[slot] != seat {
            return None;
        }
        live_at(world, slot)
    })
}

pub(super) fn driver(world: &World, vehicle: EntityId) -> Option<EntityId> {
    occupant(world, vehicle, Seat::Driver)
}

/// Takes every occupant out of `vehicle`.
pub(super) fn empty(world: &mut World, vehicle: EntityId) {
    for slot in 0..world.slot_count() {
        if world.attached_to_column()[slot] == Some(vehicle)
            && let Some(ped) = live_at(world, slot)
        {
            detach(world, ped);
        }
    }
}

pub(super) fn detach(world: &mut World, ped: EntityId) {
    let detached = world.detach(ped);
    debug_assert!(detached.is_ok(), "{detached:?}");
}

pub(super) fn driver_granted(client: ClientId, vehicle: EntityId) -> Notice {
    let claim = SeatClaim {
        client,
        vehicle,
        seat: Seat::Driver,
    };
    answer(&claim, Ok(client))
}

fn answer(claim: &SeatClaim, granted: Result<ClientId, DenyReason>) -> Notice {
    let (vehicle, seat) = (claim.vehicle.bits(), claim.seat);
    let message = match granted {
        Ok(owner) => ControlMessage::SeatGranted {
            vehicle,
            seat,
            vehicle_owner: WireOwner::Client(owner.0),
        },
        Err(reason) => ControlMessage::SeatDenied {
            vehicle,
            seat,
            reason,
        },
    };
    Notice {
        client: claim.client,
        message,
    }
}
