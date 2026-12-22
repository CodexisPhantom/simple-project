//! The real server in a folder of its own, with its standard input and output.
#![allow(dead_code, reason = "each test file uses its own part of this")]

pub mod client;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// A running server, stopped at the end of the test.
pub struct Server {
    pub process: Child,
    /// `None` once closed.
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    pub folder: PathBuf,
}

impl Server {
    pub fn start(name: &str) -> Self {
        Self::with(name, |_| {})
    }

    /// Starts it once `prepare` has written what it wants into the folder of the config.
    pub fn with(name: &str, prepare: impl FnOnce(&Path)) -> Self {
        let folder = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        prepare(&folder);
        let config = folder.join("config.toml");
        std::fs::write(&config, "[net]\nbind = \"127.0.0.1:0\"\n").expect("config.toml");
        let mut process = Command::new(env!("CARGO_BIN_EXE_sixm-server"))
            .arg("--config")
            .arg(config)
            .env("SIXM_LOG_DIR", folder.join("logs"))
            .env("SIXM_LOG_CONSOLE", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server runs");
        Self {
            input: process.stdin.take(),
            output: BufReader::new(process.stdout.take().expect("its output")),
            process,
            folder,
        }
    }

    pub fn type_line(&mut self, line: &str) {
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{line}").expect("the console reads");
    }

    /// Closes the pipe.
    pub fn close_input(&mut self) {
        self.input = None;
    }

    pub fn read_line(&mut self) -> String {
        let mut line = String::new();
        let read = self.output.read_line(&mut line).expect("a line");
        assert_ne!(read, 0, "the server ended");
        line
    }

    /// Types a line and reads the answer, which ends with `last`.
    pub fn answers(&mut self, line: &str, last: &str) -> String {
        self.type_line(line);
        let mut answer = String::new();
        while !answer.contains(last) {
            answer.push_str(&self.read_line());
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

    /// Waits until the log has `text`, and returns all of it.
    pub fn logs(&self, text: &str) -> String {
        let started = Instant::now();
        loop {
            let files = std::fs::read_dir(self.folder.join("logs"))
                .into_iter()
                .flatten();
            let texts = files
                .flatten()
                .filter_map(|it| std::fs::read_to_string(it.path()).ok());
            let log: String = texts.collect();
            if log.contains(text) {
                return log;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "no {text} in {log}"
            );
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
         server_scripts = [\"main.lua\"]\n{more}"
    );
    std::fs::write(folder.join("resource.toml"), manifest).expect("a manifest");
    std::fs::write(folder.join("main.lua"), script).expect("a script");
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
