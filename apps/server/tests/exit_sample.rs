//! The exit test of the scripting milestone without the game: a sample resource on the real server,
//! and players that get it from there (docs/plan/scripting.md §4.6).

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::client::Client;
use common::{Server, install, write};
use sixm_client_core::{
    ClientFrame, ClientScripts, GameEnd, Held, NetEnd, Outgoing, package_feed, queues,
};
use sixm_common::EntityId;
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, Vec3};
use sixm_net::{ConnectionLike, QuinnConnection, StreamWriter};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD, read_control};
use sixm_resources::store::cache::Cache;
use sixm_resources::{ClientTrust, Config, Session};
use sixm_scripting::{Config as ScriptConfig, ResourceProfile};
use sixm_security::ResourceMode;
use sixm_security::{
    Direction, EventDeclaration, EventSchema, Field, FieldType, Fingerprint, IntKind, IntRange,
    Limits, ResourceId, Value,
};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, SystemClock};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::{Instant, sleep, timeout};

/// Longer than anything takes that a test waits for.
const PATIENCE: Duration = Duration::from_secs(20);
/// The second event in the manifest of the sample.
const WALKED: u32 = 1;
const FRAME: Duration = Duration::from_millis(16);

/// A second resource: it asks the sample, lets players type commands, and does what it should not.
const ASKS: &str = r#"
client_scripts = ["client.lua"]
dependencies = ["tour@^1"]
capabilities = ["net.trigger"]

[[events]]
name = "asks:typed"
direction = "client_to_server"
fields = { line = "string:1..64" }

[[commands]]
name = "asks"

[[commands]]
name = "asks_hang"
"#;
const ASKS_SCRIPT: &str = r#"RegisterNetEvent("asks:typed")
AddEventHandler("asks:typed", function(typed, player)
    print(player, pcall(ExecuteCommand, player, typed.line))
end)
RegisterCommand("asks", function() print(`tour says {exports.tour:walked()}`) end)
RegisterCommand("asks_hang", function()
    while true do end
end)"#;
const ASKS_CLIENT: &str = r#"function Type(line)
    TriggerServerEvent("asks:typed", { line = line })
end"#;

const CFG: &str = r#"
[resources]
start = ["asks"]

[capabilities.tour]
grant = ["game.spawn", "command.tour_reset"]

[capabilities.asks]
grant = ["command.tour_reset"]

[groups]
guides = ["identifier:dev:ann"]

[rights."group.guides"]
allow = ["command.tour_reset"]
"#;

/// A client as the game has one, with the game that is not there.
struct Player {
    conn: QuinnConnection,
    writer: StreamWriter,
    messages: UnboundedReceiver<ControlMessage>,
    net: NetEnd,
    queues: GameEnd,
    frame: ClientFrame,
    game: Option<Arc<FakeGame>>,
    scripts: Option<ClientScripts>,
    /// Those that came before there was a game.
    early: Vec<ControlMessage>,
    /// The number the server has for the sample.
    tour: Option<u32>,
    session: Option<Session>,
    cache: Arc<Mutex<Cache>>,
    /// The most entities its game had at once.
    most: usize,
    /// Files of packages that came over the network.
    wanted: usize,
}

impl Player {
    async fn join(server: &Server, name: &str) -> Self {
        let client = Client::join(&server.address(), name).await;
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let frame = ClientFrame::new(&client.welcome, Arc::clone(&clock), Arc::clone(&clock));
        let config = Config::for_root(server.folder.join(name));
        let cache = Cache::open(&config, clock).expect("a cache");
        let session = Session {
            id: client.session,
            server: Fingerprint::from_bytes([0; 32]),
            trust: ClientTrust::default(),
            mode: ResourceMode::Developer,
            config,
        };
        let (conn, mut reader, writer) = client.split();
        let (heard, messages) = unbounded_channel();
        tokio::spawn(async move {
            let mut frame = [0; MAX_CONTROL_FRAME];
            while let Ok(len) = reader.read_frame(&mut frame).await {
                let message = read_control(&frame[..len]).expect("a control message");
                if heard.send(message).is_err() {
                    return;
                }
            }
        });
        let dropped = Registry::new().counter("dropped").expect("new");
        let (net, queues) = queues(dropped);
        Self {
            conn,
            writer,
            messages,
            net,
            queues,
            frame,
            game: None,
            scripts: None,
            early: Vec::new(),
            tour: None,
            session: Some(session),
            cache: Arc::new(Mutex::new(cache)),
            most: 0,
            wanted: 0,
        }
    }

    /// The game appears once the server has a ped for the player.
    fn begin(&mut self) {
        let Some(ped) = self.frame.own_ped() else {
            return;
        };
        let [x, y, z] = ped.known.position;
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let game = Arc::new(FakeGame::new(
            Arc::clone(&clock),
            ped.model,
            Vec3 { x, y, z },
        ));
        let config = ScriptConfig {
            cpu_deadline_client: PATIENCE,
            slice_client: PATIENCE,
            ..ScriptConfig::default()
        };
        let mut scripts = ClientScripts::new(config, clock, Arc::clone(&game) as _);
        let (feed, transfers) = package_feed();
        scripts.run_packages_of(feed);
        let session = self.session.take().expect("one game");
        let cache = Arc::clone(&self.cache);
        tokio::spawn(transfers.fetch(self.conn.clone(), session, cache));
        for message in self.early.drain(..) {
            scripts.hear(&message);
        }
        (self.game, self.scripts) = (Some(game), Some(scripts));
    }

