//! The built program. What it does with a game is tested with the mod of PengVIn, which starts it
//! (apps/client-pengvin), and with a server (apps/server).
#![cfg(unix)]

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[test]
fn it_ends_when_its_game_is_gone() {
    let folder = std::env::temp_dir().join(format!("sixm-net-helper-{}", std::process::id()));
    let (game, helper) = UnixStream::pair().expect("a pair");
    let mut helper = Command::new(env!("CARGO_BIN_EXE_sixm-net-helper"))
        .stdin(Stdio::from(OwnedFd::from(helper)))
        .env("XDG_STATE_HOME", &folder)
        .env_remove("SIXM_LOG_DIR")
        .stderr(Stdio::null())
        .spawn()
        .expect("the helper");
    drop(game);
    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = helper.try_wait().expect("a child") {
            break status;
        }
        assert!(Instant::now() < end, "it goes on without a game");
        sleep(Duration::from_millis(10));
    };
    // It was told nothing: it says so with its status.
    assert!(!status.success());
    let _ = std::fs::remove_dir_all(&folder);
}
