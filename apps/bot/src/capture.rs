//! `--record`: a recording that a replay can be made from.

use std::path::Path;
use std::sync::Arc;

use sixm_net::record::{CaptureRole, RecordConfig, RecordError, RecordHeader, Recording};
use sixm_telemetry::{Clock, SystemClock};

use crate::args::Options;
use crate::report::Recorded;
use crate::scenario::Scenario;

/// Longest name that fits into the label of a recording next to any scenario.
pub const MAX_NAME: usize = 39;

/// What a replay has to know about the bot: its inputs come from the scenario, and its name is in
/// what it sends.
fn label(scenario: Scenario, name: &str) -> String {
    format!("scenario={scenario} name={name}")
}

/// Reads a [`label`].
pub fn read_label(label: &str) -> Option<(Scenario, &str)> {
    let (scenario, name) = label.strip_prefix("scenario=")?.split_once(" name=")?;
    Some((scenario.parse().ok()?, name))
}

/// Starts recording into `path`.
pub fn start(path: &Path, options: &Options) -> Result<Recording, RecordError> {
    let part = |text: &str| text.parse().unwrap_or(0);
    let header = RecordHeader {
        created_unix_ms: u64::try_from(SystemClock.unix_ms()).unwrap_or(0),
        sixm_version: [
            part(env!("CARGO_PKG_VERSION_MAJOR")),
            part(env!("CARGO_PKG_VERSION_MINOR")),
            part(env!("CARGO_PKG_VERSION_PATCH")),
        ],
        ..RecordHeader::new(CaptureRole::Client, label(options.scenario, &options.name))
    };
    let config = RecordConfig {
        max_mb: options.record_max_mb,
    };
    Recording::create(path, &config, &header, Arc::new(SystemClock), None)
}

/// Closes the file and says what it holds.
pub fn finish(recording: Recording) -> Recorded {
    let summary = recording.finish();
    if !summary.flags.is_empty() {
        let error = summary.error.as_deref().unwrap_or("none");
        tracing::warn!(flags = ?summary.flags, error, "the recording is incomplete: it cannot be replayed");
    }
    Recorded {
        written: summary.written,
        dropped: summary.dropped,
        bytes: summary.bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_read_back_and_fits() {
        for scenario in [Scenario::Idle, Scenario::Walk, Scenario::JoinLeave] {
            let name = "a name=".repeat(6)[..MAX_NAME].to_owned();
            let label = label(scenario, &name);
            assert!(label.len() <= 64, "{label}");
            assert_eq!(read_label(&label), Some((scenario, name.as_str())));
        }
        assert_eq!(read_label("sixm-server"), None);
        assert_eq!(read_label("scenario=fly name=ann"), None);
    }
}
