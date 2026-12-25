//! The single-player world around a session (game-adapter.md §14.1).
//!
//! A program of its own: a test beside it could register the log line while this one installs its
//! subscriber, and then the line would stay off.

mod scene;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use scene::NOWHERE;
use sixm_client_core::{ClientFrame, Held, queues};
use sixm_common::EntityId;
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, ModelKey};
use sixm_proto::control::EntityKind;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, Welcome};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

#[derive(Clone, Default)]
struct Warnings(Arc<AtomicU32>);

impl Subscriber for Warnings {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() == Level::WARN
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, _: &Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn a_slot_the_build_lacks_is_logged_once_and_stays_visible() {
    let warnings = Warnings::default();
    let _guard = tracing::subscriber::set_default(warnings.clone());
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
    let game = FakeGame::new(Arc::clone(&clock), ModelKey(7), NOWHERE);
    game.cannot_suppress("autosave");
    let welcome = Welcome {
        session: 1,
        server_tick: 0,
        tick_hz: 30,
        snapshot_hz: 20,
        n_ped: 64,
        n_vehicle: 16,
        interp_delay_ms: 100,
        datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
        routing_bucket: 0,
    };
    let (mut net, mut queues) = queues(Registry::new().counter("dropped").expect("new"));
    let other = ControlMessage::EntitySpawned {
        entity: EntityId::new(3, 1).expect("an id").bits(),
        kind: EntityKind::Ped,
        model: 7,
    };
    assert!(net.message(MonotonicUs(0), other));
    let mut frame = ClientFrame::new(&welcome, Arc::clone(&clock), clock);
    assert!(!frame.suppression_unavailable());
    for _ in 0..3 {
        game.advance();
        let shown: &dyn Game = &game;
        frame.advance(Some(shown), &Held::default(), &mut queues);
    }
    assert!(frame.suppression_unavailable());
    assert_eq!(warnings.0.load(Ordering::Relaxed), 1);
    // The world was held off when only the player's ped was there.
    assert_eq!(game.suppression().held, 3);
    assert_eq!(game.suppression().entities_before, 1);
}
