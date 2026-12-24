//! What a run leaves behind: a summary, as a line and as JSON.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value, json};
use sixm_client_core::FrameStats;
use sixm_game_api::fake::Sky;
use sixm_net::record::ReplayOutcome;
use sixm_net::sim::SimConfig;
use sixm_telemetry::position_log::PositionLogStats;

use crate::bot::Trail;

/// What was counted during a run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub ticks: u64,
    pub datagrams_in: u64,
    pub bytes_in: u64,
    pub datagrams_out: u64,
    pub bytes_out: u64,
    /// Datagrams that could not be read, for instance because they came before the announcement of
    /// an entity.
    pub unreadable: u64,
    /// Datagrams that came faster than the bot ticks.
    pub dropped: u64,
    pub time_syncs: u64,
    pub players_joined: u64,
    pub players_left: u64,
    /// Times the server took the ped back.
    pub take_backs: u64,
    /// Those of them because it was not heard for too long.
    pub silences: u64,
    /// Entities of others: now, and at most.
    pub remote: usize,
    pub most_remote: usize,
    /// Entities the server announced, and those it took back.
    pub entered: u64,
    pub exited: u64,
    /// Entities without news in time, added up over the ticks.
    pub stalled: u64,
    /// The fewest states an entity had to be shown between (networking.md §9).
    pub least_depth: Option<usize>,
    /// Times the ped had to go to where the server had it.
    pub corrections: u64,
    /// Times the player got into a vehicle and out again.
    pub rides: u64,
    /// Datagrams and leaps that no player can do.
    pub cheats: u64,
    /// Net events it sent, and those it got.
    pub events_out: u64,
    pub events_in: u64,
    /// Times it got no seat.
    pub seat_denials: u64,
    /// The time of day and the weather in the game of the bot, at the end.
    pub sky: Sky,
    /// Of a run in real time: a replay takes another time for each.
    pub slowest_frame: FrameStats,
    pub log: Option<PositionLogStats>,
}

/// How regular the ticks were: how much later than planned each began, in µs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Jitter(Vec<u32>);

impl Jitter {
    pub fn record(&mut self, late: Duration) {
        self.0
            .push(u32::try_from(late.as_micros()).unwrap_or(u32::MAX));
    }

    /// The median, the 99th percentile and the maximum.
    fn figures(&self) -> [u32; 3] {
        let mut sorted = self.0.clone();
        sorted.sort_unstable();
        let last = sorted.len().saturating_sub(1);
        [last / 2, last * 99 / 100, last].map(|index| sorted.get(index).copied().unwrap_or(0))
    }
}

/// What `--record` wrote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recorded {
    pub written: u64,
    pub dropped: u64,
    pub bytes: u64,
    /// Whether nothing is missing.
    pub is_complete: bool,
}

/// What `--replay` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Replayed {
    pub outcome: ReplayOutcome,
    pub digest: PathBuf,
    /// How the digest differs from the one that was there.
    pub changed: Option<String>,
    /// Whether the recording was complete, so that a divergence is the fault of the bot.
    pub is_exact: bool,
}

/// One session of a run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visited {
    pub session: u32,
    /// Whether the ped appeared where it was left, and not where every player starts.
    is_resumed: bool,
    trail: Option<Trail>,
    /// From the first packet until another bot heard of the player, in ms.
    pub join_ms: Option<u64>,
    /// From the goodbye until another bot heard of it.
    pub leave_ms: Option<u64>,
}

/// The result of a run that lasted as long as it should.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub visits: Vec<Visited>,
    /// Without the time in between.
    lasted: Duration,
    pub counts: Counts,
    /// Of a run in real time.
    pub jitter: Option<Jitter>,
    /// The simulated link, if there was one. Without it the numbers cannot be compared.
    pub link: Option<SimConfig>,
    pub recorded: Option<Recorded>,
    pub replay: Option<Replayed>,
    /// How the server ended the session of a flood.
    pub ended: Option<String>,
    /// The metrics at the end.
    pub metrics: Option<Value>,
    /// The most memory the process had, with the other bots in it. Only Linux tells.
    pub peak_ram_mb: Option<i64>,
}

