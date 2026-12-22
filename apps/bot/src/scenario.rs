//! What a bot does with its controls.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use sixm_common::EntityId;
use sixm_game_api::Heading;
use sixm_game_api::fake::Controls;
use sixm_net::sim::SimConfig;
use sixm_proto::ControlMessage;
use sixm_proto::control::Seat;

pub mod cheat;
pub mod events;
pub mod ride;

use cheat::{Cheat, Cheater};
use events::Talker;
use ride::{Rider, View};

/// The named scenarios (observability.md §P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scenario {
    /// Stands where it appeared.
    Idle,
    /// Walks around a block of 7 m, for ever.
    Walk,
    /// Walks straight on, and leaves 20 times: the server has forgotten it the last time it comes
    /// back. The other bots of the run stay, and see it.
    JoinLeave,
    /// Every two bots share a car: one drives, and stops for the other to get in and out.
    VehicleRoundtrip,
    /// The bots of the exit test (networking.md §10.2): two share a car, the others walk, and one of
    /// them leaves and comes back.
    D1,
    /// The first bot walks, and the others are modified clients: one floods the server, one sends an
    /// old update again and again, and one leaps.
    Cheats,
    /// All talk to a resource of the server, two of them as often as they may. One of the others
    /// floods it, and one sends garbage.
    Events,
}

/// What a player does in a tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Act {
    pub controls: Controls,
    pub seat: Option<SeatAct>,
    /// Whether the ped is somewhere else at once, which no player can do.
    pub leaps: bool,
}

/// What it does about a seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatAct {
    Enter(EntityId, Seat),
    Leave,
}

/// One session of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visit {
    pub stay: Duration,
    /// How long the player is away afterwards.
    pub away: Duration,
}

// The server knows a player for 30 s after it left (networking.md §3).
const REMEMBERED: Duration = Duration::from_millis(500);
const FORGOTTEN: Duration = Duration::from_secs(35);

/// How often a player of `join_leave` leaves and comes back (networking.md §5, row 21).
const REJOINS: usize = 20;
/// Which of the bots of `d1` leaves, and for how long.
const RESTLESS: u8 = 5;
const REST: Duration = Duration::from_secs(5);
/// Connecting takes a moment each time. Who watches stays that much longer.
const CONNECTING: Duration = Duration::from_millis(250);
/// How much earlier it is there.
const HEAD_START: Duration = Duration::from_secs(1);

/// How long one side of the block takes.
const SIDE: Duration = Duration::from_secs(5);
/// The part of the sprint speed that is a walk: 1.4 m/s.
const STROLL: f32 = 0.2;

impl Scenario {
    const ALL: [Self; 7] = [
        Self::Idle,
        Self::Walk,
        Self::JoinLeave,
        Self::VehicleRoundtrip,
        Self::D1,
        Self::Cheats,
        Self::Events,
    ];

    /// How many bots it is made for.
    pub fn bots(self) -> u8 {
        match self {
            Self::Idle | Self::Walk => 1,
            Self::JoinLeave | Self::VehicleRoundtrip => 2,
            Self::Cheats | Self::Events => 4,
            Self::D1 => 6,
        }
    }

    /// The link it is meant to be run over.
    pub fn link(self, seed: u64) -> SimConfig {
        match self {
            Self::D1 | Self::Cheats => SimConfig::exit_run(seed),
            _ => SimConfig::symmetric(Duration::ZERO, 0.0, seed),
        }
    }

    /// How long the bot with the number `part` lets the others go first, for them to see it join.
    pub fn head_start(self, part: u8) -> Duration {
        match self {
            Self::JoinLeave if part == 0 => HEAD_START,
            _ => Duration::ZERO,
        }
    }

    /// The sessions of a run, for the bot with the number `part`. Each lasts for `stay`, and those
    /// of `d1` do so together.
    pub fn visits(self, part: u8, stay: Duration) -> Vec<Visit> {
        let once = |stay| Visit {
            stay,
            away: Duration::ZERO,
        };
        match self {
            Self::JoinLeave => {
                let mut visits = vec![
                    Visit {
                        stay,
                        away: REMEMBERED,
                    };
                    REJOINS
                ];
                visits[REJOINS - 1].away = FORGOTTEN;
                visits.push(once(stay));
                if part == 0 {
                    return visits;
                }
                let lasts = |visit: &Visit| visit.stay + visit.away + CONNECTING;
                let all: Duration = visits.iter().map(lasts).sum();
                vec![once(all + HEAD_START)]
            }
            Self::D1 if part == RESTLESS && stay > REST * 3 => {
                let first = Visit {
                    stay: stay / 2,
                    away: REST,
                };
                vec![first, once(stay - stay / 2 - REST)]
            }
            _ => vec![once(stay)],
        }
    }

    /// What the bot with the number `part` does that no player can.
    pub fn cheat(self, part: u8) -> Option<Cheat> {
        match (self, part) {
            (Self::Cheats, 1) => Some(Cheat::Flood),
            (Self::Cheats, 2) => Some(Cheat::Replay),
            (Self::Cheats, 3) => Some(Cheat::Leap),
            (Self::Events, 2) => Some(Cheat::EventFlood),
            (Self::Events, 3) => Some(Cheat::EventFuzz),
            _ => None,
        }
    }

    /// The car the bot with the number `part` rides in, and its seat.
    fn rider(self, part: u8) -> Option<Rider> {
        let is_rider = match self {
            Self::VehicleRoundtrip => true,
            Self::D1 => part < 2,
            _ => false,
        };
        let seat = if part.is_multiple_of(2) {
            Seat::Driver
        } else {
            Seat::FrontRight
        };
        is_rider.then(|| Rider::new(usize::from(part / 2), seat))
    }

