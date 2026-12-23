//! A server and its clients, with a link in between that a test controls.

use std::collections::VecDeque;

use sixm_common::{ClientId, EntityId, SessionId, Tick};
use sixm_proto::control::TakebackReason;
use sixm_proto::update::InputFrame;
use sixm_proto::{ControlMessage, LeaveReason, MAX_DATAGRAM_PAYLOAD, MovementState};
use sixm_sync::{
    CreateConfig, Creator, EntityState, ModelList, Players, PlayersConfig, Replica, SnapshotConfig,
    simulator,
};
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_world::{EntityKind, Owner, Ownership, Seat, WorldTick};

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
            players: Players::new(PlayersConfig::default(), creator, rejects),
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
    fn tick(&mut self, clients: &mut [Client], mut loses: impl FnMut(Tick) -> bool) {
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
            if let Some(client) = client.filter(|_| !loses(now)) {
                let due = now + client.latency;
                client.link.push_back((due, datagram.to_vec()));
            }
        });
    }

    fn ticks(&mut self, count: u32, clients: &mut [Client]) {
        for _ in 0..count {
            self.tick(clients, |_| false);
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
        server.tick(&mut clients, |_| {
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
    server.tick(&mut [], |_| true);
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
