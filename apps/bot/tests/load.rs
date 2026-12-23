//! A scripted run of `--load-test` against the real server program: three short steps, with ceilings
//! that no machine is slow enough to reach, and the same with the forced overload.

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};

/// Runs it, and gives the exit code, `summary.json` and what it printed.
fn load(name: &str, more: &[&str]) -> (Option<i32>, Value, String) {
    let bot = PathBuf::from(env!("CARGO_BIN_EXE_sixm-bot"));
    // `cargo test --workspace` builds it next to the bot.
    let server = bot.with_file_name(format!("sixm-server{}", std::env::consts::EXE_SUFFIX));
    assert!(
        server.exists(),
        "build the server first: cargo build -p sixm-server"
    );
    let out = std::env::temp_dir().join(format!("sixm-load-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let run = Command::new(&bot)
        .arg("--load-test")
        .arg(server)
        .arg("--out")
        .arg(&out)
        .args([
            "--start=8",
            "--add=8",
            "--bots=24",
            "--step=4s",
            "--settle=1s",
        ])
        // A slow machine is not what is tested.
        .args([
            "--max-tick-us=10000000",
            "--max-client-bytes-per-s=100000000",
        ])
        .args(["--max-rss-mb=1000000"])
        .args(more)
        .output()
        .expect("the bot runs");
    let said =
        String::from_utf8_lossy(&run.stdout).into_owned() + &String::from_utf8_lossy(&run.stderr);
    let summary = std::fs::read_to_string(out.join("summary.json"))
        .unwrap_or_else(|error| panic!("no summary.json, {error}: {said}"));
    let summary = serde_json::from_str(&summary).expect("json");
    std::fs::remove_dir_all(&out).expect("removed");
    (run.status.code(), summary, said)
}

#[test]
fn three_steps_give_three_rows_and_a_forced_overload_ends_the_first() {
    let (code, summary, said) = load("steps", &[]);
    assert_eq!(code, Some(0), "{said}");
    let steps = summary["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 3, "{said}");
    for (step, players) in steps.iter().zip([8, 16, 24]) {
        assert_eq!(step["players"], players, "{said}");
        assert_eq!(step["stayed"], players, "{said}");
        assert_eq!(step["good"], true, "{said}");
        let row = step.as_object().expect("a row");
        let empty: Vec<_> = row.iter().filter(|(_, value)| value.is_null()).collect();
        assert!(empty.is_empty(), "{empty:?}: {said}");
        assert!(step["script_mean_us"].as_f64() > Some(0.0), "{said}");
        // The steps of the server add up to its tick.
        let of_tick = step["tick_steps_pct_of_tick"].as_f64().expect("told");
        assert!((95.0..=105.0).contains(&of_tick), "{of_tick}: {said}");
        assert_eq!(
            step["tick_steps"].as_object().map(|it| it.len()),
            Some(8),
            "{said}"
        );
        // What the bots got is what the server says it sent.
        let got = step["bots_rx_bytes_per_s"].as_f64().expect("bots");
        let sent = step["server_tx_bytes_per_s"].as_f64().expect("server");
        let sent = sent / f64::from(players);
        assert!((got - sent).abs() < sent * 0.25, "{got} {sent}: {said}");
    }
    assert_eq!(summary["last_good_players"], 24);
    assert_eq!(summary["broke"], Value::Null);
    assert_eq!(summary["script_errors"], 0, "{said}");
    assert_eq!(summary["resources"].as_array().map(Vec::len), Some(5));

    let (code, summary, said) = load("overload", &["--force-overload", "--break-after=2s"]);
    assert_eq!(code, Some(1), "{said}");
    let broke = json!({ "what": "bandwidth per client p99", "step": 1 });
    assert_eq!(summary["broke"], broke, "{said}");
    assert_eq!(summary["steps"].as_array().map(Vec::len), Some(1));
    assert!(
        said.contains("ended at step 1: bandwidth per client p99"),
        "{said}"
    );
}
