//! The memory of this process. Load tests run on Linux, which tells it in a file; elsewhere nothing
//! is reported.

/// In MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ram {
    /// What it shares with nobody.
    pub private_mb: i64,
    /// The most it ever had, with what it shares.
    pub peak_mb: i64,
}

/// Reads it, if this system tells.
pub fn read() -> Option<Ram> {
    parse(&std::fs::read_to_string("/proc/self/status").ok()?)
}

/// Reads the lines of proc_pid_status(5), such as `VmHWM:     2316 kB`.
fn parse(status: &str) -> Option<Ram> {
    let in_mb = |name: &str| {
        let mut lines = status.lines();
        let value = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
        let kb: i64 = value.trim().strip_suffix(" kB")?.parse().ok()?;
        Some(kb / 1_024)
    };
    Some(Ram {
        private_mb: in_mb("RssAnon")?,
        peak_mb: in_mb("VmHWM")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_of_a_process_is_read() {
        let status = "Name:\tsixm-bot\nVmHWM:\t   20480 kB\nVmRSS:\t   18000 kB\n\
                      RssAnon:\t    5200 kB\nThreads:\t4\n";
        let ram = Ram {
            private_mb: 5,
            peak_mb: 20,
        };
        assert_eq!(parse(status), Some(ram));
        assert_eq!(parse("Name:\tsixm-bot\n"), None);
        assert_eq!(read().is_some(), cfg!(target_os = "linux"));
    }
}
