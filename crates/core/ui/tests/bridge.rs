//! What passes between a script and its page, and what does not.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sixm_telemetry::MonotonicUs;
use sixm_ui::bridge::route::MAX_OPEN;
use sixm_ui::bridge::{ENVELOPE_VERSION, Kind, MAX_DEPTH};
use sixm_ui::{
    Bridge, CallbackError, CallbackName, Envelope, MockBackend, PageDescriptor, PageId,
    RecordedCall, Reply, UiBackend, UiConfig, UiEvent,
};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const HUD: PageId = PageId::new(1);
const PHONE: PageId = PageId::new(2);
const START: MonotonicUs = MonotonicUs(0);

fn descriptor(resource: &str) -> PageDescriptor {
    let callbacks = ["close", "send"].map(|name| CallbackName::new(name).expect("a name"));
    let files = vec!["ui/index.html".to_owned()];
    PageDescriptor::new(resource, "ui/index.html", files, callbacks.into(), false).expect("valid")
}

/// Two resources with a page.
fn bridge() -> Bridge {
    let mut bridge = Bridge::new(&UiConfig::default());
    for (page, resource) in [(HUD, "hud"), (PHONE, "phone")] {
        assert!(bridge.open(page, &descriptor(resource), START).is_empty());
    }
    bridge
}

fn seconds(seconds: f64) -> MonotonicUs {
    MonotonicUs((seconds * 1e6) as i64)
}

fn close(bridge: &mut Bridge, resource: &str, now: MonotonicUs) -> Result<u32, CallbackError> {
    let host = format!("{resource}.sixm");
    match bridge.call(&Envelope::from_request(&host, "close", b"{}"), now)? {
        UiEvent::Callback { seq, .. } => Ok(seq),
        other => panic!("{other:?}"),
    }
}

fn body(reply: &Reply) -> Value {
    serde_json::from_slice(&reply.body).expect("JSON")
}

fn error(seq: u32, code: &str) -> Value {
    let body = sixm_ui::bridge::reply(seq, Err(CallbackError::Busy));
    let mut body: Value = serde_json::from_slice(&body).expect("JSON");
    body["error"]["code"] = code.into();
    body["error"]
        .as_object_mut()
        .expect("an object")
        .remove("message");
    body
}

fn without_message(mut body: Value) -> Value {
    let error = body["error"].as_object_mut().expect("an error");
    assert!(error.remove("message").is_some_and(|it| it.is_string()));
    body
}

