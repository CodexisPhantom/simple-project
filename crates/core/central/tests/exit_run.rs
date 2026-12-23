//! The exit run of M8, without the launcher and the game: a player registers, logs in, finds a licensed
//! server and joins it with a ticket, a server without a license stays small and off the list, and a
//! revoked license ends all of it.
//!
//! It goes through every call that the client of launchers and servers has, over HTTP. It is also what a
//! restored backup has to pass (services.md §13), so it needs nothing but a database.
//!
//! The test skips when `SIXM_TEST_DATABASE_URL` is unset; set it to run it.

use std::fs::File;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sixm_central::{AppState, Config, SigningKeyEntry, build_router};
use sixm_net::{AdmissionMode, AdmissionPolicy as _, AuthRefusal, DevAuth, TokenVerifier};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_security::listing::ServerStatus;
use sixm_security::services::{
    BrowseQuery, Change, LicenseEnd, ListedServer, ServicesClient, ServicesError,
};
use sixm_security::{AdmissionPolicy, Gate, LicenseFile, PublicKeySet, ServerIdentity};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use zeroize::Zeroizing;

const ADMIN: &str = "an-admin-token-of-more-than-32-characters";
const PASSWORD: &str = "correct horse battery staple";

/// An administrator, who has no client: `body` as JSON to `path`.
async fn administer(address: SocketAddr, path: &str, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("connected");
    let request = format!(
        "POST {path} HTTP/1.1\r\nhost: here\r\nauthorization: Bearer {ADMIN}\r\n\
         content-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("written");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("an answer");
    assert!(answer.starts_with("HTTP/1.1 2"), "{path}: {answer}");
    let (_, body) = answer.split_once("\r\n\r\n").expect("a body");
    body.to_owned()
}

fn refusal<T: std::fmt::Debug>(result: Result<T, ServicesError>) -> (u16, String) {
    match result {
        Err(ServicesError::Refused { status, code, .. }) => (status, code),
        other => panic!("{other:?}"),
    }
}

/// Names get into this server, and only eight players.
fn assert_small(gate: &Gate) {
    let ann = gate.verify(&hello(None), AdmissionMode::Developer);
    let ann = ann.expect("a name is enough");
    assert_eq!(ann.account, None);
    assert!(gate.admit(&ann, 7).is_ok(), "the eighth");
    assert!(gate.admit(&ann, 8).is_err(), "the ninth");
}

fn hello(ticket: Option<Vec<u8>>) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 0,
        game_build_hash: 0,
        // The client always sends the name, and with a ticket it does not count.
        dev_name: Some("ann".to_owned()),
        ticket,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_joins_a_licensed_server_until_its_license_is_revoked() {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the exit run");
        return;
    };
    // The keys of the fixture, which this build embeds.
    let key = |kid, seed| SigningKeyEntry {
        kid,
        secret: Zeroizing::new([seed; 32]),
    };
    let reports = std::env::temp_dir().join(format!("sixm-exit-run-{}", std::process::id()));
    let config = Config {
        database_url: database_url.clone(),
        pool_size: 2,
        argon2_memory_kib: 64,
        argon2_iterations: 1,
        signing_keys: vec![key(1, 0x11), key(32_768, 0x22)],
        reports_dir: Some(reports.clone()),
        ..Config::default()
    };
    let state = AppState::connect(&config).await.expect("test database");
    let state = state.with_admin_token(ADMIN).expect("long enough");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let address = listener.local_addr().expect("address");
    let router = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, router).await });

    let pool = PgPool::connect(&database_url).await.expect("pool");
    let base_url = format!("http://{address}/");
    let client = ServicesClient::new(&base_url, Duration::from_secs(20)).expect("a client");
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.expect("a clock");
    let email = format!("exit-{}@example.test", now.as_nanos());
    let license = r#"{"operator_email": "operator@example.test", "max_players": 64}"#;
    let license = administer(address, "/v1/licenses", license).await;
    let license: Value = serde_json::from_str(&license).expect("JSON");
    let text = |field: &str| license[field].as_str().expect("a text").to_owned();
    let (license_id, license_key) = (text("license_id"), text("license_key"));

    // The client blocks.
    tokio::task::block_in_place(|| {
        let run = tokio::runtime::Handle::current();
        client.register(&email, PASSWORD, "Player").expect("made");
        let login = refusal(client.login(&email, PASSWORD).map(drop));
        assert_eq!(login, (403, "email_not_verified".to_owned()));
        let secret = "SELECT payload->>'secret' AS secret FROM account.mail_job \
                      WHERE to_address = $1::text::citext ORDER BY created_at LIMIT 1";
        let secret = run.block_on(query(secret).bind(&email).fetch_one(&pool));
        let secret: String = secret.expect("a mail").get("secret");
        client.verify_email(&secret).expect("verified");
        let first = client.login(&email, PASSWORD).expect("logged in");
        let tokens = client.refresh(&first.refresh_token).expect("a new pair");
        assert!(tokens.access_expires_at > now.as_secs());
        assert_eq!(tokens.access_expires_in, 15 * 60);
        assert!(tokens.refresh_expires_at >= now.as_secs() + 30 * 24 * 60 * 60);

        // The operator gets a certificate, and the server goes on the list.
        let identity = ServerIdentity::generate().expect("a key");
        let own_key = *identity.public_key().as_bytes();
        let ticket = client.request_join_ticket(&tokens.access_token, &own_key);
        assert_eq!(
            refusal(ticket),
            (403, "server_not_licensed".to_owned()),
            "before it has a license"
        );
        // Without one it has nothing to register with either, and takes eight players.
        assert_small(&Gate::without_license(
            AdmissionPolicy::developer(0),
            DevAuth::default(),
        ));
        let wrong = client.issue_certificate("AAAA", &own_key);
        assert_eq!(refusal(wrong), (401, "invalid_license_key".to_owned()));
        let certificate = client.issue_certificate(&license_key, &own_key);
        let file = LicenseFile {
            certificate: certificate.expect("a certificate"),
            identity,
        };
        let keys = client.signing_keys().expect("keys");
        let claims = file.verify(&keys, now.as_secs()).expect("a good one");
        assert!(file.verify(PublicKeySet::embedded(), now.as_secs()).is_ok());
        let name = format!("Exit run {}", now.as_nanos());
        let mut server = ListedServer::new(client.clone(), file, name.clone());
        let status = ServerStatus {
            players_online: 3,
            max_players: 64,
            tick_rate: 30,
            protocol_version: 1,
            address: "203.0.113.7:30120".to_owned(),
            region: "eu west".to_owned(),
            tags: vec!["role & play".to_owned()],
        };
        assert_eq!(server.beat(&status).change, Some(Change::Listed));
        let beat = server.beat(&status);
        assert_eq!((beat.change, beat.wait.as_secs()), (None, 30));

        // A player finds it and joins.
        let asked = BrowseQuery {
            region: Some("eu west".to_owned()),
            tag: Some("role & play".to_owned()),
            protocol: Some(1),
            name: Some(name),
            ..BrowseQuery::default()
        };
        let page = client.browse(&asked).expect("a page");
        assert_eq!(page.servers.len(), 1);
        assert_eq!(page.servers[0].server_key, own_key);
        let other_tag = BrowseQuery {
            tag: Some("role".to_owned()),
            ..asked.clone()
        };
        assert!(
            client
                .browse(&other_tag)
                .expect("a page")
                .servers
                .is_empty()
        );
        let ticket = client
            .request_join_ticket(&tokens.access_token, &own_key)
            .expect("a ticket");
        assert_eq!(ticket.len(), 163);
        let hello = hello(Some(ticket.to_vec()));
        let gate = Gate::licensed(claims.into(), keys, own_key, DevAuth::default());
        gate.trust(beat.keys.expect("a heartbeat has them"));
        let admitted = gate.verify(&hello, AdmissionMode::Licensed);
        assert!(admitted.expect("admitted").account.is_some());
        let again = gate.verify(&hello, AdmissionMode::Licensed);
        assert_eq!(again, Err(AuthRefusal::ReplayedTicket));

        // The license is taken back.
        let revoke = format!("/v1/licenses/{license_id}/revoke");
        run.block_on(administer(address, &revoke, r#"{"reason": "a test"}"#));
        assert!(client.browse(&asked).expect("a page").servers.is_empty());
        let ticket = client.request_join_ticket(&tokens.access_token, &own_key);
        assert_eq!(refusal(ticket), (403, "license_revoked".to_owned()));
        let ended = Some(Change::Ended(LicenseEnd::Revoked));
        assert_eq!(server.beat(&status).change, ended, "the next heartbeat");
        assert_eq!(server.delist(), Ok(()), "also without a license");
        gate.end_license(8);
        assert_small(&gate);

        // A report of the player, and a file that is none.
        std::fs::create_dir_all(&reports).expect("a folder");
        let file = reports.join("of-the-player");
        std::fs::write(&file, "no zip").expect("a file");
        let send =
            || client.upload_diagnostics(&tokens.access_token, &File::open(&file).expect("it"));
        assert_eq!(refusal(send()), (422, "not_a_report".to_owned()));
        let mut zip = zip::ZipWriter::new(File::create(&file).expect("a file"));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("manifest.txt", options).expect("an entry");
        zip.finish().expect("a zip");
        let number = send().expect("taken");
        let kept = std::fs::read(reports.join(format!("{number}.zip"))).expect("kept");
        assert_eq!(kept, std::fs::read(&file).expect("the same"));
        std::fs::remove_dir_all(&reports).expect("removed");

        client.revoke(&tokens.access_token).expect("logged out");
        let refresh = client.refresh(&tokens.refresh_token).map(drop);
        assert_eq!(refusal(refresh).0, 401);

        // The mail is queued after the answer, so that its time tells nothing.
        let wrong = client.reset_password("not / a code", PASSWORD);
        assert_eq!(refusal(wrong), (400, "invalid_secret".to_owned()));
        client.ask_password_reset(&email).expect("asked");
        let queued = "SELECT payload->>'secret' AS secret FROM account.mail_job \
                      WHERE to_address = $1::text::citext AND payload->>'secret' <> $2";
        let started = std::time::Instant::now();
        let code: String = loop {
            let row = query(queued).bind(&email).bind(&secret);
            if let Some(row) = run.block_on(row.fetch_optional(&pool)).expect("mails") {
                break row.get("secret");
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no mail");
            std::thread::sleep(Duration::from_millis(20));
        };
        client
            .reset_password(&code, "another password")
            .expect("set");
        let old = client.login(&email, PASSWORD).map(drop);
        assert_eq!(refusal(old), (401, "invalid_credentials".to_owned()));
        client.login(&email, "another password").expect("logged in");
    });
}
