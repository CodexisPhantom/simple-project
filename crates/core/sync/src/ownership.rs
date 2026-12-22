//! Who simulates each entity, and how that changes (networking.md §7).
//!
//! The world stores the owner and the ownership state; this module is the only one that decides
//! them. A client asks, an owner that goes silent or cheats loses the entity, and a player who
//! leaves loses everything. What a client must be told comes out as [`Notice`]s, for its reliable
//! control stream.

mod seat;

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::ControlMessage;
use sixm_proto::control::TakebackReason;
use sixm_world::{EntityKind, Owner, Ownership, PlayerRecord, StateClaim, World};

use crate::config::OwnershipConfig;
use seat::SeatClaim;
pub use seat::seat_position;

/// Players remembered after they left. Beyond it the oldest is forgotten early.
const MAX_DEPARTED: usize = 256;

/// A message for the control stream of one client.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    /// The client to tell.
    pub client: ClientId,
    /// What to tell it.
    pub message: ControlMessage,
}

/// The last owner an entity was taken back from.
#[derive(Clone, Copy, Debug)]
struct Revoked {
    entity: EntityId,
    client: ClientId,
    /// Updates in a row that agree with the server.
    agreeing: u8,
    /// Take-backs for a violation. After the second one the entity is not given back.
    violations: u8,
}

#[derive(Clone, Copy, Debug)]
struct Departed {
    record: PlayerRecord,
    until: Tick,
}

/// Decides ownership. It allocates when created, not in a tick.
#[derive(Debug)]
pub struct OwnershipTable {
    config: OwnershipConfig,
    /// By entity slot.
    revoked: Vec<Option<Revoked>>,
    /// Seat requests of this tick, at most one per client.
    claims: Vec<SeatClaim>,
    departed: Vec<Departed>,
}

/// The client whose updates of `entity` count, if any. During a transfer it is already the new
/// owner.
pub fn simulator(world: &World, entity: EntityId) -> Option<ClientId> {
    match (world.ownership(entity)?, world.owner(entity)?) {
        (Ownership::Transferring { to, .. }, _) => Some(to),
        (Ownership::Held, Owner::Client(client)) => Some(client),
        _ => None,
    }
}

/// The entity in `slot`, when `client` simulates it.
pub(crate) fn simulator_at(world: &World, slot: usize, client: ClientId) -> Option<EntityId> {
    let owned = match world.ownership_column()[slot] {
        Ownership::Transferring { to, .. } => to == client,
        Ownership::Held => world.owner_column()[slot] == Owner::Client(client),
        Ownership::Frozen { .. } | Ownership::Free => false,
    };
    if owned { live_at(world, slot) } else { None }
}

/// Gives a player a ped where its record says it was last seen.
pub fn spawn_ped(
    world: &mut World,
    record: &mut PlayerRecord,
    model: u64,
) -> sixm_world::Result<EntityId> {
    let position = record.last_position;
    let ped = world.spawn(EntityKind::Ped, model, position, 0.0, record.bucket)?;
    world.set_player(ped, Some(record.client))?;
    world.set_ownership(ped, Owner::Client(record.client), Ownership::Held)?;
    record.ped = Some(ped);
    Ok(ped)
}

impl OwnershipTable {
    /// An empty table.
    pub fn new(config: OwnershipConfig) -> Self {
        Self {
            config,
            revoked: vec![None; sixm_world::MAX_ENTITIES],
            claims: Vec::with_capacity(usize::from(u8::MAX)),
            departed: Vec::with_capacity(MAX_DEPARTED),
        }
    }

    /// Whether `client` may write this update of `entity`. The first one after a grant completes
    /// the transfer.
    ///
    /// An update of a former owner is refused, but one that agrees with what the server shows
    /// brings the entity closer to being given back.
    pub fn accept_update(
        &mut self,
        world: &mut World,
        entity: EntityId,
        client: ClientId,
        update: &StateClaim,
    ) -> bool {
        if simulator(world, entity) == Some(client) {
            set_ownership(world, entity, Owner::Client(client), Ownership::Held);
            return true;
        }
        let radius = self.config.return_radius_m;
        if let Some(revoked) = self.revoked_mut(entity)
            && revoked.client == client
            && let Some(shown) = world.position(entity)
        {
            let agrees = update
                .position
                .is_some_and(|claimed| within(claimed, shown, radius));
            revoked.agreeing = if agrees {
                revoked.agreeing.saturating_add(1)
            } else {
                0
            };
        }
        false
    }

