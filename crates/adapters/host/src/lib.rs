//! The adapter that enters the game process through a compatibility layer.
//!
//! # Owns
//! `DllMain`, image discovery, the tick, the present and input hooks; one profile per layer
//! (layering rule 3).
//!
//! # Must not
//! Be depended on by a crate under `crates/core/` (layering rule 1).
//! Know GTA VI natives, ids or offsets; that is `sixm-gta6` (layering rule 2).
//!
//! # Depends on
//! Planned: `sixm-common`, then `sixm-game-api` once the tick can drive client logic. None yet.
//!
//! # Entry points
//! None yet; the exported DLL entry arrives with the first host issue.
//! `present::texture::TextureCache` is the shared-texture cache (#154).
#![cfg(windows)]
pub(crate) mod present {
    //! Present-hook modules. Detours land in M7-013 (#146); the shared texture cache lands here first (#154).
    pub mod texture;
}

#[doc(hidden)]
pub use present::texture::{
    PaintSync, PixelSize, Result as TextureResult, SharedTextureDevice, Slot, TextureCache,
    TextureCounters, TextureError, TextureToken,
};
