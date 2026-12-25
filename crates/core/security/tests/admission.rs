//! The gate behind the registry of the sessions, and the redemption cache boundary tests.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use sixm_net::auth::{AuthRefusal, DevAuth, TokenVerifier};
use sixm_net::{NetConfig, Rejection, SessionRegistry};
use sixm_proto::{Hello, MAX_NAME_BYTES, PINNED_BITCODE_WIRE, PROTOCOL, REJECT_AUTH};
use sixm_security::redemption::{RedemptionCache, ReplayError};
use sixm_security::{Accounts, Gate, PublicKeySet};
use sixm_telemetry::VirtualClock;

fn hello(name: Option<&str>) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 1_794_606_036,
        game_build_hash: 0,
        dev_name: name.map(str::to_owned),
        ticket: None,
    }
}

fn registry(accounts: Accounts, max_players: u16) -> SessionRegistry {
    let gate = Gate::new(accounts, max_players, PublicKeySet::new(), [0; 32]);
    SessionRegistry::new(
        NetConfig::default(),
        Box::new(gate.clone()),
        Box::new(gate),
        Arc::new(VirtualClock::new(0, 0)),
    )
}

/// The limit is the one of the operator, below and above the 8 of a server without a license that
/// there once was.
#[test]
fn as_many_players_join_as_the_operator_says() {
    for limit in [4, 64] {
        let mut registry = registry(Accounts::Off, limit);
        let mut join = |index: u16| {
            let peer = SocketAddr::from((Ipv4Addr::new(10, 0, 0, index as u8), 30210));
            let joined = registry.try_admit(&hello(Some(&format!("bot-{index}"))), peer);
            joined.map(drop)
        };
        for index in 1..=limit {
            assert_eq!(join(index), Ok(()), "player {index} of {limit}");
        }
        let refused = join(limit + 1).expect_err("full");
        assert_eq!(refused, Rejection::Capacity { limit });
        assert_eq!(refused.wire_code(), 0x11);
        assert_eq!(registry.len(), usize::from(limit));
    }
}

#[test]
fn a_name_is_not_enough_where_accounts_are_required() {
    let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, 30210));
    let bot = hello(Some("bot-1"));
    let mut open = registry(Accounts::Optional, 8);
    assert!(open.try_admit(&bot, peer).is_ok());

    let mut closed = registry(Accounts::Required, 8);
    let refused = closed.try_admit(&bot, peer).expect_err("refused");
    assert_eq!(refused, Rejection::Auth);
    assert_eq!(refused.wire_code(), REJECT_AUTH);
    assert_eq!(closed.len(), 0);
}

#[test]
fn a_name_has_to_be_there_and_not_empty() {
    let named = DevAuth.verify(&hello(Some("bot-1"))).expect("a name");
    assert_eq!(named.name.as_deref(), Some("bot-1"));
    let refused = |name| DevAuth.verify(&hello(name)).expect_err("refused");
    assert_eq!(refused(Some("")), AuthRefusal::EmptyDevName);
    assert_eq!(refused(None), AuthRefusal::MissingCredentials);

    // What `PlayerJoined` can carry, in bytes and not in letters.
    let longest = "\u{e9}".repeat(MAX_NAME_BYTES / 2);
    assert!(DevAuth.verify(&hello(Some(&longest))).is_ok());
    let longer = format!("{longest}n");
    assert_eq!(refused(Some(&longer)), AuthRefusal::LongDevName);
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
