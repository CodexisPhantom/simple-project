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

#[cfg(unix)]
#[test]
fn what_the_system_says_of_the_time_of_a_thread() {
    report("CLOCK_THREAD_CPUTIME_ID", || {
        sixm_thread_time::cpu_us().expect("told") as f64
    });
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn what_the_system_says_of_the_time_of_a_thread() {
    use std::arch::x86_64::_rdtsc;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

    // SAFETY: the counter of the processor, which every x86_64 has.
    let tsc = || unsafe { _rdtsc() };
    let (wall, before) = (Instant::now(), tsc());
    busy(Duration::from_millis(100));
    let per_us = (tsc() - before) as f64 / (wall.elapsed().as_secs_f64() * 1e6);
    say(format_args!(
        "time stamp counter: {per_us:.1} in a microsecond"
    ));

    report("QueryThreadCycleTime / time stamp rate", || {
        let mut cycles = 0;
        // SAFETY: the calling thread, and a number to write to.
        let told = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
        assert_ne!(told, 0, "not told");
        cycles as f64 / per_us
    });
    report("GetThreadTimes", || {
        let none = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut times = [none; 4];
        let [created, exited, kernel, user] = &mut times;
        // SAFETY: the calling thread, and four times to write to.
        let told = unsafe { GetThreadTimes(GetCurrentThread(), created, exited, kernel, user) };
        assert_ne!(told, 0, "not told");
        let ticks =
            |it: &FILETIME| u64::from(it.dwHighDateTime) << 32 | u64::from(it.dwLowDateTime);
        (ticks(kernel) + ticks(user)) as f64 / 10.0
    });
}
