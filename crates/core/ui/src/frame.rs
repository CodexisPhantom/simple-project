//! Composite frame types shared with the renderer.
//!
//! Frames are `Copy` plain data sized for the lock-free single slot: the
//! quad array is fixed at `MAX_QUADS` (two quads per page) so no boxed
//! slice is needed.

use std::num::NonZeroU64;

use crate::config::MAX_PAGES;
use crate::page::PageId;

/// Maximum quads per composite frame: two per page.
pub const MAX_QUADS: usize = (MAX_PAGES as usize) * 2;

/// Opaque handle to a backend texture allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct TextureToken(NonZeroU64);

impl TextureToken {
    /// Creates a token, or `None` for zero.
    pub const fn new(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }

    /// Wraps an existing nonzero value.
    pub const fn from_nonzero(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// Returns the raw token value.
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// Returns the token as `NonZeroU64`.
    pub const fn into_nonzero(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for TextureToken {
    fn from(value: NonZeroU64) -> Self {
        Self(value)
    }
}

/// How quad texture alpha is interpreted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum AlphaMode {
    /// Premultiplied alpha (default).
    #[default]
    Premultiplied,
    /// Straight (unpremultiplied) alpha.
    Straight,
}

/// A size in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl PixelSize {
    /// Creates a pixel size.
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    /// Left edge in pixels.
    pub x: i32,
    /// Top edge in pixels.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl PixelRect {
    /// Creates a pixel rectangle.
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// A normalized texture-coordinate rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UvRect {
    /// Left coordinate.
    pub u0: f32,
    /// Top coordinate.
    pub v0: f32,
    /// Right coordinate.
    pub u1: f32,
    /// Bottom coordinate.
    pub v1: f32,
}

impl UvRect {
    /// Creates a UV rectangle.
    pub const fn new(u0: f32, v0: f32, u1: f32, v1: f32) -> Self {
        Self { u0, v0, u1, v1 }
    }
}

/// One textured quad in a composite frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameQuad {
    /// Page this quad belongs to.
    pub page: PageId,
    /// Source texture.
    pub texture: TextureToken,
    /// Destination rectangle in pixels.
    pub dst: PixelRect,
    /// Source UV rectangle.
    pub src: UvRect,
    /// Alpha interpretation.
    pub alpha: AlphaMode,
    /// Z order within the frame.
    pub z: u8,
}

/// A composite frame: viewport plus a fixed quad array.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompositeFrame {
    /// Framebuffer size in pixels.
    pub viewport: PixelSize,
    /// Quad slots; `None` marks an unused slot.
    pub quads: [Option<FrameQuad>; MAX_QUADS],
    /// Monotonic frame epoch.
    pub epoch: u64,
}

impl CompositeFrame {
    /// Creates an empty frame for `viewport`.
    pub const fn new(viewport: PixelSize) -> Self {
        Self {
            viewport,
            quads: [None; MAX_QUADS],
            epoch: 0,
        }
    }

    /// Returns the number of populated quad slots.
    pub fn quad_count(&self) -> usize {
        self.quads.iter().filter(|q| q.is_some()).count()
    }

    /// Iterates over the populated quads in slot order.
    pub fn visible_quads(&self) -> impl Iterator<Item = &FrameQuad> {
        self.quads.iter().filter_map(|q| q.as_ref())
    }
}

/// Produces the latest composite frame.
pub trait FrameSource: Send + Sync {
    /// Copies the latest frame into `out`; returns `false` when no frame
    /// is available yet.
    fn take_latest(&self, out: &mut CompositeFrame) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn texture_token_is_transparent_over_nonzero_u64() {
        assert_eq!(size_of::<TextureToken>(), size_of::<NonZeroU64>());
        assert!(TextureToken::new(0).is_none());
        assert_eq!(TextureToken::new(7).unwrap().get(), 7);
    }

    #[test]
    fn composite_frame_is_under_1kib() {
        assert_eq!(MAX_QUADS, 8);
        assert!(size_of::<FrameQuad>() <= 64);
        assert!(size_of::<CompositeFrame>() < 1024);
    }

    #[test]
    fn default_frame_has_no_quads() {
        let frame = CompositeFrame::default();
        assert_eq!(frame.quad_count(), 0);
        assert_eq!(frame.visible_quads().count(), 0);
    }
}
