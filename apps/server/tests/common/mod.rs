//! The real server in a folder of its own, with its standard input and output.
#![allow(dead_code, reason = "each test file uses its own part of this")]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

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
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
