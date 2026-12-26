//! The players of a server: their place in the world, what they send and what they are sent.
//!
//! Each step of networking.md §5 to §8 has its own module. This one runs them in order for every
//! player, and knows neither sockets nor threads: bytes and messages come in through
//! [`Players::receive_datagram`] and [`Players::receive_control`], and go out through
//! [`Players::notices`] and [`Players::send`].

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::echo::{EchoEncoder, EchoHeader};
use sixm_proto::record::{Baseline, Record};
use sixm_proto::update::StateUpdateDecoder;
use sixm_proto::{ControlMessage, EntityHandle, HandleTable, LeaveReason, MAX_DATAGRAM_PAYLOAD};
use sixm_telemetry::metrics::Counter;
use sixm_world::{EntityKind, PlayerRecord, World};

use crate::baseline::BaselineRing;
use crate::budget::BandwidthBudget;
use crate::config::{Limits, MIN_DATAGRAM_PAYLOAD, PlayersConfig};
use crate::create::{Creation, Creator, kind_from_wire};
use crate::intake::{Intake, Screened};
use crate::interest::InterestSet;
use crate::ownership::{Notice, OwnershipTable, simulator, spawn_ped};
use crate::snapshot::{SnapshotBuilder, View};
use crate::state::{EntityState, Occupants, States, claim};
use crate::validate::{RejectReason, Update, Validator, Verdict};

/// Notices one tick has room for without allocating.
const NOTICES: usize = 1_024;
/// How many players there can be: one for each client id.
const MOST_PLAYERS: usize = 1 << u16::BITS;

/// One player and everything the server keeps for it.
#[derive(Debug)]
struct Player {
    record: PlayerRecord,
    name: String,
    intake: Intake,
    interest: InterestSet,
    /// It is new, or somebody changed bucket: it does not wait for its turn.
    is_urgent: bool,
    handles: HandleTable,
    ring: BaselineRing,
    builder: SnapshotBuilder,
    budget: BandwidthBudget,
    /// The newest input tick that did not come too late, for the echo.
    input: Tick,
}

/// What one [`send`](Players::send) came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outflow {
    /// Bytes in the last second of the client that got most.
    pub most_bytes_per_s: u32,
    /// Records that the budget of their client had no room for.
    pub records_dropped: usize,
    /// Snapshots it had no room for at all.
    pub snapshots_skipped: usize,
}

/// Every player of the server. It allocates when created, when a player joins, and when one is told
/// of more entities than it ever was at once.
#[derive(Debug)]
pub struct Players {
    config: PlayersConfig,
    table: OwnershipTable,
    validator: Validator,
    creator: Creator,
    occupants: Occupants,
    states: States,
    players: Vec<Player>,
    /// Where each player is in `players`, by client id.
    places: Vec<Option<usize>>,
    notices: Vec<Notice>,
    /// The updates of the datagram being read, and the entities of the one being written.
    updates: Vec<Update>,
    entities: Vec<(EntityId, Option<EntityHandle>)>,
}

impl Players {
    /// Nobody yet. `rejects` counts refused updates and messages.
    pub fn new(config: PlayersConfig, creator: Creator, rejects: Counter) -> Self {
        Self {
            table: OwnershipTable::new(config.ownership),
            validator: Validator::new(config.limits, rejects),
            creator,
            occupants: Occupants::default(),
            states: States::default(),
            players: Vec::new(),
            places: Vec::new(),
            notices: Vec::with_capacity(NOTICES),
            updates: Vec::with_capacity(usize::from(u8::MAX)),
            entities: Vec::with_capacity(config.snapshot.records()),
            config,
        }
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.players.len()
    }

    /// Whether there is nobody.
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// The newest input tick of a player that did not come too late, 0 before its first state
    /// update.
    pub fn input_tick(&self, client: ClientId) -> Tick {
        self.index(client)
            .map_or(Tick(0), |index| self.players[index].input)
    }

