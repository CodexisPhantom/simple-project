//! State bags on one side: who sees what, and how much fits (scripting.md §10.4).

mod common;

use std::sync::Arc;

use common::{Lines, manifest, roomy};
use sixm_common::{EntityId, SessionId};
use sixm_proto::{BagScope, BagValue, ControlMessage};
use sixm_scripting::api::*;
use sixm_scripting::{Audience, LuaHost, Received, Script, Violation};
use sixm_security::{Capability, CapabilitySet, Grant, ResourceId};
use sixm_telemetry::VirtualClock;

const ANN: SessionId = SessionId(7);

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl Ui for Nobody {}

fn server() -> LuaHost {
    LuaHost::server(roomy(), Arc::new(VirtualClock::new(0, 0)), Arc::new(Nobody))
}

/// Runs a script as resource `name`, and returns what it printed.
fn run(host: &mut LuaHost, name: &str, source: &str) -> Result<(ResourceId, Vec<String>), String> {
    let grants = [Capability::StateBagRead, Capability::StateBagWrite].map(Grant::Capability);
    let file = "main.lua";
    let lines = Lines::default();
    let started = tracing::subscriber::with_default(lines.clone(), || {
        let grants = CapabilitySet::from_iter(grants);
        host.start(&manifest(name), grants, &[Script { file, source }])
    });
    let id = started.map_err(|error| error.to_string())?;
    let lines = lines.taken().into_iter();
    Ok((id, lines.map(|line| line.replace('\t', " ")).collect()))
}

fn runs(host: &mut LuaHost, source: &str) -> ResourceId {
    let ran = run(host, "bank", source);
    ran.unwrap_or_else(|error| panic!("{error}")).0
}

#[test]
fn every_resource_sees_the_same_bags() {
    let mut host = server();
    host.join(ANN);
    let write = "local state = Entity(4).state
        state.netWorth = 12
        Entity(4).state.owner = 'ann'
        Player(7).state.job = { value = 'cook', replicated = true }
        GlobalState.round = 3";
    let bank = runs(&mut host, write);
    let read = "local state = Entity(4).state
        print(state.netWorth, state.owner, state.nothing, Entity(5).state.netWorth)
        print(Player(7).state.job, GlobalState.round)
        state.netWorth = 13
        state.color = 'red'
        print(table.concat(GetStateBagKeys({ kind = 'entity', entity = 4 }), ' '))";
    let (_, printed) = run(&mut host, "shop", read).expect("it runs");
    let lines = ["12 ann nil nil", "cook 3", "color netWorth owner"];
    assert_eq!(printed.len(), lines.len(), "{printed:?}");
    for (printed, line) in printed.iter().zip(lines) {
        assert!(printed.contains(line), "{printed}");
    }

    // What a resource wrote goes with it, and only that.
    assert!(host.stop(bank));
    let left = "assert(Entity(4).state.netWorth == 13 and Entity(4).state.color == 'red')
        assert(Entity(4).state.owner == nil and GlobalState.round == nil)
        assert(Player(7).state.job == nil)";
    runs(&mut host, left);
}

#[test]
fn a_bag_has_caps_that_say_what_did_not_fit() {
    let long = "k".repeat(65);
    let cases = [
        (
            "for i = 1, 65 do state[`key{i}`] = 1 end".to_owned(),
            "budget-exceeded: `key65`: a state bag has at most 64 keys".to_owned(),
        ),
        (
            "for i = 1, 9 do state[`key{i}`] = string.rep('x', 1000) end".to_owned(),
            "budget-exceeded: `key9`: a state bag has at most 8192 bytes".to_owned(),
        ),
        (
            format!("state.{long} = 1"),
            format!("invalid-argument: `{long}`: a key has 1 to 64 bytes"),
        ),
        (
            "state[''] = 1".to_owned(),
            "invalid-argument: ``: a key has 1 to 64 bytes".to_owned(),
        ),
        (
            "state.texts = { string.rep('x', 1023), '' }".to_owned(),
            "invalid-argument: `texts`: a value has at most 1024 bytes".to_owned(),
        ),
        (
            "state.odds = { value = 0 / 0, replicated = true }".to_owned(),
            "invalid-argument: `odds`: a replicated number is finite".to_owned(),
        ),
    ];
    for (source, refusal) in cases {
        let error = run(
            &mut server(),
            "bank",
            &format!("local state = Entity(4).state\n{source}"),
        );
        let error = error.expect_err(&source);
        assert!(error.contains(&refusal), "{error}");
        assert!(
            error.contains("main.lua:2"),
            "the line that wrote it: {error}"
        );
    }
    // One long text fits, and what is cleared makes room.
    runs(
        &mut server(),
        "local state = GlobalState
        for _ = 1, 3 do
            for i = 1, 8 do state[`k{i}`] = string.rep('x', 1022) end
            for i = 1, 8 do state[`k{i}`] = nil end
        end
        for i = 1, 64 do state[`k{i}`] = i end
        assert(not pcall(function() state.one_more = 1 end))
        state.k1 = 'another'
        assert(state.k1 == 'another' and state.one_more == nil)",
    );
}

