//! State bags between a server and its clients (scripting.md §10.4 and §10.5).

mod common;

use std::sync::Arc;

use common::{manifest, roomy};
use sixm_common::{EntityId, SessionId};
use sixm_proto::{
    BagScope, BagValue, ControlMessage, EntityKind, LeaveReason, frame_control, read_control,
};
use sixm_scripting::api::*;
use sixm_scripting::{Audience, LuaHost, Received, Script};
use sixm_security::{Capability, CapabilitySet, Grant, ResourceId};
use sixm_telemetry::VirtualClock;

const ANN: SessionId = SessionId(7);
const BOB: SessionId = SessionId(8);
const CAR: EntityId = EntityId::from_bits(4);

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl Ui for Nobody {}

/// Runs a script on one side.
fn run(host: &mut LuaHost, source: &str) -> ResourceId {
    let grants = [Capability::StateBagRead, Capability::StateBagWrite].map(Grant::Capability);
    let file = "main.lua";
    let grants = CapabilitySet::from_iter(grants);
    let started = host.start(&manifest("bank"), grants, &[Script { file, source }]);
    started.unwrap_or_else(|error| panic!("{error}"))
}

struct Client {
    session: SessionId,
    host: LuaHost,
}

/// A server and two clients, with the wire in between.
struct Net {
    clock: Arc<VirtualClock>,
    server: LuaHost,
    clients: [Client; 2],
}

fn travelled(message: &ControlMessage) -> ControlMessage {
    let mut frame = [0; 4096];
    let len = frame_control(message, &mut frame).expect("fits");
    read_control(&frame[..len]).expect("readable")
}

impl Net {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let mut server = LuaHost::server(roomy(), clock.clone(), Arc::new(Nobody));
        let clients = [ANN, BOB].map(|session| {
            server.join(session);
            let host = LuaHost::client(roomy(), clock.clone(), Arc::new(Nobody));
            Client { session, host }
        });
        Self {
            clock,
            server,
            clients,
        }
    }

    /// Hands over what the server has for the clients, and returns it.
    fn down(&mut self) -> Vec<(SessionId, ControlMessage)> {
        let sent = self.server.take_outgoing().into_iter().flat_map(|sent| {
            let message = travelled(&sent.message);
            let clients = sent.to.clients().to_vec();
            clients.into_iter().map(move |to| (to, message.clone()))
        });
        let sent: Vec<_> = sent.collect();
        for (to, message) in &sent {
            let mut clients = self.clients.iter_mut();
            let client = clients.find(|client| client.session == *to);
            client.expect("one of the two").host.hear(message);
        }
        sent
    }

    /// Hands over what the clients have for the server; `simulates` says who has the car.
    fn up(&mut self, simulates: SessionId) -> Vec<Received> {
        self.clock.advance(33_333);
        let mut received = Vec::new();
        for Client { session, host } in &mut self.clients {
            for sent in host.take_outgoing() {
                assert_eq!(sent.to, Audience::Server);
                let ControlMessage::StateBag { bag, key, value } = travelled(&sent.message) else {
                    panic!("{sent:?}");
                };
                assert_eq!(bag, BagScope::Entity(CAR.bits()));
                let owns = *session == simulates;
                let answer = self.server.receive_state(*session, bag, &key, value, owns);
                received.push(answer);
            }
        }
        received
    }

    /// Tells a client of an entity, or that it is out of its sight.
    fn show(&mut self, index: usize, is_shown: bool) {
        let client = &mut self.clients[index];
        self.server.show(client.session, CAR, is_shown);
        let entity = CAR.bits();
        client.host.hear(&if is_shown {
            ControlMessage::EntitySpawned {
                entity,
                kind: EntityKind::Vehicle,
                model: 1,
            }
        } else {
            ControlMessage::EntityExit { entity }
        });
    }

    /// Checks on both clients that a Lua expression gives `expected`.
    #[track_caller]
    fn expect(&mut self, expression: &str, expected: [&str; 2]) {
        for (client, expected) in self.clients.iter_mut().zip(expected) {
            let check = format!("local it = {expression} assert(it == {expected}, tostring(it))");
            let resource = run(&mut client.host, &check);
            client.host.stop(resource);
        }
    }
}

fn state(key: &str, value: Option<BagValue>) -> ControlMessage {
    ControlMessage::StateBag {
        bag: BagScope::Global,
        key: key.to_owned(),
        value,
    }
}

