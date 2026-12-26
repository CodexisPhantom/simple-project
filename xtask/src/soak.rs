//! `cargo xtask soak`: the exit run of M3 (docs/plan/issues/M3-024). A server and eight bots on a
//! link with 100 ms RTT and 1 % loss for ten minutes, a ninth bot, and one of another version.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

mod judge;

use judge::{BotRun, Check, Evidence};

const BOTS: usize = 8;
const DEFAULT_MINUTES: u64 = 10;
/// Time between two looks at the memory of the processes.
const SAMPLE_PERIOD: Duration = Duration::from_secs(5);
/// How long the bots may take to join, and those that are refused to end.
const PATIENCE: Duration = Duration::from_secs(20);

struct Options {
    minutes: u64,
    out: PathBuf,
}

/// Runs everything, prints a table of the results, and fails if one of them is not good enough.
pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let options = parse(root, args)?;
    fs::create_dir_all(&options.out)?;
    let [server, bot] = build(root)?;
    let checks = judge::judge(&play(&options, &server, &bot)?);
    let table = table(&checks);
    fs::write(options.out.join("results.md"), &table)?;
    println!("{table}\nevidence in {}", options.out.display());
    let failed = checks.iter().filter(|check| !check.is_met).count();
    ensure!(failed == 0, "{failed} of {} checks failed", checks.len());
    Ok(())
}

fn parse(root: &Path, args: &[String]) -> Result<Options> {
    let mut options = Options {
        minutes: DEFAULT_MINUTES,
        out: root.join("target/soak"),
    };
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--minutes" => {
                options.minutes = value?.parse().context("--minutes needs a number")?;
                ensure!(options.minutes > 0, "--minutes must not be 0");
            }
            "--out" => options.out = PathBuf::from(value?),
            _ => bail!(
                "unknown argument `{flag}`; usage: cargo xtask soak [--minutes <n>] [--out <dir>]"
            ),
        }
    }
    Ok(options)
}

