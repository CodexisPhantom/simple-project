//! What scripts learn of the players of the real server, and how they let one go.

mod common;

use common::client::Client;
use common::{Server, write};
use sixm_net::handshake::CLOSE_KICKED;
use sixm_proto::{ControlMessage, LeaveReason};

const COMMAND: &str = "
    [[commands]]
    name = \"NAME\"
    args = { player = \"u32\" }
";

/// A package with the command `name`, which runs `body` and may do what `capabilities` say.
fn package(name: &str, capabilities: &str, body: &str) -> (String, String) {
    let command = COMMAND.replace("NAME", name);
    (
        format!("capabilities = [{capabilities}]\n{command}"),
        format!("RegisterCommand('{name}', function(_, args) {body} end)"),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scripts_see_the_players_and_one_with_the_grant_kicks_them() {
    let mut server = Server::with("players", |folder| {
        let (manifest, script) = package(
            "warden",
            r#""players.read", "players.admin""#,
            "for _, id in ipairs(GetPlayers()) do
                local ping = GetPlayerPing(id)
                print('here: ' .. id .. ' ' .. GetPlayerName(id) .. ' ' .. tostring(ping < 1000))
            end
            if args.player > 0 then
                KickPlayer(args.player, 'come back later')
                print('kicked ' .. args.player)
            end",
        );
        write(folder, "warden", &manifest, &script);
        let (manifest, script) = package(
            "tourist",
            r#""players.read""#,
            "print(pcall(KickPlayer, args.player, 'mine'))
            print(pcall(GetPlayerName, 99))",
        );
        write(folder, "tourist", &manifest, &script);
        let cfg = "[resources]\nstart = [\"warden\", \"tourist\"]\n\n\
                   [capabilities.warden]\ngrant = [\"players.admin\"]\n";
        std::fs::write(folder.join(common::CONFIG), cfg).expect("server.toml");
    });
    let address = server.address();
    let mut ann = Client::join(&address, "ann").await;
    let bob = Client::join(&address, "bob").await;
    server.logs("name=\"bob\"");

    // Without the capability nothing happens, and the error says what is missing.
    server.type_line(&format!("tourist {}", bob.session));
    let log = server.logs("no player 99 is connected");
    assert!(log.contains("players.admin"), "{log}");

    server.type_line(&format!("warden {}", bob.session));
    // First, since it shows the log when the script did not get there.
    let log = server.logs(&format!("kicked {}", bob.session));
    let kicked = (CLOSE_KICKED, "come back later".to_owned());
    assert_eq!(bob.ended().await, kicked);
    let [ann_is_here, bob_is_here] = [(&ann, "ann"), (&bob, "bob")]
        .map(|(it, name)| log.find(&format!("here: {} {name} true", it.session)));
    assert!(ann_is_here.is_some() && ann_is_here < bob_is_here, "{log}");
    let left = loop {
        if let ControlMessage::PlayerLeft { session, reason } = ann.hear().await {
            break (session, reason);
        }
    };
    assert_eq!(left, (bob.session, LeaveReason::Kicked));

    // He is nobody any more.
    server.type_line(&format!("warden {}", bob.session));
    server.logs(&format!("no player {} is connected", bob.session));
}
