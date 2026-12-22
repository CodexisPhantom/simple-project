//! What a run leaves behind: a summary line, and the position log (observability.md §6).

use std::fmt;
use std::path::Path;
use std::time::Duration;

use sixm_common::{EntityId, Tick};
use sixm_proto::version::encode_version;
use sixm_proto::{PROTOCOL, PedState};
use sixm_telemetry::position_log::{
    EventKind, EventSample, PeerId, PositionLogHeader, PositionLogStats, PositionLogWriter, Sample,
    SampleFlags, SampleRole, SessionId,
};

/// Seat of a sample that is not in a vehicle.
const NO_SEAT: u8 = 255;

/// What was counted during a run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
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

/// The result of a run that lasted as long as it should.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub session: u32,
    pub lasted: Duration,
    pub counts: Counts,
    pub jitter: Jitter,
}

impl fmt::Display for Report {
    /// One line of `name=value`, for people and for scripts.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = &self.counts;
        let [p50, p99, max] = self.jitter.figures();
        write!(
            f,
            "session={} duration_s={:.1} ticks={} jitter_p50_us={p50} jitter_p99_us={p99} \
             jitter_max_us={max} datagrams_in={} bytes_in={} datagrams_out={} bytes_out={} \
             unreadable={} time_syncs={} players_joined={} players_left={} take_backs={} \
             remote_max={}",
            self.session,
            self.lasted.as_secs_f64(),
            self.jitter.0.len(),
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
        )?;
        if let Some(log) = &counts.log {
            let lost = log.dropped + log.write_errors;
            write!(f, " log_records={} log_lost={lost}", log.written)?;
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
            session: 3,
            lasted: Duration::from_millis(60_040),
            counts: Counts {
                most_remote: 2,
                ..Counts::default()
            },
            jitter,
        };
        let line = report.to_string();
        assert!(
            line.starts_with(
                "session=3 duration_s=60.0 ticks=200 jitter_p50_us=100 jitter_p99_us=198 \
                 jitter_max_us=200 datagrams_in=0 "
            ),
            "{line}"
        );
        assert!(line.ends_with(" take_backs=0 remote_max=2"), "{line}");

        report.jitter = Jitter::default();
        report.counts.log = Some(PositionLogStats {
            written: 5,
            dropped: 1,
            write_errors: 1,
            bytes: 288,
        });
        let line = report.to_string();
        assert!(line.contains(" jitter_max_us=0 "), "{line}");
        assert!(line.ends_with(" log_records=5 log_lost=2"), "{line}");
    }
}