impl Report {
    /// Adds a session.
    pub fn visited(&mut self, session: u32, lasted: Duration, trail: Option<Trail>) {
        let trail_of = |visited: Option<&Visited>| visited.and_then(|visited| visited.trail);
        let (first, last) = (self.visits.first(), self.visits.last());
        let is_resumed = match (trail_of(first), trail_of(last), trail) {
            (Some(first), Some(last), Some(trail)) => {
                squared_distance(trail.start, last.end) < squared_distance(trail.start, first.start)
            }
            _ => false,
        };
        self.visits.push(Visited {
            session,
            is_resumed,
            trail,
            join_ms: None,
            leave_ms: None,
        });
        self.lasted += lasted;
    }
}

fn squared_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

impl Report {
    /// Whether nothing that was recorded is missing.
    fn is_exact(&self) -> Option<bool> {
        let recorded = self.recorded.map(|recorded| recorded.is_complete);
        let replayed = self.replay.as_ref().map(|replayed| replayed.is_exact);
        recorded.or(replayed)
    }

    /// The names and the values, in the order of the summary line.
    fn fields(&self) -> Vec<(&'static str, Value)> {
        let counts = &self.counts;
        let session = self.visits.last().map_or(0, |visited| visited.session);
        let lasted = (self.lasted.as_secs_f64() * 10.0).round() / 10.0;
        let mut fields: Vec<(_, Value)> = vec![
            ("session", session.into()),
            ("duration_s", lasted.into()),
            ("ticks", counts.ticks.into()),
        ];
        if let Some(jitter) = &self.jitter {
            let [p50, p99, max] = jitter.figures();
            fields.extend([
                ("jitter_p50_us", p50.into()),
                ("jitter_p99_us", p99.into()),
                ("jitter_max_us", max.into()),
                ("frame_max_us", counts.slowest_frame.cost_us().into()),
            ]);
        }
        fields.extend([
            ("datagrams_in", counts.datagrams_in.into()),
            ("bytes_in", counts.bytes_in.into()),
            ("datagrams_out", counts.datagrams_out.into()),
            ("bytes_out", counts.bytes_out.into()),
            ("unreadable", counts.unreadable.into()),
            ("dropped", counts.dropped.into()),
            ("time_syncs", counts.time_syncs.into()),
            ("players_joined", counts.players_joined.into()),
            ("players_left", counts.players_left.into()),
            ("take_backs", counts.take_backs.into()),
            ("silences", counts.silences.into()),
            ("remote_max", counts.most_remote.into()),
            ("entered", counts.entered.into()),
            ("exited", counts.exited.into()),
            ("stalled", counts.stalled.into()),
            ("depth_min", counts.least_depth.unwrap_or(0).into()),
            ("corrections", counts.corrections.into()),
            ("rides", counts.rides.into()),
            ("seat_denials", counts.seat_denials.into()),
        ]);
        if counts.cheats > 0 {
            fields.push(("cheats", counts.cheats.into()));
        }
        if counts.events_out > 0 {
            fields.extend([
                ("events_out", counts.events_out.into()),
                ("events_in", counts.events_in.into()),
            ]);
        }
        let Sky {
            minute_of_day,
            weather,
        } = counts.sky;
        let sky = [("minute_of_day", minute_of_day), ("weather", weather)];
        fields.extend(
            sky.into_iter()
                .filter_map(|(name, it)| Some((name, it?.into()))),
        );
        if let Some(SimConfig { up, down, seed }) = self.link {
            let rtt = u64::try_from((up.delay + down.delay).as_millis()).unwrap_or(u64::MAX);
            fields.extend([
                ("rtt_ms", rtt.into()),
                ("loss", up.loss.into()),
                ("seed", seed.into()),
            ]);
        }
        fields.extend(self.file_fields());
        fields
    }

    /// What is about the files of the run.
    fn file_fields(&self) -> Vec<(&'static str, Value)> {
        let mut fields: Vec<(_, Value)> = Vec::new();
        if let Some(log) = &self.counts.log {
            fields.extend([
                ("log_records", log.written.into()),
                ("log_lost", (log.dropped + log.write_errors).into()),
            ]);
        }
        if let Some(recorded) = &self.recorded {
            fields.extend([
                ("records_written", recorded.written.into()),
                ("records_dropped", recorded.dropped.into()),
                ("record_bytes", recorded.bytes.into()),
            ]);
        }
        if let Some(replay) = &self.replay {
            let outcome = &replay.outcome;
            fields.extend([
                ("records_in", outcome.delivered.into()),
                ("records_out", outcome.produced.into()),
                ("divergences", outcome.divergences.into()),
                ("digest", replay.digest.display().to_string().into()),
            ]);
        }
        if let Some(is_exact) = self.is_exact() {
            fields.push(("inexact", (!is_exact).into()));
        }
        fields
    }

