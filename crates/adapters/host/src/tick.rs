//! The tick: a turn on the script thread of the game, once per frame of it (game-adapter.md §10).
//!
//! There is no thread of ours that may touch the game. Nearly every script of the game calls the
//! carrier native every frame, so a detour of its code is a visit on a script thread, and one visit
//! per frame is used.

mod batch;
mod cost;
mod election;

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use sixm_telemetry::{Clock, MonotonicUs};

use crate::error::{Error, Result};
pub use batch::{Batch, Queue, Work};
pub use cost::FrameCost;
use election::Election;
pub use election::ElectionConfig;

/// Without a new frame for this long the carrier counts as silent: 120 frames at 60 per second.
const SILENT_AFTER: MonotonicUs = MonotonicUs(2_000_000);

/// What the adapter of the game knows about the carrier native.
pub trait Carrier: Send {
    /// Whether the game only asks the native for its id. Such a call is not a visit.
    ///
    /// # Safety
    /// `context` must be what the carrier was called with.
    unsafe fn is_id_probe(&self, context: *mut ()) -> bool;

    /// Number of the frame of the game.
    ///
    /// # Safety
    /// Only from inside of a call of the carrier.
    unsafe fn frame(&self) -> i64;

    /// Number of the script thread of the game that runs.
    ///
    /// # Safety
    /// Only from inside of a call of the carrier.
    unsafe fn thread(&self) -> i64;
}

/// What has something to do in every tick.
pub trait TickSink: Send {
    /// One tick. The game waits for its end.
    ///
    /// # Safety
    /// Only from the detour of the carrier, on the elected script thread.
    unsafe fn on_tick(&mut self, tick: TickStats);
}

/// Where the tick is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickStats {
    /// Number of the last frame that had a tick, as the game counts.
    pub frame: i64,
    /// The elected script thread, or 0.
    pub thread: i64,
    /// Whether a script thread is elected. While none is there are no ticks, which is no fault.
    pub elected: bool,
    /// How many ticks there were.
    pub ticks: u64,
    /// What the last tick took.
    pub spent: Duration,
}

/// The numbers of [`TickStats`], for other threads.
#[derive(Debug, Default)]
struct Published {
    frame: AtomicI64,
    thread: AtomicI64,
    elected: AtomicBool,
    ticks: AtomicU64,
    spent_us: AtomicU64,
    /// The last frame number seen in any visit.
    seen: AtomicI64,
}

/// Reads where the tick is, from any thread.
#[derive(Clone, Debug, Default)]
pub struct TickReader(Arc<Published>);

impl TickReader {
    /// The numbers of now. They may be of two ticks if one ends meanwhile.
    pub fn stats(&self) -> TickStats {
        TickStats {
            frame: self.0.frame.load(Ordering::Relaxed),
            thread: self.0.thread.load(Ordering::Relaxed),
            elected: self.0.elected.load(Ordering::Relaxed),
            ticks: self.0.ticks.load(Ordering::Relaxed),
            spent: Duration::from_micros(self.0.spent_us.load(Ordering::Relaxed)),
        }
    }
}

impl sixm_game_api::Tick for TickReader {
    fn frame(&self) -> u64 {
        u64::try_from(self.0.frame.load(Ordering::Relaxed)).unwrap_or(0)
    }

    fn thread(&self) -> i64 {
        self.0.thread.load(Ordering::Relaxed)
    }

    fn elected(&self) -> bool {
        self.0.elected.load(Ordering::Relaxed)
    }
}

/// Decides which visits become ticks.
pub struct Ticker {
    carrier: Box<dyn Carrier>,
    sink: Box<dyn TickSink>,
    clock: Arc<dyn Clock>,
    election: Election,
    /// The frame of the last tick.
    last: Option<i64>,
    published: Arc<Published>,
    cost: Option<Arc<FrameCost>>,
}

impl Ticker {
    /// A ticker that elects a script thread first.
    pub fn new(
        carrier: Box<dyn Carrier>,
        config: ElectionConfig,
        sink: Box<dyn TickSink>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            carrier,
            sink,
            clock,
            election: Election::new(config),
            last: None,
            published: Arc::default(),
            cost: None,
        }
    }

    /// Has every visit measured into `cost`. Without it the clock is read for the ticks only.
    #[must_use]
    pub fn measured(mut self, cost: Arc<FrameCost>) -> Self {
        self.cost = Some(cost);
        self
    }

    /// Has `reader` show the numbers of this ticker, for a sink that wants to read them.
    #[must_use]
    pub fn shown_by(mut self, reader: &TickReader) -> Self {
        self.published = Arc::clone(&reader.0);
        self
    }

    /// The numbers of this ticker for other threads.
    pub fn reader(&self) -> TickReader {
        TickReader(Arc::clone(&self.published))
    }

    /// How many ns the tick took, if this visit is one.
    ///
    /// # Safety
    /// Only from inside of a call of the carrier.
    unsafe fn visit(&mut self) -> Option<u64> {
        // SAFETY: the caller is in a call of the carrier.
        let frame = unsafe { self.carrier.frame() };
        if self.last == Some(frame) {
            return None;
        }
        let published = &self.published;
        if published.seen.swap(frame, Ordering::Relaxed) != frame
            && let Some(cost) = &self.cost
        {
            cost.end_frame();
        }
        // SAFETY: the caller is in a call of the carrier.
        let thread = unsafe { self.carrier.thread() };
        let is_elected = self.election.is_elected(frame, thread);
        let chosen = self.election.chosen();
        published.elected.store(chosen.is_some(), Ordering::Relaxed);
        published
            .thread
            .store(chosen.unwrap_or(0), Ordering::Relaxed);
        if !is_elected {
            return None;
        }
        self.last = Some(frame);
        published.frame.store(frame, Ordering::Relaxed);
        published.ticks.fetch_add(1, Ordering::Relaxed);
        let began = self.clock.monotonic_ns();
        let stats = self.reader().stats();
        // SAFETY: this is the elected script thread, in a call of the carrier.
        unsafe { self.sink.on_tick(stats) };
        let spent = self.clock.monotonic_ns().saturating_sub(began);
        let spent = u64::try_from(spent).unwrap_or(0);
        let spent_us = spent / 1_000;
        self.published.spent_us.store(spent_us, Ordering::Relaxed);
        Some(spent)
    }
}

