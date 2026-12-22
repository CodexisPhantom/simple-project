//! The time of day and the weather the server announced, applied to the game (networking.md §4.1).

use std::time::Duration;

use sixm_game_api::{Error, Result, World};

/// Minutes in a day.
const DAY: f64 = 24.0 * 60.0;

/// A value and what the game was told of it.
#[derive(Clone, Copy, Debug, Default)]
struct Applied {
    /// What the game was last told.
    value: Option<u16>,
    /// The game cannot do it. It is asked again after the server changes something.
    refused: bool,
}

/// The environment of one session. Between two messages its clock runs by itself.
#[derive(Debug)]
pub struct Environment {
    /// Minutes of the game per real second.
    clock_rate: f64,
    /// Version of the last message applied.
    version: Option<u32>,
    minutes: f64,
    weather: u16,
    minute_applied: Applied,
    weather_applied: Applied,
}

impl Environment {
    /// Knows nothing until the first message, and leaves the game alone until then.
    ///
    /// No message says how fast the clock of the server is. A wrong `clock_rate` is corrected by
    /// each message.
    pub fn new(clock_rate: f32) -> Self {
        Self {
            clock_rate: f64::from(clock_rate),
            version: None,
            minutes: 0.0,
            weather: 0,
            minute_applied: Applied::default(),
            weather_applied: Applied::default(),
        }
    }

    /// Takes the content of an `Environment` message. `false` when it is not newer than the last
    /// one, and changed nothing.
    pub fn receive(&mut self, version: u32, minute_of_day: u16, weather: u16) -> bool {
        if self.version.is_some_and(|last| version <= last) {
            return false;
        }
        let is_first = self.version.replace(version).is_none();
        let minute = f64::from(minute_of_day) % DAY;
        let ahead = (minute - self.minutes.floor()).rem_euclid(DAY);
        if is_first || ahead != 0.0 {
            self.minutes = minute;
        }
        // One minute apart is the rounding of two clocks that agree.
        let is_jump = ahead > 1.0 && ahead < DAY - 1.0;
        if is_first || is_jump {
            self.minute_applied.refused = false;
        }
        if is_first || weather != self.weather {
            self.weather = weather;
            self.weather_applied.refused = false;
        }
        true
    }

    /// The minute of the day, once the server said it.
    pub fn minute_of_day(&self) -> Option<u16> {
        self.version.map(|_| self.minutes as u16)
    }

    /// The weather index, once the server said it.
    pub fn weather(&self) -> Option<u16> {
        self.version.map(|_| self.weather)
    }

    /// Advances the clock by `elapsed`, game or no game.
    pub fn advance(&mut self, elapsed: Duration) {
        if self.version.is_some() {
            let minutes = self.minutes + elapsed.as_secs_f64() * self.clock_rate;
            self.minutes = minutes.rem_euclid(DAY);
        }
    }

    /// Tells the game what changed: at most one call per value, and none in most frames.
    pub fn apply(&mut self, world: &dyn World) {
        if self.version.is_none() {
            return;
        }
        let minute = self.minutes as u16;
        self.minute_applied.apply("time of day", minute, |minute| {
            world.set_time_of_day(minute)
        });
        self.weather_applied
            .apply("weather", self.weather, |weather| {
                world.set_weather(weather)
            });
    }
}

impl Applied {
    fn apply(&mut self, what: &'static str, value: u16, set: impl FnOnce(u16) -> Result<()>) {
        if self.refused || self.value == Some(value) {
            return;
        }
        match set(value) {
            Ok(()) => self.value = Some(value),
            // The game is still loading: the next frame tries again.
            Err(Error::NotReady(_)) => {}
            Err(error) => {
                tracing::warn!(what, value, %error, "the game does not take this from the server");
                self.refused = true;
                self.value = None;
            }
        }
    }
}
