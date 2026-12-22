//! The time of day and the weather of each routing bucket (networking.md §4.1).
//!
//! The server is their only authority. What it says goes out when a client joins, on a change, and
//! every 30 s, so that the clock each client advances by itself does not drift away.

use sixm_common::Tick;
use sixm_proto::ControlMessage;

use crate::config::{EnvironmentConfig, TICK_HZ};

/// Minutes in a day.
const DAY: f64 = 24.0 * 60.0;

/// What is true in one bucket, or in every bucket nobody changed.
#[derive(Clone, Copy, Debug)]
struct Sky {
    /// Minutes since midnight at `since`.
    minutes: f64,
    since: Tick,
    weather: u16,
    /// When its clients were last told.
    told: Tick,
    changed: bool,
}

/// The clocks and the weather of the server.
#[derive(Debug)]
pub struct Environment {
    config: EnvironmentConfig,
    initial: Sky,
    buckets: Vec<(u16, Sky)>,
    /// Of the last message. One count for all buckets, and a new one for every message: a client
    /// applies only what is newer, also after a change of bucket, and a repeated version would
    /// not correct its clock.
    version: u32,
}

impl Environment {
    /// Every bucket starts at `now` with what the config says.
    pub fn new(config: EnvironmentConfig, now: Tick) -> Self {
        let initial = Sky {
            minutes: f64::from(config.minute_of_day) % DAY,
            since: now,
            weather: config.weather,
            told: now,
            changed: false,
        };
        Self {
            config,
            initial,
            buckets: Vec::new(),
            version: 0,
        }
    }

    /// What to tell a client that enters `bucket`: right after `Welcome`, or when it changes
    /// bucket.
    pub fn enter(&mut self, bucket: u16, now: Tick) -> ControlMessage {
        let sky = *self.sky(bucket);
        self.message(&sky, now)
    }

    /// Changes the time and the weather of `bucket`. Its clients are told in the next
    /// [`tick`](Self::tick).
    pub fn set(&mut self, bucket: u16, minute_of_day: u16, weather: u16, now: Tick) {
        let sky = self.sky(bucket);
        sky.minutes = f64::from(minute_of_day) % DAY;
        sky.since = now;
        sky.weather = weather;
        sky.changed = true;
    }

    /// Adds what is to be sent at `now` to `out`, each message with the bucket whose clients all
    /// get it.
    pub fn tick(&mut self, now: Tick, out: &mut Vec<(u16, ControlMessage)>) {
        for index in 0..self.buckets.len() {
            let (bucket, sky) = &mut self.buckets[index];
            let is_due = sky.told.wrapping_add(self.config.heartbeat_ticks) <= now;
            if is_due || sky.changed {
                sky.told = now;
                sky.changed = false;
                let (bucket, sky) = (*bucket, *sky);
                out.push((bucket, self.message(&sky, now)));
            }
        }
    }

    /// The minute of the day in `bucket`.
    pub fn minute_of_day(&self, bucket: u16, now: Tick) -> u16 {
        let known = self.buckets.iter().find(|(known, _)| *known == bucket);
        self.minute_at(known.map_or(&self.initial, |(_, sky)| sky), now)
    }

    fn sky(&mut self, bucket: u16) -> &mut Sky {
        let known = self.buckets.iter().position(|(known, _)| *known == bucket);
        let index = known.unwrap_or_else(|| {
            self.buckets.push((bucket, self.initial));
            self.buckets.len() - 1
        });
        &mut self.buckets[index].1
    }

    fn minute_at(&self, sky: &Sky, now: Tick) -> u16 {
        let seconds = f64::from((now - sky.since.0).0) / f64::from(TICK_HZ);
        let minutes = sky.minutes + seconds * f64::from(self.config.clock_rate);
        minutes.rem_euclid(DAY) as u16
    }

    fn message(&mut self, sky: &Sky, now: Tick) -> ControlMessage {
        self.version += 1;
        ControlMessage::Environment {
            version: self.version,
            minute_of_day: self.minute_at(sky, now),
            weather: sky.weather,
        }
    }
}
