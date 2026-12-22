//! What a run leaves behind: a summary line, and the position log (observability.md §6).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sixm_common::{EntityId, Tick};
use sixm_net::record::ReplayOutcome;
use sixm_net::sim::SimConfig;
use sixm_proto::version::encode_version;
use sixm_proto::{PROTOCOL, PedState};
use sixm_telemetry::position_log::{
    EventKind, EventSample, PeerId, PositionLogHeader, PositionLogStats, PositionLogWriter, Sample,
    SampleFlags, SampleRole, SessionId,
};

use crate::bot::Trail;

/// Seat of a sample that is not in a vehicle.
const NO_SEAT: u8 = 255;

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
    pub time_syncs: u64,
    pub players_joined: u64,
    pub players_left: u64,
    /// Times the server took the ped back.
    pub take_backs: u64,
    /// Entities others simulate: now, and at most.
    pub remote: usize,
    pub most_remote: usize,
    /// Entities without news in time, added up over the ticks.
    pub stalled: u64,
    /// The fewest states an entity had to be shown between (networking.md §9).
    pub least_depth: Option<usize>,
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
}

/// What `--replay` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Replayed {
    pub outcome: ReplayOutcome,
    pub digest: PathBuf,
    /// How the digest differs from the one that was there.
    pub changed: Option<String>,
}

/// One session of a run.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Visited {
    session: u32,
    /// Whether the ped appeared where it was left, and not where every player starts.
    is_resumed: bool,
    trail: Option<Trail>,
}

/// The result of a run that lasted as long as it should.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    visits: Vec<Visited>,
    /// Without the time in between.
    lasted: Duration,
    pub counts: Counts,
    /// Of a run in real time.
    pub jitter: Option<Jitter>,
    /// The simulated link, if there was one. Without it the numbers cannot be compared.
    pub link: Option<SimConfig>,
    pub recorded: Option<Recorded>,
    pub replay: Option<Replayed>,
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
        });
        self.lasted += lasted;
    }
}

fn squared_distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

impl fmt::Display for Report {
    /// One line of `name=value`, for people and for scripts.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = &self.counts;
        let session = self.visits.last().map_or(0, |visited| visited.session);
        let lasted = self.lasted.as_secs_f64();
        write!(
            f,
            "session={session} duration_s={lasted:.1} ticks={}",
            counts.ticks
        )?;
        if let Some(jitter) = &self.jitter {
            let [p50, p99, max] = jitter.figures();
            write!(
                f,
                " jitter_p50_us={p50} jitter_p99_us={p99} jitter_max_us={max}"
            )?;
        }
        write!(
            f,
            " datagrams_in={} bytes_in={} datagrams_out={} bytes_out={} unreadable={} \
             time_syncs={} players_joined={} players_left={} take_backs={} remote_max={} \
             stalled={} depth_min={}",
            counts.datagrams_in,
            counts.bytes_in,
            counts.datagrams_out,
            counts.bytes_out,
            counts.unreadable,
            counts.time_syncs,
            counts.players_joined,
            counts.players_left,
            counts.take_backs,
            counts.most_remote,
            counts.stalled,
            counts.least_depth.unwrap_or(0),
        )?;
        if let Some(SimConfig { up, down, seed }) = &self.link {
            let rtt = up.delay + down.delay;
            write!(
                f,
                " rtt_ms={} loss={} seed={seed}",
                rtt.as_millis(),
                up.loss
            )?;
        }
        if self.visits.len() > 1 {
            f.write_str(" visits=")?;
            for (index, visited) in self.visits.iter().enumerate() {
                let comma = if index > 0 { "," } else { "" };
                let how = if visited.is_resumed { "resumed" } else { "new" };
                write!(f, "{comma}{}:{how}", visited.session)?;
            }
        }
        if let Some(log) = &counts.log {
            let lost = log.dropped + log.write_errors;
            write!(f, " log_records={} log_lost={lost}", log.written)?;
        }
        if let Some(recorded) = &self.recorded {
            write!(
                f,
                " records_written={} records_dropped={} record_bytes={}",
                recorded.written, recorded.dropped, recorded.bytes
            )?;
        }
        if let Some(replay) = &self.replay {
            let outcome = &replay.outcome;
            write!(
                f,
                " records_in={} records_out={} divergences={} digest={}",
                outcome.delivered,
                outcome.produced,
                outcome.divergences,
                replay.digest.display()
            )?;
        }
        Ok(())
    }
}

/// Where the ped of the bot was. Bots write the role of the owner only.
pub struct PositionLog(PositionLogWriter);

impl PositionLog {
    /// Creates the file.
    pub fn create(
        path: &Path,
        name: &str,
        welcome: &sixm_proto::Welcome,
        start_unix_ms: i64,
    ) -> sixm_telemetry::Result<Self> {
        let header = PositionLogHeader {
            role: SampleRole::Owner,
            protocol_version: u32::from(encode_version(PROTOCOL)),
            tick_rate_hz: u32::from(welcome.tick_hz),
            game_build: None,
            first_tick: welcome.server_tick,
            // The server names no run yet that the logs of its players could share (M4-009).
            session: SessionId(0),
            peer: PeerId(welcome.session as u16),
            start_unix_ms,
            label: name.to_owned(),
        };
        PositionLogWriter::create(path, header).map(Self)
    }

    /// Writes where the ped is in `tick`.
    pub fn sample(&self, tick: Tick, entity: EntityId, ped: &PedState) {
        self.0.sample(&Sample {
            tick: tick.0,
            entity_index: entity.index(),
            entity_generation: u32::from(entity.generation()),
            flags: SampleFlags::OWNER_IS_SELF,
            seat: NO_SEAT,
            position: ped.position,
            heading_rad: ped.yaw,
            speed_mps: ped.speed,
        });
    }

    /// Writes what happened to the ped.
    pub fn event(&self, tick: Tick, entity: EntityId, event: EventKind) {
        self.0.event(&EventSample {
            event,
            tick: tick.0,
            entity_index: entity.index(),
            entity_generation: u32::from(entity.generation()),
            other_peer: 0,
        });
    }

    #[cfg(test)]
    pub fn writer(&self) -> &PositionLogWriter {
        &self.0
    }

    /// Writes what is left and closes the file.
    pub fn finish(self) -> sixm_telemetry::Result<PositionLogStats> {
        self.0.finish()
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
                 jitter_max_us=200 datagrams_in=0 "
            ),
            "{line}"
        );
        assert!(
            line.ends_with(" take_backs=0 remote_max=2 stalled=0 depth_min=3"),
            "{line}"
        );

        report.jitter = Some(Jitter::default());
        report.counts.log = Some(PositionLogStats {
            written: 5,
            dropped: 1,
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
    }
}
