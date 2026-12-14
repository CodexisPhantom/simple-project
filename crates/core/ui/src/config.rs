//! UI configuration with serde defaults.
//!
//! The serde defaults on `UiConfig` are the contract until the M0-002
//! config loader (`sixm-common`) gains a loader API; loader wiring follows
//! M0-002. `max_pages` is capped at the compile-time `MAX_PAGES` so the
//! frame capacity (`MAX_QUADS`) stays a fixed array and `CompositeFrame`
//! stays `Copy` plain data for the lock-free single slot.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Compile-time cap on the number of UI pages.
///
/// `UiConfig::validate` rejects any `max_pages` above this value so the
/// frame capacity (`MAX_QUADS`) never needs a boxed slice.
pub const MAX_PAGES: u32 = 4;

/// How the UI cursor is rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorMode {
    /// The UI draws its own cursor.
    #[default]
    Drawn,
    /// The operating system draws the cursor.
    Os,
}

impl CursorMode {
    /// Returns the canonical string form of this cursor mode.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Drawn => "drawn",
            Self::Os => "os",
        }
    }
}

/// UI configuration (ui.md §8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Whether the UI subsystem is enabled.
    pub enabled: bool,
    /// Maximum frames per second.
    pub max_fps: u32,
    /// Maximum number of pages (capped at `MAX_PAGES`).
    pub max_pages: u32,
    /// Cursor rendering mode.
    pub cursor: CursorMode,
    /// Seconds before an idle page is unloaded.
    pub idle_page_secs: u64,
    /// Seconds before the UI shuts down when fully idle.
    pub idle_shutdown_secs: u64,
    /// Maximum message payload in bytes.
    pub max_message_bytes: usize,
    /// Maximum outbound messages per second.
    pub max_send_per_sec: u32,
    /// Maximum inbound callbacks per second.
    pub max_callback_per_sec: u32,
    /// Window in seconds for page crash counting.
    pub page_crash_window_secs: u64,
    /// Whether developer tools are enabled.
    pub dev_tools: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_fps: 60,
            max_pages: 4,
            cursor: CursorMode::Drawn,
            idle_page_secs: 30,
            idle_shutdown_secs: 30,
            max_message_bytes: 65536,
            max_send_per_sec: 60,
            max_callback_per_sec: 30,
            page_crash_window_secs: 60,
            dev_tools: false,
        }
    }
}

impl UiConfig {
    /// Validates this configuration.
    ///
    /// Returns [`Error::InvalidConfig`] when `max_pages` is zero or above
    /// `MAX_PAGES`, because the fixed `MAX_QUADS` frame capacity cannot
    /// hold more pages.
    pub fn validate(&self) -> Result<()> {
        if self.max_pages == 0 || self.max_pages > MAX_PAGES {
            return Err(Error::InvalidConfig(format!(
                "max_pages {} out of range 1..={MAX_PAGES} (MAX_QUADS frame capacity)",
                self.max_pages
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_documented_values_field_by_field() {
        let cfg = UiConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.max_fps, 60);
        assert_eq!(cfg.max_pages, 4);
        assert_eq!(cfg.cursor, CursorMode::Drawn);
        assert_eq!(cfg.idle_page_secs, 30);
        assert_eq!(cfg.idle_shutdown_secs, 30);
        assert_eq!(cfg.max_message_bytes, 65536);
        assert_eq!(cfg.max_send_per_sec, 60);
        assert_eq!(cfg.max_callback_per_sec, 30);
        assert_eq!(cfg.page_crash_window_secs, 60);
        assert!(!cfg.dev_tools);
    }

    #[test]
    fn empty_object_deserializes_to_defaults() {
        let cfg: UiConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, UiConfig::default());
    }

    #[test]
    fn partial_object_keeps_other_defaults_and_parses_cursor_os() {
        let cfg: UiConfig = serde_json::from_str(r#"{"max_fps":30,"cursor":"os"}"#).unwrap();
        assert_eq!(cfg.max_fps, 30);
        assert_eq!(cfg.cursor, CursorMode::Os);
        assert_eq!(cfg.cursor.as_str(), "os");
        assert_eq!(CursorMode::Drawn.as_str(), "drawn");
        let rest = UiConfig::default();
        assert_eq!(cfg.max_pages, rest.max_pages);
        assert_eq!(cfg.max_message_bytes, rest.max_message_bytes);
    }

    #[test]
    fn validate_rejects_zero_and_above_cap_pages() {
        let cfg = UiConfig {
            max_pages: 0,
            ..UiConfig::default()
        };
        assert!(cfg.validate().is_err());
        let cfg = UiConfig {
            max_pages: 5,
            ..UiConfig::default()
        };
        assert!(cfg.validate().is_err());
        let cfg = UiConfig {
            max_pages: 4,
            ..UiConfig::default()
        };
        assert!(cfg.validate().is_ok());
    }
}
