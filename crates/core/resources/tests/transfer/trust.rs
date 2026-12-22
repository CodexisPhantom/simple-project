//! Who may vouch for a package.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sixm_resources::config::server_cfg::TrustedKey;
use sixm_resources::{ClientTrust, Config, Offer, PackageSignature, Reason, Tier};
use sixm_security::SigningKey;
use sixm_security::admission::AdmissionMode::{Developer, Offline};

use crate::harness::{Joined, Link, Player, Server, names};

fn publisher() -> SigningKey {
    SigningKey::from_seed(&[7; 32])
}

/// A server that runs a signed package, whose operator trusts the publisher.
fn signed(name: &str) -> Server {
    let mut server = Server::new(name);
    server.install("phone", "files = [\"a.txt\"]\n", &[("a.txt", "a")]);
    let signature = PackageSignature::sign(&server.packages[0].package, &publisher());
    server.packages[0].signature = Some(signature.expect("signed"));
    let key = publisher().public_key();
    let line = TrustedKey {
        key_id: key.key_id().to_string(),
        public_key: STANDARD.encode(key.as_bytes()),
    };
    server.trust.trust(&line).expect("a key");
    server
}

fn publishers(key: &SigningKey, more: &str) -> ClientTrust {
    let key = key.public_key();
    let encoded = STANDARD.encode(key.as_bytes());
    let text = format!(
        "[[publisher]]\nkey_id = \"{}\"\npublic_key = \"{encoded}\"\n{more}",
        key.key_id()
    );
    ClientTrust::parse(&text).expect("a list")
}

fn why(joined: &Joined) -> &str {
    assert_eq!(names(&joined.ready), [""; 0]);
    assert_eq!(joined.wanted(), 0, "nothing moves");
    match &joined.failed[0].reason {
        Reason::Signature(why) => why,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_player_or_the_operator_vouches_for_a_publisher() {
    let server = signed("tiers");
    let key_id = publisher().public_key().key_id();
    let mut player = Player::new("tiers");
    let link = Link::new().await;
    let (vouched, _) = server.offer_with(Some(&link.identity), &Config::default());
    let silent = server.offer();

    // Known to neither.
    let joined = player.join_over(&link, &silent, Offline).await;
    assert!(
        why(&joined).contains("neither you nor the operator"),
        "{joined:?}"
    );
    let joined = player.join_over(&link, &silent, Developer).await;
    assert_eq!(joined.ready[0].tier, Tier::Developer);

    // The statement of the operator, which counts only from the server the player pinned.
    let joined = player.join_over(&link, &vouched, Offline).await;
    assert_eq!(joined.ready[0].tier, Tier::Operator(key_id));
    let elsewhere = Link::new().await;
    for mode in [Offline, Developer] {
        let joined = player.join_over(&elsewhere, &vouched, mode).await;
        assert!(why(&joined).contains("is not of this server"), "{joined:?}");
    }

    // The player's own list.
    player.trust = publishers(&publisher(), "");
    let joined = player.join_over(&link, &silent, Offline).await;
    assert_eq!(joined.ready[0].tier, Tier::Publisher(key_id));
    player.trust = publishers(&publisher(), "revoked = true\n");
    let joined = player.join_over(&link, &vouched, Offline).await;
    assert!(why(&joined).contains("revoked"), "{joined:?}");
}

#[tokio::test]
async fn a_wrong_signature_counts_in_no_mode() {
    let server = signed("wrong");
    let mut player = Player::new("wrong");
    let link = Link::new().await;
    let (offer, _) = server.offer_with(Some(&link.identity), &Config::default());
    let honest = offer.adverts().next().expect("one");
    let mut forged = honest.clone();
    let by = forged.signed.as_mut().expect("signed");
    by.signature[0] ^= 1;
    for trust in [ClientTrust::default(), publishers(&publisher(), "")] {
        player.trust = trust;
        let joined = player.hear(&link, &forged, &offer).await;
        assert!(
            why(&joined).contains("the signature is not one of key"),
            "{joined:?}"
        );
    }

    // The word of the operator is for this package, this version and this key.
    player.trust = ClientTrust::default();
    let changes: [fn(&mut sixm_proto::OperatorStatement); 3] = [
        |it| it.signature[0] ^= 1,
        |it| it.signature.truncate(63),
        |it| it.publisher_key = *SigningKey::from_seed(&[8; 32]).public_key().as_bytes(),
    ];
    for change in changes {
        let mut forged = honest.clone();
        change(forged.statement.as_mut().expect("a statement"));
        let joined = player.hear(&link, &forged, &offer).await;
        assert!(
            why(&joined).contains("the statement of the operator"),
            "{joined:?}"
        );
    }
    let mut renamed = honest.clone();
    renamed.version = "2.0.0".parse().expect("a version");
    let joined = player.hear(&link, &renamed, &offer).await;
    assert!(why(&joined).contains("has a wrong signature"), "{joined:?}");
}

#[tokio::test]
async fn a_package_without_a_signature_is_the_word_of_the_server() {
    let mut server = Server::new("unsigned");
    server.install("phone", "files = [\"a.txt\"]\n", &[("a.txt", "a")]);
    let offer: Offer = server.offer();
    let mut player = Player::new("unsigned");
    let link = Link::new().await;
    let joined = player.join_over(&link, &offer, Offline).await;
    assert_eq!(joined.ready[0].tier, Tier::Server);
    let joined = player.join_over(&link, &offer, Developer).await;
    assert_eq!(joined.ready[0].tier, Tier::Developer);

    // Unless the player knows whose it has to be.
    player.trust = publishers(&publisher(), "resources = [\"phone\"]\n");
    let joined = player.join_over(&link, &offer, Offline).await;
    assert!(
        why(&joined).contains("you trust only its publisher"),
        "{joined:?}"
    );
    let joined = player.join_over(&link, &offer, Developer).await;
    assert_eq!(joined.ready[0].tier, Tier::Developer);
    // Another publisher does not do.
    let server = signed("other");
    let mine = SigningKey::from_seed(&[9; 32]);
    player.trust = publishers(&mine, "resources = [\"phone\"]\n");
    let (offer, _) = server.offer_with(Some(&link.identity), &Config::default());
    let joined = player.join_over(&link, &offer, Offline).await;
    assert!(
        why(&joined).contains("is not the publisher you trust"),
        "{joined:?}"
    );
}

#[test]
fn a_list_of_publishers_is_read_or_refused() {
    let key = publisher().public_key();
    let encoded = STANDARD.encode(key.as_bytes());
    let id = key.key_id();
    for (text, why) in [
        ("[[enabled]]\n".to_owned(), "enabled"),
        ("[[publisher]]\nkey_id = \"00\"\n".to_owned(), "public_key"),
        (
            format!(
                "[[publisher]]\nkey_id = \"{id}\"\npublic_key = \"{encoded}\"\nresources = [1]"
            ),
            "name",
        ),
        (
            format!("[[publisher]]\nkey_id = \"0000000000000000\"\npublic_key = \"{encoded}\""),
            "is not the id",
        ),
    ] {
        let error = ClientTrust::parse(&text).expect_err("refused").to_string();
        assert!(error.contains(why), "{error}");
    }
}
