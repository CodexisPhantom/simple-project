//! A server and its clients, with a link in between that a test controls.

use std::collections::VecDeque;

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::control::TakebackReason;
use sixm_proto::update::InputFrame;
use sixm_proto::{
    ControlMessage, LeaveReason, MAX_DATAGRAM_PAYLOAD, MovementState, SnapshotDecoder,
    SnapshotHeader,
};
use sixm_sync::{
    CreateConfig, Creator, EntityState, ModelList, Players, PlayersConfig, Replica, SnapshotConfig,
    simulator,
};
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_world::{EntityKind, Owner, Ownership, Seat, StateClaim, WorldTick};

struct Server {
    world: WorldTick,
    players: Players,
    now: Tick,
    rejects: Counter,
}

/// One client: what it knows, and what is on the way to it.
struct Client {
    id: ClientId,
    replica: Replica,
    heard: Vec<ControlMessage>,
    /// Datagrams in flight, with the tick they arrive on.
    link: VecDeque<(Tick, Vec<u8>)>,
    latency: u32,
    /// How far it walks each tick, on the x axis.
    step: f32,
    ped: Option<(EntityId, EntityState)>,
}

fn input(tick: Tick) -> InputFrame {
    InputFrame {
        move_axis: [0.0; 2],
        camera: [0.0; 2],
        buttons: 0,
        tick,
    }
}

impl Server {
    fn new() -> Self {
        Self::with(PlayersConfig::default())
    }

    fn with(config: PlayersConfig) -> Self {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let models = ModelList::default();
        let rejects = counter("rejects");
        let creator = Creator::new(
            CreateConfig::default(),
            models,
            counter("denied"),
            counter("spawned"),
        );
        Self {
            world: WorldTick::default(),
            players: Players::new(config, creator, rejects),
            now: Tick(0),
            rejects,
        }
    }

    fn join(&mut self, session: u32, latency: u32) -> Client {
        self.rejoin(session, None, latency)
    }

    fn rejoin(&mut self, session: u32, previous: Option<u32>, latency: u32) -> Client {
        let name = format!("player {session}");
        let id = self
            .players
            .join(
                self.world.world_mut(),
                SessionId(session),
                previous.map(SessionId),
                &name,
                self.now,
            )
            .expect("room");
        Client {
            id,
            replica: Replica::new(&SnapshotConfig::default()),
            heard: Vec::new(),
            link: VecDeque::new(),
            latency,
            step: 0.0,
            ped: None,
        }
    }

    /// One tick, in which `loses` says of each datagram to a client whether it is lost.
    fn tick(&mut self, clients: &mut [Client], mut loses: impl FnMut(ClientId, &[u8]) -> bool) {
        self.now += 1;
        let now = self.now;
        self.world.advance(now, []);
        for client in clients.iter_mut() {
            let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
            if let Some(datagram) = client.act(now, &mut buffer) {
                let (players, world) = (&mut self.players, self.world.world_mut());
                assert!(players.receive_datagram(world, client.id, datagram, now));
            }
        }
        self.players.tick(self.world.world_mut(), now);
        for notice in self.players.notices() {
            if let Some(client) = clients.iter_mut().find(|it| it.id == notice.client) {
                client.hear(notice.message);
            }
        }
        self.players.send(self.world.world(), now, |id, datagram| {
            let client = clients.iter_mut().find(|client| client.id == id);
            if let Some(client) = client.filter(|_| !loses(id, datagram)) {
                let due = now + client.latency;
                client.link.push_back((due, datagram.to_vec()));
            }
        });
    }

    fn ticks(&mut self, count: u32, clients: &mut [Client]) {
        for _ in 0..count {
            self.tick(clients, |_, _| false);
        }
    }
}

impl Client {
    fn hear(&mut self, message: ControlMessage) {
        match message {
            ControlMessage::EntitySpawned {
                entity,
                kind,
                model,
            } => {
                let entity = EntityId::from_bits(entity);
                self.replica.spawned(entity, kind, model).expect("room");
            }
            ControlMessage::EntityExit { entity } => {
                self.replica
                    .exited(EntityId::from_bits(entity))
                    .expect("known");
            }
            other => self.heard.push(other),
        }
    }