#[test]
fn a_script_needs_the_grants_and_an_owner_that_is_there() {
    let mut host = server();
    let error = run(&mut host, "bank", "Player(7).state.job = 'cook'").expect_err("nobody");
    assert!(
        error.contains("not-found: no player 7 is connected"),
        "{error}"
    );
    let error = run(&mut host, "bank", "Entity(2 ^ 40).state.fuel = 1").expect_err("no id");
    assert!(error.contains("there is no entity"), "{error}");
    let source = "setmetatable(GlobalState, {})";
    let error = run(&mut host, "bank", source).expect_err("locked");
    assert!(error.contains("protected metatable"), "{error}");

    let script = Script {
        file: "main.lua",
        source: "print(GlobalState.round)",
    };
    let denied = host.start(&manifest("bank"), CapabilitySet::default(), &[script]);
    let denied = denied.expect_err("not granted").to_string();
    assert!(
        denied.contains("`statebag.read` is not granted"),
        "{denied}"
    );
}

#[test]
fn a_client_writes_only_for_what_it_simulates() {
    let mut host = server();
    host.join(ANN);
    let car = EntityId::from_bits(4);
    host.show(ANN, car, true);
    runs(
        &mut host,
        "Entity(4).state.fuel = { value = 5, replicated = true }",
    );
    host.take_outgoing();

    let bag = BagScope::Entity(car.bits());
    let fuel = |value| Some(BagValue::Int(value));
    let foreign = host.receive_state(ANN, bag, "fuel", fuel(99), false);
    assert_eq!(foreign, Received::Declined);
    // It hears what holds instead.
    let sent = host.take_outgoing();
    let [answer] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    let expected = ControlMessage::StateBag {
        bag,
        key: "fuel".to_owned(),
        value: fuel(5),
    };
    assert_eq!(
        (&answer.to, &answer.message),
        (&Audience::One(ANN), &expected)
    );
    runs(&mut host, "assert(Entity(4).state.fuel == 5)");

    let own = host.receive_state(ANN, bag, "fuel", fuel(4), true);
    assert_eq!(own, Received::Delivered);
    runs(&mut host, "assert(Entity(4).state.fuel == 4)");

    // What no client of ours sends: a bag that is never its own, and a value that is no number.
    let nan = Some(BagValue::Float(f64::NAN));
    let forged = [
        (BagScope::Global, fuel(1)),
        (BagScope::Player(ANN.0), fuel(1)),
        (bag, nan),
    ];
    for (bag, value) in forged {
        let received = host.receive_state(ANN, bag, "fuel", value, true);
        assert_eq!(received, Received::Refused(Violation::Schema), "{bag:?}");
    }
    let nobody = host.receive_state(SessionId(9), bag, "fuel", fuel(1), true);
    assert_eq!(nobody, Received::Dropped);
    // They count like net events.
    let received = (0..200).map(|_| host.receive_state(ANN, bag, "fuel", fuel(3), true));
    assert!(
        received
            .into_iter()
            .any(|it| it == Received::Refused(Violation::Rate))
    );
}

#[test]
fn the_state_of_what_is_gone_is_gone() {
    let mut host = server();
    host.join(ANN);
    runs(
        &mut host,
        "Entity(4).state.fuel = 1 Entity(5).state.fuel = 2 Player(7).state.job = 'cook'",
    );
    host.sweep_state(|entity| entity.bits() == 5);
    host.leave(ANN);
    host.join(ANN);
    runs(
        &mut host,
        "assert(Entity(4).state.fuel == nil and Entity(5).state.fuel == 2)
        assert(Player(7).state.job == nil)",
    );
}

/// A bag without a value is none: it would count against the bags a side may have.
#[test]
fn a_bag_that_was_cleared_makes_room_for_another() {
    let mut server = server();
    // Cleared before anything was sent, and then after the clients knew.
    runs(
        &mut server,
        "for id = 1, 5000 do Entity(id).state.x = 1 Entity(id).state.x = nil end
        for id = 1, 4000 do Entity(id).state.x = { value = 1, replicated = true } end",
    );
    server.take_outgoing();
    runs(
        &mut server,
        "for id = 1, 4000 do Entity(id).state.x = nil end",
    );
    server.take_outgoing();
    runs(
        &mut server,
        "for id = 10001, 14096 do Entity(id).state.x = 1 end",
    );

    // The same on a client, for what it wrote and for what it heard.
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut client = LuaHost::client(roomy(), clock, Arc::new(Nobody));
    runs(
        &mut client,
        "for id = 1, 5000 do Entity(id).state.x = 1 Entity(id).state.x = nil end",
    );
    for entity in 1..=5000 {
        for value in [Some(BagValue::Int(1)), None] {
            let (bag, key) = (BagScope::Entity(entity), "y".to_owned());
            client.hear(&ControlMessage::StateBag { bag, key, value });
        }
    }
    runs(
        &mut client,
        "for id = 1, 4096 do Entity(id).state.x = 1 end",
    );
}