    /// The same for a script, with each session.
    pub fn json(&self) -> Map<String, Value> {
        let fields = self.fields().into_iter();
        let mut json: Map<_, _> = fields.map(|(name, it)| (name.to_owned(), it)).collect();
        let visits = self.visits.iter().map(|visited| {
            json!({
                "session": visited.session,
                "resumed": visited.is_resumed,
                "join_ms": visited.join_ms,
                "leave_ms": visited.leave_ms,
            })
        });
        json.insert("visits".to_owned(), visits.collect());
        if let Some(ended) = &self.ended {
            json.insert("ended".to_owned(), ended.as_str().into());
        }
        if let Some(metrics) = &self.metrics {
            json.insert("metrics".to_owned(), metrics.clone());
            json.insert("peak_ram_mb".to_owned(), self.peak_ram_mb.into());
        }
        json
    }
}

impl fmt::Display for Report {
    /// One line of `name=value`, for people and for scripts.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, (name, value)) in self.fields().iter().enumerate() {
            let space = if index > 0 { " " } else { "" };
            match value {
                Value::String(text) => write!(f, "{space}{name}={text}")?,
                value => write!(f, "{space}{name}={value}")?,
            }
        }
        if self.visits.len() > 1 {
            f.write_str(" visits=")?;
            for (index, visited) in self.visits.iter().enumerate() {
                let comma = if index > 0 { "," } else { "" };
                let how = if visited.is_resumed { "resumed" } else { "new" };
                write!(f, "{comma}{}:{how}", visited.session)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_one_line() {
        let mut jitter = Jitter::default();
        for late in 1..=200 {
            jitter.record(Duration::from_micros(late));
        }
        let mut report = Report {
            counts: Counts {
                ticks: 200,
                most_remote: 2,
                least_depth: Some(3),
                ..Counts::default()
            },
            jitter: Some(jitter),
            ..Report::default()
        };
        report.visited(3, Duration::from_millis(60_040), None);
        let line = report.to_string();
        assert!(
            line.starts_with(
                "session=3 duration_s=60.0 ticks=200 jitter_p50_us=100 jitter_p99_us=198 \
                 jitter_max_us=200 frame_max_us=0 datagrams_in=0 "
            ),
            "{line}"
        );
        assert!(
            line.ends_with(" depth_min=3 corrections=0 rides=0 seat_denials=0"),
            "{line}"
        );

        report.jitter = Some(Jitter::default());
        report.counts.log = Some(PositionLogStats {
            written: 5,
            dropped: 1,
            waiting: 0,
            write_errors: 1,
            bytes: 288,
        });
        report.link = Some(SimConfig::exit_run(73));
        let line = report.to_string();
        assert!(line.contains(" jitter_max_us=0 "), "{line}");
        assert!(
            line.ends_with(" rtt_ms=100 loss=0.01 seed=73 log_records=5 log_lost=2"),
            "{line}"
        );
    }

    #[test]
    fn a_visit_is_resumed_when_it_starts_where_the_last_one_ended() {
        let mut report = Report::default();
        let trail = |start, end| {
            let at = |x| [x, 0.0, 0.0];
            Some(Trail {
                start: at(start),
                end: at(end),
            })
        };
        let second = Duration::from_secs(1);
        for (session, trail) in [
            (1, trail(0.0, 1.4)),
            (2, trail(1.3, 2.8)),
            (4, trail(0.0, 1.4)),
            (5, None),
            (6, trail(1.4, 2.8)),
        ] {
            report.visited(session, second, trail);
        }
        let line = report.to_string();
        // Nothing says where the one without a ped left.
        assert!(
            line.ends_with(" visits=1:new,2:resumed,4:new,5:new,6:new"),
            "{line}"
        );
        assert!(line.starts_with("session=6 duration_s=5.0 "), "{line}");

        report.visits[1].join_ms = Some(40);
        let json = Value::from(report.json());
        assert_eq!(json["duration_s"], 5.0);
        let second = json!({"session": 2, "resumed": true, "join_ms": 40, "leave_ms": null});
        assert_eq!(json["visits"][1], second);
        assert_eq!(json.get("inexact"), None, "nothing was recorded");
    }
}
