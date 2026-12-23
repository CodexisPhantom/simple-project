//! When the browser runs (ui.md §8): not before a resource has a page, not longer than one is used,
//! and never again in a session in which it does not work.

use sixm_telemetry::MonotonicUs;

use crate::config::UiConfig;

/// How long the host page may take to load.
pub const START_TIMEOUT_US: i64 = 10_000_000;

const US_PER_S: i64 = 1_000_000;

/// Whether `secs` have passed since `since`.
pub(crate) fn has_passed(since: MonotonicUs, secs: u64, now: MonotonicUs) -> bool {
    let span = i64::try_from(secs).unwrap_or(i64::MAX);
    now.0.saturating_sub(since.0) >= span.saturating_mul(US_PER_S)
}

/// Where the UI of this process is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiState {
    /// No resource needed a page yet: nothing is loaded.
    #[default]
    Dormant,
    /// The backend has started, and its host page has not loaded yet.
    Starting,
    /// Pages can be shown.
    Running,
    /// Everything but the library itself is released, until a page is needed again.
    Draining,
    /// There is no UI for the rest of the session.
    Failed,
}

/// What the service has to do after a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Nothing,
    /// Release what the backend holds.
    Drain,
    /// The host page did not load in time.
    GiveUp,
}

/// The state machine. It calls nothing: the service does what it says.
#[derive(Debug)]
pub(crate) struct Lifecycle {
    state: UiState,
    idle_shutdown_secs: u64,
    crash_window_secs: u64,
    /// Since when it starts, while it does.
    started: MonotonicUs,
    /// Since when no page is loaded, while it runs.
    idle_since: Option<MonotonicUs>,
    /// The player left while it started.
    is_leaving: bool,
    host_crashed: Option<MonotonicUs>,
}

impl Lifecycle {
    pub fn new(config: &UiConfig) -> Self {
        Self {
            state: UiState::Dormant,
            idle_shutdown_secs: config.idle_shutdown_secs,
            crash_window_secs: config.page_crash_window_secs,
            started: MonotonicUs(0),
            idle_since: None,
            is_leaving: false,
            host_crashed: None,
        }
    }

    pub fn state(&self) -> UiState {
        self.state
    }

    /// A page is needed. Returns whether the backend is to start.
    pub fn need(&mut self, now: MonotonicUs) -> bool {
        self.is_leaving = false;
        if !matches!(self.state, UiState::Dormant | UiState::Draining) {
            return false;
        }
        self.start(now);
        true
    }

    fn start(&mut self, now: MonotonicUs) {
        self.state = UiState::Starting;
        self.started = now;
    }

    /// The host page loaded. Returns whether pages can be shown from now on.
    pub fn host_loaded(&mut self, now: MonotonicUs) -> bool {
        let is_new = self.state == UiState::Starting;
        if is_new {
            self.state = UiState::Running;
            self.idle_since = Some(now);
        }
        is_new
    }

    /// The host page crashed, and all pages with it. Returns whether the backend is to start again:
    /// once per window, like for any page.
    pub fn host_crashed(&mut self, now: MonotonicUs) -> bool {
        let last = self.host_crashed.replace(now);
        let is_again = last.is_some_and(|last| !has_passed(last, self.crash_window_secs, now));
        if self.state != UiState::Running || is_again {
            return false;
        }
        self.start(now);
        true
    }

    /// There is no UI any more. Returns whether that is news.
    pub fn fail(&mut self) -> bool {
        std::mem::replace(&mut self.state, UiState::Failed) != UiState::Failed
    }

    /// The player left the server. What still starts is released as soon as it has.
    pub fn leave(&mut self) -> Step {
        match self.state {
            UiState::Running => {
                self.state = UiState::Draining;
                Step::Drain
            }
            _ => {
                self.is_leaving = true;
                Step::Nothing
            }
        }
    }

    /// Looks at the clock. `loaded` is how many pages the backend holds.
    pub fn tick(&mut self, loaded: usize, now: MonotonicUs) -> Step {
        match self.state {
            UiState::Starting if now.0 - self.started.0 >= START_TIMEOUT_US => Step::GiveUp,
            UiState::Running if self.is_leaving => self.leave(),
            UiState::Running if loaded > 0 => {
                self.idle_since = None;
                Step::Nothing
            }
            UiState::Running => {
                let since = *self.idle_since.get_or_insert(now);
                if !has_passed(since, self.idle_shutdown_secs, now) {
                    return Step::Nothing;
                }
                self.leave()
            }
            _ => Step::Nothing,
        }
    }
}
