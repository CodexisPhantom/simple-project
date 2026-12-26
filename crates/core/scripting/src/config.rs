//! What a script may use (scripting.md §4.3 and §4.4).

use std::time::Duration;

use sixm_resources::{DEFAULT_THREADS, Limits};
use sixm_security::capability::Side;

/// The limits of the scripting host. The defaults are the initial values of scripting.md.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes the state of one resource may hold on a server.
    pub max_memory_server: u64,
    /// The same on a client.
    pub max_memory_client: u64,
    /// Bytes the states of all resources of a server may hold together before its operator is
    /// warned. No limit.
    pub planned_memory_server: u64,
    /// The same on a client.
    pub planned_memory_client: u64,
    /// CPU time one resource may use in a tick of a server.
    pub cpu_deadline_server: Duration,
    /// The same in a frame of a client.
    pub cpu_deadline_client: Duration,
    /// CPU time all resources together may use in a tick of a server.
    pub slice_server: Duration,
    /// The same in a frame of a client.
    pub slice_client: Duration,
    /// Loops, calls and steps of a pattern between two looks at the clock. A single one may take
    /// milliseconds, so this is also how many of those a script can get away with.
    pub check_stride: u32,
    /// Coroutines one resource may have alive on a server: `[resources] max_threads` of its operator.
    pub max_threads_server: u32,
    /// The same on a client. A server cannot raise it.
    pub max_threads_client: u32,
    /// How deep exports may call each other.
    pub max_export_depth: u8,
    /// Whether the conveniences for developers are on.
    pub dev_mode: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_memory_server: 16 << 20,
            max_memory_client: 4 << 20,
            planned_memory_server: 256 << 20,
            planned_memory_client: 32 << 20,
            cpu_deadline_server: Duration::from_micros(500),
            cpu_deadline_client: Duration::from_micros(50),
            slice_server: Duration::from_millis(4),
            slice_client: Duration::from_micros(400),
            check_stride: 8,
            max_threads_server: DEFAULT_THREADS,
            max_threads_client: 64,
            max_export_depth: 8,
            dev_mode: false,
        }
    }
}

impl Config {
    /// What one resource may use. Whether it may ask for that much is for the lifecycle to say. The
    /// `[limits]` of a manifest are those of a server: on a client they only lower.
    pub(crate) fn with(&self, limits: &Limits, side: Side) -> Self {
        let mut config = self.clone();
        let usual = Limits::default();
        if limits.memory_mb != usual.memory_mb {
            let memory = u64::from(limits.memory_mb) << 20;
            config.max_memory_server = memory;
            config.max_memory_client = memory.min(self.max_memory_client);
        }
        if limits.cpu_ms_per_tick != usual.cpu_ms_per_tick {
            let deadline = Duration::try_from_secs_f64(limits.cpu_ms_per_tick / 1000.0);
            // Too large for a duration. The operator's `[resources] max_cpu_ms_per_tick` is the bound.
            let deadline = deadline.unwrap_or(Duration::MAX);
            config.cpu_deadline_server = deadline;
            config.cpu_deadline_client = deadline.min(self.cpu_deadline_client);
        }
        if let Some(threads) = limits.threads {
            match side {
                Side::Server => config.max_threads_server = threads,
                Side::Client => {
                    config.max_threads_client = threads.min(self.max_threads_client);
                }
            }
        }
        config
    }

    /// Bytes a state on `side` may hold.
    pub fn max_memory(&self, side: Side) -> u64 {
        match side {
            Side::Server => self.max_memory_server,
            Side::Client => self.max_memory_client,
        }
    }

    /// Bytes all states of `side` are planned to hold together.
    pub fn planned_memory(&self, side: Side) -> u64 {
        match side {
            Side::Server => self.planned_memory_server,
            Side::Client => self.planned_memory_client,
        }
    }

    /// Coroutines a resource may have alive on `side`.
    pub fn max_threads(&self, side: Side) -> u32 {
        match side {
            Side::Server => self.max_threads_server,
            Side::Client => self.max_threads_client,
        }
    }

    /// CPU time of one resource per tick of `side`.
    pub fn cpu_deadline(&self, side: Side) -> Duration {
        match side {
            Side::Server => self.cpu_deadline_server,
            Side::Client => self.cpu_deadline_client,
        }
    }

    /// CPU time of all resources per tick of `side`.
    pub fn slice(&self, side: Side) -> Duration {
        match side {
            Side::Server => self.slice_server,
            Side::Client => self.slice_client,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_above_the_slice_counts_on_a_server_only() {
        let limits = Limits {
            cpu_ms_per_tick: 200.0,
            ..Limits::default()
        };
        let usual = Config::default();
        let server = usual.with(&limits, Side::Server);
        assert_eq!(
            server.cpu_deadline(Side::Server),
            Duration::from_millis(200)
        );
        assert_eq!(server.slice(Side::Server), usual.slice(Side::Server));
        let client = usual.with(&limits, Side::Client);
        assert_eq!(
            client.cpu_deadline(Side::Client),
            usual.cpu_deadline(Side::Client)
        );
    }
}
