//! Diagnostic paths for every SixM binary (observability.md §2.3).
//!
//! Re-export of [`sixm_telemetry::paths`] so binary authors depend on `sixm-common` only
//! (ADR-0025).

pub use sixm_telemetry::paths::*;
