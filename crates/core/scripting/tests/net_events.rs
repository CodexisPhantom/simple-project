//! Net events between the scripts of a server and of its clients (scripting.md §10.1).

mod common;

use std::sync::Arc;

use common::{Lines, declaring, roomy};
use sixm_common::SessionId;
use sixm_proto::{ControlMessage, frame_control, read_control};
use sixm_scripting::api::*;
use sixm_scripting::{Error, LuaHost, Outgoing, Received, Script, Violation};
use sixm_security::{Capability, CapabilitySet, EventId, Grant, ResourceId};
use sixm_telemetry::VirtualClock;

const ANN: SessionId = SessionId(7);
const BOB: SessionId = SessionId(8);

const DECLARED: &str = r#"
    [[events]]
    name = "phone:dial"
    direction = "client_to_server"
    rate = 4
    fields = { number = "u32:1..999", "target.id" = "optional<player>" }

    [[events]]
    name = "phone:ring"
    direction = "server_to_client"
    rate = 4
    fields = { from = "string:1..8" }
"#;

struct Nobody;
impl Convars for Nobody {}
impl Entities for Nobody {}
impl Kvp for Nobody {}
impl Players for Nobody {}
impl ServerEntities for Nobody {}
impl Ui for Nobody {}

/// One side, whose scripts talk with `print`.
struct Side {
    host: LuaHost,
    lines: Lines,
}

impl Side {
    fn started(&mut self, name: &str, source: &str) -> Result<ResourceId, Error> {
        let declared = DECLARED.replace("phone", name);
        let may_send = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
        let file = "main.lua";
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || {
            host.start(
                &declaring(name, &declared),
                may_send,
                &[Script { file, source }],
            )
        })
    }

    fn start(&mut self, source: &str) -> ResourceId {
        let started = self.started("phone", source);
        started.unwrap_or_else(|error| panic!("{error}"))
    }

    fn refusal(&mut self, source: &str) -> String {
        self.started("phone", source).expect_err(source).to_string()
    }

    /// Ticks, and returns what was logged.
    fn tick(&mut self) -> Vec<String> {
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || host.tick());
        let lines = self.lines.taken().into_iter();
        lines.map(|line| line.replace('\t', " ")).collect()
    }

    fn receive(&mut self, client: SessionId, message: &ControlMessage) -> Received {
        let ControlMessage::NetEvent {
            resource,
            event,
            payload,
        } = message
        else {
            panic!("{message:?}");
        };
        let (resource, event) = (ResourceId(*resource), EventId(*event));
        let host = &mut self.host;
        tracing::subscriber::with_default(self.lines.clone(), || {
            host.receive(client, resource, event, payload)
        })
    }
}

/// A server and one client, with the wire in between.
struct Pair {
    clock: Arc<VirtualClock>,
    server: Side,
    client: Side,
}

impl Pair {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let side = |host| Side {
            host,
            lines: Lines::default(),
        };
        let server = LuaHost::server(roomy(), clock.clone(), Arc::new(Nobody));
        let client = LuaHost::client(roomy(), clock.clone(), Arc::new(Nobody));
        let (server, client) = (side(server), side(client));
        let mut pair = Self {
            clock,
            server,
            client,
        };
        pair.server.host.join(ANN);
        pair
    }

    /// Takes what each side sent to the other one, and says what the server made of it.
    fn exchange(&mut self) -> Vec<Received> {
        self.clock.advance(33_333);
        for sent in self.server.host.take_outgoing() {
            if sent.to.clients().contains(&ANN) {
                self.client.host.hear(&travelled(&sent.message));
            }
        }
        let sent = self.client.host.take_outgoing().into_iter();
        let sent = sent.map(|sent| self.server.receive(ANN, &travelled(&sent.message)));
        sent.collect()
    }
}

fn travelled(message: &ControlMessage) -> ControlMessage {
    let mut frame = [0; 4096];
    let len = frame_control(message, &mut frame).expect("fits");
    read_control(&frame[..len]).expect("readable")
}

/// An event as a modified client writes it.
fn forged(resource: ResourceId, event: u32, payload: &[u8]) -> ControlMessage {
    ControlMessage::NetEvent {
        resource: resource.0,
        event,
        payload: payload.to_vec(),
    }
}

