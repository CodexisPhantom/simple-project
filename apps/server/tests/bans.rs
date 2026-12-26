//! The ban list of the real server: its console, its file and the scripts with the grant for it.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use common::client::Client;
use common::{Server, write};
use sixm_net::handshake::{CLOSE_KICKED, JoinError};
use sixm_proto::{REJECT_AUTH, REJECT_BANNED};
use sixm_security::{
    KeyList, PublicKeySet, RegisteredKid, ServerIdentity, SigningKey, TicketClaims, Validity,
};

/// As large as the services make them.
const ANN: u128 = u128::MAX - 1;
const BOB: u128 = u128::MAX - 2;

fn validity(seconds: u64) -> Validity {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let issued_at = now.expect("after 1970").as_secs();
    Validity {
        issued_at,
        expires_at: issued_at + seconds,
    }
}

/// What signs the tickets.
fn signer() -> SigningKey {
    SigningKey::from_seed(&[0x11; 32])
}

/// The `[services]` of a server: they only say which key signs the tickets.
fn services() -> String {
    let mut keys = PublicKeySet::new();
    let key = signer().public_key();
    keys.insert(RegisteredKid(1), key).expect("a new kid");
    let keys = KeyList::from_set(&keys).encode();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let request = BufReader::new(stream.try_clone().expect("a copy")).lines();
            let _ = request
                .map_while(Result::ok)
                .take_while(|it| !it.is_empty())
                .count();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                keys.len()
            );
            let _ = stream.write_all(&[head.as_bytes(), &keys].concat());
        }
    });
    format!("[services]\nbase_url = \"http://{address}\"\n")
}

/// A server that knows the key of the tickets.
fn with_accounts(name: &str, prepare: impl FnOnce(&Path)) -> Server {
    let server = Server::run(name, &[], &services(), prepare);
    server.logs("the keys that sign join tickets are known");
    server
}

/// Gives the server in `folder` its key, and returns the half that tickets are for.
fn known_by(folder: &Path) -> [u8; 32] {
    let identity = ServerIdentity::load_or_create(&folder.join("server-identity.toml"));
    *identity.expect("a key").public_key().as_bytes()
}

async fn greet(address: &str, account: u128, server_key: [u8; 32]) -> Result<Client, JoinError> {
    static TICKETS: AtomicU32 = AtomicU32::new(1);
    let claims = TicketClaims {
        kid: RegisteredKid(1),
        validity: validity(60),
        nonce: TICKETS.fetch_add(1, Ordering::Relaxed).into(),
        account,
        session: 1,
        server_key,
    };
    let ticket = claims.encode(&signer()).to_vec();
    Client::greet(address, None, Some(ticket)).await
}