/// The place of the ticker, which the detour finds without being given anything.
#[derive(Default)]
pub struct TickSlot(OnceLock<Started>);

struct Started {
    ticker: Mutex<Ticker>,
    /// That of the ticker, for the time before it is locked.
    cost: Option<Arc<FrameCost>>,
}

impl TickSlot {
    /// A slot without a ticker: visits do nothing.
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    /// Visits lead to `ticker` from now on. A slot takes only one.
    pub fn start(&self, ticker: Ticker) -> Result<()> {
        let taken = self.0.set(Started {
            cost: ticker.cost.clone(),
            ticker: Mutex::new(ticker),
        });
        taken.map_err(|_| Error::Unavailable("the tick runs already"))
    }

    /// The part of a call of the carrier that is ours. The original has to be called after it, always.
    ///
    /// Never waits: a visit while another one is not over is no visit, on another thread as well as
    /// from inside of a tick.
    ///
    /// # Safety
    /// Only from the detour of the carrier, with the context it was called with.
    pub unsafe fn visit(&self, context: *mut ()) {
        let Some(started) = self.0.get() else {
            return;
        };
        let bracket = started.cost.as_deref().map(FrameCost::begin);
        // One inside of a tick is in the time of that tick already.
        let Ok(mut ticker) = started.ticker.try_lock() else {
            return;
        };
        // SAFETY: the caller has the context from the game.
        if unsafe { ticker.carrier.is_id_probe(context) } {
            return;
        }
        // SAFETY: the caller is the detour of the carrier.
        let tick_ns = unsafe { ticker.visit() };
        drop(ticker);
        if let Some(bracket) = bracket {
            bracket.end_visit(tick_ns);
        }
    }
}

/// Notices from another thread when the frames of the game stop.
#[derive(Debug)]
pub struct Watch {
    published: Arc<Published>,
    seen: i64,
    since: MonotonicUs,
    is_told: bool,
}

impl Watch {
    /// Watches the ticks of `reader` from `now` on.
    pub fn new(reader: &TickReader, now: MonotonicUs) -> Self {
        let published = Arc::clone(&reader.0);
        Self {
            seen: published.seen.load(Ordering::Relaxed),
            published,
            since: now,
            is_told: false,
        }
    }

    /// An error while there was no new frame for two seconds. Each such time is logged once.
    pub fn check(&mut self, now: MonotonicUs) -> Result<()> {
        let seen = self.published.seen.load(Ordering::Relaxed);
        if seen != self.seen {
            if self.is_told {
                tracing::info!(frame = seen, "carrier calls again");
            }
            (self.seen, self.since, self.is_told) = (seen, now, false);
            return Ok(());
        }
        if now.0.saturating_sub(self.since.0) < SILENT_AFTER.0 {
            return Ok(());
        }
        if !self.is_told {
            self.is_told = true;
            tracing::warn!(frame = seen, "carrier silent");
        }
        Err(Error::CarrierSilent)
    }
}

#[cfg(windows)]
mod detour {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{TickSlot, Ticker};
    use crate::detour;
    use crate::error::Result;

    /// The one of the game: a detour cannot be told which.
    static TICK: TickSlot = TickSlot::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn on_carrier(context: *mut ()) {
        // SAFETY: this is the detour of the carrier.
        unsafe { TICK.visit(context) };
        // SAFETY: `install` wrote the trampoline before the first call, and it has the signature of
        // every native: a pointer to its context.
        let original: unsafe extern "system" fn(*mut ()) =
            unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        // SAFETY: the call the game made.
        unsafe { original(context) }
    }

    /// Detours the carrier, whose code is at `address`, and returns where it can be called without
    /// a visit. There are no ticks before [`start`].
    ///
    /// # Safety
    /// `address` must be the code of a native of the running game.
    pub unsafe fn install(address: usize) -> Result<usize> {
        // SAFETY: the caller vouches for the address, and every native has the signature of the hook.
        let detour =
            unsafe { detour::install(address as *const (), on_carrier as *const (), &ORIGINAL) }?;
        Ok(detour.original())
    }

    /// The ticks begin.
    pub fn start(ticker: Ticker) -> Result<()> {
        TICK.start(ticker)
    }
}

#[cfg(windows)]
pub use detour::{install, start};

#[cfg(test)]
mod tests;