#[test]
fn a_message_and_its_answer_have_an_envelope() {
    let mut bridge = bridge();
    let payload = "{\"health\": 80, \"text\": \"\\\"é\\\"\"}".as_bytes();
    let message = Envelope::from_script("hud", payload);
    let sent = bridge.send(&message, START).expect("it passes");
    let sent: Value = serde_json::from_slice(&sent).expect("JSON");
    let payload = json!({ "health": 80, "text": "\"é\"" });
    let expected =
        json!({ "v": 1, "seq": 1, "resource": "hud", "kind": "send", "payload": payload });
    assert_eq!(sent, expected);

    let call = Envelope::from_request("hud.sixm", "send", br#"{ "to": "ann" }"#);
    let event = bridge.call(&call, START).expect("it passes");
    let UiEvent::Callback {
        page,
        seq,
        name,
        payload,
    } = event
    else {
        panic!("{event:?}");
    };
    // One count for both ways, and one for each resource.
    assert_eq!((page, seq, name.as_str()), (HUD, 2, "send"));
    assert_eq!(payload.as_bytes(), br#"{ "to": "ann" }"#);
    assert_eq!(close(&mut bridge, "phone", START), Ok(1));

    let reply = bridge
        .complete(HUD, 2, Ok(b"true"))
        .expect("the page waits");
    assert_eq!(
        body(&reply),
        json!({ "v": 1, "seq": 2, "ok": true, "payload": true })
    );
    assert_eq!(bridge.complete(HUD, 2, Ok(b"true")), None, "once");
    assert_eq!(bridge.complete(PHONE, 7, Ok(b"true")), None, "never asked");
}

#[test]
fn what_is_wrong_does_not_pass() {
    let deep = |levels: u32| "[".repeat(levels as usize) + &"]".repeat(levels as usize);
    let (deepest, too_deep) = (deep(MAX_DEPTH), deep(MAX_DEPTH + 1));
    let long = |bytes: usize| format!("\"{}\"", "a".repeat(bytes - 2));
    let (longest, too_long) = (long(65_536), long(65_537));
    let call = Envelope::from_request("hud.sixm", "close", b"{}");
    let with = |payload: &'static str| Envelope {
        payload: payload.as_bytes(),
        ..call
    };
    let invalid = |why| Err(CallbackError::InvalidPayload(why));
    for (message, expected) in [
        (call, Ok(())),
        (with("{\"resource\": \"hud\"}"), Ok(())),
        (
            with("{\"inside\": {\"seq\": 4, \"resource\": \"phone\"}}"),
            Ok(()),
        ),
        (
            Envelope {
                payload: deepest.as_bytes(),
                ..call
            },
            Ok(()),
        ),
        (
            Envelope {
                payload: longest.as_bytes(),
                ..call
            },
            Ok(()),
        ),
        (
            Envelope {
                version: ENVELOPE_VERSION + 1,
                ..call
            },
            invalid("another version of the envelope"),
        ),
        (
            Envelope {
                kind: Kind::Send,
                ..call
            },
            invalid("the wrong direction"),
        ),
        (
            Envelope { name: None, ..call },
            invalid("the wrong direction"),
        ),
        (
            Envelope {
                payload: too_long.as_bytes(),
                ..call
            },
            invalid("the message is too long"),
        ),
        (
            Envelope {
                payload: too_deep.as_bytes(),
                ..call
            },
            invalid("deeper than 32 levels"),
        ),
        (with("{\"x\": NaN}"), invalid("not JSON")),
        (with("{\"x\": -Infinity}"), invalid("a number that is none")),
        (with("{\"x\": 1"), invalid("cut off")),
        (with(""), invalid("cut off")),
        // Nobody rides the call of somebody else.
        (
            with("{\"resource\": \"phone\"}"),
            invalid("the name of another resource"),
        ),
        (
            with("{\"resource\": null}"),
            invalid("the name of another resource"),
        ),
        (
            with("{\"seq\": 1}"),
            invalid("a page does not number its calls"),
        ),
        (
            Envelope {
                name: Some("open"),
                ..call
            },
            Err(CallbackError::UnknownCallback),
        ),
        (
            Envelope {
                name: Some("../close"),
                ..call
            },
            Err(CallbackError::UnknownCallback),
        ),
        (
            Envelope {
                name: Some(""),
                ..call
            },
            Err(CallbackError::UnknownCallback),
        ),
        (
            Envelope::from_request("map.sixm", "close", b"{}"),
            Err(CallbackError::ResourceStopped),
        ),
        (
            Envelope::from_request("hud.sixm.example.com", "close", b"{}"),
            Err(CallbackError::ResourceStopped),
        ),
        (
            Envelope::from_request("app.sixm", "close", b"{}"),
            Err(CallbackError::ResourceStopped),
        ),
    ] {
        let passed = bridge().call(&message, START).map(|_| ());
        assert_eq!(passed, expected, "{:.80}", format!("{message:?}"));
    }
    // A script is held to the same, and has no name to call.
    let send = Envelope::from_script("hud", b"{\"seq\": 1, \"resource\": \"phone\"}");
    assert!(bridge().send(&send, START).is_ok());
    assert_eq!(
        bridge().send(&call, START).map(drop),
        invalid("the wrong direction")
    );
    let nan = Envelope::from_script("hud", b"{\"x\":NaN}");
    assert_eq!(bridge().send(&nan, START).map(drop), invalid("not JSON"));
}

#[test]
fn a_second_has_sixty_messages_and_thirty_callbacks() {
    let mut bridge = bridge();
    let hud = Envelope::from_script("hud", b"{}");
    for number in 1..=60 {
        assert!(bridge.send(&hud, START).is_ok(), "{number}");
    }
    assert_eq!(bridge.send(&hud, START), Err(CallbackError::RateLimited));
    for number in 1..=30 {
        assert!(close(&mut bridge, "hud", START).is_ok(), "{number}");
    }
    assert_eq!(
        close(&mut bridge, "hud", START),
        Err(CallbackError::RateLimited)
    );
    assert_eq!(bridge.dropped(HUD), 2);
    // What one resource uses up is not what the other one has.
    let phone = Envelope::from_script("phone", b"{}");
    assert!(bridge.send(&phone, START).is_ok());
    assert!(close(&mut bridge, "phone", START).is_ok());
    assert_eq!(bridge.dropped(PHONE), 0);
    // Bytes have a limit of their own: 512 KiB one way, 256 KiB the other.
    let large = format!("\"{}\"", "a".repeat(65_534));
    let later = seconds(2.0);
    let sent = (0..60).filter(|_| {
        let message = Envelope::from_script("hud", large.as_bytes());
        bridge.send(&message, later).is_ok()
    });
    assert_eq!(sent.count(), 8);
    let called = (0..30).filter(|_| {
        let message = Envelope::from_request("hud.sixm", "send", large.as_bytes());
        bridge.call(&message, later).is_ok()
    });
    assert_eq!(called.count(), 4);
}

#[test]
fn sixty_four_callbacks_wait_and_each_for_five_seconds() {
    let mut bridge = bridge();
    let mut asked = 0;
    for second in 0..3 {
        for _ in 0..30 {
            match close(&mut bridge, "hud", seconds(second.into())) {
                Ok(_) => asked += 1,
                Err(error) => assert_eq!((asked, error), (MAX_OPEN, CallbackError::Busy)),
            }
        }
    }
    assert_eq!(asked, MAX_OPEN);
    // One answer makes room for one more.
    assert!(
        bridge
            .complete(HUD, 1, Err(CallbackError::HandlerError))
            .is_some()
    );
    assert_eq!(close(&mut bridge, "hud", seconds(3.0)), Ok(65));
    let mut replies = Vec::new();
    bridge.expire(seconds(4.999), &mut replies);
    assert!(replies.is_empty());
    bridge.expire(seconds(5.0), &mut replies);
    assert_eq!(
        replies.len(),
        29,
        "those of the first second, without the answered one"
    );
    assert_eq!(without_message(body(&replies[0])), error(2, "busy"));
    assert_eq!(bridge.complete(HUD, 2, Ok(b"1")), None, "too late");
}

#[test]
fn a_restart_answers_what_is_open_and_counts_from_one() {
    let mut bridge = bridge();
    assert_eq!(close(&mut bridge, "hud", START), Ok(1));
    assert_eq!(close(&mut bridge, "hud", START), Ok(2));
    let again = PageId::new(3);
    let left = bridge.open(again, &descriptor("hud"), START);
    let codes: Vec<_> = left.iter().map(|it| without_message(body(it))).collect();
    let stopped = |seq| error(seq, "resource_stopped");
    assert_eq!(codes, [stopped(1), stopped(2)]);
    assert!(left.iter().all(|it| it.page == HUD));
    // The same number again, and it is another call.
    assert_eq!(close(&mut bridge, "hud", START), Ok(1));
    assert_eq!(bridge.complete(HUD, 1, Ok(b"1")), None);
    assert!(bridge.complete(again, 1, Ok(b"1")).is_some());

    assert_eq!(close(&mut bridge, "phone", START), Ok(1));
    assert_eq!(bridge.close(PHONE).len(), 1);
    assert_eq!(
        close(&mut bridge, "phone", START),
        Err(CallbackError::ResourceStopped)
    );
}

#[test]
fn an_answer_that_a_page_cannot_read_is_none() {
    let mut bridge = bridge();
    let long = format!("\"{}\"", "a".repeat(65_535));
    for (index, answer) in [&b"nil"[..], b"", b"{\"x\": NaN}", long.as_bytes()]
        .iter()
        .enumerate()
    {
        let seq = close(&mut bridge, "hud", START).expect("it passes");
        assert_eq!(seq as usize, index + 1);
        let reply = bridge
            .complete(HUD, seq, Ok(answer))
            .expect("the page waits");
        assert_eq!(without_message(body(&reply)), error(seq, "handler_error"));
    }
}

#[derive(Clone, Default)]
struct Lines(Arc<Mutex<u32>>);

impl Subscriber for Lines {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, _: &Event<'_>) {
        *self.0.lock().expect("a count") += 1;
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn a_flood_is_told_once_and_logged_once_a_second() {
    // In place before anything logs: a line nobody wanted once is not asked for again.
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(lines.clone());
    tracing::callsite::rebuild_interest_cache();
    let mut bridge = bridge();
    for _ in 0..60 + 59 {
        let _ = bridge.send(&Envelope::from_script("hud", b"{}"), START);
    }
    assert!(bridge.take_overloaded().is_empty());
    for tick in 0..300 {
        for _ in 0..10 {
            let _ = bridge.send(
                &Envelope::from_script("hud", b"{}"),
                MonotonicUs(tick * 10_000),
            );
        }
    }
    assert_eq!(bridge.take_overloaded(), [HUD]);
    assert_eq!(*lines.0.lock().expect("a count"), 3, "in three seconds");
    assert!(bridge.dropped(HUD) > 2_000);
}

/// The bridge with a page that is not there: what M7-007 does in every frame.
#[test]
fn a_backend_gets_the_envelope_and_the_replies() {
    let (mut bridge, mut backend) = (bridge(), MockBackend::new());
    let sent = bridge
        .send(&Envelope::from_script("hud", b"[1]"), START)
        .expect("it passes");
    backend.send_message(HUD, &sent).expect("a page");
    let call = Envelope::from_request("hud.sixm", "close", b"{}");
    backend.push_event(bridge.call(&call, START).expect("it passes"));

    let mut events = Vec::new();
    backend.drain_events(&mut events).expect("events");
    let [UiEvent::Callback { page, seq, .. }] = events[..] else {
        panic!("{events:?}");
    };
    let reply = bridge
        .complete(page, seq, Ok(b"\"done\""))
        .expect("the page waits");
    backend
        .reply(reply.page, reply.seq, &reply.body)
        .expect("a page");
    let bodies: Vec<_> = backend
        .calls()
        .iter()
        .filter_map(|call| match call {
            RecordedCall::SendMessage { payload, .. } => Some(payload),
            RecordedCall::Reply { body, .. } => Some(body),
            _ => None,
        })
        .map(|body| String::from_utf8_lossy(body).into_owned())
        .collect();
    let expected = [
        "{\"v\":1,\"seq\":1,\"resource\":\"hud\",\"kind\":\"send\",\"payload\":[1]}",
        "{\"v\":1,\"seq\":2,\"ok\":true,\"payload\":\"done\"}",
    ];
    assert_eq!(bodies, expected);
}