    async fn frame(&mut self) {
        while let Ok(message) = self.messages.try_recv() {
            if let ControlMessage::ResourceStarted { resource, name } = &message
                && name == "tour"
            {
                self.tour = Some(*resource);
            }
            match &mut self.scripts {
                Some(scripts) => scripts.hear(&message),
                None => self.early.push(message.clone()),
            }
            assert!(self.net.message(SystemClock.monotonic_us(), message));
        }
        while let Ok(datagram) = timeout(Duration::ZERO, self.conn.recv_datagram()).await {
            let datagram = datagram.expect("connected");
            let now = SystemClock.monotonic_us();
            self.net.datagram(now, datagram.as_slice());
        }
        if self.game.is_none() {
            self.begin();
        }
        if let Some(game) = &self.game {
            game.advance();
        }
        let game = self.game.as_deref().map(|game| game as &dyn Game);
        self.frame.advance(game, &Held::default(), &mut self.queues);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let mut messages = Vec::new();
        while let Some(outgoing) = self.net.try_next(&mut buffer) {
            match outgoing {
                Outgoing::Update(len) => drop(self.conn.send_datagram(&buffer[..len])),
                Outgoing::Message(message) => messages.push(message),
            }
        }
        if let Some(scripts) = &mut self.scripts {
            scripts.tick(Some(&self.frame));
            let errors = scripts.host().take_errors();
            assert!(errors.is_empty(), "{errors:?}");
            messages.extend(scripts.take_outgoing());
        }
        for message in messages {
            if let ControlMessage::ResourceWantList { wants } = &message {
                self.wanted += wants.len();
            }
            self.writer.write_control(&message).await.expect("sent");
        }
        self.most = self.most.max(self.entities());
        sleep(FRAME).await;
    }

    /// Everything in its game: the players, and a guide.
    fn entities(&self) -> usize {
        self.game.as_ref().map_or(0, |game| game.entity_count())
    }

    /// Runs frames until `is_done`.
    async fn until(&mut self, what: &str, mut is_done: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is_done(self) {
            assert!(Instant::now() < end, "{what} takes too long");
            self.frame().await;
        }
    }

    fn resource(&self, name: &str) -> Option<ResourceId> {
        self.scripts.as_ref()?.running(name)
    }

    /// The value of a piece of Lua in a resource of this client.
    fn eval(&mut self, name: &str, source: &str) -> String {
        let id = self.resource(name).expect("it runs");
        let host = self.scripts.as_mut().expect("scripts").host();
        let vm = host.vm(id).expect("it runs");
        let source = format!("return tostring(({source}))");
        vm.lua().load(source).eval().expect("a value")
    }
}

/// Runs the frames of both players until `is_done`.
async fn both(
    ann: &mut Player,
    bob: &mut Player,
    what: &str,
    mut is_done: impl FnMut(&Player, &Player) -> bool,
) {
    let end = Instant::now() + PATIENCE;
    while !is_done(ann, bob) {
        assert!(Instant::now() < end, "{what} takes too long");
        tokio::join!(ann.frame(), bob.frame());
    }
}

