//! UI configuration, page model, composite frame types and the backend trait.
//!
//! # Owns
//! `UiConfig`, the page model (`PageId`, `CallbackName`, `Origin`,
//! `PageDescriptor`, `UiPage`), composite frame types (`TextureToken`,
//! `FrameQuad`, `CompositeFrame`, `FrameSource`), the `UiBackend` trait and
//! the always-public mock backend (`MockBackend`, `RecordedCall`).
//!
//! # Must not
//! Depend on `sixm-host` or `sixm-ui-cef`, load CEF, use the `windows` crate,
//! or use `unsafe`.
//!
//! # Depends on
//! Nothing inside the workspace yet; `sixm-common` is planned for the config
//! loader (M0-002) once its API exists. The serde defaults in `config` are
//! the contract until then.
//!
//! # Entry points
//! `UiConfig`, `CursorMode` (module `config`), `PageId`, `CallbackName`,
//! `Origin`, `PageDescriptor`, `UiPage`, `Visibility`, `Materialization`,
//! `is_valid_resource_name` (module `page`), `TextureToken`, `FrameQuad`,
//! `CompositeFrame`, `FrameSource`, `MAX_QUADS` (module `frame`),
//! `UiBackend`, `UiEvent`, `CefInstallInfo`, `CssSize`, `CssRect`,
//! `PageFailure`, `Payload` (module `backend`), `MockBackend`,
//! `RecordedCall` (module `backend::mock`), and `Error` / `Result` (module
//! `error`).
#![forbid(unsafe_code)]

pub mod backend;
pub mod config;
pub mod error;
pub mod frame;
pub mod page;

pub use backend::{
    CefInstallInfo, CssRect, CssSize, PageFailure, Payload, UiBackend, UiEvent, mock::MockBackend,
    mock::RecordedCall,
};
pub use config::{CursorMode, MAX_PAGES, UiConfig};
pub use error::{Error, Result};
pub use frame::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, MAX_QUADS, PixelRect, PixelSize,
    TextureToken, UvRect,
};
pub use page::{
    CallbackName, Materialization, Origin, PageDescriptor, PageId, UiPage, Visibility,
    is_valid_resource_name,
};