/// Builds the server and the bot as they are shipped, and says where they are.
fn build(root: &Path) -> Result<[PathBuf; 2]> {
    let output = Command::new(env!("CARGO"))
        .args(["build", "--release", "--locked", "--message-format=json"])
        .args(["-p", "sixm-server", "-p", "sixm-bot"])
        .current_dir(root)
        .stderr(Stdio::inherit())
        .output()?;
    ensure!(output.status.success(), "the build failed");
    let messages: Vec<serde_json::Value> = output
        .stdout
        .split(|&byte| byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect();
    let binary = |name: &str| {
        let mut built = messages.iter().filter(|it| it["target"]["name"] == name);
        let path = built.find_map(|message| message["executable"].as_str());
        path.map(PathBuf::from)
            .with_context(|| format!("no binary of {name}"))
    };
    Ok([binary("sixm-server")?, binary("sixm-bot")?])
}

/// A process that does not outlive the run.
struct Process {
    child: Child,
    name: String,
    /// Its resident memory in KiB, once per period.
    memory: Vec<u64>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Process {
    /// Starts `command`, whose output goes to `<name>.out` and `<name>.err`.
    fn start(out: &Path, name: &str, command: &mut Command) -> Result<Self> {
        let file = |end: &str| File::create(out.join(format!("{name}.{end}")));
        let child = command
            .stdout(file("out")?)
            .stderr(file("err")?)
            .spawn()
            .with_context(|| format!("cannot start {name}"))?;
        Ok(Self {
            child,
            name: name.to_owned(),
            memory: Vec::new(),
        })
    }

    fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// Waits until `deadline`, and gives the exit code.
    fn code(&mut self, deadline: Instant) -> Option<i32> {
        while self.is_running() && Instant::now() < deadline {
            sleep(Duration::from_millis(50));
        }
        self.child.try_wait().ok().flatten()?.code()
    }

    fn sample_memory(&mut self) {
        if self.is_running() {
            self.memory.extend(resident_kib(self.child.id()));
        }
    }
}

/// Asks the system, which costs no dependency.
fn resident_kib(process: u32) -> Option<u64> {
    let output = if cfg!(windows) {
        let filter = format!("PID eq {process}");
        Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output()
    } else {
        Command::new("ps")
            .args(["-o", "rss=", "-p", &process.to_string()])
            .output()
    };
    let text = String::from_utf8_lossy(&output.ok()?.stdout).into_owned();
    // `"sixm-bot.exe","4242","Console","1","12,345 K"` or ` 12345`.
    let size = text.trim().rsplit("\",\"").next()?;
    let digits: String = size.chars().filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn play(options: &Options, server: &Path, bot: &Path) -> Result<Evidence> {
    let out = &options.out;
    let address = UdpSocket::bind("127.0.0.1:0")?.local_addr()?;
    let config = out.join("server.toml");
    fs::write(&config, format!("[net]\nbind = \"{address}\"\n"))?;
    let mut server = Command::new(server);
    server
        .arg("--config")
        .arg(&config)
        .env("SIXM_LOG_DIR", out.join("logs"))
        // The judge reads the metrics line, which is not in the log by default.
        .env("SIXM_LOG", "info,sixm_net=warn,sixm_server::listen=debug")
        // The console stays open as long as this process has the other end.
        .stdin(Stdio::piped());
    let mut server = Process::start(out, "server", &mut server)?;
    let server_log = out.join("server.err");
    wait_for(&server_log, "listening", 1)?;

    let duration = Duration::from_secs(options.minutes * 60);
    let start = |name: &str, extra: &[&str]| {
        let mut command = Command::new(bot);
        command
            .args(["--server", &address.to_string(), "--name", name])
            .args(["--scenario", "walk", "--rtt-ms", "100", "--loss", "0.01"])
            .args(["--duration", &format!("{}s", duration.as_secs())])
            .args(extra);
        Process::start(out, name, &mut command)
    };
    let mut bots = Vec::new();
    for number in 1..=BOTS {
        let name = format!("bot-{number}");
        let file = |end| out.join(format!("{name}.{end}")).display().to_string();
        let (record, position_log) = (file("sixmrec"), file("plog"));
        let seed = number.to_string();
        bots.push(start(
            &name,
            &[
                "--seed",
                &seed,
                "--record",
                &record,
                "--position-log",
                &position_log,
            ],
        )?);
    }
    let started = Instant::now();
    wait_for(&server_log, "player joined", BOTS)?;
    let refused = |name: &str, extra: &[&str]| {
        let mut bot = start(name, extra)?;
        let code = bot.code(Instant::now() + PATIENCE);
        anyhow::Ok((code, fs::read_to_string(out.join(format!("{name}.err")))?))
    };
    let ninth = refused("bot-9", &[])?;
    // Major 255: no build ever speaks it.
    let stranger = refused("stranger", &["--protocol", "255.0"])?;

    println!("{BOTS} bots play for {} min", options.minutes);
    while bots.iter_mut().any(Process::is_running) && started.elapsed() < duration + PATIENCE {
        for process in bots.iter_mut().chain([&mut server]) {
            process.sample_memory();
        }
        sleep(SAMPLE_PERIOD);
    }
    let deadline = Instant::now() + PATIENCE;
    let runs = bots.iter_mut().map(|bot| {
        let summary = fs::read_to_string(out.join(format!("{}.out", bot.name)))?;
        Ok(BotRun {
            code: bot.code(deadline),
            summary: summary.lines().last().unwrap_or_default().to_owned(),
        })
    });
    let runs = runs.collect::<Result<_>>()?;
    let is_server_up = server.is_running();
    let processes = bots.iter().chain([&server]);
    Ok(Evidence {
        seconds: duration.as_secs(),
        bots: runs,
        ninth,
        stranger,
        is_server_up,
        server_log: fs::read_to_string(&server_log)?,
        memory: processes
            .map(|process| (process.name.clone(), process.memory.clone()))
            .collect(),
    })
}

/// Waits until `text` is in `count` lines of a log.
fn wait_for(log: &Path, text: &str, count: usize) -> Result<()> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let lines = BufReader::new(File::open(log)?).lines();
        let found = lines.map_while(|line| line.ok());
        if found.filter(|line| line.contains(text)).count() >= count {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "`{text}` is not {count} times in {}",
            log.display()
        );
        sleep(Duration::from_millis(50));
    }
}

fn table(checks: &[Check]) -> String {
    let mut table = String::from("| Check | Measured | Limit | |\n|---|---|---|---|\n");
    for check in checks {
        let met = if check.is_met { "ok" } else { "FAILED" };
        // Writing to a `String` does not fail.
        let _ = writeln!(
            table,
            "| {} | {} | {} | {met} |",
            check.what, check.measured, check.limit
        );
    }
    table
}
