//! `--load-test`: starts a server, adds bots in steps, and feeds what both processes say into
//! `sixm_telemetry::loadtest`, which decides. How to run it is in the usage text.
//!
//! The server is read where an operator reads it: the command `buckets` of its console. All bots run
//! here, a few threads for all of them, without position logs or recordings.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use sixm_net::{ConnectionLike, NetConfig, QuinnTransport};
use sixm_proto::Welcome;
use sixm_telemetry::Clock;
use sixm_telemetry::loadtest::{self, Bots, Fact, Look, Next, Server as Figures, StepUp, Usage};
use sixm_telemetry::metrics::{
    BYTES_PER_S_BOUNDS, HistogramSnapshot, PER_STEP_BOUNDS_US, Registry, SERVER_TICK_BOUNDS_US,
    names, steps,
};
use tokio::runtime::Builder;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{LocalSet, spawn_local};
use tokio::time::sleep;

use crate::args::{LoadTest, Options};
use crate::bot::Bot;
use crate::live::LiveDriver;
use crate::play::AnyCertificate;
use crate::report::Jitter;
use crate::run::{self, Driver, Event, Messages};
use crate::scenario::LOAD_CARS;

/// The standard set of resources: name, manifest and script. `echo` is what the bots talk to.
const RESOURCES: [(&str, &str, &str); 5] = [
    (
        "echo",
        include_str!("../tests/echo/resource.toml"),
        include_str!("../tests/echo/main.lua"),
    ),
    (
        "clock",
        include_str!("../load/clock/resource.toml"),
        include_str!("../load/clock/main.lua"),
    ),
    (
        "roster",
        include_str!("../load/roster/resource.toml"),
        include_str!("../load/roster/main.lua"),
    ),
    (
        "board",
        include_str!("../load/board/resource.toml"),
        include_str!("../load/board/main.lua"),
    ),
    (
        "jobs",
        include_str!("../load/jobs/resource.toml"),
        include_str!("../load/jobs/main.lua"),
    ),
];
/// What a script of the resources may take in a tick, in ms.
const SCRIPT_MS: u32 = 50;
/// How long the server may take to start, and to answer on its console.
const PATIENCE: Duration = Duration::from_secs(30);
/// How often both processes are looked at.
const EVERY: Duration = Duration::from_secs(1);
/// From one join of a thread to its next.
const APART: Duration = Duration::from_millis(5);
/// Bots stay until the run ends.
const STAY: Duration = Duration::from_secs(24 * 60 * 60);

