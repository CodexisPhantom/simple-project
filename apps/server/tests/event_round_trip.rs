//! Net events between the real server, with a package, and clients over QUIC (scripting.md §10.1).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Server, write};
use sixm_net::handshake::{CLOSE_VALIDATION, join};
use sixm_net::{
    CertificateVerifier, Closed, ConnectionLike, NetConfig, QuinnConnection, QuinnTransport,
    Stream, Transport,
};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, Hello, PINNED_BITCODE_WIRE, PROTOCOL, alpn, read_control};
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

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// A client without the event layer of an honest one, so that nothing holds it back.
struct Client {
    conn: QuinnConnection,
    stream: Stream,
    /// The id of `phone`, as the server told it.
    phone: u32,
}

impl Client {
    async fn join(address: &str, name: &str) -> Self {
        let transport = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate));
        let address = address.parse().expect("an address");
        let conn = transport.expect("client").connect(address, alpn()).await;
        let conn = conn.expect("connect");
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: Some(name.to_owned()),
            ticket: None,
        };
        let joined = join(&conn, &hello, Duration::from_secs(5)).await;
        let mut client = Self {
            conn,
            stream: joined.expect("joined").stream,
            phone: 0,
        };
        client.phone = loop {
            if let ControlMessage::ResourceStarted { resource, name } = client.hear().await {
                assert_eq!(name, "phone");
                break resource;
            }
        };
        client
    }

    async fn hear(&mut self) -> ControlMessage {
        let mut frame = [0; MAX_CONTROL_FRAME];
        let read =
            tokio::time::timeout(Duration::from_secs(10), self.stream.read_frame(&mut frame));
        let len = read.await.expect("a message in time").expect("read");
        read_control(&frame[..len]).expect("control message")
    }

    async fn send(&mut self, resource: u32, number: i64) {
        let message = ControlMessage::NetEvent {
            resource,
            event: DIAL,
            payload: payload(number),
        };
        self.stream.write_control(&message).await.expect("sent");
    }
}

/// `{ number = number }`, also where the manifest does not allow the number.
fn payload(number: i64) -> Vec<u8> {
    let any = FieldType::Int(IntRange::full(IntKind::U32));
    let fields = vec![Field::required("number", any)];
    let dial = EventDeclaration::new("phone:dial", Direction::ClientToServer, fields);
    let dial = EventSchema::declare(dial, &Limits::default()).expect("a schema");
    let payload = dial.encode(&[("number", Value::Int(number))]);
    payload.expect("it fits").as_bytes().to_vec()
}

/// The address in the line `listening` of the log.
fn address(server: &Server) -> String {
    let log = server.logs("listening");
    let at = log.find("127.0.0.1:").expect("its address");
    let digits = log[at..].split(|it: char| !it.is_ascii_digit() && !".:".contains(it));
    digits.into_iter().next().expect("a word").to_owned()
}

/// The threads of the runtime send while the test waits for the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_reaches_the_handler_and_gets_no_further_than_it_may() {
    let mut server = Server::with("events", |folder| write(folder, "phone", EVENTS, SCRIPT));
    server.answers("ensure phone", "phone 1.0.0 started");
    let address = address(&server);

    let mut ann = Client::join(&address, "ann").await;
    ann.send(ann.phone, 112).await;
    let answer = loop {
        if let ControlMessage::NetEvent { event, payload, .. } = ann.hear().await {
            break (event, payload);
        }
    };
    assert_eq!(answer, (RING, payload(113)));
    server.logs("calls 112;");

    // What the schema does not allow, and more than the bucket of eight holds.
    ann.send(ann.phone, 1000).await;
    for number in 1..=20 {
        ann.send(ann.phone, number).await;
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
        bob.send(bob.phone + 1, 112).await;
    }
    let closed = tokio::time::timeout(Duration::from_secs(10), bob.conn.closed()).await;
    let expected = Closed::ByPeer {
        code: CLOSE_VALIDATION.into(),
        reason: "event schema violations".to_owned(),
    };
    assert_eq!(closed.expect("the server ends it"), expected);
    server.logs("the client was told of no resource");
}
