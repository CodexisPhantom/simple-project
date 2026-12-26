//! A mistake in `server.toml`, or a file of before beside it, keeps the server from starting.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A config folder of its own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, server_toml: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a folder");
        std::fs::write(path.join(common::CONFIG), server_toml).expect("server.toml");
        Self(path)
    }

    /// Boots it and returns what it said on its way out.
    fn refuses(&self) -> String {
        let output: Output = Command::new(Path::new(env!("CARGO_BIN_EXE_sixm-server")))
            .arg("--config")
            .arg(self.0.join(common::CONFIG))
            .env("SIXM_LOG_DIR", self.0.join("logs"))
            .output()
            .expect("the server runs");
        let errors = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.code(), Some(1), "{errors}");
        errors
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_unknown_name_fails_the_boot_with_file_line_and_name() {
    let folder = Folder::new("toml-typo", "[resources]\n\nstrat = [\"chat\"]\n");
    let errors = folder.refuses();
    let said = "server.toml: line 3: strat: unknown field `strat`";
    assert!(errors.contains(said), "{errors}");
}

/// The game build is checked after the file; a wrong one ends a boot that would not stop.
#[test]
fn a_valid_file_does_not() {
    let text = "[net]\ngame_build = \"not a build\"\n[resources]\nstart = [\"chat\"]\n";
    let errors = Folder::new("toml-valid", text).refuses();
    assert!(errors.contains("game_build"), "{errors}");
    assert!(!errors.contains("line "), "{errors}");
}

#[test]
fn a_server_cfg_beside_it_is_not_silently_left_out() {
    let folder = Folder::new("toml-old-cfg", "");
    std::fs::write(folder.0.join("server.cfg"), "ensure chat\n").expect("server.cfg");
    let errors = folder.refuses();
    let said = "server.cfg: the server does not read this file";
    assert!(errors.contains(said), "{errors}");
    assert!(errors.contains("From server.cfg"), "{errors}");
}
