//! The CPU a script may use: the interrupt that looks at the clock while a script runs, and the time
//! all resources share in a tick (scripting.md §4.4).

use std::fmt::Write;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mlua::Lua;
use sixm_telemetry::{Clock, MonotonicUs};

use crate::profiler::Counts;

/// Overruns within [`OVERRUN_WINDOW`] ticks after which a resource is to be stopped.
const MAX_OVERRUNS: usize = 5;
const OVERRUN_WINDOW: u64 = 30;
/// The same for a state that is full. One time is a spike, and more are a leak.
const MAX_FULL: usize = 3;
const FULL_WINDOW: Duration = Duration::from_secs(60);

/// What the scripts of one side did in a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickReport {
    /// The time they took.
    pub cpu: Duration,
    /// Coroutines that ran.
    pub threads_resumed: u32,
    /// Those of them that did not survive it.
    pub threads_killed: u32,
    /// By how much the slice was overrun, when scripts were still due at its end.
    pub shortfall: Option<Duration>,
}

/// The time the resources of one side share in one tick.
#[derive(Debug)]
pub struct TickBudget {
    number: u64,
    slice: Duration,
    report: TickReport,
    is_short: bool,
}

impl TickBudget {
    /// For the tick `number`, which counts up by one.
    pub fn new(number: u64, slice: Duration) -> Self {
        Self {
            number,
            slice,
            report: TickReport::default(),
            is_short: false,
        }
    }

    /// Whether another script may start.
    pub fn has_room(&self) -> bool {
        self.report.cpu < self.slice
    }

    /// Ends the tick.
    pub fn finish(mut self) -> TickReport {
        if self.is_short {
            self.report.shortfall = Some(self.report.cpu.saturating_sub(self.slice));
        }
        self.report
    }

    /// Whether another script may start, asked by one that has to wait when it may not. One that
    /// starts has all the time of its resource: with what is left of the slice, the last one of a
    /// tick would end for what the others used.
    pub(crate) fn asks_room(&mut self) -> bool {
        self.is_short |= !self.has_room();
        self.has_room()
    }

    pub(crate) fn charge(&mut self, took: Duration, survived: bool) {
        self.report.cpu += took;
        self.report.threads_resumed += 1;
        self.report.threads_killed += u32::from(!survived);
    }

    /// Counts what the host did for a script outside a run of it.
    pub(crate) fn spend(&mut self, took: Duration) {
        self.report.cpu += took;
    }

    pub(crate) fn number(&self) -> u64 {
        self.number
    }
}

/// Where a script was when somebody looked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Place {
    /// `<resource>/<file>`.
    pub chunk: String,
    pub line: u32,
    pub trace: String,
}

/// Raised in a script whose budget is spent. A script may catch it, and gets it again at once.
#[derive(Debug, thiserror::Error)]
#[error("the CPU budget is spent")]
struct Spent;

/// Nothing runs. The host itself may use the state for as long as it takes.
const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const SPENT: u8 = 2;

/// What one state has used in the current run, and how often it went too far.
pub(crate) struct Meter {
    clock: Arc<dyn Clock>,
    /// Bytes the state may hold.
    memory: usize,
    stride: u32,
    /// What the interrupt reads each time, so it is not behind the lock.
    state: AtomicU8,
    steps: AtomicU32,
    run: Mutex<Run>,
    counts: Counts,
}

#[derive(Debug, Default)]
struct Run {
    deadline: MonotonicUs,
    /// Processor time of the thread when the run began, and what the run may use of it.
    used_before: Option<i64>,
    most: i64,
    /// How often the deadline moved.
    moved: i64,
    /// Where the budget ended.
    spent: Option<Place>,
    /// Whether an export of another resource used it up.
    is_excused: bool,
    /// Where the script was when the memory last grew by a good part, and how much there was. When
    /// it is full, Luau cannot say.
    filling: Option<(Place, usize)>,
    refusal: Option<(String, Place)>,
    refusals: u64,
    overruns: Vec<u64>,
    full: Vec<MonotonicUs>,
}

