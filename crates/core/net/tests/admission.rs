//! Session admission, stub bounds and per-IP connection bucket tests.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use sixm_net::auth::{AdmissionMode, DevAuth};
use sixm_net::{
    AdmissionPolicy, ConnectionRefusal, MAX_STUBS_PER_IP, NetConfig, Rejection, SessionRegistry,
};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL, REJECT_CAPACITY, Reject, RejectCode};
use sixm_telemetry::{Clock, VirtualClock};
use sixm_world::{EntityKind, World};

const US_PER_SECOND: i64 = 1_000_000;

struct FixedPolicy {
    mode: AdmissionMode,
    limit: Option<usize>,
}

impl AdmissionPolicy for FixedPolicy {
    fn mode(&self) -> AdmissionMode {
        self.mode
    }

    fn capacity(&self) -> Option<usize> {
        self.limit
    }

    fn admit(&self, _hello: &Hello, players: usize) -> Result<(), Rejection> {
        if let Some(limit) = self.limit
            && players >= limit
        {
            let limit = u16::try_from(limit).unwrap_or(u16::MAX);
            return Err(Rejection::Capacity { limit });
        }
        Ok(())
    }
}

fn registry(limit: Option<usize>, mode: AdmissionMode, clock: Arc<dyn Clock>) -> SessionRegistry {
    SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(FixedPolicy { mode, limit }),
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
    let mut sessions = registry(Some(8), AdmissionMode::Developer, clock);
    let mut world = World::new();

    for index in 1..=8u32 {
        let ip = Ipv4Addr::new(10, 0, 0, index as u8);
        let address = peer(ip, 30210);
        sessions.open_stub(address).expect("stub accepted");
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
    assert_eq!(sessions.stub_count(), 0, "stubs freed on admission");

    let ninth_peer = peer(Ipv4Addr::new(10, 0, 0, 9), 30210);
    sessions.open_stub(ninth_peer).expect("ninth stub accepted");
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
    assert_eq!(sessions.stub_count(), 0, "stub freed on rejection");
}

#[test]
fn flood_of_10k_half_open_stubs_from_one_ip_never_exceeds_caps() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(
        Some(8),
        AdmissionMode::Developer,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    let ip = Ipv4Addr::new(203, 0, 113, 7);
    let mut max_per_ip = 0;
    let mut max_total = 0;

    for attempt in 0..10_000u32 {
        let address = peer(ip, 10_000 + (attempt % 50_000) as u16);
        let _ = sessions.open_stub(address);
        max_per_ip = max_per_ip.max(sessions.stub_count_for_ip(IpAddr::V4(ip)));
        max_total = max_total.max(sessions.stub_count());
        assert!(
            max_per_ip <= MAX_STUBS_PER_IP,
            "per-IP live stubs exceeded at attempt {attempt}"
        );
        assert!(
            sessions.stub_count() <= sessions.max_stubs(),
            "total live stubs exceeded 2 x capacity + 16 at attempt {attempt}"
        );
        clock.advance(US_PER_SECOND / 4);
    }

    assert_eq!(max_per_ip, 8, "the burst filled the per-IP cap");
    assert_eq!(sessions.max_stubs(), 2 * 8 + 16);
    assert!(max_total <= 32);
}

#[test]
fn eleventh_connection_from_one_ip_within_a_minute_is_refused_at_bucket() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(
        Some(8),
        AdmissionMode::Developer,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    let ip = Ipv4Addr::new(198, 51, 100, 20);

    // Ten connections, each closed before the next so the stub cap never
    // interferes; all ten consume the per-IP bucket.
    for index in 0..10u16 {
        let address = peer(ip, 40_000 + index);
        assert_eq!(sessions.open_stub(address), Ok(()), "connection {index}");
        assert!(sessions.close_stub(address));
    }

    let eleventh = peer(ip, 40_010);
    assert!(
        matches!(
            sessions.open_stub(eleventh),
            Err(ConnectionRefusal::RateLimited { retry_after_us }) if retry_after_us > 0
        ),
        "eleventh connection in the same minute is refused at the bucket"
    );
    assert_eq!(sessions.stub_count(), 0);

    // One minute later the burst is available again.
    clock.advance(60 * US_PER_SECOND);
    assert_eq!(sessions.open_stub(eleventh), Ok(()));
}

#[test]
fn expired_stubs_are_swept_at_the_five_second_timeout() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(
        Some(8),
        AdmissionMode::Developer,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    let ip = Ipv4Addr::new(192, 0, 2, 10);
    for index in 0..3u16 {
        sessions
            .open_stub(peer(ip, 50_000 + index))
            .expect("stub accepted");
    }
    assert_eq!(sessions.stub_count(), 3);

    clock.advance(5 * US_PER_SECOND - 1);
    assert_eq!(sessions.sweep_stubs(), 0);
    assert_eq!(sessions.stub_count(), 3);

    clock.advance(1);
    assert_eq!(sessions.sweep_stubs(), 3);
    assert_eq!(sessions.stub_count(), 0);
    assert_eq!(sessions.stub_count_for_ip(IpAddr::V4(ip)), 0);
}

#[test]
fn total_stub_cap_is_two_capacity_plus_sixteen_and_sessions_are_unaffected() {
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(Some(8), AdmissionMode::Developer, clock);

    // One admitted session before the stub pressure starts.
    let admitted_peer = peer(Ipv4Addr::new(10, 0, 9, 1), 30210);
    sessions.open_stub(admitted_peer).expect("admitted stub");
    let admission = sessions
        .try_admit(&hello(1), admitted_peer)
        .expect("session admitted");
    let session_id = admission.session.id;
    assert_eq!(sessions.len(), 1);

    assert_eq!(sessions.max_stubs(), 32);
    for ip_octet in 1..=4u8 {
        let ip = Ipv4Addr::new(172, 16, 0, ip_octet);
        for port in 0..8u16 {
            sessions
                .open_stub(peer(ip, 60_000 + port))
                .expect("stub under total cap");
        }
        assert_eq!(sessions.stub_count_for_ip(IpAddr::V4(ip)), MAX_STUBS_PER_IP);
    }
    assert_eq!(sessions.stub_count(), 32);

    let fifth_ip = peer(Ipv4Addr::new(172, 16, 0, 5), 60_000);
    assert_eq!(
        sessions.open_stub(fifth_ip),
        Err(ConnectionRefusal::TotalStubCap)
    );
    assert_eq!(sessions.stub_count(), 32);

    // Stub pressure never touches an already admitted session.
    assert_eq!(sessions.len(), 1);
    assert!(sessions.session(session_id).is_some());
    assert!(sessions.remove(session_id).is_some());
    assert!(sessions.session(session_id).is_none());
}

#[test]
fn retained_session_does_not_hold_a_player_slot_and_expires_after_30s() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let mut sessions = registry(
        Some(8),
        AdmissionMode::Developer,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );

    let mut ids = Vec::new();
    for index in 1..=8u8 {
        let address = peer(Ipv4Addr::new(10, 1, 0, index), 30210);
        sessions.open_stub(address).expect("stub");
        let admission = sessions
            .try_admit(&hello(u32::from(index)), address)
            .expect("admitted");
        ids.push(admission.session.id);
    }
    assert_eq!(sessions.len(), 8);

    let ninth_peer = peer(Ipv4Addr::new(10, 1, 0, 9), 30210);
    sessions.open_stub(ninth_peer).expect("stub");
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
    sessions.open_stub(replacement).expect("stub");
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
