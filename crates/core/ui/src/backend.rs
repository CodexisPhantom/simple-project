//! The `UiBackend` trait, its event and parameter types, and the mock backend.
//!
//! The mock backend (`backend::mock`) is always public — not `cfg(test)` —
//! because later issues' integration tests in other crates need it.

pub mod mock;

use std::ops::Deref;
use std::path::PathBuf;

use crate::config::UiConfig;
use crate::error::Result;
use crate::page::{CallbackName, PageDescriptor, PageId};

/// Where the CEF install lives on disk (ui.md §8 layout).
///
/// All paths are absolute; the adapter fills them in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CefInstallInfo {
    /// Root directory of the CEF install.
    pub install_root: PathBuf,
    /// CEF version string.
    pub version: String,
    /// Absolute path to the CEF library.
    pub library_path: PathBuf,
    /// Absolute path to the helper process.
    pub helper_path: PathBuf,
}

/// A size in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CssSize {
    /// Width in CSS pixels.
    pub width: f32,
    /// Height in CSS pixels.
    pub height: f32,
}

impl CssSize {
    /// Creates a CSS size.
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// A rectangle in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CssRect {
    /// Left edge in CSS pixels.
    pub x: f32,
    /// Top edge in CSS pixels.
    pub y: f32,
    /// Width in CSS pixels.
    pub width: f32,
    /// Height in CSS pixels.
    pub height: f32,
}

impl CssRect {
    /// Creates a CSS rectangle.
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// Why a page failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageFailure {
    /// The page was not found.
    NotFound,
    /// A capability check denied the page.
    CapabilityDenied,
    /// The page is unavailable.
    Unavailable,
    /// The page failed to load with a message.
    LoadError(String),
}

impl PageFailure {
    /// Returns the machine-readable failure code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::CapabilityDenied => "capability_denied",
            Self::Unavailable => "unavailable",
            Self::LoadError(_) => "load_error",
        }
    }
}

impl std::fmt::Display for PageFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("not_found"),
            Self::CapabilityDenied => f.write_str("capability_denied"),
            Self::Unavailable => f.write_str("unavailable"),
            Self::LoadError(msg) => write!(f, "load_error: {msg}"),
        }
    }
}

/// Raw message payload bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Payload(pub Vec<u8>);

impl Payload {
    /// Creates a payload from owned bytes.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// Copies a payload from a byte slice.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }

    /// Returns the payload bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Returns the payload length in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` when the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Consumes the payload into its byte vector.
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

impl From<Vec<u8>> for Payload {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

impl From<&[u8]> for Payload {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }
}

impl From<&str> for Payload {
    fn from(s: &str) -> Self {
        Self(s.as_bytes().to_vec())
    }
}

impl From<String> for Payload {
    fn from(s: String) -> Self {
        Self(s.into_bytes())
    }
}

impl Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Events produced by the UI backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiEvent {
    /// A page finished loading.
    PageLoaded {
        /// The loaded page.
        page: PageId,
    },
    /// A page failed to load.
    PageFailed {
        /// The failed page.
        page: PageId,
        /// Why it failed.
        reason: PageFailure,
    },
    /// A page invoked a host callback.
    Callback {
        /// The calling page.
        page: PageId,
        /// Callback sequence number.
        seq: u32,
        /// Callback name.
        name: CallbackName,
        /// Callback payload.
        payload: Payload,
    },
    /// A page crashed.
    Crashed {
        /// The crashed page.
        page: PageId,
    },
    /// A CPU paint was dropped for a page.
    CpuPaintDropped {
        /// The affected page.
        page: PageId,
    },
}

/// The UI backend contract (ui.md §2).
pub trait UiBackend: Send {
    /// Starts the backend with `cfg` and optional CEF install info.
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()>;
    /// Creates a page from its descriptor.
    fn create_page(&mut self, page: &PageDescriptor) -> Result<()>;
    /// Destroys a page.
    fn destroy_page(&mut self, page: PageId) -> Result<()>;
    /// Shows or hides a page at `rect` with z order `z`.
    fn set_visible(&mut self, page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()>;
    /// Sends a message payload to a page, returning its sequence number.
    fn send_message(&mut self, page: PageId, payload: &[u8]) -> Result<u32>;
    /// Sets the backend frame rate.
    fn set_frame_rate(&mut self, fps: u32) -> Result<()>;
    /// Resizes the viewport with device scale factor `scale`.
    fn resize(&mut self, viewport: CssSize, scale: f32) -> Result<()>;
    /// Drains queued events into `out`, returning the count drained.
    fn drain_events(&mut self, out: &mut Vec<UiEvent>) -> Result<usize>;
    /// Shuts the backend down.
    fn shutdown(&mut self) -> Result<()>;
}