/// What [`Meter::end`] found.
#[derive(Debug, Default)]
pub(crate) struct Ended {
    pub spent: Option<Place>,
    pub is_excused: bool,
    pub filling: Option<Place>,
    pub refusal: Option<(String, Place)>,
}

impl Meter {
    pub fn new(clock: Arc<dyn Clock>, stride: u32, memory: usize) -> Self {
        Self {
            clock,
            memory,
            stride,
            state: AtomicU8::new(IDLE),
            steps: AtomicU32::new(0),
            run: Mutex::default(),
            counts: Counts::default(),
        }
    }

    /// Starts a run that may take `most`.
    pub fn begin(&self, most: Duration) {
        self.begin_until(self.after(most));
    }

    /// The moment `most` from now.
    pub fn after(&self, most: Duration) -> MonotonicUs {
        MonotonicUs(self.now().0.saturating_add(micros(most)))
    }

    /// What the profiler shows of the resource.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    /// When the current run has to be over, as far as is known now.
    pub fn deadline(&self) -> MonotonicUs {
        let now = self.now();
        let mut run = self.run();
        if now > run.deadline {
            self.make_up(&mut run, now);
        }
        run.deadline
    }

    /// Notes that the time of the current run went to another resource.
    pub fn excuse(&self) {
        self.run().is_excused = true;
    }

    pub fn is_running(&self) -> bool {
        self.state.load(Ordering::Relaxed) != IDLE
    }

    /// Starts a run that has to be over at `deadline`.
    pub fn begin_until(&self, deadline: MonotonicUs) {
        let most = deadline.0.saturating_sub(self.now().0);
        let mut run = self.run();
        run.deadline = deadline;
        (run.most, run.moved) = (most, 0);
        run.used_before = self.clock.thread_cpu_us();
        run.is_excused = false;
        (run.spent, run.filling, run.refusal) = (None, None, None);
        self.steps.store(0, Ordering::Relaxed);
        self.state.store(RUNNING, Ordering::Relaxed);
    }

    pub fn end(&self) -> Ended {
        self.state.store(IDLE, Ordering::Relaxed);
        let mut run = self.run();
        Ended {
            spent: run.spent.take(),
            is_excused: run.is_excused,
            filling: run.filling.take().map(|(place, _)| place),
            refusal: run.refusal.take(),
        }
    }

    /// The interrupt. Luau calls it at each turn of a loop, each call and return, and each step of a
    /// pattern.
    pub fn step(&self, lua: &Lua) -> mlua::Result<()> {
        match self.state.load(Ordering::Relaxed) {
            RUNNING => {}
            IDLE => return Ok(()),
            _ => return Err(mlua::Error::external(Spent)),
        }
        let steps = self.steps.load(Ordering::Relaxed) + 1;
        if steps < self.stride {
            self.steps.store(steps, Ordering::Relaxed);
            return Ok(());
        }
        self.steps.store(0, Ordering::Relaxed);
        self.look(lua)
    }

    fn look(&self, lua: &Lua) -> mlua::Result<()> {
        let mut run = self.run();
        let used = lua.used_memory();
        let known = run.filling.as_ref().map_or(self.memory / 2, |it| it.1);
        if used > known + self.memory / 32 {
            run.filling = Some((place(lua), used));
        }
        let now = self.now();
        if now <= run.deadline || self.make_up(&mut run, now) {
            return Ok(());
        }
        run.spent = Some(place(lua));
        self.state.store(SPENT, Ordering::Relaxed);
        Err(mlua::Error::external(Spent))
    }

    /// The clock also runs while the thread has no processor, and that is not the time of the
    /// script. Moves a deadline that has passed by what the run did not use, and says whether that
    /// was anything.
    fn make_up(&self, run: &mut Run, now: MonotonicUs) -> bool {
        let (Some(before), Some(used)) = (run.used_before, self.clock.thread_cpu_us()) else {
            return false;
        };
        // Each move counts as a microsecond at least, so a run ends where that time stands still.
        run.moved += 1;
        let left = run.most.saturating_sub((used - before).max(run.moved));
        if left <= 0 {
            return false;
        }
        run.deadline = MonotonicUs(now.0.saturating_add(left));
        true
    }

