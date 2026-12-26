//! The `UiBackend` trait, its parameter and event types, and the mock backend.

pub mod mock;

pub use mock::{MockBackend, RecordedCall};

use std::fmt;
use std::ops::Deref;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::UiConfig;
use crate::error::Result;
use crate::frame::TextureToken;
use crate::input::UiInput;
use crate::page::{CallbackName, PageDescriptor, PageId};

/// Where the CEF install lives on disk (ui.md §8 layout).
///
/// The `sixm-ui-cef` adapter fills these paths; `sixm-ui` keeps the plain data
/// type so the trait crosses the crate boundary without depending on the
/// adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CefInstallInfo {
    /// Root directory of the CEF install.
    pub install_root: PathBuf,
    /// Installed CEF version string.
    pub version: String,
    /// Absolute path to `libcef.dll`.
    pub library_path: PathBuf,
    /// Absolute path to `sixm-ui-helper.exe`.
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

/// Why a page failed to load or stay loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageFailure {
    /// The page file was not found in the resource package.
    NotFound,
    /// The resource does not hold the `ui.page` capability.
    CapabilityDenied,
    /// CEF or the backend is unavailable.
    Unavailable,
    /// The page load failed with a backend detail.
    LoadError(String),
    /// The page crashed again inside `page_crash_window_secs`.
    Crashed,
    /// The browser's sandbox restricts nothing on this system, so there are no pages at all.
    SandboxNotEnforced,
    /// The system lets no program of a user make user namespaces, which the browser's sandbox stands
    /// on, so there are no pages at all.
    UserNamespacesForbidden,
}

impl PageFailure {
    /// Returns the machine-readable code used in scripting events.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::CapabilityDenied => "capability_denied",
            Self::Unavailable => "unavailable",
            Self::LoadError(_) => "load_error",
            Self::Crashed => "crashed",
            Self::SandboxNotEnforced => "sandbox_not_enforced",
            Self::UserNamespacesForbidden => "user_namespaces_forbidden",
        }
    }
}

impl fmt::Display for PageFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("not_found"),
            Self::CapabilityDenied => f.write_str("capability_denied"),
            Self::Unavailable => f.write_str("unavailable"),
            Self::LoadError(detail) => write!(f, "load_error: {detail}"),
            Self::Crashed => f.write_str("crashed"),
            Self::SandboxNotEnforced => {
                f.write_str("sandbox_not_enforced: the sandbox restricts nothing on this system")
            }
            Self::UserNamespacesForbidden => f.write_str(
                "user_namespaces_forbidden: this system lets no program of yours make user \
                 namespaces, which the browser's sandbox needs",
            ),
        }
    }
}

/// Raw JSON message payload bytes carried by a callback event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Payload(Vec<u8>);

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

impl Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<[u8]> for Payload {
    fn as_ref(&self) -> &[u8] {
        &self.0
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
    fn from(text: &str) -> Self {
        Self(text.as_bytes().to_vec())
    }
}

impl From<String> for Payload {
    fn from(text: String) -> Self {
        Self(text.into_bytes())
    }
}

/// Events a UI backend raises for the core to drain and handle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiEvent {
    /// A page finished loading.
    PageLoaded {
        /// The loaded page.
        page: PageId,
    },
    /// A page failed to load or is unavailable.
    PageFailed {
        /// The failed page.
        page: PageId,
        /// Why the page failed.
        reason: PageFailure,
    },
    /// A page invoked a declared callback.
    Callback {
        /// The calling page.
        page: PageId,
        /// Sequence number assigned by the bridge.
        seq: u32,
        /// Callback name.
        name: CallbackName,
        /// Callback payload bytes.
        payload: Payload,
    },
    /// A page's renderer or helper crashed.
    Crashed {
        /// The crashed page.
        page: PageId,
    },
    /// The page that has the focus answers. Raised for what that page itself sends from its main
    /// thread, at least every [`RENEWAL_US`](crate::RENEWAL_US), and never by the host page in its
    /// place: a page that hangs sends nothing, and the keyboard goes back to the game after
    /// [`LEASE_US`](crate::LEASE_US).
    FocusRenewed {
        /// The focused page.
        page: PageId,
    },
    /// A CPU paint arrived and was dropped by the backend.
    CpuPaintDropped {
        /// The affected page.
        page: PageId,
    },
    /// A page has a new picture. Only the newest one of a page in a frame counts. Of
    /// [`PageId::HOST`] it is the whole view with all pages that are seen.
    Painted {
        /// The page.
        page: PageId,
        /// Its picture.
        paint: Paint,
    },
}

