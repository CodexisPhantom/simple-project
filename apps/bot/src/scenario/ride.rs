//! Bots that share a car: one drives, the other gets in beside it, over and over.
//!
//! Neither tells the other anything. Each goes by what it sees of the car, as a player would.

use std::time::Duration;

use sixm_client_core::SeatState;
use sixm_common::EntityId;
use sixm_game_api::Heading;
use sixm_game_api::fake::Controls;
use sixm_proto::control::Seat;

use super::{Act, SeatAct};

/// The part of the sprint speed that catches up with a parked car: 4.2 m/s.
const JOG: f32 = 0.6;
/// The part of the top speed the car goes at: 10 m/s.
const CRUISE: f32 = 0.67;
/// Degrees per second it turns by, so that it stays around.
const TURN: f32 = 36.0;
/// How near a ped goes before it gets in, in metres from the middle of the car.
const NEAR: f32 = 1.5;
/// How far a passenger wants to go, in metres.
const RIDE_M: f32 = 5.0;

const SECOND: Duration = Duration::from_secs(1);
/// How long the driver waits for a passenger to get in, and to get out.
const PATIENCE: Duration = Duration::from_secs(8);
const DRIVE: Duration = Duration::from_secs(5);
const DRIVE_ALONE: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_secs(2);

/// A car as the bot sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Car {
    pub entity: EntityId,
    pub position: [f32; 3],
    pub is_driven: bool,
    pub has_passenger: bool,
}

/// What a rider looks at.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    /// Since the session began.
    pub elapsed: Duration,
    pub position: [f32; 3],
    pub seat: SeatState,
    /// In the order of their ids.
    pub cars: &'a [Car],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Approach,
    /// It asked for the seat.
    Board,
    /// The driver waits for its passenger to get in.
    Wait,
    Drive,
    /// The driver waits for its passenger to get out.
    Drop,
    DriveAlone,
    Park,
    /// The passenger sits, until the car went somewhere and stopped.
    Ride,
    /// Beside the car, before it starts again.
    Pause,
}

/// One of the two.
#[derive(Clone, Debug)]
pub struct Rider {
    seat: Seat,
    /// Which car, in the order of their ids.
    number: usize,
    step: Step,
    /// When the step began.
    since: Duration,
    /// Where the car was when the passenger got in.
    from: [f32; 3],
    /// Where the car was last, and since when.
    still: ([f32; 3], Duration),
    /// How often it got in and out again as planned.
    pub rides: u64,
}

impl Rider {
    pub fn new(number: usize, seat: Seat) -> Self {
        Self {
            seat,
            number,
            step: Step::Approach,
            since: Duration::ZERO,
            from: [0.0; 3],
            still: ([0.0; 3], Duration::ZERO),
            rides: 0,
        }
    }

    pub fn act(&mut self, view: &View<'_>) -> Act {
        let Some(car) = view.cars.get(self.number) else {
            return Act::default();
        };
        let is_seated = matches!(view.seat, SeatState::Seated { .. });
        if car.position != self.still.0 {
            self.still = (car.position, view.elapsed);
        }
        let is_aboard = !matches!(self.step, Step::Approach | Step::Board | Step::Pause);
        if is_aboard && !is_seated {
            // The server took the seat.
            self.go(Step::Approach, view);
        }
        let lasted = view.elapsed.saturating_sub(self.since);
        match self.step {
            Step::Approach => return self.approach(car, view),
            Step::Board if is_seated => {
                self.from = car.position;
                let next = match self.seat {
                    Seat::Driver => Step::Wait,
                    _ => Step::Ride,
                };
                self.go(next, view);
            }
            Step::Board if view.seat == SeatState::OnFoot && lasted > SECOND => {
                self.go(Step::Approach, view);
            }
            Step::Wait if car.has_passenger && lasted > SECOND || lasted > PATIENCE => {
                self.go(Step::Drive, view);
            }
            Step::Drive if lasted > DRIVE => self.go(Step::Drop, view),
            Step::Drop if !car.has_passenger && lasted > SECOND || lasted > PATIENCE => {
                self.go(Step::DriveAlone, view);
            }
            Step::DriveAlone if lasted > DRIVE_ALONE => self.go(Step::Park, view),
            Step::Park if lasted > SECOND => return self.get_out(view),
            Step::Ride => {
                let is_still = view.elapsed.saturating_sub(self.still.1) > SECOND;
                if is_still && distance(car.position, self.from) > RIDE_M {
                    return self.get_out(view);
                }
            }
            Step::Pause if lasted > PAUSE => self.go(Step::Approach, view),
            Step::Drive | Step::DriveAlone => return drive(view.elapsed),
            Step::Board | Step::Wait | Step::Drop | Step::Park | Step::Pause => {}
        }
        Act::default()
    }

    fn go(&mut self, step: Step, view: &View<'_>) {
        tracing::debug!(seat = ?self.seat, from = ?self.step, to = ?step, "rider");
        (self.step, self.since) = (step, view.elapsed);
    }

    /// Runs to the car, and gets in once it may: the driver first.
    fn approach(&mut self, car: &Car, view: &View<'_>) -> Act {
        if distance(car.position, view.position) > NEAR {
            let [x, y] = [0, 1].map(|axis| car.position[axis] - view.position[axis]);
            return Act {
                controls: Controls {
                    move_axis: [0.0, JOG],
                    // Heading 0 looks along +y, and turns to the left.
                    heading: Heading((-x).atan2(y).to_degrees()),
                },
                ..Act::default()
            };
        }
        let is_free = match self.seat {
            Seat::Driver => !car.is_driven,
            _ => car.is_driven && !car.has_passenger,
        };
        if !is_free {
            return Act::default();
        }
        self.go(Step::Board, view);
        Act {
            seat: Some(SeatAct::Enter(car.entity, self.seat)),
            ..Act::default()
        }
    }

    fn get_out(&mut self, view: &View<'_>) -> Act {
        self.go(Step::Pause, view);
        self.rides += 1;
        Act {
            seat: Some(SeatAct::Leave),
            ..Act::default()
        }
    }
}

/// Around in a circle.
fn drive(elapsed: Duration) -> Act {
    let heading = (elapsed.as_secs_f32() * TURN) % 360.0;
    Act {
        controls: Controls {
            move_axis: [0.0, CRUISE],
            heading: Heading(heading),
        },
        ..Act::default()
    }
}

/// On the ground.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
