//! Session admission and per-IP connection bucket tests.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU32;
use std::sync::Arc;

use sixm_net::auth::{DevAuth, VerifiedIdentity};
use sixm_net::{
    AdmissionPolicy, CONNECTIONS_PER_MINUTE_PER_IP, ConnectionRefusal, NetConfig, Rejection,
    SessionRegistry,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, REJECT_CAPACITY, Reject, RejectCode};
use sixm_telemetry::{Clock, VirtualClock};
use sixm_world::{EntityKind, World};

const US_PER_SECOND: i64 = 1_000_000;

struct FixedPolicy {
    limit: Option<usize>,
}

impl AdmissionPolicy for FixedPolicy {
    fn capacity(&self) -> Option<usize> {
        self.limit
    }

    fn admit(&self, _: &VerifiedIdentity, players: usize) -> Result<(), Rejection> {
        if let Some(limit) = self.limit
            && players >= limit
        {
            let limit = u16::try_from(limit).unwrap_or(u16::MAX);
            return Err(Rejection::Capacity { limit });
        }
        Ok(())
    }
}

fn registry(limit: Option<usize>, clock: Arc<dyn Clock>) -> SessionRegistry {
    SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth),
        Box::new(FixedPolicy { limit }),
        clock,
    )
}

fn hello(index: u32) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0,
        dev_name: Some(format!("bot-{index}")),
        ticket: None,
    }
}

fn peer(ip: Ipv4Addr, port: u16) -> SocketAddr {
    SocketAddr::from((ip, port))
}

#[test]
fn nine_bots_give_eight_sessions_one_capacity_reject_and_no_entity() {
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), clock);
    let mut world = World::new();

    for index in 1..=8u32 {
        let ip = Ipv4Addr::new(10, 0, 0, index as u8);
        let address = peer(ip, 30210);
        let admission = sessions
            .try_admit(&hello(index), address)
            .expect("one of the first eight joins is admitted");
        world
            .spawn(EntityKind::Ped, 0, [0.0; 3], 0.0, 0)
            .expect("world has room");
        assert_eq!(admission.session.id.0, index);
    }
    assert_eq!(sessions.len(), 8);
    assert_eq!(world.live_count(), 8);

    let ninth_peer = peer(Ipv4Addr::new(10, 0, 0, 9), 30210);
    let rejection = sessions
        .try_admit(&hello(9), ninth_peer)
        .expect_err("ninth join refused");
    assert_eq!(rejection, Rejection::Capacity { limit: 8 });
    assert_eq!(rejection.reject_code(), RejectCode::Capacity);
    assert_eq!(rejection.wire_code(), REJECT_CAPACITY);
    assert_eq!(rejection.wire_code(), 0x11);

    let reject = Reject::new(
        rejection.reject_code(),
        PROTOCOL,
        PINNED_BITCODE_WIRE,
        8,
        PROTOCOL,
        PINNED_BITCODE_WIRE,
    );
    assert_eq!(reject.code, 0x11);
    assert_eq!(rejection.close_code(), 0x11);

    // No session or world entity was created by the refused join.
    assert_eq!(sessions.len(), 8);
    assert_eq!(world.live_count(), 8);
}

#[test]
fn eleventh_connection_from_one_ip_within_a_minute_is_refused_at_bucket() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), Arc::clone(&clock) as Arc<dyn Clock>);
    let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20));

    for index in 0..CONNECTIONS_PER_MINUTE_PER_IP {
        assert_eq!(sessions.check_join_rate(ip), Ok(()), "connection {index}");
    }

    assert!(
        matches!(
            sessions.check_join_rate(ip),
            Err(ConnectionRefusal::RateLimited { retry_after_us }) if retry_after_us > 0
        ),
        "eleventh connection in the same minute is refused at the bucket"
    );

    // One minute later the burst is available again.
    clock.advance(60 * US_PER_SECOND);
    assert_eq!(sessions.check_join_rate(ip), Ok(()));
}

#[test]
fn the_operator_sets_how_many_connections_one_ip_may_open() {
    let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 21));
    for rate in [3, 25] {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let config = NetConfig {
            connections_per_minute_per_ip: NonZeroU32::new(rate).expect("not zero"),
            ..NetConfig::default()
        };
        let mut sessions = SessionRegistry::new(
            config,
            Box::new(DevAuth),
            Box::new(FixedPolicy { limit: None }),
            Arc::clone(&clock) as Arc<dyn Clock>,
        );
        let mut let_in = || {
            (0..100)
                .filter(|_| sessions.check_join_rate(ip).is_ok())
                .count()
        };
        assert_eq!(let_in(), rate as usize);
        // Half a minute gives half of them back.
        clock.advance(30 * US_PER_SECOND);
        assert_eq!(let_in(), rate as usize / 2);
    }
}

#[test]
fn join_bucket_refill_is_exact_at_microsecond_granularity() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), Arc::clone(&clock) as Arc<dyn Clock>);
    let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
    for _ in 0..CONNECTIONS_PER_MINUTE_PER_IP {
        assert_eq!(sessions.check_join_rate(ip), Ok(()));
    }

    let retry_after_us = match sessions.check_join_rate(ip) {
        Err(ConnectionRefusal::RateLimited { retry_after_us }) => retry_after_us,
        other => panic!("expected rate limit refusal, got {other:?}"),
    };
    assert_eq!(retry_after_us, 6 * US_PER_SECOND);

    // One microsecond before the refill completes, the retry is one microsecond.
    clock.advance(6 * US_PER_SECOND - 1);
    assert_eq!(
        sessions.check_join_rate(ip),
        Err(ConnectionRefusal::RateLimited { retry_after_us: 1 })
    );

    // The next microsecond completes the token despite the earlier refusal.
    clock.advance(1);
    assert_eq!(sessions.check_join_rate(ip), Ok(()));
}