    /// Receives what arrived, walks, and gives its state update.
    fn act<'b>(&mut self, now: Tick, buffer: &'b mut [u8]) -> Option<&'b [u8]> {
        while self.link.front().is_some_and(|(due, _)| *due <= now) {
            let (_, datagram) = self.link.pop_front().expect("a datagram");
            self.replica.receive(&datagram).expect("readable");
        }
        if self.ped.is_none() {
            let own = self.replica.own().next()?;
            self.ped = Some((own.entity, own.state?.1));
        }
        let (_, EntityState::Ped(ped)) = self.ped.as_mut()? else {
            panic!("a player starts as a ped");
        };
        ped.position[0] += self.step;
        ped.speed = self.step * 30.0;
        ped.movement = match self.step {
            0.0 => MovementState::Idle,
            _ => MovementState::Walk,
        };
        let owned = [self.ped?];
        let update = self
            .replica
            .write_update(buffer, now, input(now), &owned)
            .expect("a datagram");
        Some(update)
    }

    fn walked_to(&self) -> f32 {
        position(&self.ped.expect("a ped").1)[0]
    }
}

fn position(state: &EntityState) -> [f32; 3] {
    match state {
        EntityState::Ped(ped) => ped.position,
        EntityState::Vehicle(vehicle) => vehicle.position,
    }
}

#[test]
fn two_players_see_each_other_walk() {
    let mut server = Server::new();
    let mut clients = [server.join(1, 2), server.join(2, 2)];
    clients[0].step = 0.1;
    clients[1].step = -0.05;
    server.ticks(120, &mut clients);

    for (me, other) in [(0, 1), (1, 0)] {
        let remote: Vec<_> = clients[me].replica.remote().collect();
        let [remote] = remote.as_slice() else {
            panic!("{remote:?}");
        };
        assert_eq!(remote.entity, clients[other].ped.expect("a ped").0);
        // At most the latency and one snapshot period behind.
        let (_, state) = remote.state.expect("shown");
        let behind = (position(&state)[0] - clients[other].walked_to()).abs();
        assert!(behind <= 0.1 * 5.0, "{behind} m behind");
    }
    let named = |session: u32| ControlMessage::PlayerJoined {
        session,
        name: format!("player {session}"),
    };
    assert_eq!(clients[0].heard, [named(2)]);
    assert_eq!(clients[1].heard, [named(1)]);
    assert_eq!(server.rejects.get(), 0, "a walk is legitimate");
}

#[test]
fn a_player_who_leaves_is_gone_for_the_others() {
    let mut server = Server::new();
    let mut clients = [server.join(1, 1), server.join(2, 1)];
    server.ticks(30, &mut clients);
    assert_eq!(clients[0].replica.remote().count(), 1);

    let (world, now) = (server.world.world_mut(), server.now);
    server
        .players
        .leave(world, clients[1].id, LeaveReason::Quit, now);
    server.ticks(10, &mut clients[..1]);
    assert_eq!(clients[0].replica.remote().count(), 0);
    assert_eq!(server.world.world().live_count(), 1);
    let left = ControlMessage::PlayerLeft {
        session: 2,
        reason: LeaveReason::Quit,
    };
    assert_eq!(clients[0].heard.last(), Some(&left));

    // The next player takes the free id, not the past of the one before.
    let next = server.join(3, 1);
    assert_eq!(next.id, clients[1].id);
    let [first, _] = clients;
    let mut clients = [first, next];
    server.ticks(30, &mut clients);
    assert_eq!(clients[1].replica.remote().count(), 1);
    assert_eq!(server.rejects.get(), 0);
}

