//! The settings of CEF that are not `UiConfig`.

use tracing::level_filters::LevelFilter;

/// CEF's `cef_log_severity_t` that goes with the log level of the client.
pub fn log_severity(level: LevelFilter) -> u8 {
    match level.into_level() {
        // `LOGSEVERITY_DISABLE`.
        None => 99,
        Some(tracing::Level::ERROR) => 4,
        Some(tracing::Level::WARN) => 3,
        Some(tracing::Level::INFO) => 2,
        // `LOGSEVERITY_VERBOSE`, also what Chromium calls debug.
        Some(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use tracing::level_filters::LevelFilter;

    use super::log_severity;

    #[test]
    fn each_log_level_has_its_cef_value() {
        assert_eq!(log_severity(LevelFilter::TRACE), 1);
        assert_eq!(log_severity(LevelFilter::DEBUG), 1);
        assert_eq!(log_severity(LevelFilter::INFO), 2);
        assert_eq!(log_severity(LevelFilter::WARN), 3);
        assert_eq!(log_severity(LevelFilter::ERROR), 4);
        assert_eq!(log_severity(LevelFilter::OFF), 99);
    }
}