    /// Gives an admitted player a ped, and tells everyone about each other. One who left as
    /// session `previous` a moment ago goes on where it was. `None` when the world is full.
    pub fn join(
        &mut self,
        world: &mut World,
        session: SessionId,
        previous: Option<SessionId>,
        name: &str,
        now: Tick,
    ) -> Option<ClientId> {
        // The lowest free id, so that ids stay small and dense.
        let free = self.places.iter().position(Option::is_none);
        let id = free.unwrap_or(self.places.len());
        if id >= MOST_PLAYERS {
            return None;
        }
        let client = ClientId(id as u16);
        let table = &mut self.table;
        let mut record = previous
            .and_then(|previous| table.rejoin(previous, client, session, now))
            .unwrap_or_else(|| PlayerRecord::new(client, session, self.config.spawn_position));
        spawn_ped(world, &mut record, self.config.ped_model).ok()?;

        let joined = |session: SessionId, name: &str| ControlMessage::PlayerJoined {
            session: session.0,
            name: name.to_owned(),
        };
        for other in &self.players {
            self.notices.push(Notice {
                client,
                message: joined(other.record.session, &other.name),
            });
            self.notices.push(Notice {
                client: other.record.client,
                message: joined(session, name),
            });
        }
        if id == self.places.len() {
            self.places.push(None);
        }
        self.places[id] = Some(self.players.len());
        let snapshot = &self.config.snapshot;
        self.players.push(Player {
            record,
            name: name.to_owned(),
            intake: Intake::new(&self.config.limits, now),
            interest: InterestSet::new(snapshot, self.config.interest),
            is_urgent: true,
            handles: HandleTable::new(),
            ring: BaselineRing::new(snapshot),
            builder: SnapshotBuilder::new(snapshot),
            budget: BandwidthBudget::new(self.config.budget_bytes_per_s, now),
            input: Tick(0),
        });
        Some(client)
    }

    /// What `client` is in the world, while it has a ped.
    pub fn ped(&self, client: ClientId) -> Option<EntityId> {
        self.players[self.index(client)?].record.ped
    }

    /// The routing bucket a player is in.
    pub fn bucket(&self, client: ClientId) -> Option<u16> {
        self.index(client)
            .map(|index| self.players[index].record.bucket)
    }

    /// Moves a player to another routing bucket, without what it drove. The next
    /// [`tick`](Self::tick) tells everyone in both buckets who is there and who is not, so this is
    /// nothing for every tick. `false` when it is in that bucket already, or gone.
    pub fn set_bucket(
        &mut self,
        world: &mut World,
        client: ClientId,
        bucket: u16,
        now: Tick,
    ) -> bool {
        let Some(index) = self.index(client) else {
            return false;
        };
        let record = &mut self.players[index].record;
        let before = record.bucket;
        if before == bucket {
            return false;
        }
        self.table.change_bucket(world, record, bucket, now);
        for player in &mut self.players {
            player.is_urgent |= [before, bucket].contains(&player.record.bucket);
        }
        true
    }

    /// Takes a player out of the world, and tells the others.
    pub fn leave(&mut self, world: &mut World, client: ClientId, reason: LeaveReason, now: Tick) {
        self.leave_all(world, &[(client, reason)], now);
    }

    /// [`leave`](Self::leave) for all who go in one tick, which cleans up after them once.
    pub fn leave_all(&mut self, world: &mut World, leaving: &[(ClientId, LeaveReason)], now: Tick) {
        let mut gone = Vec::with_capacity(leaving.len());
        for &(client, reason) in leaving {
            let Some(index) = self.index(client) else {
                continue;
            };
            let player = self.players.remove(index);
            self.places[usize::from(client.0)] = None;
            // Those behind it moved up.
            for (at, other) in self.players.iter().enumerate().skip(index) {
                self.places[usize::from(other.record.client.0)] = Some(at);
            }
            gone.push((player.record.session.0, reason));
            self.table.disconnect(world, player.record, now);
            // Its id goes to the next player, who must not pay for this one.
            self.validator.forget(client);
            self.creator.forget(client);
        }
        // What waits for one of them is for nobody, and must not reach who takes the id.
        let places = &self.places;
        self.notices.retain(|notice| {
            let at = places.get(usize::from(notice.client.0));
            at.is_some_and(Option::is_some)
        });
        for (session, reason) in gone {
            for other in &self.players {
                self.notices.push(Notice {
                    client: other.record.client,
                    message: ControlMessage::PlayerLeft { session, reason },
                });
            }
        }
    }

