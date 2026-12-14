//! The queue never stalls the caller: a stalled writer drops lines and counts
//! them instead of blocking the hot path.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Blocks in `write` until released, so the queue fills and drops.
struct StalledWriter {
    released: Arc<AtomicBool>,
}

impl Write for StalledWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        while !self.released.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn stalled_writer_drops_and_counts() {
    // Save the previous value so this test does not leak environment state.
    let previous = std::env::var_os("SIXM_LOG");
    // SAFETY: only test in this binary; nextest runs each test in its own
    // process, so no other thread observes the environment.
    unsafe {
        std::env::set_var("SIXM_LOG", "trace");
    }
    let released = Arc::new(AtomicBool::new(false));
    // Console off: isolate the ring from blocking stderr writes.
    let settings = sixm_common::LogSettings {
        console: false,
        ..sixm_common::LogSettings::default()
    };
    let guard = sixm_common::logging::init_with_writer(
        sixm_common::Role::Server,
        &settings,
        StalledWriter {
            released: Arc::clone(&released),
        },
    )
    .expect("init logging");
    let start = Instant::now();
    for _ in 0..10_000 {
        tracing::trace!(target: "logging_ring", "stalled event");
    }
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    assert!(guard.dropped_lines() > 0);
    released.store(true, Ordering::Relaxed);
    drop(guard);
    // SAFETY: restoring the value saved above; same single-test-binary
    // reasoning as the `set_var` at the top of this test.
    unsafe {
        match previous {
            Some(value) => std::env::set_var("SIXM_LOG", value),
            None => std::env::remove_var("SIXM_LOG"),
        }
    }
}
