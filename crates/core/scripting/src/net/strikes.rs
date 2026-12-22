//! Counts the violations of a client, and how often the log hears of them.

use std::collections::VecDeque;

/// Between two lines of the log about one client and one kind of violation.
const LOG_EVERY_US: i64 = 1_000_000;

/// The last violations of one kind.
pub(super) struct Strikes {
    /// When, oldest first. As many as end the session, at most.
    times: VecDeque<i64>,
    logged_us: Option<i64>,
    /// Those the log does not have yet.
    unlogged: u32,
}

impl Strikes {
    pub(super) fn new(limit: u32) -> Self {
        Self {
            times: VecDeque::with_capacity(limit as usize),
            logged_us: None,
            unlogged: 0,
        }
    }

    /// Notes one. True when that makes `limit` within `window_us`.
    pub(super) fn note(&mut self, now: i64, limit: u32, window_us: i64) -> bool {
        if self.times.len() >= limit as usize {
            self.times.pop_front();
        }
        self.times.push_back(now);
        let first = self.times.front().copied().unwrap_or(now);
        self.times.len() >= limit as usize && now - first < window_us
    }

    /// How many to tell the log of, once per second.
    pub(super) fn unlogged(&mut self, now: i64) -> Option<u32> {
        self.unlogged += 1;
        if self.logged_us.is_some_and(|at| now - at < LOG_EVERY_US) {
            return None;
        }
        self.logged_us = Some(now);
        Some(std::mem::take(&mut self.unlogged))
    }
}
