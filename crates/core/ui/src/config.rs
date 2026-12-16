//! UI configuration and its documented defaults (ui.md §8).
//!
//! The `[ui]` table is read through the shared `sixm-common` config loader;
//! absent fields and an absent table keep the documented defaults.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Compile-time cap on [`UiConfig::max_pages`].
///
/// [`crate::frame::MAX_QUADS`] is `2 * MAX_PAGES`, so a config above this cap
/// is rejected by [`UiConfig::validate`] instead of overflowing the
/// [`crate::frame::CompositeFrame`] quad array.
pub const MAX_PAGES: u32 = 4;

/// How the UI cursor is rendered (`ui.cursor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorMode {
    /// SixM draws its own cursor as the last composite quad.
    #[default]
    Drawn,
    /// The game window's OS cursor is used.
    Os,
}

impl CursorMode {
    /// Returns the canonical string form written in config.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Drawn => "drawn",
            Self::Os => "os",
        }
    }
}

/// UI configuration (`[ui]` in the shared `config.toml`, ui.md §8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Whether the UI subsystem is enabled.
    pub enabled: bool,
    /// Maximum UI paint frames per second (`SetWindowlessFrameRate`).
    pub max_fps: u32,
    /// Maximum number of pages that may be loaded at once, at most [`MAX_PAGES`].
    pub max_pages: u32,
    /// Cursor rendering mode.
    pub cursor: CursorMode,
    /// Seconds a hidden page stays loaded before it is destroyed.
    pub idle_page_secs: u64,
    /// Seconds after the last page is gone before the UI drains.
    pub idle_shutdown_secs: u64,
    /// Maximum message payload in bytes.
    pub max_message_bytes: usize,
    /// Maximum script-to-page messages per second.
    pub max_send_per_sec: u32,
    /// Maximum page-to-script callbacks per second.
    pub max_callback_per_sec: u32,
    /// Window in seconds for counting page crashes.
    pub page_crash_window_secs: u64,
    /// Whether developer tools (egui overlay) are enabled.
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
    /// Validates the values that bound fixed-size structures.
    ///
    /// `max_pages` must be between `1` and [`MAX_PAGES`] inclusive because a
    /// [`crate::frame::CompositeFrame`] holds a fixed `MAX_QUADS` array.
    pub fn validate(&self) -> Result<()> {
        if self.max_pages == 0 || self.max_pages > MAX_PAGES {
            return Err(Error::InvalidConfig(format!(
                "max_pages {} out of range 1..={MAX_PAGES} (MAX_QUADS = {} frame capacity)",
                self.max_pages,
                crate::frame::MAX_QUADS
            )));
        }
        Ok(())
    }

    /// Loads the `[ui]` table of the shared config file at `path` through the
    /// `sixm-common` config loader and validates it.
    ///
    /// A missing `[ui]` table yields [`UiConfig::default`]; a missing file is
    /// an error from the shared loader.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let config: Self = sixm_common::config::load_section(path, "ui")?;
        config.validate()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::{CursorMode, MAX_PAGES, UiConfig};
    use crate::error::{Error, Result};
    use std::path::PathBuf;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "sixm-ui-config-test-{}-{name}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_match_documented_values_field_by_field() {
        let cfg = UiConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.max_fps, 60);
        assert_eq!(cfg.max_pages, 4);
        assert_eq!(cfg.cursor, CursorMode::Drawn);
        assert_eq!(cfg.cursor.as_str(), "drawn");
        assert_eq!(cfg.idle_page_secs, 30);
        assert_eq!(cfg.idle_shutdown_secs, 30);
        assert_eq!(cfg.max_message_bytes, 65536);
        assert_eq!(cfg.max_send_per_sec, 60);
        assert_eq!(cfg.max_callback_per_sec, 30);
        assert_eq!(cfg.page_crash_window_secs, 60);
        assert!(!cfg.dev_tools);
        assert_eq!(MAX_PAGES, 4);
    }

    #[test]
    fn serde_defaults_fill_absent_fields_and_parse_cursor() {
        let cfg: UiConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg, UiConfig::default());

        let cfg: UiConfig =
            serde_json::from_str(r#"{"max_fps":30,"cursor":"os","max_pages":2}"#).unwrap();
        assert_eq!(cfg.max_fps, 30);
        assert_eq!(cfg.cursor, CursorMode::Os);
        assert_eq!(cfg.cursor.as_str(), "os");
        assert_eq!(cfg.max_pages, 2);
        assert_eq!(cfg.max_message_bytes, 65536);
    }

    #[test]
    fn validate_rejects_zero_and_above_cap_pages() {
        let zero = UiConfig {
            max_pages: 0,
            ..UiConfig::default()
        };
        assert!(matches!(zero.validate(), Err(Error::InvalidConfig(_))));

        let above = UiConfig {
            max_pages: MAX_PAGES + 1,
            ..UiConfig::default()
        };
        assert!(matches!(above.validate(), Err(Error::InvalidConfig(_))));

        let at_cap = UiConfig {
            max_pages: MAX_PAGES,
            ..UiConfig::default()
        };
        assert!(at_cap.validate().is_ok());
    }

    #[test]
    fn load_reads_ui_section_through_common_loader_and_keeps_defaults() {
        let file = temp_path("section");
        std::fs::write(
            &file,
            "schema = 1\n[log]\nconsole = false\n[ui]\nmax_fps = 30\ncursor = \"os\"\n",
        )
        .unwrap();
        let cfg = UiConfig::load(&file).unwrap();
        std::fs::remove_file(&file).ok();
        assert_eq!(cfg.max_fps, 30);
        assert_eq!(cfg.cursor, CursorMode::Os);
        assert_eq!(cfg.max_pages, 4);
        assert_eq!(cfg.idle_page_secs, 30);
        assert!(!cfg.dev_tools);
    }

    #[test]
    fn load_without_ui_section_returns_defaults() {
        let file = temp_path("missing-section");
        std::fs::write(&file, "schema = 1\n[log]\nconsole = false\n").unwrap();
        let cfg = UiConfig::load(&file).unwrap();
        std::fs::remove_file(&file).ok();
        assert_eq!(cfg, UiConfig::default());
    }

    #[test]
    fn load_rejects_max_pages_above_the_frame_cap() {
        let file = temp_path("above-cap");
        std::fs::write(&file, "[ui]\nmax_pages = 5\n").unwrap();
        let result: Result<UiConfig> = UiConfig::load(&file);
        std::fs::remove_file(&file).ok();
        assert!(matches!(result, Err(Error::InvalidConfig(_))));
    }

    #[test]
    fn load_reports_a_missing_file_from_the_common_loader() {
        let file = temp_path("missing-file");
        let _ = std::fs::remove_file(&file);
        assert!(matches!(
            UiConfig::load(&file),
            Err(Error::Config(sixm_common::Error::ConfigNotFound { .. }))
        ));
    }
}
