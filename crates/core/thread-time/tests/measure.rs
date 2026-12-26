//! What a system says about the processor time of a thread, written into the log of CI. Straight to
//! the error output, so that a test that passes shows it too.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

fn busy(length: Duration) {
    let end = Instant::now() + length;
    while Instant::now() < end {
        std::hint::spin_loop();
    }
}

/// Runs `work` while twice as many threads as there are processors want one.
fn crowded<T>(work: impl FnOnce() -> T) -> T {
    let stop = Arc::new(AtomicBool::new(false));
    let count = 2 * thread::available_parallelism().map_or(4, |it| it.get());
    let others: Vec<_> = (0..count)
        .map(|_| {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let done = work();
    stop.store(true, Ordering::Relaxed);
    for other in others {
        other.join().expect("it spins");
    }
    done
}

fn say(line: std::fmt::Arguments<'_>) {
    writeln!(std::io::stderr(), "thread time: {line}").expect("written");
}

/// Of `read`, in microseconds: what one call costs, and what it says of a busy time, of a sleep and
/// of a busy time on a full machine.
fn report(name: &str, read: impl Fn() -> f64) {
    const CALLS: u32 = 100_000;
    let start = Instant::now();
    for _ in 0..CALLS {
        std::hint::black_box(read());
    }
    say(format_args!("{name}: {:?} a call", start.elapsed() / CALLS));
    let first = read();
    let mut next = read();
    while next == first {
        next = read();
    }
    say(format_args!(
        "{name}: smallest step seen {:.3} us",
        next - first
    ));
    let of = |what: &str, work: &dyn Fn()| {
        let (wall, before) = (Instant::now(), read());
        work();
        let used = read() - before;
        let passed = wall.elapsed().as_secs_f64() * 1e6;
        say(format_args!(
            "{name}: {what}: {used:.1} us of {passed:.1} us"
        ));
    };
    for micros in [50, 500, 100_000] {
        of("busy", &|| busy(Duration::from_micros(micros)));
    }
    of("asleep", &|| thread::sleep(Duration::from_millis(100)));
    crowded(|| of("busy, crowded", &|| busy(Duration::from_millis(500))));
}

#[cfg(any(unix, all(windows, target_arch = "x86_64")))]
#[test]
fn what_the_system_says_of_the_time_of_a_thread() {
    let told = || sixm_thread_time::cpu_us().expect("told");
    report("cpu_us", || told() as f64);

    // Wide bounds: a busy time can lose the processor, a sleep costs next to nothing.
    let before = told();
    busy(Duration::from_millis(100));
    let used = told() - before;
    assert!((10_000..=110_000).contains(&used), "{used} us of 100 ms");
    let before = told();
    thread::sleep(Duration::from_millis(100));
    let used = told() - before;
    assert!(used < 20_000, "{used} us of a sleep");
}