async fn join(address: &str, account: u128, server_key: [u8; 32]) -> Result<Client, String> {
    match greet(address, account, server_key).await {
        Ok(client) => Ok(client),
        Err(JoinError::Rejected(reject)) => {
            assert_eq!(reject.code, REJECT_BANNED, "{}", reject.message);
            Err(reject.message)
        }
        Err(error) => panic!("{error}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ban_from_the_console_counts_at_the_next_join() {
    let mut key = [0; 32];
    let mut server = with_accounts("bans", |folder| key = known_by(folder));
    let address = server.address();
    let mut ann = join(&address, ANN, key).await.expect("joined");
    server.logs(&format!("account={ANN}"));

    assert_eq!(server.answers("banlist", "\n"), "nobody is banned\n");
    let slip = server.answers("ban 1 2x griefing", "\n");
    assert!(slip.contains("no duration"), "{slip}");
    let answer = server.answers("ban 1 7d blew up the bus", "\n");
    assert!(
        answer.starts_with(&format!("banned {ANN} until 20")),
        "{answer}"
    );
    let file = std::fs::read_to_string(server.folder.join("bans.toml")).expect("the file");
    assert!(file.contains(&ANN.to_string()), "{file}");

    // Who is on the server stays there.
    ann.hear().await;
    let why = join(&address, ANN, key).await.err().expect("refused");
    assert!(
        why.starts_with("You are banned from this server until 20"),
        "{why}"
    );
    assert!(why.ends_with("UTC. Reason: blew up the bus"), "{why}");
    server.logs("a banned account is refused");
    join(&address, BOB, key).await.expect("another account");
    let list = server.answers("banlist", "\n");
    assert!(
        list.contains("by console on 20") && list.contains("blew up the bus"),
        "{list}"
    );

    let answer = server.answers(&format!("unban {ANN}"), "\n");
    assert_eq!(answer, format!("{ANN} may join again\n"));
    join(&address, ANN, key).await.expect("joined again");
    let answer = server.answers("unban 1", "\n");
    assert_eq!(answer, format!("{ANN} is not banned\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_with_the_grant_bans_and_kicks() {
    let mut key = [0; 32];
    let mut server = with_accounts("bans-script", |folder| {
        key = known_by(folder);
        let commands = |capability: &str| {
            format!(
                "capabilities = [{capability}]
                [[commands]]
                name = \"NAME\"
                args = {{ player = \"u32\" }}"
            )
        };
        let warden = commands("\"players.ban\"").replace("NAME", "warden")
            + "\n[[commands]]\nname = \"pardon\"\nargs = { player = \"u32\" }";
        let script = "RegisterCommand('warden', function(_, args)
                BanPlayer(args.player, 'day', 'come back tomorrow')
            end)
            RegisterCommand('pardon', function(_, args)
                UnbanPlayer(args.player)
                print('pardoned ' .. args.player)
            end)";
        write(folder, "warden", &warden, script);
        let script = "RegisterCommand('tourist', function(_, args)
                print(pcall(BanPlayer, args.player, 'permanent', 'mine'))
            end)";
        write(
            folder,
            "tourist",
            &commands("").replace("NAME", "tourist"),
            script,
        );
        let cfg = "[resources]\ndev_mode = true\nstart = [\"warden\", \"tourist\"]\n\n\
                   [capabilities.warden]\ngrant = [\"players.ban\"]\n";
        std::fs::write(folder.join(common::CONFIG), cfg).expect("server.toml");
    });
    let address = server.address();
    let ann = join(&address, ANN, key).await.expect("joined");
    server.logs(&format!("account={ANN}"));

    server.type_line("tourist 1");
    let log = server.logs("false");
    assert!(log.contains("players.ban"), "{log}");

    server.type_line("warden 1");
    let kicked = (CLOSE_KICKED, "come back tomorrow".to_owned());
    assert_eq!(ann.ended().await, kicked);
    let why = join(&address, ANN, key).await.err().expect("refused");
    assert!(why.ends_with("Reason: come back tomorrow"), "{why}");

    // The number of somebody who left still says who it was.
    server.type_line("pardon 1");
    server.logs("pardoned 1");
    join(&address, ANN, key).await.expect("joined again");
    server.type_line("pardon 1");
    server.logs("player 1 is not banned");
}

/// No key is built in: whoever has the sources would have its secret half too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_services_no_ticket_is_good() {
    let mut key = [0; 32];
    let required = "[server]\naccounts = \"required\"\n";
    let server = Server::run("no-services", &[], required, |folder| {
        key = known_by(folder)
    });
    server.logs("nobody can join, because no account can be checked");
    match greet(&server.address(), ANN, key).await {
        Err(JoinError::Rejected(reject)) => assert_eq!(reject.code, REJECT_AUTH),
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("a stranger is in"),
    }
}

/// Names are free, so such a ban would only look like one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_has_no_account_cannot_be_banned() {
    let mut server = Server::start("bans-dev");
    let _ann = Client::join(&server.address(), "ann").await;
    server.logs("name=\"ann\"");
    let answer = server.answers("ban ann", "\n");
    assert!(answer.contains("only accounts can be banned"), "{answer}");
    let answer = server.answers("ban nobody", "\n");
    assert_eq!(answer, "no player nobody is or was here\n");
}

#[test]
fn a_damaged_list_stops_the_start() {
    let folder = std::env::temp_dir().join(format!("sixm-bans-damaged-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("bans.toml"), "[[ban]]\naccount =").expect("written");
    let config = folder.join(common::CONFIG);
    std::fs::write(&config, "[net]\nbind = \"127.0.0.1:0\"\n").expect("written");
    let ended = std::process::Command::new(env!("CARGO_BIN_EXE_sixm-server"))
        .arg("--config")
        .arg(config)
        .env("SIXM_LOG_DIR", folder.join("logs"))
        .output();
    let ended = ended.expect("it runs");
    let _ = std::fs::remove_dir_all(&folder);
    let said = String::from_utf8_lossy(&ended.stderr);
    assert!(!ended.status.success());
    assert!(said.contains("bans.toml is damaged: line 2"), "{said}");
}