    /// Takes `entity` from the client that simulates it, stops it where the server last saw it,
    /// and tells the client. Does nothing when no client simulates it, so one violation is
    /// answered once.
    pub fn freeze(
        &mut self,
        world: &mut World,
        entity: EntityId,
        reason: TakebackReason,
        now: Tick,
        out: &mut Vec<Notice>,
    ) {
        let Some(client) = simulator(world, entity) else {
            return;
        };
        let wronged = matches!(
            reason,
            TakebackReason::Speed | TakebackReason::Teleport | TakebackReason::StateChange
        );
        self.stop(world, entity, now, wronged);

        let before = self
            .revoked_mut(entity)
            .filter(|revoked| revoked.client == client)
            .map_or(0, |revoked| revoked.violations);
        let slot = entity.index() as usize;
        if slot >= self.revoked.len() {
            self.revoked.resize(slot + 1, None);
        }
        self.revoked[slot] = Some(Revoked {
            entity,
            client,
            agreeing: 0,
            violations: before.saturating_add(u8::from(wronged)),
        });
        out.push(Notice {
            client,
            message: ControlMessage::OwnershipRevoked {
                entity: entity.bits(),
                reason,
            },
        });
    }

    /// Whether `client` is the owner `entity` was last taken from. Its updates are then expected:
    /// they are how it gets the entity back.
    pub(crate) fn was_taken_from(&self, entity: EntityId, client: ClientId) -> bool {
        let revoked = self.revoked.get(entity.index() as usize).copied().flatten();
        revoked.is_some_and(|revoked| revoked.entity == entity && revoked.client == client)
    }

    /// The ownership pass of one tick: silent owners, ended freezes, occupants, then the seat
    /// requests received since the last one.
    pub fn tick(&mut self, world: &mut World, now: Tick, out: &mut Vec<Notice>) {
        for slot in 0..world.slot_count() {
            let Some(entity) = live_at(world, slot) else {
                continue;
            };
            let heard = match world.ownership_column()[slot] {
                Ownership::Held => world.last_update_tick_column()[slot],
                Ownership::Transferring { tick, .. } => tick,
                Ownership::Frozen { until, .. } => {
                    if until <= now {
                        set_ownership(world, entity, Owner::Server, Ownership::Held);
                    }
                    continue;
                }
                Ownership::Free => continue,
            };
            if simulator(world, entity).is_none() {
                self.give_back(world, entity, now, out);
            } else if heard.wrapping_add(self.config.lease_ticks) <= now {
                self.freeze(world, entity, TakebackReason::Silent, now, out);
            }
        }
        self.carry_occupants(world);
        self.resolve_claims(world, now, out);
        self.departed.retain(|departed| now < departed.until);
    }

    /// Removes a player: its ped leaves the world, and the vehicles it drove stop, empty, for the
    /// next player. The returned ped is the one to announce as gone. The record is kept for
    /// [`rejoin`](Self::rejoin).
    pub fn disconnect(
        &mut self,
        world: &mut World,
        mut record: PlayerRecord,
        now: Tick,
    ) -> Option<EntityId> {
        self.claims.retain(|claim| claim.client != record.client);
        record.remember_position(world);
        let ped = record.ped.take().filter(|&ped| world.despawn(ped));
        // Nobody may get back what another session lost.
        self.let_go(world, record.client, None, now);
        if self.departed.len() == MAX_DEPARTED {
            self.departed.remove(0);
        }
        self.departed.push(Departed {
            record,
            until: now.wrapping_add(self.config.rejoin_ticks),
        });
        ped
    }