/// A picture of a page, in a texture that the browser's process shares.
///
/// The backend duplicates `handle` out of that process and is the only one that closes it. It keeps
/// it open until the texture is gone for good and every picture of it has been given back with
/// [`UiBackend::release_texture`]: the host may open it again at any draw. The host opens it,
/// reads size, format and flags from the texture itself, and caches it by `texture`, never by
/// `handle`: Windows gives the value of a closed handle out again. The host holds at most two
/// textures of a page open. A handle that is closed early costs that picture and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paint {
    /// Names the texture. Never used again for another one.
    pub texture: TextureToken,
    /// Its shared NT handle, valid in the client's process. Windows keeps 32 bits of a handle.
    pub handle: u32,
    /// Counts the pictures: the same texture with a new number has new content.
    pub number: u32,
}

/// The backend contract between `sixm-ui` and `sixm-ui-cef` (ui.md §2).
pub trait UiBackend: Send {
    /// Starts the backend with `cfg` and optional CEF install information, and loads the host page.
    /// [`UiEvent::PageLoaded`] of [`PageId::HOST`] says when it has. Called again after
    /// [`drain`](Self::drain) and after a crash of the host page. It never waits for the browser.
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()>;
    /// Creates `page` from its descriptor. What is sent to it before it has loaded waits for that.
    fn create_page(&mut self, page: PageId, descriptor: &PageDescriptor) -> Result<()>;
    /// Destroys a page and releases its backend resources.
    fn destroy_page(&mut self, page: PageId) -> Result<()>;
    /// Shows or hides a page at `rect` in z order `z`.
    fn set_visible(&mut self, page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()>;
    /// Sends a message payload to a page, returning its sequence number.
    fn send_message(&mut self, page: PageId, payload: &[u8]) -> Result<u32>;
    /// Answers the callback `seq` of a page with the body of its response.
    fn reply(&mut self, page: PageId, seq: u32, body: &[u8]) -> Result<()>;
    /// Gives `page` the focus in the browser, or blurs the page that had it.
    fn set_focus(&mut self, _page: Option<PageId>) -> Result<()> {
        Ok(())
    }
    /// Passes what the player did to the page that has the focus.
    fn send_input(&mut self, _page: PageId, _input: UiInput) -> Result<()> {
        Ok(())
    }
    /// The game no longer reads the texture of `token`: the browser may paint into it again.
    ///
    /// Called once for every [`Paint`] that was announced, after the composite's fence has passed and
    /// a newer picture replaced it, or at once when a newer one came before it was shown. Never from
    /// the present hook.
    fn release_texture(&mut self, _token: TextureToken) -> Result<()> {
        Ok(())
    }
    /// Sets the backend's paint frame rate.
    fn set_frame_rate(&mut self, fps: u32) -> Result<()>;
    /// Resizes the viewport in CSS pixels at device scale factor `scale`.
    fn resize(&mut self, viewport: CssSize, scale: f32) -> Result<()>;
    /// Drains queued events into `out`, returning the number appended.
    fn drain_events(&mut self, out: &mut Vec<UiEvent>) -> Result<usize>;
    /// Releases the host page, the request context and the textures. The browser runs in a process of
    /// its own, which ends with this.
    fn drain(&mut self) -> Result<()>;
    /// Shuts the backend down, for good.
    fn shutdown(&mut self) -> Result<()>;
}
