use std::collections::HashSet;
use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::to_bytes;
use sixm_security::{JOIN_TICKET_LEN, MAX_CLOCK_SKEW_SECS, PublicKeySet, RegisteredKid};
use sixm_telemetry::clock::VirtualClock;

use super::*;
use crate::signing::SigningKeys;

const NOW: u64 = 1_800_000_000;
const SESSION: SessionClaims = SessionClaims {
    kid: RegisteredKid(1),
    validity: Validity {
        issued_at: NOW,
        expires_at: NOW + 900,
    },
    account: 0x1111_2222_3333_4444,
    session: 0x5555_6666_7777_8888,
};

/// The services with the auth key of `PublicKeySet::embedded`, and no database.
fn services() -> AppState {
    let pool = sqlx_postgres::PgPoolOptions::new()
        .connect_lazy("postgres://sixm:sixm@127.0.0.1:1/sixm_services")
        .expect("pool");
    let mut keys = SigningKeys::empty();
    keys.insert(1, &[0x11; 32]).expect("key");
    let now_ms = i64::try_from(NOW * 1000).expect("a time");
    AppState::new(pool, keys, Arc::new(VirtualClock::new(0, now_ms)))
}

fn minted(state: &AppState, server_key: [u8; PUBLIC_KEY_LEN]) -> Vec<u8> {
    let answer = sign_ticket(state, &SESSION, server_key).expect("a ticket");
    assert_eq!(answer.expires_at, NOW + 60);
    URL_SAFE_NO_PAD.decode(answer.ticket).expect("base64url")
}

#[tokio::test]
async fn ticket_is_163_bytes_and_verifies() {
    let (mine, other) = ([7; PUBLIC_KEY_LEN], [8; PUBLIC_KEY_LEN]);
    let ticket = minted(&services(), mine);
    assert_eq!(ticket.len(), 163);
    assert_eq!(ticket.len(), JOIN_TICKET_LEN);

    let verify = |key, now| {
        TicketClaims::verify(
            &ticket,
            PublicKeySet::embedded(),
            key,
            now,
            MAX_CLOCK_SKEW_SECS,
        )
    };
    let claims = verify(&mine, NOW).expect("valid for its server");
    assert_eq!(claims.validity.expires_at - claims.validity.issued_at, 60);
    assert_eq!(
        (claims.account, claims.session, claims.server_key),
        (SESSION.account, SESSION.session, mine)
    );
    assert_eq!(verify(&other, NOW), Err(sixm_security::Error::WrongServer));
    assert!(verify(&mine, NOW + 60 + MAX_CLOCK_SKEW_SECS).is_err());
}

#[tokio::test]
async fn thousand_mints_have_distinct_nonces() {
    let state = services();
    let nonces: HashSet<_> = (0..1000)
        .map(|_| minted(&state, [7; PUBLIC_KEY_LEN])[19..35].to_vec())
        .collect();
    assert_eq!(nonces.len(), 1000);
}

#[tokio::test]
async fn session_token_never_in_response() {
    let state = services();
    let (_, key) = state.keys.newest(KeyPurpose::Auth).expect("key");
    let token = SESSION.encode(&key);
    let answer = sign_ticket(&state, &SESSION, [7; PUBLIC_KEY_LEN]).expect("a ticket");
    let body = serde_json::to_value(&answer).expect("JSON");
    // Two fields and no more: a refresh secret or an email has no place to be.
    let fields: Vec<_> = body.as_object().expect("an object").keys().collect();
    assert_eq!(fields, ["expires_at", "ticket"]);
    assert!(!body.to_string().contains(&URL_SAFE_NO_PAD.encode(token)));
    let ticket = URL_SAFE_NO_PAD.decode(answer.ticket).expect("base64url");
    let signature = &token[token.len() - 64..];
    assert!(!ticket.windows(64).any(|part| part == signature));
}

/// Keeps what is logged.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn refusal_is_audited_once() {
    for (reason, status, body) in [
        (Reason::SessionEnded, 401, r#"{"error":"invalid_token"}"#),
        (
            Reason::EmailNotVerified,
            403,
            r#"{"error":"email_not_verified"}"#,
        ),
        (Reason::NoLicense, 403, r#"{"error":"server_not_licensed"}"#),
        (
            Reason::LicenseRevoked,
            403,
            r#"{"error":"license_revoked"}"#,
        ),
        (
            Reason::LicenseExpired,
            403,
            r#"{"error":"license_expired"}"#,
        ),
        (
            Reason::ServerFull(64),
            409,
            r#"{"error":"server_full","max_players":64}"#,
        ),
    ] {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let refusal = Refusal::Gate {
            reason,
            license: Some("license-7".to_owned()),
        };
        let response = tracing::subscriber::with_default(subscriber, || refusal.answer(&SESSION));
        assert_eq!(response.status(), status);
        let answer = to_bytes(response.into_body(), 1024).await.expect("body");
        assert_eq!(answer, body);

        let log = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
        assert_eq!(log.lines().count(), 1, "{log}");
        for part in [
            "ticket_refused".to_owned(),
            format!("account={:032x}", SESSION.account),
            "license=\"license-7\"".to_owned(),
            format!("reason={reason:?}"),
        ] {
            assert!(log.contains(&part), "{part} is not in {log}");
        }
    }
}