    /// Handles a datagram of `client`. `false` when it broke the rules so often that its session
    /// must end, with [`LeaveReason::Validation`].
    #[must_use]
    pub fn receive_datagram(
        &mut self,
        world: &mut World,
        client: ClientId,
        bytes: &[u8],
        now: Tick,
    ) -> bool {
        let Some(index) = self.index(client) else {
            return true;
        };
        let player = &mut self.players[index];
        self.updates.clear();
        let limits = &self.config.limits;
        match read_update(player, world, bytes, limits, now, &mut self.updates) {
            Screened::Pass => {}
            Screened::Drop => return true,
            Screened::Refuse(reason) => return self.refuse(client, now, reason),
        }
        let (table, notices) = (&mut self.table, &mut self.notices);
        for update in &self.updates {
            let verdict = self.validator.receive(world, table, update, now, notices);
            if verdict == Verdict::Disconnect {
                return false;
            }
        }
        true
    }

    /// What `client` was refused last, for the log.
    pub fn refusals(&self, client: ClientId) -> String {
        self.validator.refusals(client)
    }

    /// Handles a message of the control stream of `client`. The result is that of
    /// [`receive_datagram`](Self::receive_datagram).
    #[must_use]
    pub fn receive_control(
        &mut self,
        world: &mut World,
        client: ClientId,
        message: &ControlMessage,
        now: Tick,
    ) -> bool {
        let Some(index) = self.index(client) else {
            return true;
        };
        let player = &mut self.players[index];
        match player.intake.control(message, now) {
            Screened::Pass => {}
            Screened::Drop => return true,
            Screened::Refuse(reason) => return self.refuse(client, now, reason),
        }
        match *message {
            ControlMessage::SeatRequest { vehicle, seat } => {
                let vehicle = EntityId::from_bits(vehicle);
                self.table
                    .request_seat(client, vehicle, seat, &mut self.notices);
            }
            ControlMessage::SeatRelease { vehicle, seat } => {
                let vehicle = EntityId::from_bits(vehicle);
                self.table.release_seat(world, client, vehicle, seat);
            }
            ControlMessage::EntityCreateRequest {
                kind,
                model,
                position,
                heading,
            } => {
                let creation = Creation {
                    kind: kind_from_wire(kind),
                    model,
                    position,
                    heading,
                    bucket: player.record.bucket,
                };
                let (record, notices) = (&player.record, &mut self.notices);
                self.creator.request(world, record, &creation, now, notices);
            }
            ControlMessage::SpawnFailed { entity } => {
                let entity = EntityId::from_bits(entity);
                // Only what it was told about: the rest it cannot have tried.
                if player.handles.lookup(entity).is_some() {
                    player.interest.exclude(entity, now);
                }
            }
            // The resource messages come with the transfer (M6-027).
            _ => {}
        }
        true
    }

    /// To be called in a tick in which `client` sent more datagrams than it may. The result is
    /// that of [`receive_datagram`](Self::receive_datagram).
    #[must_use]
    pub fn flooded(&mut self, client: ClientId, now: Tick) -> bool {
        let Some(index) = self.index(client) else {
            return true;
        };
        match self.players[index].intake.flooded(now) {
            Screened::Refuse(reason) => self.refuse(client, now, reason),
            Screened::Pass | Screened::Drop => true,
        }
    }

    /// Runs the ownership pass, then selects again what each player whose turn it is sees. To be
    /// called once per tick, after what was received in it.
    pub fn tick(&mut self, world: &mut World, now: Tick) {
        self.pass_ownership(world, now);
        self.select_interest(world, now);
    }

    /// The first half of [`tick`](Self::tick), for a caller that measures them.
    pub fn pass_ownership(&mut self, world: &mut World, now: Tick) {
        self.table.tick(world, now, &mut self.notices);
    }

    /// The second half of [`tick`](Self::tick).
    pub fn select_interest(&mut self, world: &World, now: Tick) {
        self.occupants.refresh(world);
        for player in &mut self.players {
            let client = player.record.client;
            if !player.is_urgent && !player.interest.is_due(client, now) {
                continue;
            }
            player.is_urgent = false;
            player
                .interest
                .select(world, &self.occupants, &player.record);
            let (handles, ring) = (&mut player.handles, &mut player.ring);
            player
                .interest
                .announce(world, client, handles, ring, &mut self.notices);
        }
    }