#[test]
fn an_event_goes_to_the_server_and_its_answer_comes_back() {
    let mut pair = Pair::new();
    pair.server.start(
        "RegisterNetEvent('phone:dial')
        AddEventHandler('phone:dial', function(call, source)
            print(source, call.number, call['target.id'])
            local receipt = TriggerClientEvent('phone:ring', source, { from = 'ann' })
            print(receipt.accepted, receipt.refused)
        end)",
    );
    pair.client.start(
        "RegisterNetEvent('phone:ring')
        AddEventHandler('phone:ring', function(call, source) print(call.from, source) end)
        SetTimeout(0, function()
            TriggerServerEvent('phone:dial', { number = 112, ['target.id'] = 8 })
        end)",
    );
    assert_eq!(pair.exchange(), []);
    assert_eq!(pair.client.tick(), [] as [&str; 0]);
    assert_eq!(pair.exchange(), [Received::Delivered]);
    let said = ["INFO 7 112 8 resource=phone", "INFO 1 0 resource=phone"];
    assert_eq!(pair.server.tick(), said);
    assert_eq!(pair.exchange(), []);
    assert_eq!(pair.client.tick(), ["INFO ann nil resource=phone"]);
}

#[test]
fn the_direction_and_the_declaration_hold_from_the_start() {
    let mut pair = Pair::new();
    let undeclared = "the manifest declares no net event `phone:hang`";
    let refusal = pair.server.refusal("RegisterNetEvent('phone:hang')");
    assert!(refusal.contains(undeclared), "{refusal}");
    let refusal = pair.server.refusal("RegisterNetEvent('phone:ring')");
    let other = "`phone:ring` is declared server_to_client: only the server sends it";
    assert!(refusal.contains(other), "{refusal}");
    let refusal = pair
        .client
        .refusal("AddEventHandler('phone:ring', function() end)");
    let forgotten = "resource `phone` handles the net event `phone:ring` and never calls \
                     RegisterNetEvent(\"phone:ring\")";
    assert_eq!(refusal, forgotten);

    // Whoever sends learns what is wrong.
    for (source, why) in [
        ("TriggerServerEvent('phone:ring', { from = 'x' })", other),
        ("TriggerServerEvent('phone:hang')", undeclared),
        (
            "TriggerServerEvent('phone:dial', { number = 1000 })",
            "phone:dial: number: number out of range",
        ),
        (
            "TriggerServerEvent('phone:dial', { number = 'ann' })",
            "phone:dial: number: expected",
        ),
        ("TriggerServerEvent('phone:dial')", "number: missing"),
        (
            "TriggerServerEvent('phone:dial', { number = 1 })",
            "the server does not run `phone`",
        ),
    ] {
        let refusal = pair.client.refusal(source);
        assert!(refusal.contains(why), "{source}: {refusal}");
    }
    assert_eq!(pair.client.host.take_outgoing(), []);
    let refusal = pair
        .server
        .refusal("TriggerClientEvent('phone:dial', nil, { number = 1 })");
    assert!(refusal.contains("only a client sends it"), "{refusal}");
}

/// Its own host would not let it.
#[test]
fn a_modified_client_gets_nothing_through() {
    let mut pair = Pair::new();
    let phone = pair.server.start(
        "RegisterNetEvent('phone:dial')
        AddEventHandler('phone:dial', function(call) print(call.number) end)",
    );
    let schema = Received::Refused(Violation::Schema);
    for (event, payload, logged) in [
        (1, &[][..], "phone event is declared the other way"),
        (9, &[], "no such event"),
        (0, &[1, 2, 3], "phone:dial"),
    ] {
        let event = forged(phone, event, payload);
        assert_eq!(pair.server.receive(ANN, &event), schema, "{logged}");
        pair.clock.advance(1_000_000);
    }
    let unknown = forged(ResourceId(phone.0 + 1), 0, &[]);
    assert_eq!(pair.server.receive(ANN, &unknown), schema);
    let lines = pair.server.tick();
    assert_eq!(lines.len(), 4, "{lines:#?}");
    assert!(lines.iter().all(|line| line.starts_with("WARN")));
    assert!(lines[2].contains("phone:dial"), "{}", lines[2]);

    // One who is not there, and an event for a resource that was there a moment ago.
    assert_eq!(pair.server.receive(BOB, &unknown), Received::Dropped);
    assert!(pair.server.host.stop(phone));
    let late = forged(phone, 0, &[]);
    assert_eq!(pair.server.receive(ANN, &late), Received::Dropped);
}

