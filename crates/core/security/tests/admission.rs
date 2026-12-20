//! Admission policy, dev auth and the redemption cache boundary tests.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use sixm_net::auth::{AdmissionMode, AuthRefusal, DevAuth, TokenVerifier, VerifiedIdentity};
use sixm_net::{NetConfig, Rejection, SessionRegistry};
use sixm_proto::{Hello, JOIN_TICKET_BYTES, PINNED_BITCODE_WIRE, PROTOCOL, REJECT_AUTH};
use sixm_security::admission::{
    AdmissionPolicy, AdmissionRefusal, LicenseCertificate, PlayerCount,
};
use sixm_security::redemption::{RedemptionCache, ReplayError};
use sixm_telemetry::{Clock, VirtualClock};

fn hello_with_name(name: &str) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0,
        dev_name: Some(name.to_owned()),
        ticket: None,
    }
}

fn hello_with_ticket() -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0,
        dev_name: None,
        ticket: Some(vec![0x5A; JOIN_TICKET_BYTES]),
    }
}

fn empty_hello() -> Hello {
    Hello {
        dev_name: None,
        ticket: None,
        ..hello_with_ticket()
    }
}

fn peer(last_octet: u8) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::new(10, 0, 0, last_octet), 30210))
}

fn new_clock() -> Arc<dyn Clock> {
    Arc::new(VirtualClock::new(0, 0))
}

/// A verifier that accepts any credential, used only to isolate the capacity
/// arithmetic of a licensed policy until M8 supplies the central verifier.
struct AcceptAll;

impl TokenVerifier for AcceptAll {
    fn verify(
        &self,
        _hello: &Hello,
        _mode: AdmissionMode,
    ) -> Result<VerifiedIdentity, AuthRefusal> {
        Ok(VerifiedIdentity {
            name: Some("verified-ticket".to_owned()),
            account: Some(7),
        })
    }
}

fn join(
    registry: &mut SessionRegistry,
    hello: &Hello,
    peer: SocketAddr,
) -> Result<sixm_net::Admission, Rejection> {
    registry.open_stub(peer).expect("accept-time gate admits");
    registry.try_admit(hello, peer)
}

#[test]
fn developer_mode_admits_eight_and_refuses_ninth_with_capacity_reason() {
    let policy = AdmissionPolicy::developer(8);
    assert_eq!(policy.capacity(), Some(8));
    assert_eq!(
        AdmissionPolicy::admit(&policy, &hello_with_name("bot"), PlayerCount::new(8)),
        Err(AdmissionRefusal::Capacity { limit: 8 })
    );

    let mut registry = SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(policy),
        new_clock(),
    );
    for index in 1..=8u8 {
        let hello = hello_with_name(&format!("bot-{index}"));
        assert!(
            join(&mut registry, &hello, peer(index)).is_ok(),
            "player {index} admitted"
        );
    }
    assert_eq!(registry.len(), 8);

    let ninth = join(&mut registry, &hello_with_name("bot-9"), peer(9));
    assert_eq!(ninth, Err(Rejection::Capacity { limit: 8 }));
    assert_eq!(ninth.unwrap_err().wire_code(), 0x11);
    assert_eq!(registry.len(), 8);
}

#[test]
fn raising_max_players_in_config_admits_the_ninth() {
    let policy = AdmissionPolicy::developer(9);
    assert_eq!(policy.capacity(), Some(9));
    let mut registry = SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(policy),
        new_clock(),
    );

    for index in 1..=9u8 {
        let hello = hello_with_name(&format!("bot-{index}"));
        assert!(
            join(&mut registry, &hello, peer(index)).is_ok(),
            "player {index} admitted"
        );
    }
    assert_eq!(registry.len(), 9);
    assert_eq!(
        join(&mut registry, &hello_with_name("bot-10"), peer(10)),
        Err(Rejection::Capacity { limit: 9 })
    );
}