#[test]
fn a_player_who_comes_back_soon_goes_on_where_it_was() {
    // Thirty seconds are 900 ticks.
    for (away, comes_back) in [(100, true), (899, true), (901, false)] {
        let mut server = Server::new();
        let mut client = server.join(1, 1);
        client.step = 0.1;
        server.ticks(100, std::slice::from_mut(&mut client));
        let walked = client.walked_to();
        assert!(walked > 9.0, "{walked} m");
        let (world, now) = (server.world.world_mut(), server.now);
        server
            .players
            .leave(world, client.id, LeaveReason::Quit, now);
        server.ticks(away, &mut []);

        let mut again = server.rejoin(2, Some(1), 1);
        server.ticks(10, std::slice::from_mut(&mut again));
        let expected = if comes_back { walked } else { 0.0 };
        let off = (again.walked_to() - expected).abs();
        assert!(off < 0.3, "{off} m off after {away} ticks");
        assert_eq!(server.rejects.get(), 0);
    }
}

/// A tenth of all datagrams is lost. What does arrive can always be read, and is right.
#[test]
fn a_lossy_link_still_shows_the_right_place() {
    let mut server = Server::new();
    let mut clients = [server.join(1, 3), server.join(2, 3)];
    clients[1].step = 0.1;
    let mut random = 0x9e37_79b9_u32;
    for _ in 0..600 {
        server.tick(&mut clients, |_, _| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random.is_multiple_of(10)
        });
    }
    server.ticks(10, &mut clients);
    let remote = clients[0].replica.remote().next().expect("shown");
    let (_, state) = remote.state.expect("shown");
    let behind = (position(&state)[0] - clients[1].walked_to()).abs();
    assert!(behind <= 0.1 * 6.0, "{behind} m behind");
    assert_eq!(server.rejects.get(), 0);
}

/// Datagrams of `payload` bytes, and `count` players who walk in one crowd. A client is told of 64
/// peds, its own among them, so more than 64 would not all see each other.
fn crowd(payload: usize, count: u32) -> (Server, Vec<Client>) {
    let mut config = PlayersConfig::default();
    config.snapshot.datagram_payload = payload;
    let mut server = Server::with(config);
    let mut clients: Vec<_> = (1..=count).map(|session| server.join(session, 1)).collect();
    for client in &mut clients {
        client.step = 0.05;
    }
    server.ticks(60, &mut clients);
    (server, clients)
}

/// Every client shows every other one where it walked to a moment ago.
fn assert_all_in_place(clients: &[Client]) {
    for me in clients {
        let mut shown = 0;
        for remote in me.replica.remote() {
            let other = clients
                .iter()
                .find(|other| other.ped.expect("a ped").0 == remote.entity)
                .expect("a player");
            let (_, state) = remote.state.expect("shown");
            let behind = (position(&state)[0] - other.walked_to()).abs();
            assert!(behind <= 0.05 * 6.0, "{behind} m behind");
            shown += 1;
        }
        assert_eq!(shown, clients.len() - 1);
    }
}

fn snapshot(bytes: &[u8]) -> Option<SnapshotHeader> {
    let decoder = SnapshotDecoder::new(bytes);
    decoder.ok().map(|decoder| *decoder.header())
}

/// Pseudo-random numbers that are the same in every run.
fn dice(mut state: u32) -> impl FnMut(u32) -> u32 {
    move |below| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state % below
    }
}

/// What the server encodes against has to be what the client has, to the last datagram. A client
/// that acked a snapshot it had only a part of fails in [`Client::act`], on a record without a
/// baseline.
#[test]
fn a_snapshot_after_one_that_lost_a_datagram_can_be_read() {
    let (mut server, mut clients) = crowd(420, 64);
    let victim = clients[0].id;
    let mut lost = 0;
    for _ in 0..60 {
        server.tick(&mut clients, |id, bytes| {
            let is_lost = id == victim
                && lost < 3
                && snapshot(bytes).is_some_and(|header| header.is_last && header.part > 0);
            lost += u32::from(is_lost);
            is_lost
        });
    }
    server.ticks(10, &mut clients);
    assert_eq!(lost, 3, "no snapshot of several datagrams");
    assert_all_in_place(&clients);
}

