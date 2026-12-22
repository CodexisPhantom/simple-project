//! The console of the real server, through its standard input and output.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use sixm_telemetry::metrics::names;

/// A running server, stopped at the end of the test.
struct Server {
    process: Child,
    /// `None` once closed.
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    folder: PathBuf,
}

impl Server {
    fn start(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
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

    fn type_line(&mut self, line: &str) {
        let input = self.input.as_mut().expect("its input is open");
        writeln!(input, "{line}").expect("the console reads");
    }

    fn read_line(&mut self) -> String {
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

#[test]
fn metrics_shows_the_ticks_of_a_running_server() {
    let mut server = Server::start("console");

    server.type_line("metrics json");
    let first = server.read_line();
    let first: serde_json::Value = serde_json::from_str(&first).expect("one JSON object");
    let ticks = |metrics: &serde_json::Value| metrics[names::SERVER_TICK_US]["count"].as_u64();
    let before = ticks(&first).expect("a tick histogram");

    server.type_line("metrics watch 1");
    let mut headers = 0;
    let mut rows = 0;
    while headers < 3 {
        let line = server.read_line();
        headers += usize::from(line.starts_with("NAME"));
        rows += usize::from(line.starts_with(names::SERVER_TICK_US));
    }
    assert_eq!(rows, 2, "one row in each table");

    server.type_line("");
    server.type_line("restart");
    server.type_line("metrics json");
    let mut usage = 0;
    let last = loop {
        let line = server.read_line();
        usage += usize::from(line.starts_with("unknown command"));
        if line.starts_with('{') {
            break line;
        }
    };
    assert_eq!(usage, 1);
    let last: serde_json::Value = serde_json::from_str(&last).expect("one JSON object");
    // Two seconds went by, at 30 ticks per second. A loaded machine may skip some.
    let ran = ticks(&last).expect("a tick histogram") - before;
    assert!(ran >= 30, "{ran} ticks");
}

#[test]
fn a_server_without_input_keeps_running() {
    let mut server = Server::start("no-input");
    server.type_line("metrics watch 1");
    // Closes the pipe, as a service manager without a terminal does.
    server.input = None;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let state = server.process.try_wait().expect("its state");
    assert!(state.is_none(), "{state:?}");
}
