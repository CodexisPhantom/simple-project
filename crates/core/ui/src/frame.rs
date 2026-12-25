//! Composite frame types shared with the present hook.
//!
//! Frames are `Copy` plain data sized for the lock-free single slot: the quad
//! array is fixed at [`MAX_QUADS`] so no boxed slice is needed.

use std::num::NonZeroU64;

use crate::backend::Paint;
use crate::config::MAX_PAGES;
use crate::page::PageId;

/// Maximum quads in one [`CompositeFrame`]: two per page at the compile-time
/// [`MAX_PAGES`] cap.
pub const MAX_QUADS: usize = MAX_PAGES as usize * 2;

/// An opaque handle to a backend texture, always non-zero.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[repr(transparent)]
pub struct TextureToken(NonZeroU64);

impl TextureToken {
    /// Wraps a non-zero texture handle.
    pub const fn new(value: NonZeroU64) -> Self {
        Self(value)
    }

    /// Wraps a raw handle, returning `None` for zero.
    pub const fn from_u64(value: u64) -> Option<Self> {
        match NonZeroU64::new(value) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// Returns the raw handle as `u64`.
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// Returns the underlying `NonZeroU64`.
    pub const fn into_nonzero(self) -> NonZeroU64 {
        self.0
    }
}

impl From<NonZeroU64> for TextureToken {
    fn from(value: NonZeroU64) -> Self {
        Self(value)
    }
}

impl From<TextureToken> for NonZeroU64 {
    fn from(token: TextureToken) -> Self {
        token.0
    }
}

impl From<TextureToken> for u64 {
    fn from(token: TextureToken) -> Self {
        token.0.get()
    }
}

/// How a quad texture's alpha channel is interpreted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlphaMode {
    /// Premultiplied alpha (`ONE, INV_SRC_ALPHA`).
    #[default]
    Premultiplied,
    /// Straight alpha (`SRC_ALPHA, INV_SRC_ALPHA`).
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

/// A destination rectangle in physical pixels.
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
    /// The picture to draw.
    pub paint: Paint,
    /// Destination rectangle in physical pixels.
    pub dst: PixelRect,
    /// Source UV rectangle.
    pub src: UvRect,
    /// Alpha interpretation.
    pub alpha: AlphaMode,
    /// Z order within the frame.
    pub z: u8,
}

/// One frame handed to the present hook through the lock-free single slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositeFrame {
    /// Framebuffer size in physical pixels.
    pub viewport: PixelSize,
    /// Quad slots in draw order; `None` marks an unused slot.
    pub quads: [Option<FrameQuad>; MAX_QUADS],
    /// Where the tip of a cursor to draw over all quads is, in pixels.
    pub cursor: Option<(i32, i32)>,
    /// How many times a page was unloaded so far. When it goes up, pictures of pages that are gone
    /// may be open still.
    pub unloads: u64,
    /// Monotonic frame epoch.
    pub epoch: u64,
}

impl Default for CompositeFrame {
    fn default() -> Self {
        Self {
            viewport: PixelSize::default(),
            quads: [None; MAX_QUADS],
            cursor: None,
            unloads: 0,
            epoch: 0,
        }
    }
}

impl CompositeFrame {
    /// Creates an empty frame for `viewport`.
    pub const fn new(viewport: PixelSize) -> Self {
        Self {
            viewport,
            quads: [None; MAX_QUADS],
            cursor: None,
            unloads: 0,
            epoch: 0,
        }
    }

    /// Returns the number of populated quad slots.
    pub fn quad_count(&self) -> usize {
        self.quads.iter().filter(|quad| quad.is_some()).count()
    }

    /// Iterates over the populated quads in slot order.
    pub fn visible_quads(&self) -> impl Iterator<Item = &FrameQuad> {
        self.quads.iter().filter_map(Option::as_ref)
    }
}

/// Produces the latest composite frame for the present hook.
pub trait FrameSource: Send + Sync {
    /// Copies the latest frame into `out`; returns `false` when no frame is
    /// available yet.
    fn take_latest(&self, out: &mut CompositeFrame) -> bool;

    /// Whether there is anything to draw. The present thread asks this first and does nothing else
    /// when there is not: it costs one atomic load.
    fn has_content(&self) -> bool {
        true
    }

    /// [`CompositeFrame::unloads`] of the latest frame: with nothing to draw, a change of it is the
    /// one thing left to do.
    fn unloads(&self) -> u64 {
        0
    }

    /// The window's back buffers have this size now. Called on the present thread, once for each
    /// resize: it must not wait.
    fn resized(&self, _size: PixelSize) {}

    /// The present thread reports that the GPU has run a list that drew the frame of `epoch`. A
    /// picture that a frame up to then did not have is read no more.
    fn drawn(&self, _epoch: u64) {}
}

#[cfg(test)]
mod tests {
    use super::{
        AlphaMode, CompositeFrame, FrameQuad, MAX_QUADS, PixelRect, PixelSize, TextureToken, UvRect,
    };
    use crate::backend::Paint;
    use crate::page::PageId;
    use std::mem::{align_of, size_of};
    use std::num::NonZeroU64;

    #[test]
    fn texture_token_is_repr_transparent_over_nonzero_u64() {
        assert_eq!(size_of::<TextureToken>(), size_of::<NonZeroU64>());
        assert_eq!(align_of::<TextureToken>(), align_of::<NonZeroU64>());
        assert!(TextureToken::from_u64(0).is_none());
        let token = TextureToken::new(NonZeroU64::new(7).unwrap());
        assert_eq!(token.get(), 7);
        assert_eq!(u64::from(token), 7);
        assert_eq!(NonZeroU64::from(token).get(), 7);
    }

    #[test]
    fn composite_frame_stays_under_one_kib() {
        assert_eq!(MAX_QUADS, 8);
        assert!(size_of::<FrameQuad>() <= 64, "{}", size_of::<FrameQuad>());
        assert!(
            size_of::<CompositeFrame>() < 1024,
            "{}",
            size_of::<CompositeFrame>()
        );
    }

    #[test]
    fn frame_new_is_empty_and_default_matches() {
        let frame = CompositeFrame::new(PixelSize::new(1920, 1080));
        assert_eq!(frame.viewport, PixelSize::new(1920, 1080));
        assert_eq!(frame.quad_count(), 0);
        assert_eq!(frame.visible_quads().count(), 0);
        assert_eq!(frame.epoch, 0);

        let default = CompositeFrame::default();
        assert_eq!(default.viewport, PixelSize::default());
        assert_eq!(default.quad_count(), 0);
    }

    #[test]
    fn frame_holds_quads_in_slot_order() {
        let mut frame = CompositeFrame::new(PixelSize::new(1280, 720));
        let quad = FrameQuad {
            page: PageId::new(1),
            paint: Paint {
                texture: TextureToken::from_u64(3).unwrap(),
                handle: 0,
                number: 0,
            },
            dst: PixelRect::new(0, 0, 1280, 720),
            src: UvRect::new(0.0, 0.0, 1.0, 1.0),
            alpha: AlphaMode::Premultiplied,
            z: 2,
        };
        frame.quads[0] = Some(quad);
        frame.epoch = 9;
        assert_eq!(frame.quad_count(), 1);
        assert_eq!(frame.visible_quads().next(), Some(&quad));
        let copied = frame;
        assert_eq!(copied, frame);
    }
}