/// Random loss, bursts, and a stretch in which no snapshot gets through whole, so that the server
/// has to go back to full records. Everything that arrives can be read, within the budget, and
/// deltas come back once snapshots do.
#[test]
fn heavy_and_bursty_loss_is_recovered_from() {
    // 2 datagrams a snapshot, and 5 to 7.
    for payload in [420, 128] {
        let (mut server, mut clients) = crowd(payload, 64);
        let watched = clients[0].id;
        let mut random = dice(0x9e37_79b9);
        let mut burst = 0;
        // Bytes to the watched client in each of the last 30 ticks.
        let mut second = VecDeque::from([0; 30]);
        let (mut deltas, mut full) = (0, 0);
        // The most bytes of one second, and all of them while nothing gets through whole.
        let (mut most, mut cut_off) = (0, 0);
        for tick in 0..900 {
            let (mut sent, mut first_lost) = (0, Vec::new());
            server.tick(&mut clients, |id, bytes| {
                let header = snapshot(bytes);
                if id == watched {
                    sent += bytes.len();
                    if header.is_some_and(|header| header.part == 0) {
                        match header.and_then(|header| header.baseline) {
                            Some(_) => deltas += 1,
                            None => full += 1,
                        }
                    }
                }
                match tick {
                    0..200 => random(10) < 2,
                    200..400 => random(10) < 3,
                    400..600 => {
                        if burst == 0 && random(200) == 0 {
                            burst = 60 + random(120);
                        }
                        let is_lost = burst > 0;
                        burst = burst.saturating_sub(1);
                        is_lost
                    }
                    600..700 => {
                        let is_first = header.is_some() && !first_lost.contains(&id);
                        if is_first {
                            first_lost.push(id);
                        }
                        is_first
                    }
                    _ => false,
                }
            });
            second.pop_front();
            second.push_back(sent);
            let bytes: usize = second.iter().sum();
            most = most.max(bytes);
            if (600..700).contains(&tick) {
                cut_off += sent;
            }
            if tick == 699 {
                // Full records at 20 Hz want more than the budget. It holds: 100 ticks of it, and
                // the one second a client may have left unused before.
                println!(
                    "{payload} B: {cut_off} B in 100 ticks cut off, at most {most} B a second"
                );
                assert!(cut_off <= 20_480 * 100 / 30 + 20_480, "{cut_off} B");
                assert!(most <= 2 * 20_480, "{most} B in a second");
                assert!(full > 0, "nothing whole got through, and no full snapshot");
                (deltas, full) = (0, 0);
            }
        }
        // The first of them may be full, sent before an ack was back.
        assert!(deltas > 100 && full <= 3, "{deltas} deltas, {full} full");
        assert_all_in_place(&clients);
    }
}

/// Datagrams overtake each other, come twice and late, and some are lost, over more snapshots
/// than a sequence number counts.
#[test]
fn reordered_and_repeated_datagrams_and_a_sequence_that_wraps() {
    // Two datagrams a snapshot.
    let (mut server, mut clients) = crowd(64, 10);
    let mut random = dice(0x2545_f491);
    let mut highest = 0;
    let mut wrapped = false;
    // What is sent from here on is marked with a latency no jitter reaches, until it has one.
    const NEW: u32 = 1_000;
    for client in &mut clients {
        client.latency = NEW;
    }
    // 20 snapshots in 30 ticks, so 65,536 of them are 98,304 ticks.
    for _ in 0..100_000 {
        server.tick(&mut clients, |_, bytes| {
            if let Some(header) = snapshot(bytes) {
                wrapped |= header.seq.0 < highest && highest - header.seq.0 > 0x8000;
                highest = header.seq.0;
            }
            random(10) == 0
        });
        let due = server.now + NEW;
        for client in &mut clients {
            // What was just sent takes 1 to 12 ticks, and one in ten comes twice.
            let mut again = Vec::new();
            for (at, bytes) in client.link.iter_mut().filter(|(at, _)| *at == due) {
                *at = server.now + 1 + random(12);
                if random(10) == 0 {
                    again.push((server.now + 1 + random(12), bytes.clone()));
                }
            }
            client.link.extend(again);
            client.link.make_contiguous().sort_by_key(|&(at, _)| at);
        }
    }
    assert!(wrapped);
    for client in &mut clients {
        client.link.clear();
        client.latency = 1;
    }
    server.ticks(30, &mut clients);
    assert_all_in_place(&clients);
}