/// What no script of the sample can send: more steps than its manifest allows.
fn walked_too_far() -> Vec<u8> {
    let any = FieldType::Int(IntRange::full(IntKind::U8));
    let fields = vec![
        Field::required("ped", FieldType::Entity),
        Field::required("steps", any),
    ];
    let walked = EventDeclaration::new("tour:walked", Direction::ClientToServer, fields);
    let walked = EventSchema::declare(walked, &Limits::default()).expect("a schema");
    let payload = walked.encode(&[
        ("ped", Value::Entity(EntityId::from_bits(1))),
        ("steps", Value::Int(200)),
    ]);
    payload.expect("it fits").as_bytes().to_vec()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sample_resource_does_what_a_resource_can() {
    let mut server = Server::with("exit-sample", |folder| {
        install(folder, "tour");
        write(folder, "asks", ASKS, ASKS_SCRIPT);
        let client = folder.join("resources/asks/client.lua");
        std::fs::write(client, ASKS_CLIENT).expect("written");
        std::fs::write(folder.join(common::CONFIG), CFG).expect("server.toml");
    });
    server.logs("asks 1.0.0 started");
    let mut ann = Player::join(&server, "ann").await;
    let mut bob = Player::join(&server, "bob").await;
    both(&mut ann, &mut bob, "the join", |ann, bob| {
        [ann, bob].iter().all(|it| {
            it.resource("tour").is_some() && it.resource("asks").is_some() && it.entities() == 2
        })
    })
    .await;
    assert!(ann.wanted > 0, "its packages came over the network");

    everybody_walks(&mut server, &mut ann, &mut bob).await;
    it_starts_again(&mut server, &mut ann, &mut bob).await;
    only_a_guide_starts_over(&server, &mut ann, &mut bob).await;
    what_is_wrong_is_said(&mut server, &mut bob).await;
    the_others_go_on(&mut server, &mut ann, &mut bob).await;
    who_comes_back_has_it(&server, ann).await;
    the_number_outlives(server).await;
}

/// An event to everybody, a ped that comes, walks and goes, an event back, a state and an export.
async fn everybody_walks(server: &mut Server, ann: &mut Player, bob: &mut Player) {
    server.type_line("tour 3");
    both(ann, bob, "the tour", |ann, bob| {
        [ann, bob]
            .iter()
            .all(|it| it.most == 3 && it.entities() == 2)
    })
    .await;
    let walked = "Entity(GetPlayerPed()).state.walked";
    ann.until("the state", |ann| ann.eval("tour", walked) == "3")
        .await;
    server.logs("bob walked 3 steps");
    server.type_line("asks");
    server.logs("tour says 6");
}

/// The number is stored, and the scripts of the players start again without another download.
async fn it_starts_again(server: &mut Server, ann: &mut Player, bob: &mut Player) {
    let wanted = (ann.wanted, bob.wanted);
    let before = (ann.resource("tour"), bob.resource("tour"));
    server.answers("restart tour", "tour 1.0.0 started");
    both(ann, bob, "the restart", |ann, bob| {
        let is_new = |it: &Player, before| {
            let now = it.resource("tour");
            now.is_some() && now != before && it.resource("asks").is_some()
        };
        is_new(ann, before.0) && is_new(bob, before.1)
    })
    .await;
    assert_eq!((ann.wanted, bob.wanted), wanted);
    server.type_line("asks");
    server.logs_times("tour says 6", 2);
}

async fn only_a_guide_starts_over(server: &Server, ann: &mut Player, bob: &mut Player) {
    bob.eval("asks", "Type('tour_reset')");
    bob.frame().await;
    let log = server.logs("may not run `tour_reset`");
    assert!(!log.contains("nobody walked"), "{log}");
    ann.eval("asks", "Type('tour_reset')");
    ann.frame().await;
    server.logs("nobody walked");
}

/// What the manifest does not allow is refused by name, and what never ends is ended.
async fn what_is_wrong_is_said(server: &mut Server, bob: &mut Player) {
    let line = |log: String, text: &str| {
        let line = log.lines().find(|it| it.contains(text));
        line.expect("the line").to_owned()
    };
    let too_far = ControlMessage::NetEvent {
        resource: bob.tour.expect("it runs"),
        event: WALKED,
        payload: walked_too_far(),
    };
    bob.writer.write_control(&too_far).await.expect("sent");
    let refused = "net event refused";
    let refused = line(server.logs(refused), refused);
    assert!(refused.contains("tour:walked"), "{refused}");
    assert!(refused.contains("steps"), "{refused}");
    server.type_line("asks_hang");
    let ended = "CPU budget exceeded";
    let ended = line(server.logs(ended), ended);
    assert!(ended.contains("[asks]"), "{ended}");
    assert!(ended.contains("main.lua:7"), "{ended}");
}

async fn the_others_go_on(server: &mut Server, ann: &mut Player, bob: &mut Player) {
    server.type_line("tour 2");
    both(ann, bob, "the last tour", |_, _| {
        server.logs("").matches("walked 2 steps").count() == 2
    })
    .await;
    let rows = server.answers("resmon json", "\"asks\"");
    let rows = rows.lines().filter(|it| it.starts_with('{'));
    let rows = rows.map(|row| ResourceProfile::parse(row).expect("a record"));
    let errors: Vec<_> = rows.map(|it| (it.resource, it.errors)).collect();
    assert_eq!(errors, [("tour".to_owned(), 0), ("asks".to_owned(), 1)]);
}

/// A second join finds the packages in the cache.
async fn who_comes_back_has_it(server: &Server, ann: Player) {
    drop(ann);
    let mut ann = Player::join(server, "ann").await;
    ann.until("the second join", |ann| {
        ann.resource("tour").is_some() && ann.resource("asks").is_some()
    })
    .await;
    assert_eq!(ann.wanted, 0);
}

/// The server dies, and another one with the same files goes on.
async fn the_number_outlives(mut server: Server) {
    let end = Instant::now() + PATIENCE;
    let is_kept = || {
        let files = std::fs::read_dir(server.folder.join("kvp/tour")).expect("its folder");
        let mut files = files
            .flatten()
            .filter_map(|it| std::fs::read(it.path()).ok());
        files.any(|file| file.ends_with(b"walked4"))
    };
    while !is_kept() {
        assert!(Instant::now() < end, "the disk takes too long");
        sleep(FRAME).await;
    }
    server.process.kill().expect("it runs");
    server.process.wait().expect("it ends");
    let mut second = Server::with("exit-sample-again", |folder| {
        for name in ["resources", "kvp", common::CONFIG] {
            std::fs::rename(server.folder.join(name), folder.join(name)).expect("moved");
        }
    });
    second.logs("asks 1.0.0 started");
    second.type_line("asks");
    second.logs("tour says 4");
}
