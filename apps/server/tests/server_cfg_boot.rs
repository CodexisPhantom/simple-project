//! A mistake in `server.cfg` keeps the server from starting.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A config folder of its own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, config: &str, server_cfg: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a folder");
        std::fs::write(path.join("config.toml"), config).expect("config.toml");
        std::fs::write(path.join("server.cfg"), server_cfg).expect("server.cfg");
        Self(path)
    }

    fn boot(&self) -> Output {
        Command::new(Path::new(env!("CARGO_BIN_EXE_sixm-server")))
            .arg("--config")
            .arg(self.0.join("config.toml"))
            .env("SIXM_LOG_DIR", self.0.join("logs"))
            .output()
            .expect("the server runs")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_unknown_directive_fails_the_boot_with_its_line() {
    let folder = Folder::new("cfg-typo", "", "set locale fr\n\nensrue chat\n");
    let output = folder.boot();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(
        errors.contains("server.cfg: line 3: ensrue: unknown directive"),
        "{errors}"
    );
}

/// The game build is checked after `server.cfg`; a wrong one ends a boot that would not stop.
#[test]
fn a_valid_file_does_not() {
    let config = "[net]\ngame_build = \"not a build\"\n";
    let folder = Folder::new("cfg-valid", config, "set locale fr\nensure chat\n");
    let output = folder.boot();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{errors}");
    assert!(errors.contains("game_build"), "{errors}");
    assert!(!errors.contains("server.cfg:"), "{errors}");
}