#[test]
fn licensed_limit_comes_from_certificate_not_config() {
    let fake_certificate = LicenseCertificate::new(12);
    let policy =
        AdmissionPolicy::new(AdmissionMode::Licensed, 8).with_certificate(fake_certificate);
    assert_eq!(policy.mode(), AdmissionMode::Licensed);
    assert_eq!(policy.capacity(), Some(12), "config max_players 8 ignored");

    let mut registry = SessionRegistry::new(
        NetConfig::default(),
        Box::new(AcceptAll),
        Box::new(policy),
        new_clock(),
    );
    for index in 1..=12u8 {
        assert!(
            join(&mut registry, &hello_with_ticket(), peer(index)).is_ok(),
            "licensed slot {index} admitted"
        );
    }
    assert_eq!(registry.len(), 12);
    assert_eq!(
        join(&mut registry, &hello_with_ticket(), peer(13)),
        Err(Rejection::Capacity { limit: 12 })
    );
}

#[test]
fn offline_mode_uses_the_developer_cap_and_zero_license_is_uncapped() {
    let offline = AdmissionPolicy::offline(8);
    assert_eq!(offline.mode(), AdmissionMode::Offline);
    assert_eq!(offline.capacity(), Some(8));
    assert_eq!(
        offline.check(PlayerCount::new(8)),
        Err(AdmissionRefusal::Capacity { limit: 8 })
    );

    let uncapped = AdmissionPolicy::licensed(LicenseCertificate::new(0));
    assert_eq!(uncapped.capacity(), None, "0 means uncapped");
    assert_eq!(uncapped.check(PlayerCount::new(10_000)), Ok(()));
}

#[test]
fn dev_auth_accepts_name_only_in_developer_or_offline_mode() {
    let auth = DevAuth::default();
    let hello = hello_with_name("bot-1");

    let admitted = auth
        .verify(&hello, AdmissionMode::Developer)
        .expect("developer mode accepts dev_name");
    assert_eq!(admitted.name.as_deref(), Some("bot-1"));
    assert!(auth.verify(&hello, AdmissionMode::Offline).is_ok());
    assert_eq!(
        auth.verify(&hello, AdmissionMode::Licensed),
        Err(AuthRefusal::DeveloperNameNotAllowed)
    );

    assert_eq!(
        auth.verify(&hello_with_name(""), AdmissionMode::Developer),
        Err(AuthRefusal::EmptyDevName)
    );
    assert_eq!(
        DevAuth::new(false).verify(&hello, AdmissionMode::Developer),
        Err(AuthRefusal::DevAuthDisabled)
    );
}

#[test]
fn hello_without_ticket_or_name_is_refused_in_both_modes() {
    let auth = DevAuth::default();
    let hello = empty_hello();
    assert_eq!(
        auth.verify(&hello, AdmissionMode::Developer),
        Err(AuthRefusal::MissingCredentials)
    );
    assert_eq!(
        auth.verify(&hello, AdmissionMode::Licensed),
        Err(AuthRefusal::MissingCredentials)
    );

    let ticket_only = hello_with_ticket();
    assert_eq!(
        auth.verify(&ticket_only, AdmissionMode::Licensed),
        Err(AuthRefusal::UnverifiedTicket)
    );
}

#[test]
fn dev_name_in_licensed_mode_is_refused_with_auth_rejection() {
    let dev_policy = AdmissionPolicy::developer(8);
    let licensed_policy = AdmissionPolicy::licensed(LicenseCertificate::new(12));
    let hello = hello_with_name("bot-1");

    let mut developer = SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(dev_policy),
        new_clock(),
    );
    assert!(join(&mut developer, &hello, peer(1)).is_ok());

    let mut licensed = SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(licensed_policy),
        new_clock(),
    );
    let result = join(&mut licensed, &hello, peer(1));
    assert_eq!(result, Err(Rejection::Auth));
    assert_eq!(result.unwrap_err().wire_code(), REJECT_AUTH);
    assert_eq!(licensed.len(), 0);
    assert_eq!(licensed.stub_count(), 0, "stub freed on rejection");
}