    /// What the player holds after `elapsed`. The session turns the block, so that bots that start
    /// in one place do not stay in one. Who comes back goes on in one direction: it must not get to
    /// where new players start.
    pub fn controls(self, session: u32, elapsed: Duration) -> Controls {
        let corner = match self {
            Self::Walk | Self::D1 | Self::Cheats => elapsed.as_secs() / SIDE.as_secs() % 4,
            Self::Idle | Self::JoinLeave | Self::VehicleRoundtrip | Self::Events => 0,
        };
        let turned = match self {
            Self::JoinLeave => 0,
            _ => 45 * u64::from(session % 8),
        };
        let heading = 90 * corner + turned;
        match self {
            Self::Idle | Self::VehicleRoundtrip | Self::Events => Controls::default(),
            Self::Walk | Self::JoinLeave | Self::D1 | Self::Cheats => Controls {
                move_axis: [0.0, STROLL],
                heading: Heading((heading % 360) as f32),
            },
        }
    }
}

/// What one bot does in one session. It goes by what the bot sees and by its clock, so that a replay
/// does the same.
#[derive(Clone, Debug)]
pub struct Script {
    scenario: Scenario,
    session: u32,
    rider: Option<Rider>,
    cheater: Option<Cheater>,
    talker: Option<Talker>,
}

impl Script {
    /// That of the bot with the number `part`.
    pub fn new(scenario: Scenario, part: u8, session: u32) -> Self {
        Self {
            scenario,
            session,
            rider: scenario.rider(part),
            cheater: scenario.cheat(part).map(Cheater::new),
            talker: (scenario == Scenario::Events).then(|| Talker::new(scenario.cheat(part))),
        }
    }

    /// Whether it has to know the cars around.
    pub fn is_rider(&self) -> bool {
        self.rider.is_some()
    }

    pub fn act(&mut self, view: &View<'_>) -> Act {
        match &mut self.rider {
            Some(rider) => rider.act(view),
            None => Act {
                controls: self.scenario.controls(self.session, view.elapsed),
                seat: None,
                leaps: (self.cheater.as_mut()).is_some_and(|cheater| cheater.leaps(view.elapsed)),
            },
        }
    }

    /// Handles a message of the server. True when it is an event for the bot.
    pub fn hears(&mut self, message: &ControlMessage) -> bool {
        (self.talker.as_mut()).is_some_and(|talker| talker.hears(message))
    }

    /// The events the bot sends in the tick `elapsed` after the start.
    pub fn says(&mut self, elapsed: Duration) -> Vec<ControlMessage> {
        let says = |talker: &mut Talker| talker.says(elapsed);
        self.talker.as_mut().map(says).unwrap_or_default()
    }

    /// What the bot sends besides its `update`, `elapsed` after the start.
    pub fn besides(&mut self, elapsed: Duration, update: &[u8]) -> impl Iterator<Item = &[u8]> {
        let cheater = self.cheater.as_mut();
        cheater
            .into_iter()
            .flat_map(move |it| it.besides(elapsed, update))
    }

    /// How often the bot got into a vehicle and out again.
    pub fn rides(&self) -> u64 {
        self.rider.as_ref().map_or(0, |rider| rider.rides)
    }
}

impl FromStr for Scenario {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        let mut all = Self::ALL.into_iter();
        let found = all.find(|scenario| scenario.to_string() == name);
        found.ok_or_else(|| {
            let names = Self::ALL.map(|scenario| scenario.to_string());
            format!("unknown scenario `{name}`: {}", names.join(", "))
        })
    }
}

impl fmt::Display for Scenario {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle => "idle",
            Self::Walk => "walk",
            Self::JoinLeave => "join_leave",
            Self::VehicleRoundtrip => "vehicle_roundtrip",
            Self::D1 => "d1",
            Self::Cheats => "cheats",
            Self::Events => "events",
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
        let straight = Scenario::JoinLeave.controls(5, SIDE * 3);
        assert_eq!(straight, Scenario::Walk.controls(0, Duration::ZERO));
    }

    #[test]
    fn join_leave_is_back_inside_and_outside_the_window() {
        let window = Duration::from_secs(sixm_net::SESSION_RETENTION_SECS);
        let visits = Scenario::JoinLeave.visits(0, SIDE);
        assert_eq!(visits.len(), 21, "20 times back");
        let is_remembered = |visit: &Visit| visit.away < window;
        assert!(visits[..19].iter().all(is_remembered));
        assert!(!is_remembered(&visits[19]));
        assert_eq!(Scenario::Walk.visits(0, SIDE).len(), 1);

        // The other one stays for all of it.
        let lasts: Duration = visits.iter().map(|visit| visit.stay + visit.away).sum();
        let watching = Scenario::JoinLeave.visits(1, SIDE);
        assert_eq!(watching.len(), 1);
        assert!(watching[0].stay > lasts);
    }

    #[test]
    fn one_bot_of_the_exit_test_leaves_and_all_end_together() {
        let minute = Duration::from_secs(60);
        let lasts = |part| {
            let visits = Scenario::D1.visits(part, minute);
            let lasts = visits.iter().map(|visit| visit.stay + visit.away).sum();
            (visits.len(), lasts)
        };
        let expected = [1, 1, 1, 1, 1, 2].map(|visits| (visits, minute));
        assert_eq!([0, 1, 2, 3, 4, 5].map(lasts), expected);
        assert_eq!(Scenario::D1.visits(5, SIDE).len(), 1, "too short for it");
    }

    #[test]
    fn a_name_is_read_back() {
        for scenario in Scenario::ALL {
            assert_eq!(scenario.to_string().parse(), Ok(scenario));
        }
        assert!("fly".parse::<Scenario>().is_err());
    }
}