/// The client compares the state in an echo with what it said in the update the echo names.
#[test]
fn an_echo_does_not_name_an_update_that_came_too_late() {
    let stale = PlayersConfig::default().limits.stale_ticks;
    let mut server = Server::new();
    let mut client = server.join(1, 0);
    client.step = 0.1;
    server.ticks(5, std::slice::from_mut(&mut client));

    let mut said = Vec::new();
    // Just in time, too late, and in time again.
    for (tick, late) in [(6, stale), (7, stale + 1), (8, stale)] {
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let update = client.act(Tick(tick), &mut buffer).expect("an update");
        said.push((tick as u16, client.walked_to()));
        let (players, world) = (&mut server.players, server.world.world_mut());
        let now = Tick(tick + late);
        assert!(players.receive_datagram(world, client.id, update, now));

        let mut echo = None;
        players.send(server.world.world(), now, |_, datagram| {
            echo.get_or_insert_with(|| datagram.to_vec());
        });
        let echo = echo.expect("an echo");
        let received = client.replica.receive(&echo).expect("readable");
        let (input, state) = (received.input.expect("an echo"), received.records[0].state);
        let expected = if late > stale {
            said[0]
        } else {
            said[said.len() - 1]
        };
        assert_eq!(input, expected.0);
        let off = (position(&state)[0] - expected.1).abs();
        assert!(off < 0.02, "{off} m from what it said in tick {input}");
    }
    assert_eq!(server.rejects.get(), 0);
}

#[test]
fn a_teleporter_loses_its_ped_and_then_its_session() {
    let mut server = Server::new();
    let mut client = server.join(1, 0);
    server.ticks(5, std::slice::from_mut(&mut client));
    client.step = 50.0;
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let mut ticks = 0;
    loop {
        server.now += 1;
        ticks += 1;
        let now = server.now;
        let update = client.act(now, &mut buffer).expect("an update");
        let (players, world) = (&mut server.players, server.world.world_mut());
        let stays = players.receive_datagram(world, client.id, update, now);
        players.tick(world, now);
        for notice in players.notices() {
            client.hear(notice.message);
        }
        if !stays || ticks > 100 {
            break;
        }
    }
    let revoked = client.heard.iter().any(|message| {
        matches!(
            message,
            ControlMessage::OwnershipRevoked {
                reason: TakebackReason::Teleport,
                ..
            }
        )
    });
    assert!(revoked, "{:?}", client.heard);
}

#[test]
fn garbage_ends_a_session_and_changes_nothing() {
    let mut server = Server::new();
    let client = server.join(1, 0);
    server.tick(&mut [], |_, _| true);
    let (players, world) = (&mut server.players, server.world.world_mut());
    let before = *world.position_column().first().expect("a ped");
    let refused = (0..100)
        .position(|index| !players.receive_datagram(world, client.id, &[index; 40], server.now));
    assert_eq!(refused, Some(19));
    let wrong_way = ControlMessage::EntityExit { entity: 0 };
    assert!(!players.receive_control(world, client.id, &wrong_way, server.now));
    assert_eq!(world.position_column().first(), Some(&before));
    // Nobody, or somebody who just left.
    assert!(players.receive_datagram(world, ClientId(9), &[0; 40], server.now));
}

/// Vehicles nobody drives are in the snapshots of everyone near them.
#[test]
fn a_parked_car_is_seen() {
    let mut server = Server::new();
    let car = server
        .world
        .world_mut()
        .spawn(EntityKind::Vehicle, 7, [5.0, 5.0, 0.0], 0.0, 0)
        .expect("room");
    let mut client = server.join(1, 1);
    server.ticks(10, std::slice::from_mut(&mut client));
    let seen: Vec<_> = client.replica.remote().collect();
    assert_eq!(seen.len(), 1);
    assert_eq!((seen[0].entity, seen[0].model), (car, 7));
    assert_eq!(client.replica.own().count(), 1);
}

