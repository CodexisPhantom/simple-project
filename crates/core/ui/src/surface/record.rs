//! What the service knows of the page of one resource.

use sixm_telemetry::MonotonicUs;

use crate::backend::Paint;
use crate::frame::TextureToken;
use crate::lifecycle::has_passed;
use crate::page::{Materialization, UiPage};

/// Messages that wait for a page to load. A script that starts sends a few before the browser is up.
const MAX_HELD: usize = 64;

#[derive(Debug)]
pub(super) struct Record {
    pub page: UiPage,
    /// Which time of all that a page was shown its last one was.
    pub shown: u64,
    /// Since when it is hidden, once it was shown.
    pub hidden: Option<MonotonicUs>,
    crashed: Option<MonotonicUs>,
    /// Envelopes for a page that is about to load.
    pub held: Vec<Vec<u8>>,
    /// The newest picture of the loaded page.
    pub paint: Option<Paint>,
    /// The texture that the last frame with this page had.
    pub published: Option<TextureToken>,
}

impl Record {
    pub fn new(page: UiPage) -> Self {
        Self {
            page,
            shown: 0,
            hidden: None,
            crashed: None,
            held: Vec::new(),
            paint: None,
            published: None,
        }
    }

    pub fn is_full(&self) -> bool {
        self.held.len() >= MAX_HELD
    }

    pub fn has_failed(&self) -> bool {
        self.page.materialization() == Materialization::Failed
    }

    pub fn set_failed(&mut self) {
        self.page.set_materialization(Materialization::Failed);
    }

    pub fn set_loaded(&mut self, is_loaded: bool) {
        // Each load has its own pictures, and the backend closes those of the last one.
        self.paint = None;
        self.published = None;
        self.page.set_materialization(match is_loaded {
            true => Materialization::Materialized,
            false => Materialization::NotMaterialized,
        });
    }

    /// Whether it is loaded and has been hidden for `secs`.
    pub fn is_idle(&self, secs: u64, now: MonotonicUs) -> bool {
        let is_long = self
            .hidden
            .is_some_and(|since| has_passed(since, secs, now));
        self.page.is_materialized() && is_long
    }

    /// Notes a crash. Returns whether the last one was less than `secs` ago.
    pub fn crashes_again(&mut self, secs: u64, now: MonotonicUs) -> bool {
        let last = self.crashed.replace(now);
        last.is_some_and(|last| !has_passed(last, secs, now))
    }
}
