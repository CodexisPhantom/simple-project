//! The programs together (#542): the services, a `sixm-server` with a sample resource, the launcher
//! and players. The layer and the game are stand-ins.
//!
//! It skips without `SIXM_TEST_DATABASE_URL`, and unless `sixm-server` and `sixm-bot` are built.

use std::net::{SocketAddr, UdpSocket};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use sixm_central::{AppState, SigningKeyEntry, build_router};
use sixm_proto::ControlMessage;
use sixm_security::services::{BrowseQuery, Kept, ServicesClient, TokenStore};
use zeroize::Zeroizing;

use super::account::Memory;
use super::*;
use crate::ui::{AccountState, Screen};

#[allow(dead_code, reason = "the server's own tests use the rest")]
#[path = "../../../../server/tests/common/client.rs"]
mod client;

const PASSWORD: &str = "correct horse battery staple";

struct Hosted {
    process: Child,
    folder: PathBuf,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        if std::thread::panicking() {
            let logs = fs::read_dir(self.folder.join("logs")).into_iter().flatten();
            for log in logs.flatten() {
                eprintln!("{}", fs::read_to_string(log.path()).unwrap_or_default());
            }
        }
    }
}

/// A program of the workspace, next to the folder of the test.
fn program(name: &str) -> Option<PathBuf> {
    let test = std::env::current_exe().expect("this test");
    let built = test.parent()?.parent()?;
    let file = built.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    file.is_file().then_some(file)
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("a folder") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copied");
        }
    }
}

#[test]
fn a_player_goes_from_the_list_of_the_launcher_onto_a_server() {
    let database = std::env::var("SIXM_TEST_DATABASE_URL").ok();
    let programs = program("sixm-server").zip(program("sixm-bot"));
    let (Some(database_url), Some((server_program, bot_program))) = (database, programs) else {
        eprintln!("no database, or sixm-server and sixm-bot are not built; skipping");
        return;
    };
    let _turn = TURN.lock();
    let folder = folder("together");

    // The services.
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let config = sixm_central::Config {
        database_url: database_url.clone(),
        pool_size: 2,
        argon2_memory_kib: 64,
        argon2_iterations: 1,
        // The key of the fixture, which this build embeds.
        signing_keys: vec![SigningKeyEntry {
            kid: 1,
            secret: Zeroizing::new([0x11; 32]),
        }],
        ..sixm_central::Config::default()
    };
    let state = runtime.block_on(AppState::connect(&config));
    let state = state.expect("test database");
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
    let listener = listener.expect("a port");
    let services = format!("http://{}/", listener.local_addr().expect("address"));
    let router = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    runtime.spawn(async move { axum::serve(listener, router).await });

    // A server with a resource of the guide, which puts itself on the list.
    let free = UdpSocket::bind("127.0.0.1:0").expect("a port");
    let address = free.local_addr().expect("address").to_string();
    drop(free);
    let hosted = folder.join("server");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples");
    copy(&examples.join("phone"), &hosted.join("resources/phone"));
    let name = format!("Together {}", std::process::id());
    let settings = format!(
        "[server]\nname = \"{name}\"\naccounts = \"optional\"\naddress = \"{address}\"\n\
         [net]\nbind = \"{address}\"\n[services]\nbase_url = \"{services}\"\n"
    );
    fs::write(hosted.join("config.toml"), settings).expect("config.toml");
    let cfg = "grant phone command.broadcast\nensure phone\n";
    fs::write(hosted.join("server.cfg"), cfg).expect("server.cfg");
    let process = Command::new(server_program)
        .arg("--config")
        .arg(hosted.join("config.toml"))
        .env("SIXM_LOG_DIR", hosted.join("logs"))
        .env("SIXM_LOG_CONSOLE", "0")
        // Its console ends the server when its input does.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the server runs");
    let _server = Hosted {
        process,
        folder: hosted,
    };

    // Somebody with an account.
    let api = ServicesClient::new(&services, Duration::from_secs(20)).expect("a client");
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let email = format!("together-{}@example.test", now.expect("a clock").as_nanos());
    api.register(&email, PASSWORD, "Ana").expect("made");
    let pool = runtime.block_on(sqlx_postgres::PgPool::connect(&database_url));
    let pool = pool.expect("pool");
    let secret = "SELECT payload->>'secret' AS secret FROM account.mail_job \
                  WHERE to_address = $1::text::citext ORDER BY created_at LIMIT 1";
    let secret = sqlx_core::query::query(secret).bind(&email);
    let secret = runtime.block_on(secret.fetch_one(&pool)).expect("a mail");
    let secret: String = sqlx_core::row::Row::get(&secret, "secret");
    api.verify_email(&secret).expect("verified");
    let tokens = api.login(&email, PASSWORD).expect("logged in");

    let started = Instant::now();
    let asked = BrowseQuery {
        name: Some(name.clone()),
        ..BrowseQuery::default()
    };
    while api.browse(&asked).expect("a page").servers.is_empty() {
        assert!(started.elapsed().as_secs() < 30, "never on the list");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The launcher of that player, signed in from the last time.
    let (app, _window) = open();
    let (_, root) = with_client(&app, &folder);
    plays(&root, "exec sleep 60");
    let file = folder.join("config.toml");
    let mut settings = fs::read_to_string(&file).expect("settings");
    settings += &format!("\n[services]\nbase_url = \"{services}\"\n");
    fs::write(&file, settings).expect("settings");
    let store = Memory::default();
    let kept = Kept {
        email,
        refresh_token: tokens.refresh_token.into(),
    };
    store.save(&kept).expect("saved");
    let places = Places {
        store: Some(Arc::new(store)),
        ask: super::super::servers::ask,
        ..places(&folder)
    };
    let shell = Shell::new(&app, places);
    app.invoke_go(Screen::Browser);
    shell.resume_account();
    shell.finish_jobs();
    assert_eq!(app.get_account().state, AccountState::SignedIn);
    let rows = app.get_servers().servers;
    let row = rows.iter().find(|row| row.name == name.as_str());
    app.invoke_join(row.expect("the server is shown"));
    wait(&shell, "the start", |app| app.get_trip().leg == Leg::Client);

    // In the place of the layer and the client: the launch file, and where it says to.
    let launch = sixm_layers::handoff::consume(&folder.join("launch"), SystemTime::now());
    let launch = launch.expect("readable").expect("a launch file");
    assert_eq!(launch.target.to_string(), address);
    let ticket = launch.ticket.expect("a ticket").0.to_vec();
    // A ticket that is not good is refused, so this one counted.
    let mut ana = runtime.block_on(async {
        let ana = client::Client::greet(&address, None, Some(ticket)).await;
        let mut ana = ana.expect("the server takes the ticket");
        ana.resource("phone").await;
        ana
    });

    // And a bot walks around with them.
    let mut bot = Command::new(bot_program);
    bot.args(["--server", &address, "--scenario", "walk"])
        .args(["--name", "bob", "--duration", "2s"])
        .env("SIXM_LOG_DIR", folder.join("bot-logs"))
        .stdout(Stdio::null());
    assert!(bot.status().expect("the bot runs").success());
    runtime.block_on(async {
        loop {
            if let ControlMessage::PlayerJoined { name, .. } = ana.hear().await
                && name == "bob"
            {
                break;
            }
        }
    });
}