#[test]
fn a_key_travels_once_per_tick_whatever_happened_to_it() {
    let mut net = Net::new();
    run(
        &mut net.server,
        "for lap = 1, 3 do GlobalState.lap = { value = lap, replicated = true } end
        GlobalState.here = 'server'
        GlobalState.gone = { value = 1, replicated = true }
        GlobalState.gone = nil",
    );
    let lap = state("lap", Some(BagValue::Int(3)));
    assert_eq!(net.down(), [(ANN, lap.clone()), (BOB, lap)]);
    assert_eq!(net.down(), [], "nothing is new");
    net.expect("GlobalState.lap", ["3", "3"]);
    net.expect("GlobalState.here", ["nil", "nil"]);

    // Writing what is there already is no news.
    run(
        &mut net.server,
        "GlobalState.lap = { value = 3, replicated = true }",
    );
    assert_eq!(net.down(), []);
    // Cleared, or kept on the server from now on: the clients lose it.
    for write in ["nil", "4"] {
        run(&mut net.server, &format!("GlobalState.lap = {write}"));
        let cleared = state("lap", None);
        assert_eq!(net.down(), [(ANN, cleared.clone()), (BOB, cleared)]);
        net.expect("GlobalState.lap", ["nil", "nil"]);
        run(
            &mut net.server,
            "GlobalState.lap = { value = 3, replicated = true }",
        );
        net.down();
    }
}

#[test]
fn every_kind_of_value_arrives_as_it_was() {
    let mut net = Net::new();
    run(
        &mut net.server,
        "local values = {
            yes = true, lap = -3, fuel = 0.25, name = 'änn', at = vector.create(1, 2.5, -3),
            crew = { 'ann', 'bob' }, laps = { 1, 2 },
        }
        for key, value in values do GlobalState[key] = { value = value, replicated = true } end",
    );
    net.down();
    for (expression, expected) in [
        ("GlobalState.yes", "true"),
        ("GlobalState.lap", "-3"),
        ("GlobalState.fuel", "0.25"),
        ("GlobalState.name", "'änn'"),
        ("GlobalState.at", "vector.create(1, 2.5, -3)"),
        ("table.concat(GlobalState.crew, ' ')", "'ann bob'"),
        ("table.concat(GlobalState.laps, ' ')", "'1 2'"),
    ] {
        net.expect(expression, [expected; 2]);
    }
}

#[test]
fn the_state_of_an_entity_is_for_those_that_know_it() {
    let mut net = Net::new();
    net.show(0, true);
    run(
        &mut net.server,
        "Entity(4).state.fuel = { value = 5, replicated = true }",
    );
    assert_eq!(net.down().len(), 1);
    net.expect("Entity(4).state.fuel", ["5", "nil"]);

    // Who comes near gets what is there, and who goes away loses it.
    net.show(1, true);
    net.show(0, false);
    net.down();
    net.expect("Entity(4).state.fuel", ["nil", "5"]);
}

#[test]
fn players_in_two_buckets_do_not_see_each_others_state() {
    let mut net = Net::new();
    run(
        &mut net.server,
        "for _, id in { 7, 8 } do
            Player(id).state.job = { value = 'job ' .. id, replicated = true }
        end
        GlobalState.lap = { value = 1, replicated = true }",
    );
    net.down();
    let (ann, bob) = ("Player(7).state.job", "Player(8).state.job");
    net.expect(ann, ["'job 7'", "'job 7'"]);

    net.server.set_bucket(BOB, 3);
    net.down();
    net.expect(ann, ["'job 7'", "nil"]);
    net.expect(bob, ["nil", "'job 8'"]);
    let change = "Player(7).state.job = { value = 'cook', replicated = true }";
    run(&mut net.server, change);
    let sent = net.down();
    assert!(sent.iter().all(|(to, _)| *to == ANN), "{sent:?}");
    // What is global is not partitioned.
    net.expect("GlobalState.lap", ["1", "1"]);

    net.server.set_bucket(BOB, 0);
    net.down();
    net.expect(ann, ["'cook'", "'cook'"]);
    net.expect(bob, ["'job 8'", "'job 8'"]);

    net.server.leave(BOB);
    let left = ControlMessage::PlayerLeft {
        session: BOB.0,
        reason: LeaveReason::Quit,
    };
    net.clients[0].host.hear(&left);
    net.expect(bob, ["nil", "'job 8'"]);
}

