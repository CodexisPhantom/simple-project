//! Diagnostic paths for every SixM binary (observability.md §2.3).
//!
//! Re-export of the [`sixm_telemetry`](sixm_telemetry) path tree so binaries
//! depend on `sixm-common` only (ADR-0025).

pub use sixm_telemetry::paths::{Role, data_dir, dump_dir, log_dir, session_dir, status_dir};
