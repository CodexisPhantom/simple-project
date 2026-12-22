//! What a script may use (scripting.md §4.3 and §4.4).

use std::time::Duration;

use sixm_security::capability::Side;

/// The limits of the scripting host. The defaults are the initial values of scripting.md.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes the state of one resource may hold on a server.
    pub max_memory_server: u64,
    /// The same on a client.
    pub max_memory_client: u64,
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
    /// Coroutines one resource may have alive.
    pub max_threads_per_resource: u32,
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
            cpu_deadline_server: Duration::from_micros(500),
            cpu_deadline_client: Duration::from_micros(50),
            slice_server: Duration::from_millis(4),
            slice_client: Duration::from_micros(400),
            check_stride: 8,
            max_threads_per_resource: 64,
            max_export_depth: 8,
            dev_mode: false,
        }
    }
}

impl Config {
    /// Bytes a state on `side` may hold.
    pub fn max_memory(&self, side: Side) -> u64 {
        match side {
            Side::Server => self.max_memory_server,
            Side::Client => self.max_memory_client,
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
