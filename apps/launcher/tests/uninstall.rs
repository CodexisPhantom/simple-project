//! What `ops/linux/launcher/uninstall.sh` leaves alone.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Runs the script with `--delete-data` in a home folder that holds `file` among the launcher's
/// data, and returns whether that data is still there.
fn is_kept(file: &str) -> bool {
    let home = std::env::temp_dir().join(format!("sixm-uninstall-{}-{file}", std::process::id()));
    let state = home.join(".local/state/sixm");
    let tools = home.join("tools");
    for folder in [&state, &tools] {
        fs::create_dir_all(folder).expect("a folder");
    }
    fs::write(state.join(file), "data").expect("a file");
    // In front of the real one, which would forget the sign-in of whoever runs this test.
    let keyring = tools.join("secret-tool");
    fs::write(&keyring, "#!/bin/sh\n").expect("a file");
    fs::set_permissions(&keyring, fs::Permissions::from_mode(0o755)).expect("may run");

    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ops/linux/launcher/uninstall.sh");
    let path = format!("{}:/usr/bin:/bin", tools.display());
    let mut run = Command::new("sh");
    run.arg(script).arg("--delete-data").env_clear();
    let done = run.env("HOME", &home).env("PATH", path).status();
    assert!(done.expect("started").success());
    let is_kept = state.join(file).exists();
    fs::remove_dir_all(&home).expect("removed");
    is_kept
}

#[test]
fn the_data_of_a_game_server_survives_the_uninstall_of_the_launcher() {
    assert!(is_kept("server-identity.toml"));
    assert!(is_kept("bans.toml"));
    assert!(!is_kept("launcher.log"));
}
