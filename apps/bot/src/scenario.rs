//! What a bot does with its controls.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use sixm_game_api::Heading;
use sixm_game_api::fake::Controls;

/// The named scenarios (observability.md §P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Stands where it appeared.
    Idle,
    /// Walks around a block of 7 m, for ever.
    Walk,
    /// Walks straight on, and leaves twice: it is back once before the server has forgotten it, and
    /// once after.
    JoinLeave,
}

/// One session of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visit {
    pub stay: Duration,
    /// How long the player is away afterwards.
    pub away: Duration,
}

// The server knows a player for 30 s after it left (networking.md §3).
const REMEMBERED: Duration = Duration::from_secs(5);
const FORGOTTEN: Duration = Duration::from_secs(35);

/// How long one side of the block takes.
const SIDE: Duration = Duration::from_secs(5);
/// The part of the sprint speed that is a walk: 1.4 m/s.
const STROLL: f32 = 0.2;

impl Scenario {
    /// The sessions of a run, each of which lasts for `stay`.
    pub fn visits(self, stay: Duration) -> Vec<Visit> {
        let away: &[Duration] = match self {
            Self::Idle | Self::Walk => &[Duration::ZERO],
            Self::JoinLeave => &[REMEMBERED, FORGOTTEN, Duration::ZERO],
        };
        away.iter().map(|&away| Visit { stay, away }).collect()
    }

    /// What the player holds after `elapsed`. The session turns the block, so that bots that start
    /// in one place do not stay in one.
    pub fn controls(self, session: u32, elapsed: Duration) -> Controls {
        let corner = match self {
            Self::Walk => elapsed.as_secs() / SIDE.as_secs() % 4,
            Self::Idle | Self::JoinLeave => 0,
        };
        let heading = 90 * corner + 45 * u64::from(session % 8);
        match self {
            Self::Idle => Controls::default(),
            Self::Walk | Self::JoinLeave => Controls {
                move_axis: [0.0, STROLL],
                heading: Heading((heading % 360) as f32),
            },
        }
    }
}

impl FromStr for Scenario {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        match name {
            "idle" => Ok(Self::Idle),
            "walk" => Ok(Self::Walk),
            "join_leave" => Ok(Self::JoinLeave),
            _ => Err(format!(
                "unknown scenario `{name}`: idle, walk or join_leave"
            )),
        }
    }
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::JoinLeave => "join_leave",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_turns_at_each_corner_and_comes_back() {
        let heading = |session, seconds| {
            let elapsed = Duration::from_secs(seconds);
            Scenario::Walk.controls(session, elapsed).heading.0
        };
        assert_eq!(
            [0, 5, 10, 15, 20].map(|at| heading(0, at)),
            [0.0, 90.0, 180.0, 270.0, 0.0]
        );
        assert_eq!([0, 5, 10].map(|at| heading(7, at)), [315.0, 45.0, 135.0]);
        assert_eq!(Scenario::Idle.controls(3, SIDE), Controls::default());
        let straight = Scenario::JoinLeave.controls(0, SIDE * 3);
        assert_eq!(straight, Scenario::Walk.controls(0, Duration::ZERO));
    }

    #[test]
    fn join_leave_is_back_inside_and_outside_the_window() {
        let window = Duration::from_secs(sixm_net::SESSION_RETENTION_SECS);
        let visits = Scenario::JoinLeave.visits(SIDE);
        let away: Vec<_> = visits.iter().map(|visit| visit.away).collect();
        assert!(away[0] < window && away[1] > window, "{away:?}");
        assert_eq!(visits.len(), 3);
        assert_eq!(Scenario::Walk.visits(SIDE).len(), 1);
    }

    #[test]
    fn a_name_is_read_back() {
        for scenario in [Scenario::Idle, Scenario::Walk, Scenario::JoinLeave] {
            assert_eq!(scenario.to_string().parse(), Ok(scenario));
        }
    }
}
