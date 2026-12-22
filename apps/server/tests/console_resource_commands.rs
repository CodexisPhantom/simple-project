//! Resources of the real server, started and stopped through its console and by scripts.

mod common;

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::Server;

/// Writes a package: `more` goes into its manifest.
fn write(folder: &Path, name: &str, more: &str, script: &str) {
    let folder = folder.join("resources").join(name);
    std::fs::create_dir_all(&folder).expect("a folder");
    let manifest = format!(
        "manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         server_scripts = [\"main.lua\"]\n{more}"
    );
    std::fs::write(folder.join("resource.toml"), manifest).expect("a manifest");
    std::fs::write(folder.join("main.lua"), script).expect("a script");
}

const DIAL: &str = "
    [[commands]]
    name = \"dial\"
    args = { number = \"u32:1..999\" }
";

impl Server {
    /// Types a line and reads the answer, which ends with `last`.
    fn answers(&mut self, line: &str, last: &str) -> String {
        self.type_line(line);
        let mut answer = String::new();
        while !answer.contains(last) {
            answer.push_str(&self.read_line());
        }
        answer
    }

    /// Waits until a line of the log has `text`.
    fn logs(&self, text: &str) {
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
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "no {text} in {log}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn the_operator_starts_restarts_and_stops_a_resource() {
    let mut server = Server::with("resources", |folder| {
        write(folder, "db", "", "");
        let more = format!("dependencies = [\"db@^1\"]\n{DIAL}");
        let script = "RegisterCommand('dial', function(_, args)
            print('calls ' .. args.number)
        end)";
        write(folder, "phone", &more, script);
    });
    let started = server.answers("ensure phone", "phone 1.0.0 started, sha256:");
    assert!(
        started.starts_with("db 1.0.0 started, sha256:"),
        "{started}"
    );

    // Its command, with an argument that fits and one that does not.
    server.type_line("dial 112");
    server.logs("calls 112");
    let wrong = server.answers("dial 1000", "usage");
    assert!(wrong.contains("dial <number: u32>"), "{wrong}");

    let needed = server.answers("stop db", "--force");
    assert!(needed.starts_with("`db` is needed by `phone`"), "{needed}");
    let again = server.answers("restart db", "phone 1.0.0 started");
    let lines: Vec<_> = again.lines().map(|line| line.split(',').next()).collect();
    let expected = [
        "phone stopped",
        "db stopped",
        "db 1.0.0 started",
        "phone 1.0.0 started",
    ];
    assert_eq!(lines, expected.map(Some));

    // A mistake in the new version.
    write(&server.folder.clone(), "phone", DIAL, "\nerror('oh no')");
    let failed = server.answers("restart phone", "oh no");
    assert!(failed.starts_with("phone stopped\n"), "{failed}");
    assert!(failed.contains("phone/main.lua:2: oh no"), "{failed}");
    server.answers("dial 112", "unknown command");
    write(&server.folder.clone(), "phone", DIAL, "");
    server.answers("start phone", "phone 1.0.0 started");

    server.answers("stop db --force", "db stopped");
    server.answers("stop db --force", "`db` does not run");
    server.answers("ensure sms", "`sms` is not installed");
    server.answers("ensure", "expected the name of one resource");
    server.answers("restart phone --force", "expected the name of one resource");
}

#[test]
fn server_cfg_starts_resources_and_a_script_may_too() {
    let server = Server::with("boot-resources", |folder| {
        let lines = "ensure nothing\nensure admin\n";
        std::fs::write(folder.join("server.cfg"), lines).expect("server.cfg");
        let script = "Ensure('chat')
            CreateThread(function()
                while GetResourceState('chat') ~= 'started' do Wait(0) end
                print('chat is there')
            end)";
        write(
            folder,
            "admin",
            "capabilities = [\"resources.manage\"]",
            script,
        );
        write(folder, "chat", "", "");
    });
    // One that is missing did not keep the others from starting.
    server.logs("`nothing` is not installed");
    server.logs("admin 1.0.0 started");
    server.logs("chat is there");
}

#[test]
fn a_trust_policy_nobody_can_read_fails_the_boot() {
    let folder = std::env::temp_dir().join(format!("sixm-trust-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("config.toml"), "").expect("config.toml");
    std::fs::write(folder.join("trust.toml"), "publishers = 3").expect("trust.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_sixm-server"))
        .arg("--config")
        .arg(folder.join("config.toml"))
        .env("SIXM_LOG_DIR", folder.join("logs"))
        .stdin(Stdio::null())
        .output()
        .expect("the server runs");
    let errors = String::from_utf8_lossy(&output.stderr).into_owned();
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(errors.contains("trust.toml"), "{errors}");
}
