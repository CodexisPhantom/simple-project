//! Which entities a client is told about: the nearest of each kind, and always the ones it is
//! itself involved with (networking.md §8).

use sixm_common::{ClientId, EntityId, Tick};
use sixm_proto::{ControlMessage, EntityHandle, HandleTable};
use sixm_world::{EntityKind, Neighbor, PlayerRecord, World};

use crate::baseline::BaselineRing;
use crate::config::{InterestConfig, SnapshotConfig};
use crate::create::kind_to_wire;
use crate::ownership::Notice;
use crate::state::Occupants;

/// What changed in a set. Every entity that entered needs an `EntitySpawned` before its first
/// record, and every one that left an `EntityExit`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterestDiff {
    /// New in the set.
    pub entered: Vec<EntityId>,
    /// No longer in it, or no longer in the world.
    pub left: Vec<EntityId>,
}

/// Entities one client cannot show, before the list of them grows.
const EXCLUDED: usize = 16;

/// Whether `list` holds `entity`. Unlike `contains`, which looks at one id at a time, this
/// compares a chunk of them without a branch, which the compiler turns into vector instructions.
/// Every entity of a selection is looked for in the other one.
fn holds(list: &[EntityId], entity: EntityId) -> bool {
    list.chunks(16).any(|some| {
        some.iter()
            .fold(false, |found, &other| found | (other == entity))
    })
}

fn is_excluded(excluded: &[(EntityId, Tick)], entity: EntityId) -> bool {
    excluded.iter().any(|(other, _)| *other == entity)
}

/// The entities one client is told about. It allocates when created, and later only for a client
/// that owns more than its share of entities.
#[derive(Debug)]
pub struct InterestSet {
    config: InterestConfig,
    n_ped: usize,
    n_vehicle: usize,
    members: Vec<EntityId>,
    /// The members with their names, so that no snapshot has to look them up.
    named: Vec<(EntityId, Option<EntityHandle>)>,
    /// By place in `members`: whether it is one of those sent less often.
    is_far: Vec<bool>,
    /// The members that are not, for the next selection.
    full: Vec<EntityId>,
    /// The set being built, then the one before.
    other: Vec<EntityId>,
    diff: InterestDiff,
    neighbors: Vec<Neighbor>,
    ranked: Vec<Neighbor>,
    /// The nearest of each kind.
    nearest: Vec<Neighbor>,
    /// What the client cannot show, and until when it is left out.
    excluded: Vec<(EntityId, Tick)>,
}

impl InterestSet {
    /// An empty set. The numbers of entities come from `snapshot`, so that a set always fits the
    /// snapshots built from it.
    pub fn new(snapshot: &SnapshotConfig, config: InterestConfig) -> Self {
        let room = snapshot.records();
        Self {
            config,
            n_ped: snapshot.n_ped,
            n_vehicle: snapshot.n_vehicle,
            members: Vec::with_capacity(room),
            named: Vec::with_capacity(room),
            is_far: Vec::with_capacity(room),
            full: Vec::with_capacity(room),
            other: Vec::with_capacity(room),
            diff: InterestDiff {
                entered: Vec::with_capacity(room),
                left: Vec::with_capacity(room),
            },
            // The grid query needs room for twice what it is asked for.
            neighbors: Vec::with_capacity(2 * room),
            excluded: Vec::with_capacity(EXCLUDED),
            ranked: Vec::with_capacity(2 * room),
            nearest: Vec::with_capacity(room),
        }
    }

    /// Whether the set of `client` is to be selected again at `now`: 5 times per second, with the
    /// clients spread over the ticks in between.
    pub fn is_due(&self, client: ClientId, now: Tick) -> bool {
        let turn = now.0.wrapping_add(u32::from(client.0));
        turn.is_multiple_of(self.config.every_ticks.max(1))
    }

    /// The entities of the set, most important first: those the player is involved with, then the
    /// others by distance, whatever they are. A snapshot that gets too long leaves out the last.
    pub fn members(&self) -> &[EntityId] {
        &self.members
    }

    /// The [`members`](Self::members) with the handles the client knows them by, as of the last
    /// [`announce`](Self::announce). `None` for one it was not told about.
    pub fn named(&self) -> &[(EntityId, Option<EntityHandle>)] {
        &self.named
    }

