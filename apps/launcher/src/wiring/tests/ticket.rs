//! To a server of the list, with a ticket that the services give.

use std::sync::atomic::{AtomicU32, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_layers::handoff::{PENDING_FILE, USED_FILE};
use sixm_net::Fingerprint;
use sixm_proto::{PROTOCOL, encode_version};
use sixm_security::Accounts;
use sixm_security::listing::{Listing, ListingPage};
use sixm_security::services::{Kept, ServerInfo, TokenStore};

use super::account::Memory;
use super::http::Services;
use super::*;
use crate::ui::{AccountPage, AccountState, Needs, Said};

const PLACE: &str = "play.example.net:7";

fn listed(number: u8) -> Listing {
    Listing {
        server_key: [number; 32],
        name: format!("Server {number}"),
        address: PLACE.to_owned(),
        region: String::new(),
        tags: Vec::new(),
        players_online: 0,
        max_players: 0,
        protocol_version: encode_version(PROTOCOL),
        accounts: Accounts::Required,
        last_seen: 0,
    }
}

/// Servers that are on no list and whose address says what they want. The others say nothing.
fn says(target: &ConnectTarget) -> Option<ServerInfo> {
    let accounts = match &*target.host() {
        "members.example" => Accounts::Required,
        "open.example" => Accounts::Optional,
        "lan.example" => Accounts::Off,
        _ => return None,
    };
    Some(ServerInfo {
        name: "Nights".to_owned(),
        description: "Slow cars only".to_owned(),
        region: "eu".to_owned(),
        tags: vec!["rp".to_owned()],
        players_online: 3,
        max_players: 64,
        accounts,
        version: "0.1.0".to_owned(),
        protocol: encode_version(PROTOCOL),
        game_build: None,
        server_key: URL_SAFE_NO_PAD.encode([9; 32]),
        pages: None,
    })
}

/// What the services do and were asked.
#[derive(Default)]
struct Desk {
    /// The keys of the servers that a ticket was wanted for.
    asked: Vec<String>,
    /// Said in the place of a ticket.
    refusal: Option<(u16, &'static str)>,
    is_session_over: bool,
}

/// Two servers that say they are at the same place, and one player.
fn services(desk: &Arc<Mutex<Desk>>) -> Services {
    let desk = Arc::clone(desk);
    let mut number = 0;
    Services::new(move |request| {
        let mut desk = desk.lock().expect("the desk");
        let refused = |status, code: &str| (status, format!(r#"{{"error":"{code}"}}"#).into());
        let path = request.path.split('?').next().expect("a path");
        match path {
            "/v1/servers" => {
                let servers = vec![listed(1), listed(2)];
                let has_more = false;
                (200, ListingPage { servers, has_more }.encode())
            }
            "/v1/sessions/refresh" if desk.is_session_over => refused(401, "invalid_token"),
            "/v1/sessions/refresh" => {
                number += 1;
                let tokens = format!(
                    r#"{{"access_token":"access-{number}","access_expires_at":0,"access_expires_in":900,
                        "refresh_token":"refresh-{number}","refresh_expires_at":1800576000}}"#
                );
                (200, tokens.into())
            }
            "/v1/join-tickets" => {
                assert!(request.head.contains("bearer access-"), "{}", request.head);
                if let Some((status, code)) = desk.refusal {
                    return refused(status, code);
                }
                let body: serde_json::Value = serde_json::from_str(&request.body).expect("JSON");
                desk.asked
                    .push(body["server_key"].as_str().expect("a key").to_owned());
                let ticket = URL_SAFE_NO_PAD.encode([desk.asked.len() as u8; 163]);
                let answer = format!(r#"{{"ticket":"{ticket}","expires_at":0}}"#);
                (200, answer.into())
            }
            other => panic!("{other}"),
        }
    })
}

struct Player {
    app: App,
    _window: Rc<MinimalSoftwareWindow>,
    shell: Rc<Shell>,
    folder: PathBuf,
    desk: Arc<Mutex<Desk>>,
    services: Services,
}

impl Player {
    /// Somebody with the client, the game and the list, who is not signed in.
    fn new(name: &str) -> Self {
        let folder = folder(name);
        let (app, window) = open();
        let (_, root) = with_client(&app, &folder);
        plays(&root, "exec sleep 20");
        let desk = Arc::default();
        let services = services(&desk);
        let file = folder.join("config.toml");
        let mut settings = fs::read_to_string(&file).expect("settings");
        settings += &format!("\n[services]\nbase_url = \"{}\"\n", services.address);
        fs::write(&file, settings).expect("settings");
        let store = Memory::default();
        let kept = Kept {
            email: "ana@example.test".to_owned(),
            refresh_token: "refresh-0".to_owned().into(),
        };
        store.save(&kept).expect("saved");
        let places = Places {
            store: Some(Arc::new(store)),
            ask: says,
            ..places(&folder)
        };
        let shell = Shell::new(&app, places);
        app.invoke_go(Screen::Browser);
        shell.finish_jobs();
        fs::create_dir_all(folder.join("status")).expect("a folder");
        Self {
            app,
            _window: window,
            shell,
            folder,
            desk,
            services,
        }
    }

    fn sign_in(&self) {
        self.shell.resume_account();
        self.shell.finish_jobs();
        assert_eq!(self.app.get_account().state, AccountState::SignedIn);
    }

    /// Presses the second row.
    fn join(&self) {
        self.app.set_trouble(Trouble::default());
        let row = self.app.get_servers().servers.row_data(1).expect("a row");
        self.app.invoke_join(row);
    }

    fn wait_for_start(&self) {
        wait(&self.shell, "the start", |app| {
            app.get_trip().leg == Leg::Client
        });
    }

    fn wait_for(&self, problem: Problem) -> Trouble {
        wait(&self.shell, "the trouble", |app| {
            app.get_trouble().problem != Problem::None
        });
        let trouble = self.app.get_trouble();
        assert_eq!(trouble.problem, problem, "{trouble:?}");
        assert!(self.shell.state().journey.is_none());
        trouble
    }

    fn report(&self, written: u64, server: &str, error: serde_json::Value) {
        let install = self.shell.in_use().expect("a layer").2.install;
        let pid = (self.shell.state().journey.as_ref())
            .expect("a journey")
            .pid();
        let status = serde_json::json!({
            "schema": 1, "phase": "in_game", "loader_state": "initialised", "pid": pid,
            "written_unix_ms": written, "dll_path": install.join("sixm-client.dll"),
            "dll_version": "0.1.0", "host_profile": "larp-amd", "protocol_version": 1,
            "server_state": server, "last_error": error,
        });
        let file = self.folder.join("status").join("sixm-client.json");
        fs::write(file, status.to_string()).expect("a file");
    }

    /// Takes the launch file, as the client does.
    fn take(&self) -> serde_json::Value {
        let launch = self.folder.join("launch");
        let used = launch.join(USED_FILE);
        fs::rename(launch.join(PENDING_FILE), &used).expect("a launch file");
        let text = fs::read_to_string(used).expect("a file");
        for secret in ["access-", "refresh-", "ana@"] {
            assert!(!text.contains(secret), "{text}");
        }
        serde_json::from_str(&text).expect("JSON")
    }

    fn asked(&self) -> usize {
        self.desk.lock().expect("the desk").asked.len()
    }
}

/// The server is asked once on the way, for its pages and for what it wants of the player.
#[test]
fn a_server_is_asked_once_for_the_whole_trip() {
    static ASKED: AtomicU32 = AtomicU32::new(0);
    let folder = folder("asked-once");
    let (app, _window) = open();
    with_client(&app, &folder);
    let desk = Arc::default();
    let services = services(&desk);
    let file = folder.join("config.toml");
    let mut settings = fs::read_to_string(&file).expect("settings");
    settings += &format!("\n[services]\nbase_url = \"{}\"\n", services.address);
    fs::write(&file, settings).expect("settings");
    let places = Places {
        ask: |target| {
            ASKED.fetch_add(1, Ordering::Relaxed);
            says(target)
        },
        ..places(&folder)
    };
    let bundle = server::archive(&[("libcef.dll", b"the browser")]);
    let dll = common::dll("SixM", "0.1.0");
    let offered = Server::offering(1, ("0.1.0", &dll), Some(("133.0.0", &bundle)));
    let (shell, _server) = served(&app, places, offered);
    shell.finish_jobs();
    app.invoke_connect("lan.example".into());
    shell.finish_jobs();
    assert!(folder.join("cef/133.0.0/version.txt").is_file());
    assert_eq!(ASKED.load(Ordering::Relaxed), 1);
}

fn expired() -> serde_json::Value {
    serde_json::json!({ "code": "ticket_expired", "message": "too old" })
}

fn stranger(key: Fingerprint) -> serde_json::Value {
    serde_json::json!({ "code": "new-server", "message": "new", "fingerprint": key.to_string() })
}

#[test]
fn a_ticket_goes_with_the_launch_and_is_renewed_once() {
    let _turn = TURN.lock();
    let it = Player::new("ticket");
    it.join();
    assert_eq!(it.app.get_trouble().problem, Problem::NoAccount);
    assert_eq!(it.app.get_trouble().subject, "play.example.net");
    assert!(!it.app.get_is_travelling());

    it.sign_in();
    it.join();
    it.wait_for_start();
    let first = it.take();
    let ticket = |number: u8| URL_SAFE_NO_PAD.encode([number; 163]);
    assert_eq!(first["ticket"], ticket(1));
    assert_eq!(first["target"]["address"], PLACE);
    assert_eq!(first["origin"], "browser");
    let key = URL_SAFE_NO_PAD.encode([2; 32]);
    assert_eq!(
        it.desk.lock().expect("the desk").asked,
        std::slice::from_ref(&key)
    );

    // The list says which key the server has, so there is no question about it.
    it.report(1, "refused", stranger(Fingerprint::of_ed25519(&[2; 32])));
    let pins = it.folder.join("servers.txt");
    wait(&it.shell, "the pin", |_| pins.exists());
    assert_eq!(it.app.get_ask().question, Question::None);

    it.report(2, "refused", expired());
    let pending = it.folder.join("launch").join(PENDING_FILE);
    wait(&it.shell, "the next ticket", |_| pending.exists());
    // The client has not looked yet.
    for _ in 0..3 {
        it.shell.look_at_journey();
        it.shell.finish_jobs();
    }
    assert_eq!(it.asked(), 2);
    let second = it.take();
    assert_eq!(second["ticket"], ticket(2));
    for same in ["nonce", "target", "origin", "launcher", "channel"] {
        assert_eq!(second[same], first[same], "{same}");
    }

    it.report(3, "connecting", serde_json::Value::Null);
    wait(&it.shell, "the next try", |_| {
        let state = it.shell.state();
        let last = state.journey.as_ref().and_then(Journey::last);
        last.is_some_and(|it| it.written_unix_ms == 3)
    });
    it.report(4, "refused", expired());
    let trouble = it.wait_for(Problem::NoConnection);
    assert!(trouble.details.contains("too long"), "{}", trouble.details);
    assert!(it.app.get_can_retry());
    assert_eq!(it.asked(), 2);

    // The way from Home knows the key as well.
    it.app.set_trouble(Trouble::default());
    it.app.invoke_connect(PLACE.into());
    it.wait_for_start();
    assert_eq!(it.take()["ticket"], ticket(3));
    assert_eq!(it.desk.lock().expect("the desk").asked[2], key);
    // Whoever is there now has the key of the other row.
    it.report(5, "refused", stranger(Fingerprint::of_ed25519(&[1; 32])));
    it.wait_for(Problem::OtherServer);

    // A server that is on no list needs none of this.
    it.app.set_trouble(Trouble::default());
    it.app.invoke_connect("192.0.2.9".into());
    it.wait_for_start();
    assert_eq!(it.take().get("ticket"), None);
    assert_eq!(it.asked(), 3);
    it.app.invoke_cancel_trip();
}

#[test]
fn without_a_ticket_no_game_starts_and_the_reason_is_said() {
    let _turn = TURN.lock();
    let it = Player::new("no-ticket");
    it.sign_in();
    it.desk.lock().expect("the desk").refusal = Some((403, "email_not_verified"));
    it.join();
    let trouble = it.wait_for(Problem::NoTicket);
    assert!(
        trouble.details.contains("email_not_verified"),
        "{}",
        trouble.details
    );
    assert!(it.app.get_can_retry());
    assert!(!it.folder.join("launch").exists());

    {
        let mut desk = it.desk.lock().expect("the desk");
        desk.refusal = Some((401, "invalid_token"));
        desk.is_session_over = true;
    }
    it.join();
    it.wait_for(Problem::NoAccount);
    assert_eq!(it.app.get_account().state, AccountState::Over);
    assert_eq!(it.app.get_account_form().email, "ana@example.test");
    assert_eq!(it.app.get_account_page(), AccountPage::Closed);

    it.desk.lock().expect("the desk").is_session_over = false;
    let kept = Kept {
        email: "ana@example.test".to_owned(),
        refresh_token: "refresh-0".to_owned().into(),
    };
    let store = it.shell.places.store.clone().expect("a store");
    store.save(&kept).expect("saved");
    it.sign_in();
    it.services.stop();
    it.join();
    let trouble = it.wait_for(Problem::NoTicket);
    assert!(
        trouble.details.contains("cannot be reached"),
        "{}",
        trouble.details
    );
}

#[test]
fn a_server_that_is_on_no_list_says_itself_whom_it_lets_in() {
    let _turn = TURN.lock();
    let it = Player::new("own-word");
    let go = |address: &str| {
        it.app.set_trouble(Trouble::default());
        it.app.invoke_connect(address.into());
    };
    let arrive = |ticket: bool| {
        it.wait_for_start();
        let launch = it.take();
        assert_eq!(launch.get("ticket").is_some(), ticket, "{launch}");
        it.app.invoke_cancel_trip();
    };
    // As a guest.
    go("members.example");
    it.wait_for(Problem::NoAccount);
    for address in ["open.example", "lan.example"] {
        go(address);
        arrive(false);
    }
    assert_eq!(it.asked(), 0);

    it.sign_in();
    go("lan.example");
    arrive(false);
    assert_eq!(it.asked(), 0);
    go("members.example");
    arrive(true);
    go("open.example");
    // Nobody but the user vouches for the key of such a server.
    it.wait_for_start();
    it.report(1, "refused", stranger(Fingerprint::of_ed25519(&[9; 32])));
    wait(&it.shell, "the question", |app| {
        app.get_ask().question == Question::Trust
    });
    it.app.set_ask(Ask::default());
    assert!(it.take().get("ticket").is_some());
    it.app.invoke_cancel_trip();
    let key = URL_SAFE_NO_PAD.encode([9; 32]);
    assert_eq!(it.desk.lock().expect("the desk").asked, [&*key, &*key]);

    // Without the services one needs a guest, and nobody becomes one without knowing.
    it.desk.lock().expect("the desk").refusal = Some((503, "busy"));
    go("members.example");
    it.wait_for(Problem::NoTicket);
    go("open.example");
    it.wait_for(Problem::OnlyAsGuest);
    it.app.set_trouble(Trouble::default());
    it.app.invoke_retry();
    arrive(false);
}

#[test]
fn a_server_is_shown_before_anybody_goes_there() {
    let _turn = TURN.lock();
    let it = Player::new("greeting");
    let ask = |address: &str| {
        it.app.invoke_ask_server(address.into());
        it.app.get_greeting().said
    };
    assert_eq!(ask("not an address"), Said::Nothing);
    assert_eq!(ask("open.example"), Said::Asking);
    it.shell.finish_jobs();
    let shown = it.app.get_greeting();
    assert_eq!((&*shown.name, &*shown.about), ("Nights", "eu, rp"));
    assert_eq!((shown.players, shown.places), (3, 64));
    assert_eq!((shown.needs, &*shown.version), (Needs::Any, ""));

    // The answer for an address that is not in the field any more.
    ask("members.example");
    assert_eq!(ask("silent.example"), Said::Asking);
    it.shell.finish_jobs();
    assert_eq!(it.app.get_greeting().said, Said::Silent);
}