#[test]
fn a_client_shares_the_state_of_what_it_simulates() {
    let mut net = Net::new();
    net.show(0, true);
    net.show(1, true);
    let write =
        |value: &str| format!("Entity(4).state.fuel = {{ value = {value}, replicated = true }}");
    run(&mut net.clients[0].host, &write("5"));
    assert_eq!(net.up(ANN), [Received::Delivered]);
    net.down();
    net.expect("Entity(4).state.fuel", ["5", "5"]);
    run(&mut net.server, "assert(Entity(4).state.fuel == 5)");

    // Bob does not have the car. He believes it until the server says what holds.
    run(&mut net.clients[1].host, &write("99"));
    assert_eq!(net.up(ANN), [Received::Declined]);
    let sent = net.down();
    assert!(sent.iter().all(|(to, _)| *to == BOB), "{sent:?}");
    net.expect("Entity(4).state.fuel", ["5", "5"]);

    run(&mut net.clients[0].host, "Entity(4).state.fuel = nil");
    assert_eq!(net.up(ANN), [Received::Delivered]);
    net.down();
    net.expect("Entity(4).state.fuel", ["nil", "nil"]);

    // Its own copy of what the server says is its own business.
    run(&mut net.clients[0].host, "Entity(4).state.note = 'mine'");
    assert_eq!(net.up(ANN), []);
    let file = "main.lua";
    let source = "GlobalState.lap = { value = 1, replicated = true }";
    let grants = CapabilitySet::from_iter([Grant::Capability(Capability::StateBagWrite)]);
    let host = &mut net.clients[0].host;
    let refused = host.start(&manifest("bank"), grants, &[Script { file, source }]);
    let refused = refused.expect_err("not its own").to_string();
    assert!(
        refused.contains("`lap`: a client replicates only the state of an entity"),
        "{refused}"
    );
}

/// A player who joins hears of the bucket it is in already.
#[test]
fn a_bucket_that_stays_the_same_tells_nothing_again() {
    let mut net = Net::new();
    run(
        &mut net.server,
        "for _, id in { 7, 8 } do
            Player(id).state.job = { value = 'cook', replicated = true }
        end",
    );
    net.down();
    net.server.set_bucket(ANN, 0);
    assert_eq!(net.down(), []);
}

/// What a client writes goes to all who see the entity: the bytes count, not only the writes.
#[test]
fn a_client_sends_no_more_bytes_to_the_others_than_its_share() {
    let mut net = Net::new();
    net.show(0, true);
    net.show(1, true);
    // A hundred players in all know the car.
    for session in 100..198 {
        net.server.join(SessionId(session));
        net.server.show(SessionId(session), CAR, true);
    }
    net.server.take_outgoing();
    let bag = BagScope::Entity(CAR.bits());
    let text = |lap: u32| Some(BagValue::Text(format!("{lap:0>1023}")));
    let write = |net: &mut Net, who, value| net.server.receive_state(who, bag, "k", value, true);

    // 1 KiB to 100 players is 100 KiB: five fit into the 512 KiB of a burst.
    let taken: Vec<_> = (0..8).map(|lap| write(&mut net, ANN, text(lap))).collect();
    assert_eq!(taken[..5], [Received::Delivered; 5]);
    assert_eq!(taken[5..], [Received::Declined; 3]);
    // It hears what holds instead.
    let told = net.server.take_outgoing();
    let holds = ControlMessage::StateBag {
        bag,
        key: "k".to_owned(),
        value: text(4),
    };
    assert!(
        told.iter()
            .any(|sent| sent.to.clients().contains(&ANN) && sent.message == holds)
    );
    // What is there already costs nothing, what is small still goes, and others have their own.
    assert_eq!(write(&mut net, ANN, text(4)), Received::Delivered);
    let small = Some(BagValue::Int(1));
    assert_eq!(write(&mut net, ANN, small), Received::Delivered);
    assert_eq!(write(&mut net, BOB, text(9)), Received::Delivered);

    // 256 KiB come back in a second.
    net.clock.advance(1_000_000);
    let taken: Vec<_> = (10..14)
        .map(|lap| write(&mut net, ANN, text(lap)))
        .collect();
    assert_eq!(taken[..2], [Received::Delivered; 2]);
    assert_eq!(taken[2..], [Received::Declined; 2]);
}

/// A script may write as often as it likes. What there is no permit for waits, and is not lost.
#[test]
fn a_client_never_sends_more_than_it_may() {
    let mut net = Net::new();
    net.show(0, true);
    let source = "local lap = 0
        CreateThread(function()
            while true do
                lap = lap + 1
                for key = 1, 10 do
                    Entity(4).state['k' .. key] = { value = lap, replicated = true }
                end
                Wait(0)
            end
        end)";
    run(&mut net.clients[0].host, source);
    let mut taken = 0;
    for _ in 0..90 {
        net.clients[0].host.tick();
        let received = net.up(ANN);
        assert!(
            received.iter().all(|it| *it == Received::Delivered),
            "{received:?}"
        );
        taken += received.len();
    }
    // The burst and three seconds of 64.
    assert!((280..=330).contains(&taken), "{taken}");
}

#[test]
fn what_a_resource_wrote_goes_with_it_on_the_clients_too() {
    let mut net = Net::new();
    let bank = run(
        &mut net.server,
        "GlobalState.lap = { value = 1, replicated = true }",
    );
    net.down();
    net.server.stop(bank);
    assert_eq!(net.down().len(), 2);
    net.expect("GlobalState.lap", ["nil", "nil"]);
}
