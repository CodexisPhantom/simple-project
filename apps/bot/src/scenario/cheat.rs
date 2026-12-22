//! What a modified client does, to see that the server and the other players bear it (networking.md
//! §7.3 and §7.8).

use std::time::Duration;

/// Datagrams per tick: 1 020 per second, where a server takes 150.
const FLOOD: usize = 34;
/// The time of an update that is sent again and again.
const KEPT_AT: Duration = Duration::from_secs(1);
/// How often a ped is somewhere else at once, while it is its own. The server gives it back after the
/// first time only.
const LEAP_EVERY: Duration = Duration::from_secs(10);
/// How far, in metres.
pub const LEAP_M: f32 = 30.0;

/// The kinds of modified clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cheat {
    /// Sends each update many times. The server ends that.
    Flood,
    /// Sends an old update again in every tick.
    Replay,
    /// Puts its ped somewhere else.
    Leap,
    /// Sends net events far faster than it may. The server ends that.
    EventFlood,
    /// Sends net events with garbage in them. The server ends that too.
    EventFuzz,
}

impl Cheat {
    /// Whether the server has to end the session.
    pub fn is_ended(self) -> bool {
        matches!(self, Self::Flood | Self::EventFlood | Self::EventFuzz)
    }
}

/// One session of a modified client.
#[derive(Clone, Debug)]
pub struct Cheater {
    cheat: Cheat,
    /// The update to send again.
    kept: Vec<u8>,
    leaps: u32,
}

impl Cheater {
    pub fn new(cheat: Cheat) -> Self {
        Self {
            cheat,
            kept: Vec::new(),
            leaps: 0,
        }
    }

    /// Whether the ped leaps in the tick `elapsed` after the start.
    pub fn leaps(&mut self, elapsed: Duration) -> bool {
        let is_due = self.cheat == Cheat::Leap && elapsed >= LEAP_EVERY * (self.leaps + 1);
        self.leaps += u32::from(is_due);
        is_due
    }

    /// What it sends besides `update`, the one of the tick `elapsed` after the start.
    pub fn besides(&mut self, elapsed: Duration, update: &[u8]) -> impl Iterator<Item = &[u8]> {
        let times = match self.cheat {
            Cheat::Flood => {
                self.kept.clear();
                FLOOD - 1
            }
            Cheat::Replay if elapsed >= KEPT_AT => 1,
            Cheat::Replay | Cheat::Leap | Cheat::EventFlood | Cheat::EventFuzz => 0,
        };
        if times > 0 && self.kept.is_empty() {
            self.kept.extend_from_slice(update);
        }
        std::iter::repeat_n(self.kept.as_slice(), times)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_flood_repeats_each_update_and_a_replay_one_of_them() {
        let mut flood = Cheater::new(Cheat::Flood);
        for update in [[1], [2]] {
            let sent: Vec<_> = flood.besides(SECOND, &update).collect();
            assert_eq!(sent, vec![&update[..]; 33]);
        }
        let mut replay = Cheater::new(Cheat::Replay);
        assert_eq!(replay.besides(SECOND / 2, &[1]).count(), 0);
        for update in [[2], [3]] {
            let sent: Vec<_> = replay.besides(SECOND, &update).collect();
            assert_eq!(sent, [&[2][..]]);
        }
        assert!(!replay.leaps(SECOND * 60));
    }

    #[test]
    fn a_leap_comes_every_ten_seconds() {
        let mut leap = Cheater::new(Cheat::Leap);
        let ticks = (0..35 * 30).filter(|tick| leap.leaps(SECOND * *tick / 30));
        assert_eq!(ticks.collect::<Vec<_>>(), [300, 600, 900]);
        assert_eq!(leap.besides(SECOND, &[1]).count(), 0);
    }
}