pub fn run(test: &LoadTest) -> ExitCode {
    match load(test) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// `false` when the run ended before its last step.
fn load(test: &LoadTest) -> io::Result<bool> {
    let folder = test.out.join("server");
    prepare(test, &folder)?;
    let mut server = Server::start(&test.server, &folder)?;
    let base = Options {
        server: server.address()?,
        scenario: test.scenario,
        events: test.events,
        seed: test.seed,
        duration: STAY,
        ..Options::default()
    };
    let threads = thread::available_parallelism().map_or(1, |cores| (cores.get() / 2).max(1));
    let tally = Arc::new(Tally::default());
    let bots = BotThreads::start(threads, &tally)?;
    let mut steps = StepUp::new(test.plan);
    let mut metrics = File::create(test.out.join("metrics.jsonl"))?;
    let mut started = 0;
    let began = Instant::now();
    let mut due = began;
    let ended = loop {
        while started < steps.asked() {
            bots.add(&base, started);
            started += 1;
        }
        due += EVERY;
        thread::sleep(due.saturating_duration_since(Instant::now()));
        let (json, figures) = match server.metrics() {
            Ok(read) => read,
            Err(error) => break Some(error),
        };
        // The counters at the time of the look: asking the system takes a while.
        let at = began.elapsed();
        let mut bots_now = tally.read();
        let server_os = usage(server.process.id());
        bots_now.os = usage(std::process::id());
        let look = Look {
            at,
            server: figures,
            server_os,
            bots: bots_now,
        };
        writeln!(metrics, "{}", line(&look, &json))?;
        match steps.look(&look) {
            Next::Look => {}
            Next::Join(players) => eprintln!("up to {players} bots\n{}", steps.table()),
            Next::Stop => break None,
        }
    };
    // Before the report, so that the machine is quiet again.
    drop(server);
    // A resource that fails stops doing what the run is to measure.
    let script_errors = server_log(&folder)
        .lines()
        .filter(|line| line.contains("ERROR sixm_scripting"))
        .count() as u64;

    let lost = tally.first_lost.lock().ok().and_then(|it| it.clone());
    let mut about = about(test, threads);
    about.push(("script_errors", Fact::Number(script_errors)));
    if let Some(error) = &ended {
        about.push(("error", Fact::Text(error.to_string())));
    }
    if let Some(lost) = &lost {
        about.push(("first_lost_bot", Fact::Text(lost.clone())));
    }
    fs::write(test.out.join("summary.json"), steps.summary(&about))?;
    println!("{}", steps.table());
    let players = steps.last_good();
    let players = players.map_or("none".to_owned(), |players| players.to_string());
    println!("last step under all budgets: {players} players");
    if let Some((broke, step)) = steps.broke() {
        println!("ended at step {step}: {}", broke.name());
    }
    if let Some(lost) = lost {
        println!("first lost bot: {lost}");
    }
    if script_errors > 0 {
        let logs = folder.join("logs");
        println!(
            "warning: {script_errors} script errors, see {}",
            logs.display()
        );
    }
    match ended {
        Some(error) => Err(error),
        None => Ok(steps.broke().is_none()),
    }
}

/// Writes the folder of the server: its config, the resources, and the cars bots share.
fn prepare(test: &LoadTest, folder: &Path) -> io::Result<()> {
    if folder.exists() {
        let why = format!("{} has a run already", test.out.display());
        return Err(io::Error::other(why));
    }
    let players = test.plan.max;
    let mut config = format!(
        "[server]\nname = \"load test\"\nmax_players = {players}\npublic_info = false\n\n\
         [net]\nbind = \"127.0.0.1:0\"\n\
         # All bots are one address.\n\
         connections_per_minute_per_ip = 1000000\nmax_half_open_per_ip = 1000000\n\
         # The cars of the test stand around here.\n\
         spawn_position = [0.0, 0.0, 0.0]\n\
         build_data = \"build.toml\"\n"
    );
    for car in 0..u32::from(LOAD_CARS).min(players.div_ceil(4)) {
        let (x, y) = (10 * (car % 4), 10 * (car / 4));
        config.push_str(&format!(
            "\n[[spawn]]\nkind = \"vehicle\"\nmodel = \"sultan\"\n\
             position = [{x}.0, {}.0, 0.0]\nheading_deg = 0.0\n",
            y + 10
        ));
    }
    for (name, manifest, script) in RESOURCES {
        let resource = folder.join("resources").join(name);
        fs::create_dir_all(&resource)?;
        // A machine full of bots must not end a script for the time it did not get.
        let manifest = format!("{manifest}\n[limits]\ncpu_ms_per_tick = {SCRIPT_MS}\n");
        fs::write(resource.join("resource.toml"), manifest)?;
        fs::write(resource.join("main.lua"), script)?;
    }
    let names = RESOURCES.map(|(name, ..)| format!("\"{name}\""));
    config.push_str(&format!(
        "\n[resources]\nstart = [{}]\nmax_cpu_ms_per_tick = {SCRIPT_MS}\n",
        names.join(", ")
    ));
    fs::write(folder.join("server.toml"), config)?;
    fs::write(folder.join("build.toml"), "[models]\nsultan = \"0x1\"\n")
}

/// The server program, killed at the end.
struct Server {
    process: Child,
    input: ChildStdin,
    /// The lines of its output. Reading a pipe has no time limit, so a thread does it.
    output: Receiver<String>,
    folder: PathBuf,
}

impl Server {
    fn start(program: &Path, folder: &Path) -> io::Result<Self> {
        let mut process = Command::new(program)
            .arg("--config")
            .arg(folder.join("server.toml"))
            .env("SIXM_LOG_DIR", folder.join("logs"))
            .env("SIXM_LOG_CONSOLE", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(File::create(folder.join("stderr.txt"))?)
            .spawn()
            .map_err(|error| {
                io::Error::other(format!("cannot start {}: {error}", program.display()))
            })?;
        let (Some(input), Some(stdout)) = (process.stdin.take(), process.stdout.take()) else {
            return Err(io::Error::other("the server has no pipes"));
        };
        let (sender, output) = channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            process,
            input,
            output,
            folder: folder.to_owned(),
        })
    }

    /// Where it listens, once it does and all resources run. Only its log says so.
    fn address(&mut self) -> io::Result<SocketAddr> {
        let since = Instant::now();
        loop {
            let log = server_log(&self.folder);
            let address = log
                .lines()
                .filter(|line| line.contains("listening"))
                .find_map(|line| {
                    let text = &line[line.find("127.0.0.1:")?..];
                    let is_part = |c: char| c.is_ascii_digit() || c == '.' || c == ':';
                    text.split(|c| !is_part(c)).next()?.parse().ok()
                });
            let runs = |name: &str| log.contains(&format!("{name} 1.0.0 started"));
            if let Some(address) = address
                && RESOURCES.iter().all(|(name, ..)| runs(name))
            {
                return Ok(address);
            }
            if self.process.try_wait()?.is_some() || since.elapsed() > PATIENCE {
                let why = format!(
                    "the server or one of its resources did not start: see {}",
                    self.folder.display()
                );
                return Err(io::Error::other(why));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The answer to `buckets`, as it came and as figures.
    fn metrics(&mut self) -> io::Result<(String, Figures)> {
        writeln!(self.input, "buckets")?;
        loop {
            let line = self.output.recv_timeout(PATIENCE).map_err(|error| {
                io::Error::other(format!("no metrics from the server: {error}"))
            })?;
            if line.starts_with('{') {
                let figures = serde_json::from_str(&line).ok().and_then(|it| figures(&it));
                let unread = || io::Error::other(format!("cannot read the metrics: {line}"));
                let figures = figures.ok_or_else(unread)?;
                return Ok((line, figures));
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// All that the server has logged.
fn server_log(folder: &Path) -> String {
    let files = fs::read_dir(folder.join("logs"));
    let files = files.into_iter().flatten().flatten();
    files
        .filter_map(|file| fs::read_to_string(file.path()).ok())
        .collect()
}

fn figures(json: &Value) -> Option<Figures> {
    let number = |name: &str| json.get(name)?.as_u64();
    let histogram = |name: &str, bounds| {
        let it = json.get(name)?;
        let number = |field: &str| it.get(field)?.as_u64();
        let buckets = it.get("buckets")?.as_array()?.iter().map(Value::as_u64);
        let buckets: Vec<_> = buckets.collect::<Option<_>>()?;
        HistogramSnapshot::from_parts(
            bounds,
            &buckets,
            number("sum")?,
            number("count")?,
            number("max")?,
        )
    };
    let step = |name| histogram(name, PER_STEP_BOUNDS_US);
    let mut tick_steps = [step(steps::NAMES[0])?; steps::NAMES.len()];
    for (slot, name) in tick_steps.iter_mut().zip(steps::NAMES) {
        *slot = step(name)?;
    }
    Some(Figures {
        players: number(names::SERVER_PLAYERS)?,
        tick_us: histogram(names::SERVER_TICK_US, SERVER_TICK_BOUNDS_US)?,
        script_us: histogram(names::SERVER_SCRIPT_CPU_US_PER_TICK, SERVER_TICK_BOUNDS_US)?,
        client_bytes_per_s: histogram(names::SERVER_CLIENT_TX_BYTES_PER_S, BYTES_PER_S_BOUNDS)?,
        tx_bytes_per_s: number(names::SERVER_NET_TX_BYTES_PER_S)?,
        overruns: number(names::SERVER_TICK_OVERRUNS_TOTAL)?,
        records_dropped: number(names::SERVER_SNAPSHOT_RECORDS_DROPPED_TOTAL)?,
        steps: tick_steps,
    })
}

/// A line of `metrics.jsonl`: what a step is computed from.
fn line(look: &Look, server: &str) -> String {
    let number = |value: Option<u64>| value.map_or("null".to_owned(), |value| value.to_string());
    let usage = |os: Option<Usage>| {
        let rss = number(os.map(|os| os.rss_mb));
        let cpu = os.map_or("null".to_owned(), |os| os.cpu.as_secs_f64().to_string());
        format!("{{\"rss_mb\":{rss},\"cpu_s\":{cpu}}}")
    };
    format!(
        "{{\"at_s\":{:.1},\"bots\":{{\"joined\":{},\"lost\":{},\"rx_bytes\":{},\"ticks\":{},\
         \"os\":{}}},\"server_os\":{},\"server\":{server}}}",
        look.at.as_secs_f64(),
        look.bots.joined,
        look.bots.lost,
        look.bots.rx_bytes,
        look.bots.ticks,
        usage(look.bots.os),
        usage(look.server_os),
    )
}

/// Memory and CPU time of a process. `None` when the system does not say.
fn usage(pid: u32) -> Option<Usage> {
    if cfg!(windows) {
        let filter = format!("PID eq {pid}");
        let said = output("tasklist", &["/V", "/FI", &filter, "/FO", "CSV", "/NH"])?;
        loadtest::usage_of_tasklist(&said)
    } else {
        let said = output("ps", &["-o", "rss=,time=", "-p", &pid.to_string()])?;
        loadtest::usage_of_ps(&said)
    }
}

fn output(program: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(program).args(arguments).output().ok()?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !said.is_empty()).then_some(said)
}

/// What `summary.json` says of the run, so that a figure can be traced back to it.
fn about(test: &LoadTest, threads: usize) -> Vec<(&'static str, Fact<'static>)> {
    let read = |path| fs::read_to_string(path).ok();
    let (cpu, ram_mb) = if cfg!(target_os = "macos") {
        let bytes = output("sysctl", &["-n", "hw.memsize"]);
        let mb = bytes.and_then(|it| it.parse::<u64>().ok());
        (
            output("sysctl", &["-n", "machdep.cpu.brand_string"]),
            mb.map(|bytes| bytes / 1024 / 1024),
        )
    } else if cfg!(windows) {
        (std::env::var("PROCESSOR_IDENTIFIER").ok(), None)
    } else {
        (
            read("/proc/cpuinfo").and_then(|it| loadtest::cpu_of_cpuinfo(&it)),
            read("/proc/meminfo").and_then(|it| loadtest::ram_mb_of_meminfo(&it)),
        )
    };
    let cores = thread::available_parallelism().map_or(0, |cores| cores.get() as u64);
    let text = |text: &str| Fact::Text(text.to_owned());
    let hardware = vec![
        ("os", text(std::env::consts::OS)),
        ("arch", text(std::env::consts::ARCH)),
        ("cpu", cpu.map_or(Fact::None, Fact::Text)),
        ("cores", Fact::Number(cores)),
        ("ram_mb", ram_mb.map_or(Fact::None, Fact::Number)),
        (
            "network",
            text("loopback, bots and server share the machine"),
        ),
    ];
    vec![
        ("profile", text(&test.profile)),
        ("hardware", Fact::Object(hardware)),
        ("bot_build", text(env!("CARGO_PKG_VERSION"))),
        (
            "bots_built_with_debug_assertions",
            Fact::Bool(cfg!(debug_assertions)),
        ),
        ("movement", Fact::Text(test.scenario.to_string())),
        ("recordings", text("none: the movement is scripted")),
        ("seed", Fact::Number(test.seed)),
        ("events_per_bot_per_s", Fact::Number(test.events.into())),
        (
            "resources",
            Fact::List(RESOURCES.iter().map(|(name, ..)| text(name)).collect()),
        ),
        ("bot_threads", Fact::Number(threads as u64)),
    ]
}

/// What the bots count, all together.
#[derive(Default)]
struct Tally {
    joined: AtomicU32,
    lost: AtomicU32,
    rx_bytes: AtomicU64,
    ticks: AtomicU64,
    first_lost: Mutex<Option<String>>,
}

impl Tally {
    /// What the operating system says of them is left out.
    fn read(&self) -> Bots {
        Bots {
            joined: self.joined.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            ticks: self.ticks.load(Ordering::Relaxed),
            os: None,
        }
    }

    fn lose(&self, why: String) {
        if let Ok(mut first) = self.first_lost.lock() {
            first.get_or_insert(why);
        }
        self.lost.fetch_add(1, Ordering::Relaxed);
    }
}

/// The threads the bots run in, each with a runtime of its own.
struct BotThreads(Vec<UnboundedSender<Options>>);

impl BotThreads {
    fn start(threads: usize, tally: &Arc<Tally>) -> io::Result<Self> {
        let start = |_| {
            let (sender, bots) = unbounded_channel();
            let runtime = Builder::new_current_thread().enable_all().build()?;
            let tally = Arc::clone(tally);
            thread::Builder::new()
                .name("bots".to_owned())
                .spawn(move || LocalSet::new().block_on(&runtime, join(bots, tally)))?;
            Ok(sender)
        };
        (0..threads).map(start).collect::<io::Result<_>>().map(Self)
    }

    fn add(&self, base: &Options, part: u32) {
        let options = Options {
            part: u16::try_from(part).unwrap_or(u16::MAX),
            name: format!("load-{}", part + 1),
            ..base.clone()
        };
        // A thread that is gone shows as a bot that never joins.
        let _ = self.0[part as usize % self.0.len()].send(options);
    }
}

async fn join(mut bots: UnboundedReceiver<Options>, tally: Arc<Tally>) {
    while let Some(options) = bots.recv().await {
        spawn_local(bot(options, Arc::clone(&tally)));
        sleep(APART).await;
    }
}

async fn bot(options: Options, tally: Arc<Tally>) {
    let played = async {
        let transport = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate))?;
        let mut driver = Counted {
            live: LiveDriver::default(),
            tally: &tally,
        };
        run::run(&transport, &mut driver, &options, &Registry::new()).await
    };
    // It was to stay for a day: however it ended, it is lost.
    let why = match played.await {
        Ok(_) => "it left".to_owned(),
        Err(error) => error.to_string(),
    };
    tally.lose(format!("{}: {why}", options.name));
}

/// The live driver, counting for all bots and keeping nothing that grows with the time.
struct Counted<'a> {
    live: LiveDriver,
    tally: &'a Tally,
}

impl Driver for Counted<'_> {
    fn clock(&self) -> Arc<dyn Clock> {
        self.live.clock()
    }

    async fn handshake<F: Future>(&mut self, handshake: F) -> F::Output {
        self.live.handshake(handshake).await
    }

    fn begin(&mut self, welcome: &Welcome, stay: Duration) {
        self.tally.joined.fetch_add(1, Ordering::Relaxed);
        self.live.begin(welcome, stay);
    }

    async fn next<C: ConnectionLike>(&mut self, conn: &C, messages: &mut Messages) -> Event {
        let event = self.live.next(conn, messages).await;
        match &event {
            Event::Tick => {
                self.tally.ticks.fetch_add(1, Ordering::Relaxed);
            }
            Event::Datagram(datagram) => {
                let bytes = datagram.as_slice().len() as u64;
                self.tally.rx_bytes.fetch_add(bytes, Ordering::Relaxed);
            }
            _ => {}
        }
        event
    }

    fn ticked(&mut self, bot: &Bot) {
        self.live.ticked(bot);
        self.live.jitter = Jitter::default();
        self.live.sightings.clear();
    }

    async fn rest(&mut self, away: Duration) -> bool {
        self.live.rest(away).await
    }
}
