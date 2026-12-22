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

/// What a client heard until the server said `text` to all.
async fn until_said(client: &mut Client, text: &str) -> Vec<ControlMessage> {
    let said = ControlMessage::StateBag {
        bag: BagScope::Global,
        key: "said".to_owned(),
        value: Some(BagValue::Text(text.to_owned())),
    };
    let mut heard = Vec::new();
    loop {
        let message = client.hear().await;
        if message == said {
            return heard;
        }
        heard.push(message);
    }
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
        let cfg = "grant arena routing.bucket\nensure arena\n";
        std::fs::write(folder.join("server.cfg"), cfg).expect("server.cfg");
    });
    let address = server.address();
    let mut ann = Client::join(&address, "ann").await;
    let mut bob = Client::join(&address, "bob").await;
    server.logs("name=\"bob\"");
    let (ann_id, bob_id) = (ann.session, bob.session);
    let both = vec![(ann_id, true), (bob_id, true)];

    server.type_line("say one");
    for client in [&mut ann, &mut bob] {
        let (words, [came, went, _]) = sum_up(&until_said(client, "one").await);
        assert_eq!(words, both);
        // Its own ped, and the other one.
        assert_eq!((came, went), (2, 0));
    }

    server.type_line(&format!("move {} 3", bob_id));
    server.logs("player changed routing bucket");
    server.type_line("say two");
    for (client, other, skies) in [(&mut ann, bob_id, 0), (&mut bob, ann_id, 1)] {
        let own = vec![(client.session, true)];
        let (words, counts) = sum_up(&until_said(client, "two").await);
        assert_eq!(words, [vec![(other, false)], own].concat());
        assert_eq!(counts, [0, 1, skies]);
    }

    server.type_line(&format!("move {} 0", bob_id));
    server.logs("in 0");
    server.type_line("say three");
    for (client, other, skies) in [(&mut ann, bob_id, 0), (&mut bob, ann_id, 1)] {
        let (words, counts) = sum_up(&until_said(client, "three").await);
        assert_eq!(words, [vec![(other, true)], both.clone()].concat());
        assert_eq!(counts, [1, 0, skies]);
    }

    server.type_line(&format!("move {} 65536", bob_id));
    server.logs("the last routing bucket is 65535, got 65536");
}
