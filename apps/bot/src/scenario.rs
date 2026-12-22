//! What a bot does with its controls.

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
}

/// How long one side of the block takes.
const SIDE: Duration = Duration::from_secs(5);
/// The part of the sprint speed that is a walk: 1.4 m/s.
const STROLL: f32 = 0.2;

impl Scenario {
    /// What the player holds after `elapsed`. The session turns the block, so that bots that start
    /// in one place do not stay in one.
    pub fn controls(self, session: u32, elapsed: Duration) -> Controls {
        let corner = elapsed.as_secs() / SIDE.as_secs() % 4;
        let heading = 90 * corner + 45 * u64::from(session % 8);
        match self {
            Self::Idle => Controls::default(),
            Self::Walk => Controls {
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
            _ => Err(format!("unknown scenario `{name}`: idle or walk")),
        }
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
    }
}
