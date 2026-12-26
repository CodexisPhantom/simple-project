//! A script moves players between the routing buckets of the real server (scripting.md §10.5).

mod common;

use common::client::Client;
use common::{Server, write};
use sixm_proto::{BagScope, BagValue, ControlMessage};

const MANIFEST: &str = r#"capabilities = ["players.read", "routing.bucket", "statebag.write"]
    [[commands]]
    name = "move"
    args = { player = "u32", bucket = "u32" }

    [[commands]]
    name = "say"
    args = { text = "string" }
"#;

/// `say` gives every player a new word, and then the world.
const SCRIPT: &str = "RegisterCommand('move', function(_, args)
        SetPlayerRoutingBucket(args.player, args.bucket)
        print('in ' .. GetPlayerRoutingBucket(args.player))
    end)
    RegisterCommand('say', function(_, args)
        for _, id in ipairs(GetPlayers()) do
            Player(id).state.word = { value = args.text, replicated = true }
        end
        GlobalState.said = { value = args.text, replicated = true }
    end)";

/// Waits until `count` entities came or went for each client, which is up to a few ticks later. Then
/// has the script say `text`, and returns what each client heard until it did.
async fn say(
    server: &mut Server,
    clients: [&mut Client; 2],
    count: usize,
    text: &str,
) -> [Vec<ControlMessage>; 2] {
    let mut heard = [Vec::new(), Vec::new()];
    let is_change = |it: &ControlMessage| {
        matches!(
            it,
            ControlMessage::EntitySpawned { .. } | ControlMessage::EntityExit { .. }
        )
    };
    let [ann, bob] = clients;
    for (client, heard) in [&mut *ann, &mut *bob].into_iter().zip(&mut heard) {
        while heard.iter().filter(|it| is_change(it)).count() < count {
            heard.push(client.hear().await);
        }
    }
    server.type_line(&format!("say {text}"));
    let said = ControlMessage::StateBag {
        bag: BagScope::Global,
        key: "said".to_owned(),
        value: Some(BagValue::Text(text.to_owned())),
    };
    for (client, heard) in [ann, bob].into_iter().zip(&mut heard) {
        loop {
            let message = client.hear().await;
            if message == said {
                break;
            }
            heard.push(message);
        }
    }
    heard
}

/// The players whose word changed, and how many entities came, went, and skies there were.
fn sum_up(heard: &[ControlMessage]) -> (Vec<(u32, bool)>, [usize; 3]) {
    let words = heard.iter().filter_map(|message| match message {
        ControlMessage::StateBag {
            bag: BagScope::Player(session),
            value,
            ..
        } => Some((*session, value.is_some())),
        _ => None,
    });
    let count = |is: fn(&ControlMessage) -> bool| heard.iter().filter(|it| is(it)).count();
    let counts = [
        count(|it| matches!(it, ControlMessage::EntitySpawned { .. })),
        count(|it| matches!(it, ControlMessage::EntityExit { .. })),
        count(|it| matches!(it, ControlMessage::Environment { .. })),
    ];
    (words.collect(), counts)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn players_in_two_buckets_share_neither_entities_nor_state() {
    let mut server = Server::with("buckets", |folder| {
        write(folder, "arena", MANIFEST, SCRIPT);
        let cfg = "[resources]\nstart = [\"arena\"]\n\n\
                   [capabilities.arena]\ngrant = [\"routing.bucket\"]\n";
        std::fs::write(folder.join(common::CONFIG), cfg).expect("server.toml");
    });
    let address = server.address();
    let mut ann = Client::join(&address, "ann").await;
    let mut bob = Client::join(&address, "bob").await;
    server.logs("name=\"bob\"");
    let (ann_id, bob_id) = (ann.session, bob.session);
    let both = vec![(ann_id, true), (bob_id, true)];

    for heard in say(&mut server, [&mut ann, &mut bob], 2, "one").await {
        // Its own ped, and the other one.
        let (words, [came, went, _]) = sum_up(&heard);
        assert_eq!((words, came, went), (both.clone(), 2, 0));
    }

    let sides = [(ann_id, bob_id, 0), (bob_id, ann_id, 1)];
    server.type_line(&format!("move {bob_id} 3"));
    let heard = say(&mut server, [&mut ann, &mut bob], 1, "two").await;
    for (heard, (own, other, skies)) in heard.iter().zip(sides) {
        let words = vec![(other, false), (own, true)];
        assert_eq!(sum_up(heard), (words, [0, 1, skies]));
    }

    server.type_line(&format!("move {bob_id} 0"));
    let heard = say(&mut server, [&mut ann, &mut bob], 1, "three").await;
    for (heard, (_, other, skies)) in heard.iter().zip(sides) {
        let words = [vec![(other, true)], both.clone()].concat();
        assert_eq!(sum_up(heard), (words, [1, 0, skies]));
    }

    server.type_line(&format!("move {bob_id} 65536"));
    server.logs("the last routing bucket is 65535, got 65536");
}