#[test]
fn a_payload_that_does_not_fit_is_logged_with_its_field() {
    let mut pair = Pair::new();
    let phone = pair.server.start("RegisterNetEvent('phone:dial')");
    // One field, `number`, of the wrong type.
    let mut client = Pair::new().client;
    let other = DECLARED.replace("u32:1..999", "string:1..8");
    let may_send = CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)]);
    let source = "SetTimeout(0, function() TriggerServerEvent('phone:dial', { number = 'x' }) end)";
    let file = "main.lua";
    let started = client.host.start(
        &declaring("phone", &other),
        may_send,
        &[Script { file, source }],
    );
    started.expect("it is a modified one");
    client.host.hear(&ControlMessage::ResourceStarted {
        resource: phone.0,
        name: "phone".to_owned(),
    });
    client.tick();
    let sent = client.host.take_outgoing();
    let [event] = &sent[..] else {
        panic!("{sent:?}");
    };
    let received = pair.server.receive(ANN, &event.message);
    assert_eq!(received, Received::Refused(Violation::Schema));
    let lines = pair.server.tick();
    let [line] = &lines[..] else {
        panic!("{lines:?}");
    };
    for part in ["phone:dial", "field `number`: wrong type", "session=7"] {
        assert!(line.contains(part), "{line}");
    }
}

#[test]
fn a_flood_and_a_fuzzer_have_to_go() {
    for (payload, violation, passed) in [
        // Eight events fit in the burst.
        (None, Violation::Rate, 8),
        (Some(vec![0xFF; 9]), Violation::Schema, 0),
    ] {
        let mut pair = Pair::new();
        let phone = pair.server.start(
            "RegisterNetEvent('phone:dial')
            AddEventHandler('phone:dial', function() end)",
        );
        pair.client.start(
            "SetTimeout(0, function() TriggerServerEvent('phone:dial', { number = 1 }) end)",
        );
        pair.exchange();
        pair.client.tick();
        let sent = pair.client.host.take_outgoing();
        let honest = sent[0].message.clone();
        let event = payload.map_or(honest, |payload| forged(phone, 0, &payload));

        // The buckets do not refill: no time passes.
        for _ in 0..passed {
            assert_eq!(pair.server.receive(ANN, &event), Received::Delivered);
        }
        let limit = match violation {
            Violation::Rate => 64,
            Violation::Schema => 16,
        };
        // A payload is looked at only while the bucket has something left.
        let mut refused = Vec::new();
        while !matches!(refused.last(), Some(Received::Disconnect(_))) {
            // Slow enough for the bucket, and fast enough for the window.
            if violation == Violation::Schema {
                pair.clock.advance(250_000);
            }
            refused.push(pair.server.receive(ANN, &event));
            assert!(refused.len() <= limit, "{violation:?}");
        }
        assert_eq!(refused.len(), limit);
        assert_eq!(refused.last(), Some(&Received::Disconnect(violation)));
        assert_eq!(refused[0], Received::Refused(violation));
        let lines = pair.server.tick();
        let lines = lines.iter().filter(|line| line.starts_with("WARN")).count();
        assert!(lines <= limit / 4 + 1, "{lines} lines, one per second");
    }
}

/// What it does within its limits never adds up.
#[test]
fn violations_far_apart_are_forgiven() {
    let mut pair = Pair::new();
    let phone = pair.server.start("RegisterNetEvent('phone:dial')");
    for _ in 0..40 {
        pair.clock.advance(4_000_000);
        let received = pair.server.receive(ANN, &forged(phone, 0, &[0xFF]));
        assert_eq!(received, Received::Refused(Violation::Schema));
    }
}

