//! Turns `--record` into a running recording, and reports it at the end.

use std::path::Path;
use std::sync::Arc;

use sixm_net::handshake::ServerSettings;
use sixm_net::record::{CaptureRole, RecordConfig, RecordError, RecordHeader, Recording};
use sixm_telemetry::{Clock, SystemClock};

/// Starts recording into `path`.
pub fn start(
    path: &Path,
    max_mb: u64,
    settings: &ServerSettings,
) -> Result<Recording, RecordError> {
    let clock = SystemClock;
    let part = |text: &str| text.parse().unwrap_or(0);
    let mut header = RecordHeader {
        created_unix_ms: u64::try_from(clock.unix_ms()).unwrap_or(0),
        tick_rate_hz: u32::from(settings.tick_hz),
        sixm_version: [
            part(env!("CARGO_PKG_VERSION_MAJOR")),
            part(env!("CARGO_PKG_VERSION_MINOR")),
            part(env!("CARGO_PKG_VERSION_PATCH")),
        ],
        ..RecordHeader::new(CaptureRole::Server, "sixm-server")
    };
    if let Some(build) = settings.build {
        header.game_build_timestamp = build.timestamp;
        // The setting names 8 bytes of the hash; the rest stays zero.
        header.image_hash[..8].copy_from_slice(&build.hash.to_be_bytes());
    }
    // The metrics registry reaches the server with M3-006; the summary covers the counters.
    let config = RecordConfig { max_mb };
    let recording = Recording::create(path, &config, &header, Arc::new(clock), None)?;
    tracing::warn!(
        path = %path.display(),
        max_mb,
        "recording this session: the file holds the players' data, tell them"
    );
    Ok(recording)
}

/// Closes the file and logs what it contains.
pub fn finish(recording: Recording) {
    let summary = recording.finish();
    tracing::info!(
        records = summary.written,
        dropped = summary.dropped,
        bytes = summary.bytes,
        complete = summary.flags.is_empty(),
        error = summary.error.as_deref().unwrap_or("none"),
        "recording finished"
    );
}