    /// Takes the messages for the control streams, oldest first. They go out before what
    /// [`send`](Self::send) gives, which may name an entity they announce.
    pub fn notices(&mut self) -> impl Iterator<Item = Notice> + '_ {
        // Many joining or leaving at once make a long list. Its memory is given back.
        let waiting = self.notices.len();
        if waiting < self.notices.capacity() / 4 {
            self.notices.shrink_to(waiting.max(NOTICES));
        }
        self.notices.drain(..)
    }

    /// Passes the datagrams of this tick to `send`: to every player an echo of what it simulates,
    /// and a snapshot of the rest at the snapshot rate (networking.md §4), as long as its budget
    /// allows. To be called once per tick.
    pub fn send(
        &mut self,
        world: &World,
        now: Tick,
        mut send: impl FnMut(ClientId, &[u8]),
    ) -> Outflow {
        let mut outflow = Outflow::default();
        self.states.refresh(world);
        for player in &mut self.players {
            let client = player.record.client;
            player.budget.advance(now);
            let mut echo = 0;
            write_echo(world, &self.occupants, player, now, |datagram| {
                echo = datagram.len();
                send(client, datagram);
            });
            player.budget.sent(echo);
            let spent = player.budget.last_second();
            outflow.most_bytes_per_s = outflow.most_bytes_per_s.max(spent);
            if !is_snapshot_tick(client, now, self.config.snapshot_hz) {
                continue;
            }
            let room = player.budget.left();
            if room < MIN_DATAGRAM_PAYLOAD {
                outflow.snapshots_skipped += 1;
                continue;
            }
            let (every, seq) = (
                self.config.interest.far_every.max(1),
                player.builder.next_seq(),
            );
            let baseline = player.ring.newest_acked_like(seq, every);
            let (states, ring) = (&self.states, &player.ring);
            let held = baseline.and_then(|seq| ring.baseline(seq));
            // Those that are far have their turn by slot, so that each snapshot gets its share.
            let is_due = |&(&(entity, handle), &is_far): &(&(EntityId, Option<_>), &bool)| {
                let row = states.get(entity);
                // What the player simulates itself comes back in the echo.
                if row.is_some_and(|row| row.simulator == Some(client)) {
                    return false;
                }
                let turn = u32::from(seq.0).wrapping_add(entity.index());
                turn.is_multiple_of(u32::from(every))
                    || !is_far
                        && handle.zip(row).is_none_or(|(handle, row)| {
                            ring.is_ready(handle, &row.state, seq, held, every)
                        })
            };
            self.entities.clear();
            let interest = &player.interest;
            let due = interest
                .named()
                .iter()
                .zip(interest.is_far())
                .filter(is_due);
            self.entities.extend(due.map(|(&named, _)| named));
            let view = View {
                states,
                occupants: &self.occupants,
                entities: &self.entities,
                handles: &player.handles,
            };
            let header = player.builder.begin(now, baseline);
            let written = player
                .builder
                .write_datagrams(&header, &view, room, held, |datagram| {
                    send(client, datagram)
                });
            debug_assert!(written.is_ok(), "{written:?}");
            let stats = written.unwrap_or_default();
            player.budget.sent(stats.bytes);
            outflow.records_dropped += stats.over_budget;
            let spent = player.budget.last_second();
            outflow.most_bytes_per_s = outflow.most_bytes_per_s.max(spent);
            player.ring.keep(header.seq, &player.builder);
        }
        outflow
    }

    fn index(&self, client: ClientId) -> Option<usize> {
        self.places.get(usize::from(client.0)).copied().flatten()
    }

    fn refuse(&mut self, client: ClientId, now: Tick, reason: RejectReason) -> bool {
        self.validator.refuse(client, now, reason) != Verdict::Disconnect
    }
}

/// Reads a state update into `updates`. Nothing of a datagram that cannot be read to its end is
/// kept, not even its acks.
fn read_update(
    player: &mut Player,
    world: &World,
    bytes: &[u8],
    limits: &Limits,
    now: Tick,
    updates: &mut Vec<Update>,
) -> Screened {
    const UNREADABLE: Screened = Screened::Refuse(RejectReason::Range);
    let Ok(mut decoder) = StateUpdateDecoder::new(bytes) else {
        return UNREADABLE;
    };
    let header = *decoder.header();
    let screened = player.intake.state_update(&header, now);
    if screened != Screened::Pass {
        return screened;
    }
    // Without a baseline: an owner writes its records in full.
    let baseline = |handle| {
        let kind = world.kind(player.handles.resolve(handle)?)?;
        Some(match kind {
            EntityKind::Ped => Baseline::Ped(None),
            EntityKind::Vehicle => Baseline::Vehicle(None),
        })
    };
    loop {
        let (handle, state) = match decoder.next(baseline) {
            Ok(Some(Record::Ped(handle, state))) => (handle, EntityState::Ped(state)),
            Ok(Some(Record::Vehicle(handle, state))) => (handle, EntityState::Vehicle(state)),
            Ok(None) => break,
            Err(_) => return UNREADABLE,
        };
        if let Some(entity) = player.handles.resolve(handle) {
            updates.push(Update {
                client: player.record.client,
                entity,
                claim: claim(&state),
                tick: header.tick,
            });
        }
    }
    player.ring.ack(header.ack);
    // The echo says what the server made of this input. Nothing, if it comes too late: naming it
    // would tell an honest client that it is not where it said.
    if !limits.is_stale(header.tick, now) {
        player.input = header.input.tick;
    }
    Screened::Pass
}