    /// Counts a call that the sandbox refuses, and notes where it was.
    pub fn refused(&self, lua: &Lua, message: String) {
        let mut run = self.run();
        run.refusals += 1;
        run.refusal = Some((message, place(lua)));
    }

    pub fn refusals(&self) -> u64 {
        self.run().refusals
    }

    /// Notes an overrun in the tick `number`.
    pub fn overran(&self, number: u64) {
        self.counts.overruns.add();
        let mut run = self.run();
        run.overruns
            .retain(|tick| number.saturating_sub(*tick) < OVERRUN_WINDOW);
        run.overruns.push(number);
    }

    /// Notes that the memory was full.
    pub fn was_full(&self) {
        let now = self.now();
        let mut run = self.run();
        run.full.retain(|at| now.0 - at.0 < micros(FULL_WINDOW));
        run.full.push(now);
    }

    /// Whether the resource did either too often.
    pub fn is_hopeless(&self) -> bool {
        let run = self.run();
        run.overruns.len() >= MAX_OVERRUNS || run.full.len() >= MAX_FULL
    }

    pub fn now(&self) -> MonotonicUs {
        self.clock.monotonic_us()
    }

    /// The time since `start`.
    pub fn since(&self, start: MonotonicUs) -> Duration {
        Duration::from_micros(u64::try_from(self.now().0 - start.0).unwrap_or(0))
    }

    fn run(&self) -> MutexGuard<'_, Run> {
        self.run.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn micros(duration: Duration) -> i64 {
    i64::try_from(duration.as_micros()).unwrap_or(i64::MAX)
}

/// The innermost line of a script that is running now, and the calls that led to it.
fn place(lua: &Lua) -> Place {
    let mut place = Place::default();
    for level in 0.. {
        let found = lua.inspect_stack(level, |debug| {
            let source = debug.source().source?;
            // The chunks of the host itself have names that start with `=`.
            let chunk = source.strip_prefix('@')?.to_owned();
            let line = u32::try_from(debug.current_line()?).ok()?;
            Some((chunk, line))
        });
        match found {
            Some(Some((chunk, line))) => {
                (place.chunk, place.line) = (chunk, line);
                break;
            }
            Some(None) => {}
            None => break,
        }
    }
    // Without room for a trace there is none.
    if let Ok(trace) = lua.traceback(None, 0) {
        let _ = write!(place.trace, "{}", trace.to_string_lossy());
    }
    place
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::VirtualClock;

    use super::*;

    #[test]
    fn the_slice_is_shared_and_says_when_it_was_too_short() {
        let ms = Duration::from_millis;
        let mut tick = TickBudget::new(1, ms(4));
        assert!(tick.asks_room());
        tick.charge(ms(3), true);
        assert!(tick.asks_room(), "a millisecond is left");
        tick.charge(ms(2), false);
        assert!(!tick.asks_room());
        let report = tick.finish();
        assert_eq!((report.threads_resumed, report.threads_killed), (2, 1));
        assert_eq!(report.shortfall, Some(ms(1)));

        let mut enough = TickBudget::new(2, ms(4));
        enough.charge(ms(5), true);
        assert_eq!(enough.finish().shortfall, None, "nobody waited");
    }

    #[test]
    fn five_overruns_in_thirty_ticks_or_three_full_states_in_a_minute_are_too_many() {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let meter = Meter::new(clock.clone(), 1, 1);
        for tick in [1, 10, 20, 29, 31] {
            meter.overran(tick);
        }
        assert!(!meter.is_hopeless(), "the first one is forgotten");
        meter.overran(32);
        assert!(meter.is_hopeless());

        let meter = Meter::new(clock.clone(), 1, 1);
        for wait in [0, 30, 31] {
            clock.advance(wait * 1_000_000);
            meter.was_full();
        }
        assert!(!meter.is_hopeless(), "the first one is forgotten");
        meter.was_full();
        assert!(meter.is_hopeless());
    }
}
