//! What a flood of messages leaves in the log.
//!
//! A program of its own: a test beside it could register the log line while this one installs its
//! subscriber, and then the line would stay off.

use std::sync::{Arc, Mutex};

use sixm_telemetry::MonotonicUs;
use sixm_ui::{Bridge, Envelope, PageDescriptor, PageId, UiConfig};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const HUD: PageId = PageId::new(1);
const START: MonotonicUs = MonotonicUs(0);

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
    let lines = Lines::default();
    let _guard = tracing::subscriber::set_default(lines.clone());
    let page = PageDescriptor::new(
        "hud",
        "ui/index.html",
        vec!["ui/index.html".to_owned()],
        vec![],
        false,
    );
    let mut bridge = Bridge::new(&UiConfig::default());
    let closed = bridge.open(HUD, &page.expect("valid"), START);
    assert!(closed.is_empty());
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
