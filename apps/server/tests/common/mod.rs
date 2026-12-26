//! The real server in a folder of its own, with its standard input and output.
#![allow(dead_code, reason = "each test file uses its own part of this")]

pub mod client;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// Longer than anything takes that a test waits for.
const PATIENCE: Duration = Duration::from_secs(20);
/// What a script of the tests may take in a tick, in ms. The time goes on while a busy machine runs
/// something else, and a script that never ends is still ended.
const SCRIPT_MS: u32 = 200;

/// The file of a server, as `sixm-server` names it.
pub const CONFIG: &str = "server.toml";

/// Adds what `more` says to `into`, table by table.
fn merge(into: &mut toml::Table, more: toml::Table) {
    for (key, value) in more {
        match (into.get_mut(&key), value) {
            (Some(toml::Value::Table(into)), toml::Value::Table(more)) => merge(into, more),
            (_, value) => {
                into.insert(key, value);
            }
        }
    }
}

/// A running server, stopped at the end of the test.
pub struct Server {
    pub process: Child,
    /// `None` once closed.
    input: Option<ChildStdin>,
    /// The lines of its output. Reading a pipe has no time limit, so a thread does it.
    output: Receiver<String>,
    pub folder: PathBuf,
}

impl Server {
    pub fn start(name: &str) -> Self {
        Self::with(name, |_| {})
    }

    /// Starts it once `prepare` has written what it wants into the folder of the config.
    pub fn with(name: &str, prepare: impl FnOnce(&Path)) -> Self {
        Self::with_arguments(name, &[], prepare)
    }

    /// The same with more `arguments`.
    pub fn with_arguments(name: &str, arguments: &[&str], prepare: impl FnOnce(&Path)) -> Self {
        Self::run(name, arguments, "", prepare)
    }

    /// Starts it with more `settings` in its config.
    pub fn with_settings(name: &str, settings: &str) -> Self {
        Self::run(name, &[], settings, |_| {})
    }

    /// All of the above at once.
    pub fn run(
        name: &str,
        arguments: &[&str],
        settings: &str,
        prepare: impl FnOnce(&Path),
    ) -> Self {
        let folder = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        prepare(&folder);
        let config = folder.join(CONFIG);
        let prepared = std::fs::read_to_string(&config).unwrap_or_default();
        let mut file: toml::Table = toml::from_str(&prepared).expect("the prepared file");
        let harness = format!(
            "[net]\nbind = \"127.0.0.1:0\"\n{settings}\n\
             [resources]\nmax_cpu_ms_per_tick = {SCRIPT_MS}\n"
        );
        merge(&mut file, toml::from_str(&harness).expect("the settings"));
        std::fs::write(&config, file.to_string()).expect("server.toml");
        let mut process = Command::new(env!("CARGO_BIN_EXE_sixm-server"))
            .arg("--config")
            .arg(config)
            .args(arguments)
            .env("SIXM_LOG_DIR", folder.join("logs"))
            .env("SIXM_LOG_CONSOLE", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server runs");
        let lines = BufReader::new(process.stdout.take().expect("its output")).lines();
        let (sender, output) = channel();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if sender.send(line + "\n").is_err() {
                    return;
                }
            }
        });
        let server = Self {
            input: process.stdin.take(),
            output,
            process,
            folder,
        };
        let first = server.read_line();
        assert!(first.starts_with("server fingerprint: sha256:"), "{first}");
        server
    }

    pub fn type_line(&mut self, line: &str) {
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{line}").expect("the console reads");
    }

    /// Closes the pipe.
    pub fn close_input(&mut self) {
        self.input = None;
    }

    pub fn read_line(&self) -> String {
        match self.output.recv_timeout(PATIENCE) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => panic!("the server says nothing more"),
            Err(RecvTimeoutError::Disconnected) => panic!("the server ended"),
        }
    }

    /// Types a line and reads the answer, which ends with `last`.
    pub fn answers(&mut self, line: &str, last: &str) -> String {
        self.type_line(line);
        let mut answer = String::new();
        while !answer.contains(last) {
            match self.output.recv_timeout(PATIENCE) {
                Ok(line) => answer.push_str(&line),
                Err(error) => panic!("no {last} but {error} after {answer}"),
            }
        }
        answer
    }

    /// Where it listens, which only the log knows.
    pub fn address(&self) -> String {
        let log = self.logs("listening");
        let at = log.find("127.0.0.1:").expect("its address");
        let mut words = log[at..].split(|it: char| !it.is_ascii_digit() && !".:".contains(it));
        words.next().expect("a word").to_owned()
    }

    /// All of the log so far.
    fn log(&self) -> String {
        let files = std::fs::read_dir(self.folder.join("logs"));
        let files = files.into_iter().flatten().flatten();
        files
            .filter_map(|it| std::fs::read_to_string(it.path()).ok())
            .collect()
    }

    /// Waits until the log has `text`, and returns all of it.
    pub fn logs(&self, text: &str) -> String {
        self.logs_times(text, 1)
    }

    /// Waits until the log has `text` that many times, and returns all of it.
    pub fn logs_times(&self, text: &str, times: usize) -> String {
        let started = Instant::now();
        loop {
            let log = self.log();
            if log.matches(text).count() >= times {
                return log;
            }
            assert!(started.elapsed() < PATIENCE, "no {text} in {log}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Writes a package: `more` goes into its manifest.
pub fn write(folder: &Path, name: &str, more: &str, script: &str) {
    let folder = folder.join("resources").join(name);
    std::fs::create_dir_all(&folder).expect("a folder");
    let manifest = format!(
        "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         server_scripts = [\"main.lua\"]\n{more}\n[limits]\ncpu_ms_per_tick = {SCRIPT_MS}\n"
    );
    std::fs::write(folder.join("resource.toml"), manifest).expect("a manifest");
    std::fs::write(folder.join("main.lua"), script).expect("a script");
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        if std::thread::panicking() {
            eprintln!("the log of the server:\n{}", self.log());
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Copies an example of the guide into the resources of a server. It gets the time of a slow machine.
pub fn install(folder: &Path, name: &str) {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples");
    let mut folders = vec![(examples.join(name), folder.join("resources").join(name))];
    while let Some((from, to)) = folders.pop() {
        std::fs::create_dir_all(&to).expect("a folder");
        for entry in std::fs::read_dir(from).expect("a folder") {
            let entry = entry.expect("an entry");
            let copy = to.join(entry.file_name());
            if entry.path().is_dir() {
                folders.push((entry.path(), copy));
            } else {
                std::fs::copy(entry.path(), copy).expect("copied");
            }
        }
    }
    give_time(&folder.join("resources").join(name));
}

/// Raises the limit of the package in `folder` to [`SCRIPT_MS`].
pub fn give_time(folder: &Path) {
    let manifest = folder.join("resource.toml");
    let text = std::fs::read_to_string(&manifest).expect("a manifest");
    // Git writes another end of a line on Windows.
    let text = text.replace("\r\n", "\n");
    let more = format!("[limits]\ncpu_ms_per_tick = {SCRIPT_MS}\n");
    let text = match text.contains("[limits]\n") {
        true => text.replace("[limits]\n", &more),
        false => text + "\n" + &more,
    };
    std::fs::write(manifest, text).expect("written");
}