/// A client that cannot make a car appear is not told of it for 10 s, and then it is again.
#[test]
fn what_a_client_cannot_show_is_left_out_for_a_while() {
    let mut server = Server::new();
    let place = |server: &mut Server, x| {
        let world = server.world.world_mut();
        let spawned = world.spawn(EntityKind::Vehicle, 7, [x, 5.0, 0.0], 0.0, 0);
        spawned.expect("room")
    };
    let (broken, fine) = (place(&mut server, 5.0), place(&mut server, 9.0));
    let mut clients = [server.join(1, 0), server.join(2, 0)];
    server.ticks(10, &mut clients);
    let own = clients[0].replica.own().next().expect("its ped").entity;

    for entity in [broken, own] {
        let entity = entity.bits();
        let failed = ControlMessage::SpawnFailed { entity };
        let (id, now) = (clients[0].id, server.now);
        let world = server.world.world_mut();
        assert!(server.players.receive_control(world, id, &failed, now));
    }
    let failed_at = server.now;
    server.ticks(10, &mut clients);
    let knows = |client: &Client, entity| client.replica.get(entity).is_some();
    assert!(!knows(&clients[0], broken));
    assert!(knows(&clients[0], fine) && knows(&clients[1], broken));
    assert!(knows(&clients[0], own), "what it simulates it must have");

    while !knows(&clients[0], broken) {
        server.ticks(1, &mut clients);
    }
    let ticks = server.now.0 - failed_at.0;
    assert!((300..=310).contains(&ticks), "{ticks}");
    assert_eq!(server.rejects.get(), 0);
}

/// The next tick tells both, whoever's turn it is, and what a client is shown again it gets in full.
#[test]
fn players_in_two_buckets_do_not_see_each_other() {
    let mut server = Server::new();
    let mut clients = [server.join(1, 1), server.join(2, 1)];
    server.ticks(30, &mut clients);
    let seen = |clients: &[Client]| {
        let remote = clients.iter().map(|it| it.replica.remote().count());
        remote.collect::<Vec<_>>()
    };
    assert_eq!(seen(&clients), [1, 1]);

    // What appears needs a snapshot, which is up to a tick away, and a tick on the link.
    for (bucket, soon, expected) in [(9, 1, [0, 0]), (0, 3, [1, 1])] {
        let (world, now) = (server.world.world_mut(), server.now);
        let id = clients[1].id;
        assert!(server.players.set_bucket(world, id, bucket, now));
        assert!(!server.players.set_bucket(world, id, bucket, now), "again");
        assert_eq!(server.players.bucket(id), Some(bucket));
        server.ticks(soon, &mut clients);
        assert_eq!(seen(&clients), expected, "bucket {bucket}");
        server.ticks(30, &mut clients);
        assert_eq!(seen(&clients), expected, "bucket {bucket}");
    }
    let shown = clients[0].replica.remote().next().expect("the other");
    assert!(shown.state.is_some());
    assert_eq!(server.rejects.get(), 0);
}

/// The car stays with the players of its bucket: at rest, empty, and for the next driver.
#[test]
fn a_driver_who_changes_bucket_leaves_the_car() {
    let mut server = Server::new();
    let mut clients = [server.join(1, 1), server.join(2, 1)];
    let world = server.world.world_mut();
    let car = world.spawn(EntityKind::Vehicle, 7, [5.0, 5.0, 0.0], 0.0, 0);
    let car = car.expect("room");
    server.ticks(10, &mut clients);

    let peds = [0, 1].map(|index: usize| clients[index].ped.expect("a ped").0);
    let world = server.world.world_mut();
    for (ped, seat) in peds.into_iter().zip([Seat::Driver, Seat::FrontRight]) {
        world.attach(ped, car, seat).expect("live");
    }
    let owner = Owner::Client(clients[0].id);
    world
        .set_ownership(car, owner, Ownership::Held)
        .expect("live");
    assert!(
        server
            .players
            .set_bucket(world, clients[0].id, 4, server.now)
    );

    assert_eq!(peds.map(|ped| world.attached_to(ped)), [None, None]);
    assert_eq!(peds.map(|ped| world.bucket(ped)), [Some(4), Some(0)]);
    assert_eq!(world.bucket(car), Some(0));
    assert_eq!(simulator(world, car), None);
    // Nobody simulates it, so it would not leave by itself.
    server.ticks(2, &mut clients);
    let shows = |client: &Client| client.replica.remote().any(|it| it.entity == car);
    assert_eq!([0, 1].map(|index| shows(&clients[index])), [false, true]);
}

