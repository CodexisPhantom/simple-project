//! The exit run of M8, without the launcher and the game: a player registers, logs in, finds a server
//! that nobody had to approve, and joins it with a ticket.
//!
//! It goes through every call that the client of launchers and servers has, over HTTP. It is also what a
//! restored backup has to pass (services.md §13), so it needs nothing but a database.
//!
//! The test skips when `SIXM_TEST_DATABASE_URL` is unset; set it to run it.

use std::fs::File;
use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sixm_central::{AppState, Config, SigningKeyEntry, build_router};
use sixm_net::{AuthRefusal, TokenVerifier};
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_security::listing::ServerStatus;
use sixm_security::services::{
    BrowseQuery, Change, ListedServer, MAX_REPORT_TEXT_BYTES, ReportCategory, ServicesClient,
    ServicesError,
};
use sixm_security::{Accounts, Gate, PublicKeySet, ServerIdentity};
use sqlx_core::query::query;
use sqlx_core::row::Row;
use sqlx_postgres::PgPool;
use zeroize::Zeroizing;

const PASSWORD: &str = "correct horse battery staple";

fn refusal<T: std::fmt::Debug>(result: Result<T, ServicesError>) -> (u16, String) {
    match result {
        Err(ServicesError::Refused { status, code, .. }) => (status, code),
        other => panic!("{other:?}"),
    }
}

fn hello(ticket: Option<Vec<u8>>) -> Hello {
    Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 1,
        game_build_timestamp: 0,
        game_build_hash: 0,
        // The client always sends the name, and next to a ticket it does not count.
        dev_name: Some("ann".to_owned()),
        ticket,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_joins_a_server_that_nobody_approved() {
    let Ok(database_url) = std::env::var("SIXM_TEST_DATABASE_URL") else {
        eprintln!("SIXM_TEST_DATABASE_URL is not set; skipping the exit run");
        return;
    };
    let reports = std::env::temp_dir().join(format!("sixm-exit-run-{}", std::process::id()));
    let config = Config {
        database_url: database_url.clone(),
        pool_size: 2,
        argon2_memory_kib: 64,
        argon2_iterations: 1,
        // The key of the fixture, which this build embeds.
        signing_keys: vec![SigningKeyEntry {
            kid: 1,
            secret: Zeroizing::new([0x11; 32]),
        }],
        reports_dir: Some(reports.clone()),
        ..Config::default()
    };
    let state = AppState::connect(&config).await.expect("test database");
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

        // An operator starts a server, and it goes on the list.
        let identity = ServerIdentity::generate().expect("a key");
        let own_key = *identity.public_key().as_bytes();
        let info = r#"{"description":"a test"}"#.to_owned();
        let name = format!("Exit run {}", now.as_nanos());
        let mut server = ListedServer::new(client.clone(), identity, name.clone(), info);
        let status = ServerStatus {
            players_online: 3,
            max_players: 64,
            accounts: Accounts::Required,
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
        assert_eq!(page.servers[0].accounts, Accounts::Required);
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
        // The services take what the launcher sends for a report, up to the limit it knows.
        let report = |text: &str| {
            let category = ReportCategory::AbusiveNameOrTags;
            client.report_server(&tokens.access_token, &own_key, category, text)
        };
        assert_eq!(report(&"a".repeat(MAX_REPORT_TEXT_BYTES)), Ok(()));
        let too_long = report(&"a".repeat(MAX_REPORT_TEXT_BYTES + 1));
        assert_eq!(refusal(too_long), (422, "invalid_fields".to_owned()));

        let hello = hello(Some(ticket.to_vec()));
        let gate = Gate::new(Accounts::Required, 64, PublicKeySet::new(), own_key);
        gate.trust(beat.keys.expect("a heartbeat has them"));
        let admitted = gate.verify(&hello);
        assert!(admitted.expect("admitted").account.is_some());
        let again = gate.verify(&hello);
        assert_eq!(again, Err(AuthRefusal::ReplayedTicket));

        assert_eq!(server.delist(), Ok(()));
        assert!(client.browse(&asked).expect("a page").servers.is_empty());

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
        let tokens = client.login(&email, "another password").expect("logged in");
        client.delete_account(&tokens.access_token).expect("closed");
        let closed = client.login(&email, "another password").map(drop);
        assert_eq!(refusal(closed), (401, "invalid_credentials".to_owned()));
    });
}
