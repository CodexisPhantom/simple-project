//! How much a client is sent (networking.md §10): what it was, and what the next snapshot may be.
//!
//! It counts the datagrams, which are what the server can make shorter. Messages of the control
//! stream must arrive, however many they are.

use sixm_common::Tick;

/// Ticks of a second.
const TICKS: usize = 30;

/// The datagrams of one client, against a ceiling. To be told of every tick.
///
/// What it did not use in the last second, it may use now: a player that joins gets its first,
/// long snapshots whole. One that sees too much for longer gets a little less in each snapshot,
/// and not everything in one half of a second and nothing in the other.
#[derive(Clone, Debug)]
pub struct BandwidthBudget {
    ceiling: u32,
    /// Bytes it may be sent now, times [`TICKS`], so that no tick rounds. Below zero after an echo
    /// that went out anyway.
    credit: i64,
    /// Bytes in each of the last ticks, by tick.
    recent: [u32; TICKS],
    now: Tick,
}

impl BandwidthBudget {
    /// A client that was sent nothing yet, in `now`. The ceiling is in bytes per second.
    pub fn new(ceiling: u32, now: Tick) -> Self {
        Self {
            ceiling,
            credit: i64::from(ceiling) * TICKS as i64,
            recent: [0; TICKS],
            now,
        }
    }

    /// Goes on to the tick `now`.
    pub fn advance(&mut self, now: Tick) {
        let passed = now.0.wrapping_sub(self.now.0).min(TICKS as u32);
        for ago in 0..passed {
            self.recent[now.0.wrapping_sub(ago) as usize % TICKS] = 0;
        }
        let most = i64::from(self.ceiling) * TICKS as i64;
        self.credit = most.min(self.credit + i64::from(self.ceiling) * i64::from(passed));
        self.now = now;
    }

    /// Counts a datagram of this tick.
    pub fn sent(&mut self, bytes: usize) {
        self.recent[self.now.0 as usize % TICKS] += bytes as u32;
        self.credit -= bytes as i64 * TICKS as i64;
    }

    /// The most bytes that may follow in this tick.
    pub fn left(&self) -> usize {
        usize::try_from(self.credit / TICKS as i64).unwrap_or(0)
    }

    /// Bytes in the last second.
    pub fn last_second(&self) -> u32 {
        self.recent.iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wants `bytes` in every tick for a while. Gives the most that a second had, and what each of
    /// the last ticks got.
    fn run(budget: &mut BandwidthBudget, seconds: u32, bytes: usize) -> (u32, Vec<usize>) {
        let (mut most, mut got) = (0, Vec::new());
        for _ in 0..seconds * TICKS as u32 {
            budget.advance(budget.now.wrapping_add(1));
            let part = bytes.min(budget.left());
            budget.sent(part);
            most = most.max(budget.last_second());
            got.push(part);
        }
        got.drain(..got.len() - TICKS);
        (most, got)
    }

    #[test]
    fn below_the_ceiling_nothing_is_kept_back() {
        // Over the end of the ticks, too.
        let mut budget = BandwidthBudget::new(3_000, Tick(u32::MAX - 50));
        let (most, got) = run(&mut budget, 4, 100);
        assert_eq!((most, got), (3_000, vec![100; TICKS]));
    }

    #[test]
    fn above_it_every_tick_gets_its_share() {
        let mut budget = BandwidthBudget::new(1_000, Tick(7));
        let (_, got) = run(&mut budget, 5, 400);
        assert!(got.iter().all(|got| (33..=34).contains(got)), "{got:?}");
        assert!((999..=1_001).contains(&budget.last_second()));

        // A pause gives back one second, and not more.
        budget.advance(budget.now.wrapping_add(300));
        assert_eq!((budget.last_second(), budget.left()), (0, 1_000));
        let (most, _) = run(&mut budget, 5, 400);
        assert!(most <= 2_000, "{most}");
    }

    #[test]
    fn what_goes_out_anyway_is_owed() {
        let mut budget = BandwidthBudget::new(3_000, Tick(0));
        budget.sent(3_150);
        assert_eq!(budget.left(), 0);
        budget.advance(Tick(1));
        assert_eq!(budget.left(), 0);
        budget.advance(Tick(3));
        assert_eq!(budget.left(), 150);
    }
}
