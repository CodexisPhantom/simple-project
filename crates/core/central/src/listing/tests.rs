//! These run against the database of `SIXM_TEST_DATABASE_URL`, and skip without it.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::Request;
use sixm_security::listing::seal;
use sixm_security::{KeyPurpose, LICENSE_CERTIFICATE_LEN, SigningKey, Validity};
use sixm_telemetry::clock::VirtualClock;
use tower::ServiceExt;
use zeroize::Zeroizing;

use super::*;
use crate::app::build_router;
use crate::config::{Config, SigningKeyEntry};

/// Long ago, so that a sweep at this time does not touch the servers of other tests.
const NOW_MS: i64 = 1_000_000_000_000;
const YEAR_S: u64 = 365 * 24 * 60 * 60;

/// The services, and one server with a license.
pub(crate) struct Setup {
    pub(crate) state: AppState,
    pub(crate) clock: Arc<VirtualClock>,
    pub(crate) key: SigningKey,
    pub(crate) id: u128,
    certificate: [u8; LICENSE_CERTIFICATE_LEN],
}

impl Setup {
    /// `day` keeps the clocks of two tests apart.
    pub(crate) async fn new(test: &str, day: i64) -> Option<Self> {
        let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
            eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping {test}");
            return None;
        };
        let config = Config {
            database_url,
            pool_size: 2,
            signing_keys: [(1, 0x11), (32_768, 0x22)]
                .map(|(kid, seed)| SigningKeyEntry {
                    kid,
                    secret: Zeroizing::new([seed; 32]),
                })
                .into(),
            ..Config::default()
        };
        let mut state = AppState::connect(&config).await.expect("test database");
        let clock = Arc::new(VirtualClock::new(0, NOW_MS + day * 24 * 60 * 60 * 1000));
        state.clock = clock.clone();
        let now = unix_secs(state.clock.unix_ms());

        let mut seed = [0; 32];
        getrandom(&mut seed);
        let key = SigningKey::from_seed(&seed);
        let row = query(
            "INSERT INTO license.license (key_hash, server_key, operator_email, max_players, \
                 expires_at) \
             VALUES ($1, $2, 'operator@example.test', 64, to_timestamp($3::bigint)) \
             RETURNING id::text",
        )
        .bind(seed.to_vec())
        .bind(key.public_key().as_bytes().to_vec())
        .bind(i64::try_from(now + YEAR_S).expect("a date"))
        .fetch_one(&state.pool)
        .await
        .expect("license");
        let id = uuid_number(row.try_get("id").expect("id")).expect("uuid");
        let (kid, signer) = state.keys.newest(KeyPurpose::License).expect("key");
        let certificate = LicenseClaims {
            kid,
            validity: Validity {
                issued_at: now,
                expires_at: now + YEAR_S,
            },
            license: id,
            server_key: *key.public_key().as_bytes(),
            max_players: 64,
        }
        .encode(&signer);
        Some(Self {
            state,
            clock,
            key,
            id,
            certificate,
        })
    }

    pub(crate) fn registration(&self, sequence: u64) -> Registration {
        Registration {
            sequence,
            certificate: self.certificate,
            server_key: *self.key.public_key().as_bytes(),
            name: "Test server".to_owned(),
            info: r#"{"discord":"none"}"#.to_owned(),
            status: status(),
        }
    }

    pub(crate) fn heartbeat(&self, sequence: u64) -> Heartbeat {
        Heartbeat {
            server_id: self.id,
            sequence,
            status: status(),
        }
    }

    async fn send(&self, path: &str, body: Vec<u8>, signature: &[u8]) -> (StatusCode, Vec<u8>) {
        let path = match path {
            "" => "/v1/servers".to_owned(),
            path => format!("/v1/servers/{:032x}/{path}", self.id),
        };
        let request = Request::post(path)
            .header(SIGNATURE_HEADER, URL_SAFE_NO_PAD.encode(signature))
            .body(Body::from(body))
            .expect("request");
        let response = build_router(self.state.clone())
            .oneshot(request)
            .await
            .expect("response");
        let status = response.status();
        let body = to_bytes(response.into_body(), 4096).await.expect("body");
        (status, body.to_vec())
    }

    pub(crate) async fn post<M: ListingMessage>(
        &self,
        path: &str,
        message: &M,
    ) -> (StatusCode, Vec<u8>) {
        let (body, signature) = seal(message, |bytes| self.key.sign(bytes));
        self.send(path, body, &signature).await
    }

    /// Registers with sequence 1.
    async fn register(&self) {
        let (status, body) = self.post("", &self.registration(1)).await;
        assert_eq!(status, StatusCode::OK);
        let registered = Registered::decode(&body).expect("an answer");
        assert_eq!(registered.server_id, self.id);
    }

    async fn is_listed(&self) -> bool {
        let row = query("SELECT listed FROM listing.server WHERE id = $1::text::uuid")
            .bind(format!("{:032x}", self.id))
            .fetch_one(&self.state.pool)
            .await
            .expect("row");
        row.try_get("listed").expect("a flag")
    }

    async fn change_license(&self, set: &str) {
        query(&format!(
            "UPDATE license.license SET {set} WHERE id = $1::text::uuid"
        ))
        .bind(format!("{:032x}", self.id))
        .execute(&self.state.pool)
        .await
        .expect("changed");
    }
}