/// What `player` simulates, as the server has it.
fn write_echo(
    world: &World,
    occupants: &Occupants,
    player: &Player,
    now: Tick,
    send: impl FnOnce(&[u8]),
) {
    let header = EchoHeader {
        tick: now,
        ack_snapshot_seq: player.ring.newest_acked().unwrap_or_default(),
        ack_input_seq: player.input.0 as u16,
    };
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let client = player.record.client;
    let write = |buffer| {
        let mut out = EchoEncoder::new(buffer, &header)?;
        // Nothing is left to find after the last of its own: most simulate their ped alone.
        let own = occupants.simulated_by(client).count();
        let members = player.interest.members().iter().copied();
        for entity in members
            .filter(|&entity| simulator(world, entity) == Some(client))
            .take(own)
        {
            let state = EntityState::read(world, occupants, &player.handles, entity);
            let Some((handle, state)) = player.handles.lookup(entity).zip(state) else {
                continue;
            };
            let written = match state {
                EntityState::Ped(ped) => out.write_ped(handle, &ped, None)?.is_some(),
                EntityState::Vehicle(vehicle) => {
                    out.write_vehicle(handle, &vehicle, None)?.is_some()
                }
            };
            if !written {
                break;
            }
        }
        out.finish()
    };
    let written: sixm_proto::Result<&[u8]> = write(&mut buffer);
    match written {
        Ok(datagram) => send(datagram),
        Err(error) => debug_assert!(false, "{error}"),
    }
}

/// Spreads `hz` snapshots over the 30 ticks of a second, and the players over the ticks. At 20 Hz
/// it is every tick where `(tick + client) % 3` is not zero.
fn is_snapshot_tick(client: ClientId, now: Tick, hz: u16) -> bool {
    let turn = u64::from(now.0) + u64::from(client.0);
    let sent = |ticks: u64| ticks * u64::from(hz) / 30;
    sent(turn + 1) > sent(turn)
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::metrics::{Registry, names};

    use super::*;
    use crate::config::CreateConfig;
    use crate::create::ModelList;

    #[test]
    fn snapshots_are_spread_over_the_ticks() {
        for client in 0..4 {
            for tick in 0..60 {
                let is_due = is_snapshot_tick(ClientId(client), Tick(tick), 20);
                assert_eq!(is_due, !(tick + u32::from(client)).is_multiple_of(3));
            }
        }
        for hz in [1, 7, 10, 20, 30, 60] {
            let count = (0..300)
                .filter(|&tick| is_snapshot_tick(ClientId(5), Tick(tick), hz))
                .count();
            assert_eq!(count, usize::from(hz.min(30)) * 10, "{hz} Hz");
        }
    }

    #[test]
    fn the_memory_of_a_burst_of_notices_is_given_back() {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let creator = Creator::new(
            CreateConfig::default(),
            ModelList::default(),
            counter(names::SERVER_ENTITY_CREATE_DENIED_TOTAL),
            counter(names::SERVER_ENTITIES_SPAWNED_TOTAL),
        );
        let rejects = counter(names::SERVER_VALIDATION_REJECTS_TOTAL);
        let mut players = Players::new(PlayersConfig::default(), creator, rejects);
        let mut world = World::new();
        for session in 1..=100 {
            let joined = players.join(&mut world, SessionId(session), None, "one", Tick(0));
            joined.expect("room");
        }
        assert!(players.notices.capacity() > 4 * NOTICES, "no burst");
        // Those of the burst go out, and the list shrinks the next time there is little in it.
        players.notices().for_each(drop);
        players.notices().for_each(drop);
        assert!(players.notices.capacity() <= 2 * NOTICES);
    }
}