    /// By place in [`members`](Self::members), whether the entity is far enough away to be left out
    /// of some snapshots, as of the last [`select`](Self::select). What the client is involved with
    /// never is.
    pub fn is_far(&self) -> &[bool] {
        &self.is_far
    }

    /// Leaves `entity` out from the next selection on, for as long as the configuration says: the
    /// client could not make it appear. What the client itself simulates stays.
    ///
    /// There are few at a time, because a client may only report one per second.
    pub fn exclude(&mut self, entity: EntityId, now: Tick) {
        let until = now.wrapping_add(self.config.exclude_ticks);
        self.excluded.retain(|(other, _)| *other != entity);
        self.excluded.push((entity, until));
    }

    /// Selects the set again and returns what changed.
    pub fn select(
        &mut self,
        world: &World,
        occupants: &Occupants,
        viewer: &PlayerRecord,
    ) -> &InterestDiff {
        let now = world.now();
        self.excluded.retain(|(_, until)| now < *until);
        self.other.clear();
        self.add_involved(world, occupants, viewer);
        let involved = self.other.len();
        self.nearest.clear();
        for (kind, limit) in [
            (EntityKind::Ped, self.n_ped),
            (EntityKind::Vehicle, self.n_vehicle),
        ] {
            let of_kind = |entity: &&EntityId| world.kind(**entity) == Some(kind);
            let taken = self.other[..involved].iter().filter(of_kind).count();
            self.add_nearest(world, viewer, kind, limit.saturating_sub(taken));
        }
        self.nearest.sort_unstable();
        self.other
            .extend(self.nearest.iter().map(|found| found.entity));
        std::mem::swap(&mut self.members, &mut self.other);
        self.rate(world, viewer, involved);

        self.diff.entered.clear();
        self.diff.left.clear();
        let (now, before) = (&self.members, &self.other);
        for &entity in now {
            if !holds(before, entity) {
                self.diff.entered.push(entity);
            }
        }
        for &entity in before {
            if !holds(now, entity) {
                self.diff.left.push(entity);
            }
        }
        &self.diff
    }

    /// Tells `client` what the last [`select`](Self::select) changed, and gives and frees the
    /// handles that go with it. To be called before the next snapshot: a record of an entity the
    /// client was not told about is one it drops.
    ///
    /// The messages do not carry the handles. The client keeps a [`HandleTable`] of its own and
    /// makes the same changes in the order of the messages, so both ends agree.
    ///
    /// An entity for which the client has no handle left is not announced, and is tried again
    /// after the next selection.
    pub fn announce(
        &mut self,
        world: &World,
        client: ClientId,
        handles: &mut HandleTable,
        ring: &mut BaselineRing,
        out: &mut Vec<Notice>,
    ) {
        for &entity in &self.diff.left {
            if let Some(handle) = handles.free(entity) {
                ring.remove(handle);
                let entity = entity.bits();
                let message = ControlMessage::EntityExit { entity };
                out.push(Notice { client, message });
            }
        }
        self.named.clear();
        for &entity in &self.members {
            let mut handle = handles.lookup(entity);
            if handle.is_none()
                && let Some((kind, model)) = world.kind(entity).zip(world.model(entity))
                && let Ok(new) = handles.handle_for(entity)
            {
                handle = Some(new);
                let message = ControlMessage::EntitySpawned {
                    entity: entity.bits(),
                    kind: kind_to_wire(kind),
                    model,
                };
                out.push(Notice { client, message });
            }
            self.named.push((entity, handle));
        }
    }

    /// Says who of the new set is far; the first `involved` never are. `full` still is that of the
    /// set before: one that had the full rate keeps it up to the hysteresis factor farther out, as
    /// a member keeps its place, because each way back costs a record in full.
    fn rate(&mut self, world: &World, viewer: &PlayerRecord, involved: usize) {
        let focus = viewer.focus_point(world);
        let closer = self.config.hysteresis.max(1.0).powi(2);
        let full = self.config.full_rate_m.powi(2);
        let far = self.config.far_m.powi(2);
        // The others again, in the order of the set, by the distance that decides their rate.
        self.ranked.clear();
        for &entity in &self.members[involved..] {
            let position = world.position(entity).unwrap_or(focus);
            let square: f32 = (0..3)
                .map(|axis| (position[axis] - focus[axis]).powi(2))
                .sum();
            let bonus = if holds(&self.full, entity) {
                closer
            } else {
                1.0
            };
            self.ranked.push(Neighbor {
                entity,
                distance_sq: square / bonus,
            });
        }
        // The first that is not among the `full_rate_count` nearest, if there are that many.
        self.neighbors.clear();
        self.neighbors.extend_from_slice(&self.ranked);
        let count = self.config.full_rate_count;
        let cut =
            (count < self.neighbors.len()).then(|| *self.neighbors.select_nth_unstable(count).1);

        self.is_far.clear();
        self.is_far.resize(involved, false);
        self.is_far.extend(self.ranked.iter().map(|near| {
            let is_outside = near.distance_sq > far || cut.is_some_and(|cut| *near >= cut);
            near.distance_sq > full && is_outside
        }));
        self.full.clear();
        let rated = self.members.iter().zip(&self.is_far);
        let at_full_rate = rated.filter(|&(_, &is_far)| !is_far);
        self.full.extend(at_full_rate.map(|(&entity, _)| entity));
    }