#[test]
fn both_ends_keep_to_the_declared_rate() {
    let mut pair = Pair::new();
    pair.server.start(
        "RegisterNetEvent('phone:dial')
        AddEventHandler('phone:dial', function(call) print('got', call.number) end)
        SetTimeout(100, function()
            local accepted, refused = 0, 0
            for _ = 1, 10 do
                local receipt = TriggerClientEvent('phone:ring', nil, { from = 'x' })
                accepted += receipt.accepted
                refused += receipt.refused
            end
            print(accepted, refused, TriggerClientEvent('phone:ring', 99, { from = 'x' }).refused)
        end)",
    );
    pair.client.start(
        "SetTimeout(0, function()
            for number = 1, 10 do
                local sent, why = pcall(TriggerServerEvent, 'phone:dial', { number = number })
                if not sent then print(number, why) break end
            end
        end)",
    );
    pair.exchange();
    let lines = pair.client.tick();
    let [line] = &lines[..] else {
        panic!("{lines:?}");
    };
    let why = "9 rate-limited: `phone:dial` is sent more often than the manifest declares";
    assert!(line.contains(why), "{line}");
    // The server agrees with all that the client let through.
    assert_eq!(pair.exchange(), [Received::Delivered; 8]);
    assert_eq!(pair.server.tick().len(), 8);
    pair.server.host.join(BOB);
    pair.exchange();
    pair.exchange();
    assert_eq!(pair.server.tick(), ["INFO 16 4 1 resource=phone"]);
}

/// The client hears nothing of it: that would tell an attacker what the server does.
#[test]
fn an_error_of_a_handler_stays_on_its_side() {
    let mut pair = Pair::new();
    pair.server.start(
        "RegisterNetEvent('phone:dial')
        AddEventHandler('phone:dial', function() error('broken') end)
        AddEventHandler('phone:dial', function() print('the next one') end)",
    );
    pair.client
        .start("SetTimeout(0, function() TriggerServerEvent('phone:dial', { number = 1 }) end)");
    pair.exchange();
    pair.client.tick();
    pair.client.host.take_errors();
    assert_eq!(pair.exchange(), [Received::Delivered]);
    let lines = pair.server.tick();
    assert!(
        lines.contains(&"INFO the next one resource=phone".to_owned()),
        "{lines:?}"
    );
    let errors = pair.server.host.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(errors[0].message.contains("broken"), "{}", errors[0]);
    assert_eq!(pair.server.host.take_outgoing(), []);
    assert_eq!(pair.client.host.take_errors(), []);
}

#[test]
fn a_client_that_leaves_takes_only_itself_off_a_broadcast() {
    let mut pair = Pair::new();
    pair.server.host.join(BOB);
    pair.server
        .start("TriggerClientEvent('phone:ring', nil, { from = 'ann' })");
    pair.server.host.leave(BOB);
    let sent = pair.server.host.take_outgoing();
    assert!(sent.iter().all(|it| it.to.clients() == [ANN]), "{sent:?}");
    let event = |it: &Outgoing| matches!(it.message, ControlMessage::NetEvent { .. });
    assert!(sent.iter().any(event), "{sent:?}");
}

#[test]
fn clients_know_the_resources_that_have_net_events() {
    let mut pair = Pair::new();
    let told = |pair: &mut Pair| {
        let sent = pair.server.host.take_outgoing().into_iter();
        let sent = sent.flat_map(|sent| {
            let clients = sent.to.clients().to_vec();
            clients
                .into_iter()
                .map(move |to| (to.0, sent.message.clone()))
        });
        sent.collect::<Vec<_>>()
    };
    let started = |resource: ResourceId, name: &str| ControlMessage::ResourceStarted {
        resource: resource.0,
        name: name.to_owned(),
    };
    let phone = pair.server.start("");
    let silent = declaring("silent", "");
    let silent = pair
        .server
        .host
        .start(&silent, CapabilitySet::default(), &[]);
    silent.expect("it runs");
    assert_eq!(told(&mut pair), [(7, started(phone, "phone"))]);

    let bank = pair.server.started("bank", "").expect("it runs");
    pair.server.host.join(BOB);
    let expected = [
        (7, started(bank, "bank")),
        (8, started(phone, "phone")),
        (8, started(bank, "bank")),
    ];
    assert_eq!(told(&mut pair), expected);

    pair.server.host.leave(ANN);
    pair.server.host.stop(phone);
    let stopped = ControlMessage::ResourceStopped { resource: phone.0 };
    assert_eq!(told(&mut pair), [(8, stopped)]);
}
