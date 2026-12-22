//! Net events between the real server, with a package, and clients over QUIC (scripting.md §10.1).

mod common;

use common::client::Client;
use common::{Server, write};
use sixm_net::handshake::CLOSE_VALIDATION;
use sixm_proto::ControlMessage;
use sixm_security::{
    Direction, EventDeclaration, EventSchema, Field, FieldType, IntKind, IntRange, Limits, Value,
};

const EVENTS: &str = "
    capabilities = [\"net.trigger\"]

    [[events]]
    name = \"phone:dial\"
    direction = \"client_to_server\"
    rate = 4
    fields = { number = \"u32:1..999\" }

    [[events]]
    name = \"phone:ring\"
    direction = \"server_to_client\"
    rate = 4
    fields = { number = \"u32\" }
";
const SCRIPT: &str = "RegisterNetEvent('phone:dial')
    AddEventHandler('phone:dial', function(call, source)
        print('calls ' .. call.number .. ';')
        TriggerClientEvent('phone:ring', source, { number = call.number + 1 })
    end)";
/// Their place in the manifest.
const DIAL: u32 = 0;
const RING: u32 = 1;

/// `{ number = number }`, also where the manifest does not allow the number.
fn payload(number: i64) -> Vec<u8> {
    let any = FieldType::Int(IntRange::full(IntKind::U32));
    let fields = vec![Field::required("number", any)];
    let dial = EventDeclaration::new("phone:dial", Direction::ClientToServer, fields);
    let dial = EventSchema::declare(dial, &Limits::default()).expect("a schema");
    let payload = dial.encode(&[("number", Value::Int(number))]);
    payload.expect("it fits").as_bytes().to_vec()
}

/// The id the server gave to `phone`.
async fn phone(client: &mut Client) -> u32 {
    loop {
        if let ControlMessage::ResourceStarted { resource, name } = client.hear().await {
            assert_eq!(name, "phone");
            return resource;
        }
    }
}

fn dial(resource: u32, number: i64) -> ControlMessage {
    ControlMessage::NetEvent {
        resource,
        event: DIAL,
        payload: payload(number),
    }
}

/// The threads of the runtime send while the test waits for the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_reaches_the_handler_and_gets_no_further_than_it_may() {
    let mut server = Server::with("events", |folder| write(folder, "phone", EVENTS, SCRIPT));
    server.answers("ensure phone", "phone 1.0.0 started");
    let address = server.address();

    let mut ann = Client::join(&address, "ann").await;
    let phone = phone(&mut ann).await;
    ann.send(&dial(phone, 112)).await;
    let answer = loop {
        if let ControlMessage::NetEvent { event, payload, .. } = ann.hear().await {
            break (event, payload);
        }
    };
    assert_eq!(answer, (RING, payload(113)));
    server.logs("calls 112;");

    // What the schema does not allow, and more than the bucket of eight holds.
    ann.send(&dial(phone, 1000)).await;
    for number in 1..=20 {
        ann.send(&dial(phone, number)).await;
    }
    let log = server.logs("too many");
    let refused: Vec<_> = (log.lines())
        .filter(|line| line.contains("net event refused"))
        .collect();
    assert!(refused.iter().all(|line| line.contains("phone:dial")));
    assert!(refused[0].contains("field `number`"), "{refused:?}");
    let log = server.logs("calls 5;");
    for never in ["calls 1000;", "calls 20;"] {
        assert!(!log.contains(never), "{never} in {log}");
    }

    // Nobody told it of this one. The sixteenth time is the last.
    let mut bob = Client::join(&address, "bob").await;
    for _ in 0..16 {
        bob.send(&dial(phone + 1, 112)).await;
    }
    let expected = (CLOSE_VALIDATION, "event schema violations".to_owned());
    assert_eq!(bob.ended().await, expected);
    server.logs("the client was told of no resource");
}
