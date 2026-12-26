//! UI configuration, page model, composite frames and the backend trait.
//!
//! # Owns
//! The game-agnostic UI model shared with scripting and the present hook:
//! [`UiConfig`] and its documented defaults, the page model (`PageId`,
//! `CallbackName`, `PageDescriptor`, `Origin`, `UiPage`), the composite frame
//! types (`TextureToken`, `FrameQuad`, `CompositeFrame`, `FrameSource`), the
//! bridge between a script and its page with its limits, the lifecycle of the
//! browser and which pages are loaded, which page has the keyboard, the `UiBackend` trait and the public mock backend used by integration tests.
//!
//! # Must not
//! Know the game, a layer or an adapter; depend on `sixm-host` or
//! `sixm-ui-cef`; load CEF or use the `windows` crate; use `unsafe`.
//!
//! # Depends on
//! `sixm-common` for the shared config loader, `sixm-telemetry` for the time.
//! Nothing else in the workspace.
//!
//! # Entry points
//! `Error` and `Result` (module `error`), `UiConfig`, `CursorMode` and
//! `MAX_PAGES` (module `config`), `PageId`, `CallbackName`, `Origin`,
//! `PageDescriptor`, `Visibility`, `Materialization`, `UiPage` and
//! `is_valid_resource_name` (module `page`), `TextureToken`, `FrameQuad`,
//! `AlphaMode`, `PixelSize`, `PixelRect`, `UvRect`, `CompositeFrame`,
//! `FrameSource` and `MAX_QUADS` (module `frame`), `UiBackend`, `UiEvent`,
//! `PageFailure`, `Payload`, `CefInstallInfo`, `CssSize` and `CssRect`
//! (module `backend`), [`Bridge`], `Envelope`, `Reply` and `CallbackError`
//! (module `bridge`), [`UiService`] and [`UiNotice`] (module `surface`), [`InputRouter`]
//! (module `focus`), [`UiInput`] (module `input`), [`UiState`] (module `lifecycle`), and `MockBackend` / `RecordedCall`
//! (module `backend::mock`).
#![forbid(unsafe_code)]

pub mod backend;
pub mod bridge;
pub mod config;
pub mod error;
pub mod focus;
pub mod frame;
pub mod input;
pub mod lifecycle;
pub mod page;
mod slot;
pub mod surface;
pub mod texture_cache;

pub use backend::{
    CefInstallInfo, CssRect, CssSize, MockBackend, PageFailure, Paint, Payload, RecordedCall,
    UiBackend, UiEvent,
};
pub use bridge::{Bridge, CallbackError, Envelope, Reply};
pub use config::{CursorMode, MAX_PAGES, UiConfig};
pub use error::{Error, Result};
pub use focus::{ESCAPE_BLOCK_US, ESCAPE_HOLD_US, InputRouter, LEASE_US, RENEWAL_US};
pub use frame::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, MAX_QUADS, PixelRect, PixelSize,
    TextureToken, UvRect,
};
pub use input::{MouseButton, Point, UiInput};
pub use lifecycle::UiState;
pub use page::{
    CallbackName, Materialization, Origin, PageDescriptor, PageId, UiPage, Visibility,
    is_valid_resource_name,
};
pub use surface::{FocusLoss, PaintCounts, Screen, UiNotice, UiService};
pub use texture_cache::{CacheCounts, MAX_PICTURES, PICTURES_PER_PAGE, TextureCache};