    /// Moves the ped of a player to another routing bucket. It leaves its seat, and everything else
    /// the player simulates stays behind, empty and still, for the players there.
    pub(crate) fn change_bucket(
        &mut self,
        world: &mut World,
        record: &mut PlayerRecord,
        bucket: u16,
        now: Tick,
    ) {
        record.bucket = bucket;
        let ped = record.ped.filter(|&ped| world.is_live(ped));
        self.let_go(world, record.client, ped, now);
        if let Some(ped) = ped {
            seat::detach(world, ped);
            let moved = world.set_bucket(ped, bucket);
            debug_assert!(moved.is_ok(), "{moved:?}");
        }
    }

    /// Takes everything from `client` but `kept`: it stops, empty, and is not given back.
    fn let_go(&mut self, world: &mut World, client: ClientId, kept: Option<EntityId>, now: Tick) {
        for slot in 0..world.slot_count() {
            let Some(entity) = live_at(world, slot).filter(|&entity| Some(entity) != kept) else {
                continue;
            };
            if simulator(world, entity) == Some(client) {
                self.stop(world, entity, now, false);
                seat::empty(world, entity);
            }
        }
        for revoked in &mut self.revoked {
            if revoked.is_some_and(|it| it.client == client && Some(it.entity) != kept) {
                *revoked = None;
            }
        }
    }

    /// The record of the player who left as session `previous`, bound to its new session. `None`
    /// when it came back too late. That both sessions are the same player is for admission to say.
    pub fn rejoin(
        &mut self,
        previous: SessionId,
        client: ClientId,
        session: SessionId,
        now: Tick,
    ) -> Option<PlayerRecord> {
        let index = self
            .departed
            .iter()
            .position(|departed| departed.record.session == previous && now < departed.until)?;
        let record = self.departed.remove(index).record;
        Some(PlayerRecord {
            client,
            session,
            ..record
        })
    }

    /// Gives an entity back to an owner that agreed with the server long enough.
    fn give_back(&mut self, world: &mut World, entity: EntityId, now: Tick, out: &mut Vec<Notice>) {
        let needed = self.config.agreeing_updates;
        let Some(revoked) = self.revoked_mut(entity) else {
            return;
        };
        if revoked.agreeing < needed || revoked.violations > 1 {
            return;
        }
        revoked.agreeing = 0;
        let client = revoked.client;
        if world.kind(entity) == Some(EntityKind::Vehicle) {
            // It may have left the wheel meanwhile.
            let drives = seat::driver(world, entity)
                .is_some_and(|driver| world.player(driver) == Some(client));
            if !drives {
                return;
            }
            out.push(seat::driver_granted(client, entity));
        }
        let state = Ownership::Transferring {
            to: client,
            tick: now,
        };
        set_ownership(world, entity, Owner::Server, state);
    }

    /// The server holds the entity, where it is and without speed.
    fn stop(&self, world: &mut World, entity: EntityId, now: Tick, wronged: bool) {
        let still = StateClaim {
            velocity: Some([0.0; 3]),
            speed: Some(0.0),
            ..StateClaim::default()
        };
        write(world, entity, &still);
        let state = Ownership::Frozen {
            until: now.wrapping_add(self.config.freeze_ticks),
            wronged,
        };
        set_ownership(world, entity, Owner::Server, state);
    }

    fn revoked_mut(&mut self, entity: EntityId) -> Option<&mut Revoked> {
        self.revoked
            .get_mut(entity.index() as usize)?
            .as_mut()
            .filter(|revoked| revoked.entity == entity)
    }
}

fn live_at(world: &World, slot: usize) -> Option<EntityId> {
    let generation = world.generation_column()[slot];
    EntityId::new(slot as u32, generation).filter(|&entity| world.is_live(entity))
}

/// Changes the state of a live entity without renewing the lease of its owner.
fn write(world: &mut World, entity: EntityId, change: &StateClaim) {
    if let Some(tick) = world.last_update_tick(entity) {
        let written = world.apply(entity, change, tick);
        debug_assert!(written.is_ok(), "{written:?}");
    }
}

fn set_ownership(world: &mut World, entity: EntityId, owner: Owner, state: Ownership) {
    let set = world.set_ownership(entity, owner, state);
    debug_assert!(set.is_ok(), "{set:?}");
}

fn within(a: [f32; 3], b: [f32; 3], radius: f32) -> bool {
    let square: f32 = (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum();
    square <= radius * radius
}