/// Every datagram of a crowd among vehicles that others sit in, over a lossy link, with a budget
/// that cuts snapshots, as one number. The value is that of the encoder that read, looked up and
/// packed every state again for every client that saw it (#434): the bytes are still those.
#[test]
fn a_crowd_with_vehicles_is_sent_the_bytes_it_was() {
    let mut config = PlayersConfig {
        budget_bytes_per_s: 9_000,
        ..PlayersConfig::default()
    };
    config.snapshot.datagram_payload = 420;
    // Who is sent less often is not what these bytes are about.
    config.interest.far_every = 1;
    let mut server = Server::with(config);
    let mut clients: Vec<_> = (1..=40).map(|session| server.join(session, 2)).collect();
    for (index, client) in clients.iter_mut().enumerate() {
        client.step = [0.0, 0.05, -0.03][index % 3];
    }

    let world = server.world.world_mut();
    let spawn = |world: &mut sixm_world::World, kind, x| {
        world.spawn(kind, 1, [x, 4.0, 0.0], 0.0, 0).expect("room")
    };
    let vehicles: Vec<_> = (0..12)
        .map(|index| spawn(world, EntityKind::Vehicle, index as f32 * 3.0))
        .collect();
    for (index, &vehicle) in vehicles.iter().enumerate().take(8) {
        let driver = spawn(world, EntityKind::Ped, index as f32 * 3.0);
        world.attach(driver, vehicle, Seat::Driver).expect("seat");
    }

    let mut random = dice(0x1234_5678);
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut snapshots = 0;
    for tick in 0..600_u32 {
        for (index, &vehicle) in vehicles.iter().enumerate() {
            let phase = ((tick + index as u32 * 7) % 40) as f32;
            // Every third one stands still.
            if index % 3 != 0 {
                let claim = StateClaim {
                    position: Some([index as f32 * 3.0 + phase * 0.2, 4.0, 0.0]),
                    rotation: Some([phase * 0.05, 0.0, 0.01]),
                    velocity: Some([phase * 0.25, 0.0, 0.0]),
                    ..StateClaim::default()
                };
                let world = server.world.world_mut();
                world.apply(vehicle, &claim, server.now).expect("live");
            }
        }
        server.tick(&mut clients, |id, bytes| {
            for byte in id.0.to_le_bytes().into_iter().chain(bytes.iter().copied()) {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
            snapshots += u32::from(snapshot(bytes).is_some());
            random(10) == 0
        });
    }
    println!("{snapshots} snapshot datagrams, hash {hash:#018x}");
    assert_eq!((snapshots, hash), (28_271, 0x47b2_7b79_4e54_5e08));
}

/// A player, and peds that stand still `distances` metres along the x axis from it.
fn with_peds(distances: impl IntoIterator<Item = f32>) -> (Server, Vec<Client>, Vec<EntityId>) {
    let mut server = Server::new();
    let clients = vec![server.join(1, 1)];
    let world = server.world.world_mut();
    let spawn = |x| {
        world
            .spawn(EntityKind::Ped, 1, [x, 0.0, 0.0], 0.0, 0)
            .expect("room")
    };
    let peds = distances.into_iter().map(spawn).collect();
    (server, clients, peds)
}

/// The tick of the state a client has of `entity`, and its place on the x axis.
fn shown(client: &Client, entity: EntityId) -> (Tick, f32) {
    let mut known = client.replica.remote();
    let known = known.find(|it| it.entity == entity).expect("known");
    let (tick, state) = known.state.expect("shown");
    (tick, position(&state)[0])
}

/// Within 15 m every snapshot has an entity, farther out it does if it is one of the 16 nearest
/// and within 30 m, and every second one has the others.
#[test]
fn those_far_away_are_sent_half_as_often() {
    let at_20_m = (0..18).map(|index| 20.0 + index as f32 * 0.1);
    let distances = [5.0].into_iter().chain(at_20_m).chain([40.0]);
    let (mut server, mut clients, peds) = with_peds(distances);
    server.ticks(30, &mut clients);

    let mut last: Vec<_> = peds.iter().map(|&ped| shown(&clients[0], ped).0).collect();
    let mut heard = vec![0; peds.len()];
    for _ in 0..60 {
        server.tick(&mut clients, |_, _| false);
        for (index, &ped) in peds.iter().enumerate() {
            let tick = shown(&clients[0], ped).0;
            heard[index] += u32::from(tick != std::mem::replace(&mut last[index], tick));
        }
    }
    // 60 ticks are 40 snapshots. The very near one and 15 at 20 m are the 16 nearest.
    let expected: Vec<u32> = (0..peds.len())
        .map(|index| if index < 16 { 40 } else { 20 })
        .collect();
    assert_eq!(heard, expected);
}

/// One that comes near is then in every snapshot, and in full only in the first it was not in
/// before: the others have it in their baseline.
#[test]
fn a_change_of_rate_costs_one_record_in_full() {
    let (mut server, mut clients, _) = with_peds([-5.0, 35.0]);
    server.ticks(30, &mut clients);

    // 9 m towards the second one, which stays within 15 m of the first.
    clients[0].step = 0.1;
    let mut sizes = Vec::new();
    for _ in 0..90 {
        server.tick(&mut clients, |_, bytes| {
            if snapshot(bytes).is_some() {
                sizes.push(bytes.len());
            }
            false
        });
    }
    // 11 bytes of header and 3 for each that did not change.
    let in_full = sizes.iter().filter(|&&size| size > 11 + 2 * 3).count();
    assert_eq!(in_full, 1, "{sizes:?}");
    assert_eq!(sizes[..2], [17, 14], "one far at first: {sizes:?}");
    assert!(sizes[sizes.len() - 10..].iter().all(|&size| size == 17));
}

/// Deltas against a baseline of the same turn, whatever is lost.
#[test]
fn those_far_away_are_shown_where_they_are_under_loss() {
    let start = [5.0, 20.0, 35.0, 40.0, 60.0, 80.0];
    let (mut server, mut clients, peds) = with_peds(start);
    let mut random = dice(0x2545_F491);
    for tick in 1..=600 {
        let now = server.now;
        for (&ped, x) in peds.iter().zip(start) {
            // They come and go across the 30 m, and stop for the last second and more.
            let phase = tick.min(500) % 100;
            let claim = StateClaim {
                position: Some([x + phase.min(100 - phase) as f32 * 0.2, 0.0, 0.0]),
                ..StateClaim::default()
            };
            server
                .world
                .world_mut()
                .apply(ped, &claim, now)
                .expect("live");
        }
        server.tick(&mut clients, |_, _| tick <= 500 && random(10) == 0);
    }
    for &ped in &peds {
        let real = server.world.world().position(ped).expect("live")[0];
        let (_, there) = shown(&clients[0], ped);
        assert!((there - real).abs() < 0.02, "{there} instead of {real}");
    }
}

/// Until the first ack is back, those near are in every snapshot, in full.
#[test]
fn those_near_are_sent_at_the_full_rate_before_the_first_ack() {
    let (mut server, mut clients, _) = with_peds([-5.0, 5.0]);
    clients[0].latency = 30;
    let mut sizes = Vec::new();
    // Not longer: the player is silent that long too, and loses its own ped, which comes on top.
    for _ in 0..14 {
        server.tick(&mut clients, |_, bytes| {
            if snapshot(bytes).is_some() {
                sizes.push(bytes.len());
            }
            false
        });
    }
    // 11 bytes of header and 16 for each in full.
    assert!(sizes.len() >= 8, "{sizes:?}");
    assert!(sizes.iter().all(|&size| size == 43), "{sizes:?}");
}