    /// The client's ped, everything it simulates, and the vehicle it sits in with all aboard:
    /// a passenger needs the car before it needs a stranger 40 m away.
    fn add_involved(&mut self, world: &World, occupants: &Occupants, viewer: &PlayerRecord) {
        let ped = viewer.ped.filter(|&ped| world.is_live(ped));
        let vehicle = ped
            .and_then(|ped| world.attached_to(ped))
            .filter(|&vehicle| world.is_live(vehicle));
        let aboard = vehicle
            .into_iter()
            .flat_map(|vehicle| occupants.aboard(vehicle));
        let simulated = occupants.simulated_by(viewer.client);
        let with = |is_mine| move |entity| (entity, is_mine);
        let ped = ped.into_iter().map(with(true));
        let around = vehicle.into_iter().chain(aboard).map(with(false));
        for (entity, is_mine) in ped.chain(around).chain(simulated.map(with(true))) {
            let is_shown = is_mine || !is_excluded(&self.excluded, entity);
            if is_shown && world.is_live(entity) && !self.other.contains(&entity) {
                self.other.push(entity);
            }
        }
    }

    /// Fills the set with the `room` best entities of `kind`.
    ///
    /// A member competes as if it were closer by the hysteresis factor. If the last place goes to
    /// distance `r`, newcomers get in up to `r` and members stay up to 1.2 `r`. Without a crowd
    /// `r` is the size of a grid cell, the distance the grid sees in every direction.
    fn add_nearest(&mut self, world: &World, viewer: &PlayerRecord, kind: EntityKind, room: usize) {
        if room == 0 {
            return;
        }
        let focus = viewer.focus_point(world);
        let reach = world.grid().cell_size_m().powi(2);
        let closer = self.config.hysteresis.max(1.0).powi(2);
        self.ranked.clear();
        for &entity in &self.members {
            if world.kind(entity) != Some(kind) || world.bucket(entity) != Some(viewer.bucket) {
                continue;
            }
            // Asked directly: at 1.2 r it may be out of the cells the grid searches.
            let Some(position) = world.position(entity) else {
                continue;
            };
            let square: f32 = (0..3)
                .map(|axis| (position[axis] - focus[axis]).powi(2))
                .sum();
            self.ranked.push(Neighbor {
                entity,
                distance_sq: square / closer,
            });
        }
        self.find_newcomers(world, viewer, kind, focus);
        self.ranked.extend(&self.neighbors);
        let (selected, excluded) = (&self.other, &self.excluded);
        self.ranked.retain(|candidate| {
            candidate.distance_sq <= reach
                && !selected.contains(&candidate.entity)
                && !is_excluded(excluded, candidate.entity)
        });
        self.ranked.sort_unstable();
        self.nearest.extend(self.ranked.iter().take(room));
    }

    /// Leaves the nearest entities that are not in the set yet in `neighbors`.
    fn find_newcomers(
        &mut self,
        world: &World,
        viewer: &PlayerRecord,
        kind: EntityKind,
        focus: [f32; 3],
    ) {
        let limit = match kind {
            EntityKind::Ped => self.n_ped,
            EntityKind::Vehicle => self.n_vehicle,
        };
        let excluded = &self.excluded;
        let is_candidate =
            |entity| world.bucket(entity) == Some(viewer.bucket) && !is_excluded(excluded, entity);
        let grid = world.grid();
        grid.nearest_where(focus, kind, limit, is_candidate, &mut self.neighbors);
        let members = &self.members;
        self.neighbors.retain(|near| !holds(members, near.entity));
    }
}
