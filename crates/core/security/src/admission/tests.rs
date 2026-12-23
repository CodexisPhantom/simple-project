use sixm_proto::{PINNED_BITCODE_WIRE, PROTOCOL};

use super::*;
use crate::key::RegisteredKid;
use crate::signature::SigningKey;
use crate::token::Validity;

const NOW: u64 = 1_800_000_000;
const KID: RegisteredKid = RegisteredKid(1);
const OWN_KEY: [u8; PUBLIC_KEY_LEN] = [9; PUBLIC_KEY_LEN];

fn services(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

fn keys(seed: u8) -> PublicKeySet {
    let mut keys = PublicKeySet::new();
    keys.insert(KID, services(seed).public_key()).expect("key");
    keys
}

fn gate() -> Gate {
    let certificate = LicenseCertificate::new(64);
    Gate::licensed(certificate, keys(7), OWN_KEY, DevAuth::default())
}

fn hello(name: Option<&str>, ticket: Option<Vec<u8>>) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 0,
        game_build_hash: 0,
        dev_name: name.map(str::to_owned),
        ticket,
    }
}

/// A ticket of account 5 for `server_key`, signed at `NOW` with the key of `seed`.
fn ticket(seed: u8, server_key: [u8; PUBLIC_KEY_LEN], nonce: u128) -> Hello {
    let claims = TicketClaims {
        kid: KID,
        validity: Validity {
            issued_at: NOW,
            expires_at: NOW + 60,
        },
        nonce,
        account: 5,
        session: 6,
        server_key,
    };
    hello(None, Some(claims.encode(&services(seed)).to_vec()))
}

#[test]
fn a_ticket_gets_one_player_in_once() {
    let gate = gate();
    let admitted = gate.redeem(&ticket(7, OWN_KEY, 1), NOW).expect("admitted");
    assert_eq!((admitted.name, admitted.account), (None, Some(5)));

    for (hello, now, refusal) in [
        (ticket(7, OWN_KEY, 1), NOW, AuthRefusal::ReplayedTicket),
        (ticket(7, OWN_KEY, 2), NOW + 71, AuthRefusal::ExpiredTicket),
        (ticket(7, OWN_KEY, 3), NOW - 11, AuthRefusal::ExpiredTicket),
        (
            ticket(7, [8; PUBLIC_KEY_LEN], 4),
            NOW,
            AuthRefusal::TicketForAnotherServer,
        ),
        (ticket(6, OWN_KEY, 5), NOW, AuthRefusal::BadTicket),
        (hello(None, Some(vec![1; 163])), NOW, AuthRefusal::BadTicket),
        (
            hello(Some("bot"), None),
            NOW,
            AuthRefusal::DeveloperNameNotAllowed,
        ),
        (hello(None, None), NOW, AuthRefusal::MissingCredentials),
    ] {
        assert_eq!(gate.redeem(&hello, now), Err(refusal));
    }
}

#[test]
fn the_keys_change_under_a_server_that_runs() {
    let gate = gate();
    let new = ticket(6, OWN_KEY, 1);
    assert_eq!(gate.redeem(&new, NOW), Err(AuthRefusal::BadTicket));
    gate.clone().trust(keys(6));
    assert!(gate.redeem(&new, NOW).is_ok());
    let old = ticket(7, OWN_KEY, 2);
    assert_eq!(gate.redeem(&old, NOW), Err(AuthRefusal::BadTicket));
}

/// F5: no license, so no tickets, names again, and the cap of developer mode counts who stayed.
#[test]
fn a_license_that_ends_leaves_developer_mode() {
    let gate = gate();
    assert_eq!(gate.policy().mode(), AdmissionMode::Licensed);
    assert_eq!(gate.policy().capacity(), Some(64));
    gate.clone().end_license(8);

    let policy = gate.policy();
    let (named, with_ticket) = (hello(Some("bot"), None), ticket(7, OWN_KEY, 1));
    assert_eq!(policy, AdmissionPolicy::developer(8));
    assert!(gate.verify(&named, policy.mode()).is_ok());
    assert_eq!(
        gate.verify(&with_ticket, policy.mode()),
        Err(AuthRefusal::UnverifiedTicket)
    );
    // The license may end between the two questions of the registry.
    assert_eq!(
        gate.verify(&with_ticket, AdmissionMode::Licensed),
        Err(AuthRefusal::UnverifiedTicket)
    );
    let nobody = VerifiedIdentity {
        name: Some("bot".to_owned()),
        account: None,
    };
    let full = sixm_net::AdmissionPolicy::admit(&gate, &nobody, 20);
    assert_eq!(full, Err(Rejection::Capacity { limit: 8 }));
    assert!(sixm_net::AdmissionPolicy::admit(&gate, &nobody, 7).is_ok());
}

/// Before the cap: a banned player hears "banned", and an honest one that the server is full.
#[test]
fn banned_account_refused() {
    let nowhere = std::env::temp_dir()
        .join("sixm-no-such-folder")
        .join("bans.toml");
    let bans = Bans::load(&nowhere).expect("nobody");
    let gate = gate().with_bans(bans.clone());
    let expires_at = unix_now() + 60;
    bans.ban(Ban {
        account: 5,
        reason: "griefing".to_owned(),
        banned_by: "console".to_owned(),
        banned_at: NOW,
        expires_at,
    })
    .expect("banned");
    let player = |account| VerifiedIdentity {
        name: None,
        account: Some(account),
    };
    let admit = |account, players| {
        sixm_net::AdmissionPolicy::admit(&gate.clone(), &player(account), players)
    };
    let banned = Err(Rejection::Banned {
        reason: "griefing".to_owned(),
        expires_at,
    });
    assert_eq!(admit(5, 0), banned);
    assert_eq!(admit(5, 64), banned);
    assert_eq!(admit(6, 64), Err(Rejection::Capacity { limit: 64 }));
    assert!(admit(6, 63).is_ok());
    bans.unban(5, "console", NOW);
    assert!(admit(5, 0).is_ok());
}