#[test]
fn two_servers_accept_and_refuse_the_same_joins_differently() {
    let developer_policy = AdmissionPolicy::developer(8);
    let licensed_policy = AdmissionPolicy::licensed(LicenseCertificate::new(12));
    let mut developer = SessionRegistry::new(
        NetConfig::default(),
        Box::new(DevAuth::default()),
        Box::new(developer_policy),
        new_clock(),
    );
    let mut licensed = SessionRegistry::new(
        NetConfig::default(),
        Box::new(AcceptAll),
        Box::new(licensed_policy),
        new_clock(),
    );

    for index in 1..=12u8 {
        let hello = hello_with_name(&format!("bot-{index}"));
        let peer = peer(index);
        developer.open_stub(peer).expect("developer stub");
        let developer_result = developer.try_admit(&hello, peer);
        licensed.open_stub(peer).expect("licensed stub");
        let licensed_result = licensed.try_admit(&hello_with_ticket(), peer);

        if index <= 8 {
            assert!(developer_result.is_ok(), "developer admits {index}");
        } else {
            assert_eq!(
                developer_result,
                Err(Rejection::Capacity { limit: 8 }),
                "developer refuses {index}"
            );
        }
        assert!(licensed_result.is_ok(), "licensed admits {index}");
    }
    assert_eq!(developer.len(), 8);
    assert_eq!(licensed.len(), 12);
}

#[test]
fn redemption_cache_rejects_replayed_nonce_and_sweeps_only_expired() {
    let mut cache = RedemptionCache::new(4096);
    assert_eq!(cache.check_and_insert(1, 100, 0), Ok(()));
    assert_eq!(
        cache.check_and_insert(1, 100, 1),
        Err(ReplayError::Replayed),
        "second presentation refused"
    );
    assert_eq!(cache.check_and_insert(2, 500, 1), Ok(()));
    assert_eq!(cache.len(), 2);

    assert_eq!(cache.sweep(150), 1, "only the expired entry leaves");
    assert!(!cache.contains(&1));
    assert!(cache.contains(&2));
    assert_eq!(cache.len(), 1);

    assert_eq!(cache.sweep(500), 1, "live entry expires at its boundary");
    assert_eq!(cache.len(), 0);
}

#[test]
fn redemption_cache_auto_sweeps_at_twice_ticket_lifetime() {
    let mut cache = RedemptionCache::new(16);
    assert_eq!(cache.check_and_insert(10, 50, 0), Ok(()));
    assert_eq!(cache.check_and_insert(11, 500, 0), Ok(()));

    // Default sweep interval is 2 x 60 s ticket lifetime (120 s).
    assert_eq!(cache.check_and_insert(12, 500, 120), Ok(()));
    assert!(!cache.contains(&10), "expired entry swept automatically");
    assert!(cache.contains(&11), "live entry kept");
    assert!(cache.contains(&12));
    assert_eq!(cache.len(), 2);
}

#[test]
fn redemption_cache_stays_bounded_under_10k_inserts() {
    let mut cache = RedemptionCache::new(4096);
    let mut accepted = 0;
    let mut full = 0;

    for nonce in 0..10_000u128 {
        match cache.check_and_insert(nonce, 10_000, 0) {
            Ok(()) => accepted += 1,
            Err(ReplayError::CacheFull) => full += 1,
            Err(other) => panic!("unexpected replay error: {other:?}"),
        }
        assert!(cache.len() <= 4096, "cache exceeded its cap");
    }

    assert_eq!(accepted, 4096);
    assert_eq!(full, 10_000 - 4096);
    assert_eq!(cache.len(), 4096);

    // Once the live entries expire, the cache admits new nonces again.
    assert_eq!(cache.sweep(10_000), 4096);
    assert_eq!(cache.len(), 0);
    assert_eq!(cache.check_and_insert(10_001, 20_000, 10_000), Ok(()));
}
