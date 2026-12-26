//! A player types a command into a chat, which is a resource like others: what it takes to run it
//! (scripting.md §10.3 and §10.8).

mod common;

use common::client::Client;
use common::{Server, write};
use sixm_proto::ControlMessage;
use sixm_security::{
    Direction, EventDeclaration, EventSchema, Field, FieldType, Limits, TextBounds, Value,
};
use sixm_telemetry::metrics::names;

const CHAT: &str = r#"
    capabilities = ["net.trigger"]

    [[events]]
    name = "chat:typed"
    direction = "client_to_server"
    fields = { from = "string:0..64", line = "string:0..256" }

    [[events]]
    name = "chat:said"
    direction = "server_to_client"
    fields = { line = "string:0..256" }
"#;
const CHAT_SCRIPT: &str = "RegisterNetEvent('chat:typed')
    AddEventHandler('chat:typed', function(it, source)
        local ok, why = pcall(ExecuteCommand, source, it.line)
        if not ok then
            TriggerClientEvent('chat:said', source, { line = 'not allowed' })
            print('refused: ' .. why)
        end
    end)";
const TYPED: u32 = 0;
const SAID: u32 = 1;

const GATE: &str = r#"
    capabilities = ["players.read"]

    [[commands]]
    name = "gate"
    restricted = true
    args = { state = "enum(open,shut)" }
"#;
const GATE_SCRIPT: &str = "RegisterCommand('gate', function(source, args)
        local may = source and IsPlayerAceAllowed(source, 'command.gate')
        local other = source and IsPlayerAceAllowed(source, 'command.other')
        print('the gate is ' .. args.state .. ' for ' .. tostring(source or 'the console'))
        print('asked: ' .. tostring(may) .. ' ' .. tostring(other))
        print(pcall(IsPlayerAceAllowed, 99, 'command.gate'))
    end)";

/// Ann is in a group that may move the gate.
const CFG: &str = r#"
[resources]
start = ["gate", "chat"]

[capabilities.gate]
grant = ["command.gate"]

[capabilities.chat]
grant = ["command.gate"]

[groups]
keepers = ["identifier:dev:ann"]

[rights."group.keepers"]
allow = ["command.gate"]
"#;

fn typed(chat: u32, from: &str, line: &str) -> ControlMessage {
    let text = |name| Field::required(name, FieldType::Text(TextBounds { min: 0, max: 256 }));
    let fields = vec![text("from"), text("line")];
    let typed = EventDeclaration::new("chat:typed", Direction::ClientToServer, fields);
    let typed = EventSchema::declare(typed, &Limits::default()).expect("a schema");
    let payload = typed.encode(&[("from", Value::Text(from)), ("line", Value::Text(line))]);
    ControlMessage::NetEvent {
        resource: chat,
        event: TYPED,
        payload: payload.expect("it fits").as_bytes().to_vec(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restricted_command_needs_a_player_that_may_run_it() {
    let mut server = Server::with("chat", |folder| {
        write(folder, "chat", CHAT, CHAT_SCRIPT);
        write(folder, "gate", GATE, GATE_SCRIPT);
        std::fs::write(folder.join(common::CONFIG), CFG).expect("server.toml");
    });
    let address = server.address();
    server.logs("keeps nobody out who takes that name");
    let mut ann = Client::join(&address, "ann").await;
    let mut bob = Client::join(&address, "bob").await;
    let chat = ann.resource("chat").await;

    ann.send(&typed(chat, "ann", "gate open")).await;
    server.logs(&format!("the gate is open for {}", ann.session));
    let log = server.logs("no player 99 is connected");
    assert!(log.contains("asked: true false"), "{log}");

    // What he says about himself changes nothing. He gets an answer, so he is still there.
    bob.send(&typed(chat, "ann", "gate shut")).await;
    loop {
        if let ControlMessage::NetEvent { event, .. } = bob.hear().await {
            assert_eq!(event, SAID);
            break;
        }
    }
    let log = server.logs("refused: capability-denied");
    assert!(log.contains("may not run `gate`"), "{log}");
    assert!(!log.contains("the gate is shut"), "{log}");

    server.type_line("gate shut");
    server.logs("the gate is shut for the console");
    let metrics = server.answers("metrics json", "}\n");
    let denied = format!("\"{}\":1", names::SERVER_COMMANDS_DENIED_TOTAL);
    assert!(metrics.contains(&denied), "{metrics}");
}
