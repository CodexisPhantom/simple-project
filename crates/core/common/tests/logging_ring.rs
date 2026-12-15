//! The bounded ring never stalls the caller: a stalled writer drops lines and counts them.
//!
//! The test process spawns itself in child mode with stdout/stderr pipes that the parent never
//! reads. Once the pipe buffer fills, the writer thread blocks; 10 000 trace events from one
//! thread must still return promptly and leave `LoggingGuard::dropped_lines()` above zero.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CHILD_ENV: &str = "SIXM_RING_CHILD";
const RESULT_ENV: &str = "SIXM_RING_RESULT";

#[test]
fn stalled_writer_drops_and_counts() {
    if std::env::var_os(CHILD_ENV).is_some() {
        child_body();
    }
    parent_check();
}

fn child_body() -> ! {
    let result_path = match std::env::var(RESULT_ENV) {
        Ok(path) => path,
        Err(_) => std::process::exit(2),
    };
    let settings = sixm_common::LogSettings {
        console: true,
        file: false,
        queue_lines: 1,
        ..sixm_common::LogSettings::default()
    };
    let Ok(guard) = sixm_common::logging::init(sixm_common::Role::Server, &settings) else {
        let _ = std::fs::write(&result_path, "init_failed=1\n");
        std::process::exit(2);
    };
    let start = Instant::now();
    for _ in 0..10_000 {
        tracing::trace!(target: "logging_ring", "stalled event");
    }
    let elapsed_us = start.elapsed().as_micros();
    let dropped = guard.dropped_lines();
    guard.flush();
    let dropped_after_flush = guard.dropped_lines();
    let mut samples = Vec::new();
    guard.metrics_snapshot(&mut samples);
    let metric_dropped = samples
        .iter()
        .find_map(|sample| match sample {
            sixm_telemetry::metrics::Sample::Counter { name, value }
                if *name == sixm_telemetry::metrics::names::CLIENT_LOG_LINES_DROPPED_TOTAL =>
            {
                Some(*value)
            }
            _ => None,
        })
        .unwrap_or(u64::MAX);
    let metric_write_errors = samples
        .iter()
        .find_map(|sample| match sample {
            sixm_telemetry::metrics::Sample::Counter { name, value }
                if *name == sixm_telemetry::metrics::names::CLIENT_LOG_WRITE_ERRORS_TOTAL =>
            {
                Some(*value)
            }
            _ => None,
        })
        .unwrap_or(u64::MAX);
    let _ = std::fs::write(
        &result_path,
        format!(
            "dropped={dropped} dropped_after_flush={dropped_after_flush} \
             metric_dropped={metric_dropped} metric_write_errors={metric_write_errors} \
             elapsed_us={elapsed_us}\n"
        ),
    );
    // Do not drop the guard: the writer thread is blocked writing to the full pipe.
    std::process::exit(0);
}

fn parent_check() {
    let root = std::env::temp_dir().join(format!(
        "sixm-logging-ring-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos())
    ));
    std::fs::create_dir_all(&root).expect("create temp root");
    let result_path = root.join("result.txt");
    let exe = std::env::current_exe().expect("current test executable");
    let mut child = Command::new(exe)
        .arg("--exact")
        .arg("stalled_writer_drops_and_counts")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("SIXM_LOG", "trace")
        .env(RESULT_ENV, &result_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child test process");
    // Keep the pipe read ends open and unread so the child's console writer stalls.
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        match child.try_wait().expect("poll child") {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child did not finish within 30 s; the caller appears blocked");
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    drop(stdout);
    drop(stderr);

    let text = std::fs::read_to_string(&result_path).unwrap_or_default();
    std::fs::remove_dir_all(&root).ok();
    assert!(
        status.success(),
        "child failed ({status}), result: {text:?}"
    );
    let dropped = text
        .split_whitespace()
        .find_map(|part| part.strip_prefix("dropped="))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let elapsed_us = text
        .split_whitespace()
        .find_map(|part| part.strip_prefix("elapsed_us="))
        .and_then(|value| value.parse::<u128>().ok())
        .unwrap_or(u128::MAX);
    assert!(dropped > 0, "expected dropped lines > 0, result: {text:?}");
    let dropped_after_flush = text
        .split_whitespace()
        .find_map(|part| part.strip_prefix("dropped_after_flush="))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    assert_eq!(
        dropped_after_flush, dropped,
        "flush control markers must not count as dropped log lines: {text:?}"
    );
    let metric_dropped = text
        .split_whitespace()
        .find_map(|part| part.strip_prefix("metric_dropped="))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    assert_eq!(
        metric_dropped, dropped,
        "registry snapshot must publish the ring drop count: {text:?}"
    );
    let metric_write_errors = text
        .split_whitespace()
        .find_map(|part| part.strip_prefix("metric_write_errors="))
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(u64::MAX);
    assert_eq!(
        metric_write_errors, 0,
        "registry snapshot must publish the write-error counter: {text:?}"
    );
    assert!(
        elapsed_us < 5_000_000,
        "caller was not responsive: {elapsed_us} us, result: {text:?}"
    );
}
