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

fn gate(accounts: Accounts) -> Gate {
    Gate::new(accounts, 64, keys(7), OWN_KEY)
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
    let gate = gate(Accounts::Required);
    let admitted = gate.check(&ticket(7, OWN_KEY, 1), NOW).expect("admitted");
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
        (hello(Some("bot"), None), NOW, AuthRefusal::AccountNeeded),
        (hello(None, None), NOW, AuthRefusal::AccountNeeded),
    ] {
        assert_eq!(gate.check(&hello, now), Err(refusal));
    }
}

#[test]
fn the_keys_change_under_a_server_that_runs() {
    let gate = gate(Accounts::Required);
    let new = ticket(6, OWN_KEY, 1);
    assert_eq!(gate.check(&new, NOW), Err(AuthRefusal::BadTicket));
    gate.clone().trust(keys(6));
    assert!(gate.check(&new, NOW).is_ok());
    let old = ticket(7, OWN_KEY, 2);
    assert_eq!(gate.check(&old, NOW), Err(AuthRefusal::BadTicket));
}

/// A launcher sends the name with the ticket. What counts is up to the operator.
#[test]
fn the_operator_decides_whether_accounts_count() {
    let both = |nonce| Hello {
        dev_name: Some("ann".to_owned()),
        ..ticket(7, OWN_KEY, nonce)
    };
    let guest = || hello(Some("ann"), None);
    let known = |identity: VerifiedIdentity| (identity.name, identity.account);
    let ann = || Some("ann".to_owned());

    let required = gate(Accounts::Required);
    assert_eq!(
        required.check(&both(1), NOW).map(known),
        Ok((None, Some(5)))
    );
    let refused = required.check(&guest(), NOW);
    assert_eq!(refused, Err(AuthRefusal::AccountNeeded));

    let optional = gate(Accounts::Optional);
    assert_eq!(
        optional.check(&both(1), NOW).map(known),
        Ok((None, Some(5)))
    );
    assert_eq!(optional.check(&guest(), NOW).map(known), Ok((ann(), None)));
    // A ticket that is wrong does not make its owner a guest.
    let again = optional.check(&both(1), NOW);
    assert_eq!(again, Err(AuthRefusal::ReplayedTicket));

    let off = gate(Accounts::Off);
    assert_eq!(off.check(&both(1), NOW).map(known), Ok((ann(), None)));
    assert_eq!(off.check(&guest(), NOW).map(known), Ok((ann(), None)));
    let nameless = off.check(&ticket(7, OWN_KEY, 2), NOW);
    assert_eq!(nameless, Err(AuthRefusal::MissingCredentials));
}

/// Before the cap: a banned player hears "banned", and an honest one that the server is full.
#[test]
fn banned_account_refused() {
    let nowhere = std::env::temp_dir()
        .join("sixm-no-such-folder")
        .join("bans.toml");
    let bans = Bans::load(&nowhere).expect("nobody");
    let gate = gate(Accounts::Optional).with_bans(bans.clone());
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