#[test]
fn join_bucket_sweep_drops_full_and_idle_buckets() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), Arc::clone(&clock) as Arc<dyn Clock>);
    let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));
    for _ in 0..CONNECTIONS_PER_MINUTE_PER_IP {
        assert_eq!(sessions.check_join_rate(ip), Ok(()));
    }
    assert_eq!(sessions.join_bucket_count(), 1);

    // Halfway through the refill window the bucket is not full: keep it.
    clock.advance(30 * US_PER_SECOND);
    let (swept, retained) = sessions.sweep();
    assert_eq!(swept, 0);
    assert_eq!(retained, 0);
    assert_eq!(sessions.join_bucket_count(), 1);

    // After a full minute the bucket is full and equals an absent entry.
    clock.advance(30 * US_PER_SECOND);
    let (swept, retained) = sessions.sweep();
    assert_eq!(swept, 1, "full bucket is dropped like an absent entry");
    assert_eq!(retained, 0);
    assert_eq!(sessions.join_bucket_count(), 0);
}

#[test]
fn admitted_session_is_unaffected_by_bucket_pressure() {
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), clock);

    let admitted_peer = peer(Ipv4Addr::new(10, 0, 9, 1), 30210);
    let admission = sessions
        .try_admit(&hello(1), admitted_peer)
        .expect("session admitted");
    let session_id = admission.session.id;
    assert_eq!(sessions.len(), 1);

    let noisy_ip = IpAddr::V4(Ipv4Addr::new(172, 16, 0, 5));
    for _ in 0..CONNECTIONS_PER_MINUTE_PER_IP {
        sessions
            .check_join_rate(noisy_ip)
            .expect("under the per-IP rate");
    }
    assert!(matches!(
        sessions.check_join_rate(noisy_ip),
        Err(ConnectionRefusal::RateLimited { .. })
    ));

    // Rate pressure never touches an already admitted session.
    assert_eq!(sessions.len(), 1);
    assert!(sessions.session(session_id).is_some());
    assert!(sessions.remove(session_id).is_some());
    assert!(sessions.session(session_id).is_none());
}

#[test]
fn retained_session_does_not_hold_a_player_slot_and_expires_after_30s() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), Arc::clone(&clock) as Arc<dyn Clock>);

    let mut ids = Vec::new();
    for index in 1..=8u8 {
        let address = peer(Ipv4Addr::new(10, 1, 0, index), 30210);
        let admission = sessions
            .try_admit(&hello(u32::from(index)), address)
            .expect("admitted");
        ids.push(admission.session.id);
    }
    assert_eq!(sessions.len(), 8);

    let ninth_peer = peer(Ipv4Addr::new(10, 1, 0, 9), 30210);
    assert_eq!(
        sessions.try_admit(&hello(9), ninth_peer),
        Err(Rejection::Capacity { limit: 8 })
    );

    // Disconnect one player: its slot is free immediately while state stays
    // retained for 30 s.
    let removed = sessions.remove(ids[0]).expect("session removed");
    assert_eq!(removed.id, ids[0]);
    assert_eq!(sessions.len(), 7);
    assert_eq!(sessions.retained_len(), 1);
    assert!(sessions.retained_session(ids[0]).is_some());

    let replacement = peer(Ipv4Addr::new(10, 1, 0, 10), 30210);
    assert!(
        sessions.try_admit(&hello(10), replacement).is_ok(),
        "retained session must not hold a slot"
    );
    assert_eq!(sessions.len(), 8);
    assert_eq!(sessions.retained_len(), 1);

    clock.advance(30 * US_PER_SECOND - 1);
    assert_eq!(sessions.sweep_retained(), 0);
    assert_eq!(sessions.retained_len(), 1);

    clock.advance(1);
    assert_eq!(sessions.sweep_retained(), 1);
    assert_eq!(sessions.retained_len(), 0);
    assert!(sessions.retained_session(ids[0]).is_none());
}

#[test]
fn a_player_who_comes_back_within_30s_is_the_same_one() {
    // Seconds away, the name it comes back with, and whether it is known.
    for (away_us, name, is_known) in [
        (5 * US_PER_SECOND, 1, true),
        (30 * US_PER_SECOND - 1, 1, true),
        (30 * US_PER_SECOND, 1, false),
        (5 * US_PER_SECOND, 2, false),
    ] {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let clock_of_registry = Arc::clone(&clock) as Arc<dyn Clock>;
        let mut sessions = registry(None, clock_of_registry);
        let join = |sessions: &mut SessionRegistry, name| {
            let address = peer(Ipv4Addr::LOCALHOST, 30210);
            sessions.try_admit(&hello(name), address).expect("admitted")
        };
        let first = join(&mut sessions, 1);
        assert_eq!(first.previous, None);
        sessions.remove(first.session.id);
        clock.advance(away_us);

        let second = join(&mut sessions, name);
        assert_ne!(second.session.id, first.session.id);
        assert_eq!(
            second.previous,
            is_known.then_some(first.session.id),
            "{away_us} µs away as {name}"
        );
        assert_eq!(second.session.player == first.session.player, is_known);

        // The old session went with it: nobody else can take it up.
        let third = join(&mut sessions, name);
        assert_eq!(third.previous, None);
        assert_ne!(third.session.player, second.session.player);
    }
}