fn getrandom(bytes: &mut [u8]) {
    use argon2::password_hash::rand_core::{OsRng, RngCore};
    OsRng.fill_bytes(bytes);
}

/// The longest a server may say of itself.
fn status() -> ServerStatus {
    ServerStatus {
        players_online: 3,
        max_players: 64,
        tick_rate: 30,
        protocol_version: 1,
        address: format!("{}.example.test:30120", "a".repeat(45)),
        region: "r".repeat(MAX_REGION_CHARS),
        tags: vec!["t".repeat(MAX_TAG_CHARS); MAX_TAGS],
    }
}

fn ack(body: &[u8]) -> HeartbeatAck {
    HeartbeatAck::decode(body).expect("an answer")
}

#[tokio::test]
async fn heartbeat_signature_is_over_sha256_body() {
    let Some(it) = Setup::new("heartbeat_signature", 0).await else {
        return;
    };
    it.register().await;
    let (body, signature) = seal(&it.heartbeat(2), |bytes| it.key.sign(bytes));
    // The last byte belongs to a tag, so that the message still reads.
    let mut changed = body.clone();
    *changed.last_mut().expect("a byte") ^= 1;
    assert!(read::<Heartbeat>(&changed).is_ok());
    for (body, signature) in [
        (&changed, signature),
        (&body, it.key.sign(&body)),
        (&body, it.key.sign(&Sha256::digest(&body))),
        (&body, SigningKey::from_seed(&[1; 32]).sign(&body)),
    ] {
        let (status, _) = it.send("heartbeat", body.clone(), &signature).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = it.send("heartbeat", body.clone(), &[]).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = it.send("heartbeat", body, &signature).await;
    assert_eq!(status, StatusCode::OK);
    let ack = ack(&body);
    assert!(ack.listed && ack.license == LicenseState::Active);
    assert_eq!(ack.signing_keys, Some(it.state.keys.key_list()));
}

/// A signature is good for one kind of message.
#[test]
fn a_heartbeat_is_not_a_delist() {
    let key = SigningKey::from_seed(&[1; 32]);
    let message = Delist {
        server_id: 1,
        sequence: 2,
    };
    let (body, signature) = seal(&message, |bytes| key.sign(bytes));
    let public = *key.public_key().as_bytes();
    assert!(verify::<Delist>(&body, &signature, &public).is_ok());
    assert!(verify::<Heartbeat>(&body, &signature, &public).is_err());
}

#[tokio::test]
async fn sequence_regression_refused() {
    let Some(it) = Setup::new("sequence_regression", 1).await else {
        return;
    };
    it.register().await;
    for (sequence, expected) in [
        (5, StatusCode::OK),
        (5, StatusCode::CONFLICT),
        (4, StatusCode::CONFLICT),
        (u64::MAX, StatusCode::UNPROCESSABLE_ENTITY),
        (6, StatusCode::OK),
    ] {
        let (status, _) = it.post("heartbeat", &it.heartbeat(sequence)).await;
        assert_eq!(status, expected, "{sequence}");
    }
    // Neither an old registration nor an old delist comes back.
    let (status, _) = it.post("", &it.registration(1)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let old = Delist {
        server_id: it.id,
        sequence: 6,
    };
    assert_eq!(it.post("delist", &old).await.0, StatusCode::CONFLICT);
    assert!(it.is_listed().await);
}

#[tokio::test]
async fn body_cap_is_512_bytes() {
    let Some(it) = Setup::new("body_cap", 2).await else {
        return;
    };
    it.register().await;
    let (status, _) = it.send("heartbeat", vec![0; 513], &[0; 64]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (status, _) = it.send("heartbeat", vec![0; 512], &[0; 64]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (body, _) = seal(&it.heartbeat(2), |bytes| it.key.sign(bytes));
    println!("the longest honest heartbeat has {} bytes", body.len());
    assert!((200..320).contains(&body.len()), "{}", body.len());
}

#[tokio::test]
async fn address_is_inside_the_signature() {
    let Some(it) = Setup::new("address", 3).await else {
        return;
    };
    it.register().await;
    let message = it.heartbeat(2);
    let (_, signature) = seal(&message, |bytes| it.key.sign(bytes));
    let mut moved = message;
    moved.status.address = "attacker.example.test:30120".to_owned();
    let (body, _) = seal(&moved, |bytes| it.key.sign(bytes));
    let (status, _) = it.send("heartbeat", body, &signature).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn revoked_license_acks_revoked() {
    let Some(mut it) = Setup::new("revoked", 4).await else {
        return;
    };
    let admin = "an-admin-token-of-more-than-32-characters";
    it.state = it
        .state
        .clone()
        .with_admin_token(admin)
        .expect("long enough");
    it.register().await;
    let request = Request::post(format!("/v1/licenses/{:032x}/revoke", it.id))
        .header("authorization", format!("Bearer {admin}"))
        .header("content-type", "application/json")
        .body(Body::from(r#"{"reason":"test"}"#))
        .expect("request");
    let response = build_router(it.state.clone())
        .oneshot(request)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    // Players do not see it from this moment on, and the server hears why.
    assert!(!it.is_listed().await);
    let (status, body) = it.post("heartbeat", &it.heartbeat(2)).await;
    assert_eq!(status, StatusCode::OK);
    let ack = ack(&body);
    assert_eq!((ack.listed, ack.license), (false, LicenseState::Revoked));
    let (status, _) = it.post("", &it.registration(3)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn unlicensed_server_cannot_register() {
    let Some(it) = Setup::new("unlicensed", 5).await else {
        return;
    };
    let forged = LicenseClaims::verify(
        &it.certificate,
        &it.state.keys.key_list().key_set().expect("keys"),
        it.key.public_key().as_bytes(),
        unix_secs(it.state.clock.unix_ms()),
    )
    .expect("a good one")
    .encode(&SigningKey::from_seed(&[1; 32]));
    let stranger = SigningKey::from_seed(&[2; 32]);
    for (certificate, server_key) in [
        ([0; LICENSE_CERTIFICATE_LEN], &it.key),
        (forged, &it.key),
        // The certificate of another server.
        (it.certificate, &stranger),
    ] {
        let message = Registration {
            certificate,
            server_key: *server_key.public_key().as_bytes(),
            ..it.registration(1)
        };
        let (body, signature) = seal(&message, |bytes| server_key.sign(bytes));
        let (status, _) = it.send("", body, &signature).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = it.post("heartbeat", &it.heartbeat(2)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "there is no row");
}

#[tokio::test]
async fn a_replaced_key_has_its_last_days_and_no_more() {
    let Some(it) = Setup::new("replaced", 6).await else {
        return;
    };
    it.register().await;
    let soon = unix_secs(it.state.clock.unix_ms()) + 60;
    it.change_license(&format!(
        "previous_key = server_key, server_key = sha256(server_key), \
         previous_until = to_timestamp({soon})"
    ))
    .await;
    let (status, _) = it.post("heartbeat", &it.heartbeat(2)).await;
    assert_eq!(status, StatusCode::OK);
    it.clock.advance(60_000_000);
    let (status, _) = it.post("heartbeat", &it.heartbeat(3)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = it.post("", &it.registration(4)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn sweep_unlists_after_90s() {
    let Some(it) = Setup::new("sweep", -100).await else {
        return;
    };
    it.register().await;
    it.clock.advance(89_000_000);
    assert_eq!(sweep(&it.state).await.expect("swept"), 0);
    assert!(it.is_listed().await);
    it.clock.advance(1_000_000);
    assert_eq!(sweep(&it.state).await.expect("swept"), 1);
    assert!(!it.is_listed().await);
    assert_eq!(sweep(&it.state).await.expect("swept"), 0);
    assert_eq!(it.state.metrics.listings_expired.get(), 1);

    // A heartbeat alone does not bring it back.
    let (_, body) = it.post("heartbeat", &it.heartbeat(2)).await;
    assert!(!ack(&body).listed);
    let (status, _) = it.post("", &it.registration(3)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(it.is_listed().await);
}

#[test]
fn an_address_has_one_spelling() {
    for (text, expected) in [
        ("Play.Example.net:30120", Some("play.example.net:30120")),
        ("203.0.113.7:30120", Some("203.0.113.7:30120")),
        ("[2001:DB8::1]:30120", Some("[2001:db8::1]:30120")),
        ("2001:db8::1:30120", None),
        ("example.net", None),
        ("example.net:0", None),
        ("example.net:99999", None),
        (":30120", None),
        ("exa mple.net:1", None),
        ("example.net/path:1", None),
    ] {
        assert_eq!(address(text).as_deref(), expected, "{text}");
    }
}

#[test]
fn what_cannot_go_on_the_list_is_named() {
    assert_eq!(bad_status(&status(), 64), Vec::<&str>::new());
    let bad = ServerStatus {
        players_online: 65,
        max_players: 65,
        tick_rate: 0,
        protocol_version: 1,
        address: "nowhere".to_owned(),
        region: "\u{7}".to_owned(),
        tags: vec!["t".to_owned(); MAX_TAGS + 1],
    };
    let all = ["players_online", "tick_rate", "address", "region", "tags"];
    assert_eq!(bad_status(&bad, 64), all);
    assert_eq!(bad_status(&bad, 0), all[1..], "0 is no cap");
}
