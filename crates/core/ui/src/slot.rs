//! The single slot between the service and the present thread: the newest frame wins. The writer
//! never waits. A reader that meets a publish under way tries again a bounded number of times and
//! then has nothing, because the writer may be a thread that only runs once the reader lets it.
//!
//! The frame is kept in atomics, so a reader never races the writer's bytes and there is no unsafe
//! code. The one writer publishes under an odd sequence number; a reader that saw it change copies
//! again.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};

use crate::backend::Paint;
use crate::frame::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, MAX_QUADS, PixelRect, PixelSize,
    TextureToken, UvRect,
};
use crate::page::PageId;

const HEADER_WORDS: usize = 4;
/// How often a reader looks for a frame that is not being written: a few microseconds.
const TRIES: u32 = 1_000;
const QUAD_WORDS: usize = 7;
const FRAME_WORDS: usize = HEADER_WORDS + MAX_QUADS * QUAD_WORDS;
/// The word of a cursor that is not drawn. The pointer stays in the window, so no place has it.
const NO_CURSOR: u64 = u64::MAX;

pub(crate) struct Slot {
    seq: AtomicU64,
    words: [AtomicU64; FRAME_WORDS],
    has_content: AtomicBool,
    /// The size the present thread reported last and nobody took yet; 0 is none.
    resized: AtomicU64,
    /// The last size it reported; 0 is none.
    size: AtomicU64,
    /// The last epoch that the GPU has drawn.
    drawn: AtomicU64,
}

impl Slot {
    pub(crate) const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            words: [const { AtomicU64::new(0) }; FRAME_WORDS],
            has_content: AtomicBool::new(false),
            resized: AtomicU64::new(0),
            size: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
        }
    }

    /// Takes the next frame. There is one writer: the service, which holds `&mut self` for it.
    pub(crate) fn publish(&self, frame: &CompositeFrame) {
        let mut words = [0_u64; FRAME_WORDS];
        encode(frame, &mut words);
        let odd = self.seq.load(Ordering::Relaxed).wrapping_add(1);
        self.seq.store(odd, Ordering::Relaxed);
        fence(Ordering::Release);
        for (slot, value) in self.words.iter().zip(words) {
            slot.store(value, Ordering::Relaxed);
        }
        self.seq.store(odd.wrapping_add(1), Ordering::Release);
        let has_content = frame.quad_count() > 0 || frame.cursor.is_some();
        self.has_content.store(has_content, Ordering::Release);
    }

    /// The epoch of the last frame that was published, for the writer.
    pub(crate) fn epoch(&self) -> u64 {
        self.words[1].load(Ordering::Relaxed)
    }

    /// Another writer takes over: it has not heard of the window's size.
    pub(crate) fn report_size_again(&self) {
        let size = self.size.load(Ordering::Acquire);
        if size != 0 {
            // One that waits is newer.
            let _ = self
                .resized
                .compare_exchange(0, size, Ordering::AcqRel, Ordering::Relaxed);
        }
    }

    pub(crate) fn drawn_epoch(&self) -> u64 {
        self.drawn.load(Ordering::Acquire)
    }

    pub(crate) fn take_resized(&self) -> Option<PixelSize> {
        let size = self.resized.swap(0, Ordering::AcqRel);
        (size != 0).then(|| {
            let (width, height) = unpack(size);
            PixelSize::new(width, height)
        })
    }
}

impl FrameSource for Slot {
    fn has_content(&self) -> bool {
        self.has_content.load(Ordering::Acquire)
    }

    fn take_latest(&self, out: &mut CompositeFrame) -> bool {
        for _ in 0..TRIES {
            let first = self.seq.load(Ordering::Acquire);
            if first == 0 {
                return false;
            }
            if first & 1 == 0 {
                let mut words = [0_u64; FRAME_WORDS];
                for (slot, value) in self.words.iter().zip(words.iter_mut()) {
                    *value = slot.load(Ordering::Relaxed);
                }
                fence(Ordering::Acquire);
                if first == self.seq.load(Ordering::Relaxed) {
                    decode(&words, out);
                    return true;
                }
            }
            std::hint::spin_loop();
        }
        false
    }

    fn resized(&self, size: PixelSize) {
        let size = pack(size.width, size.height);
        self.size.store(size, Ordering::Release);
        self.resized.store(size, Ordering::Release);
    }

    // shortcut: the newest of all swap chains counts; a game that shows the UI on two of them at
    // once needs the oldest instead.
    fn drawn(&self, epoch: u64) {
        self.drawn.fetch_max(epoch, Ordering::AcqRel);
    }
}

const fn pack(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

const fn unpack(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

fn encode(frame: &CompositeFrame, out: &mut [u64; FRAME_WORDS]) {
    out[0] = pack(frame.viewport.width, frame.viewport.height);
    out[1] = frame.epoch;
    out[2] = frame
        .cursor
        .map_or(NO_CURSOR, |(x, y)| pack(x as u32, y as u32));
    out[3] = frame.unloads;
    let quads = out[HEADER_WORDS..].as_chunks_mut::<QUAD_WORDS>().0;
    for (words, quad) in quads.iter_mut().zip(&frame.quads) {
        let Some(quad) = quad else {
            words.fill(0);
            continue;
        };
        words[0] = 1
            | (u64::from(quad.z) << 1)
            | (u64::from(matches!(quad.alpha, AlphaMode::Straight)) << 9)
            | (u64::from(quad.page.get()) << 10);
        words[1] = quad.paint.texture.get();
        words[2] = pack(quad.paint.handle, quad.paint.number);
        words[3] = pack(quad.dst.x as u32, quad.dst.y as u32);
        words[4] = pack(quad.dst.width, quad.dst.height);
        words[5] = pack(quad.src.u0.to_bits(), quad.src.v0.to_bits());
        words[6] = pack(quad.src.u1.to_bits(), quad.src.v1.to_bits());
    }
}

fn decode(words: &[u64; FRAME_WORDS], out: &mut CompositeFrame) {
    let (width, height) = unpack(words[0]);
    *out = CompositeFrame::new(PixelSize::new(width, height));
    out.epoch = words[1];
    out.unloads = words[3];
    out.cursor = (words[2] != NO_CURSOR).then(|| {
        let (x, y) = unpack(words[2]);
        (x as i32, y as i32)
    });
    let quads = words[HEADER_WORDS..].as_chunks::<QUAD_WORDS>().0;
    for (words, quad) in quads.iter().zip(&mut out.quads) {
        // A token is never zero; an empty slot is all zeroes.
        let Some(texture) = TextureToken::from_u64(words[1]) else {
            continue;
        };
        let marker = words[0];
        let (handle, number) = unpack(words[2]);
        let (x, y) = unpack(words[3]);
        let (w, h) = unpack(words[4]);
        let (u0, v0) = unpack(words[5]);
        let (u1, v1) = unpack(words[6]);
        *quad = Some(FrameQuad {
            page: PageId::new((marker >> 10) as u32),
            paint: Paint {
                texture,
                handle,
                number,
            },
            dst: PixelRect::new(x as i32, y as i32, w, h),
            src: UvRect::new(
                f32::from_bits(u0),
                f32::from_bits(v0),
                f32::from_bits(u1),
                f32::from_bits(v1),
            ),
            alpha: if marker & (1 << 9) == 0 {
                AlphaMode::Premultiplied
            } else {
                AlphaMode::Straight
            },
            z: (marker >> 1) as u8,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;

    fn quad(token: u64, alpha: AlphaMode) -> FrameQuad {
        FrameQuad {
            page: PageId::new(7),
            paint: Paint {
                texture: TextureToken::new(NonZeroU64::new(token).expect("not zero")),
                handle: 0xfeed_beef,
                number: u32::MAX,
            },
            dst: PixelRect::new(-4, 48, 256, 192),
            src: UvRect::new(0.125, 0.25, 0.875, 0.75),
            alpha,
            z: 5,
        }
    }

    #[test]
    fn a_frame_comes_out_as_it_went_in_and_the_newest_one_wins() {
        let slot = Slot::new();
        let mut out = CompositeFrame::default();
        assert!(!slot.take_latest(&mut out) && !slot.has_content());
        // A publish that never ends, as of a writer that does not get to run.
        slot.seq.store(1, Ordering::Release);
        assert!(!slot.take_latest(&mut out));
        slot.seq.store(0, Ordering::Release);
        for epoch in [7, 5] {
            slot.drawn(epoch);
        }
        assert_eq!(slot.drawn_epoch(), 7, "no report takes one back");

        let mut frame = CompositeFrame::new(PixelSize::new(1280, 720));
        frame.unloads = 3;
        frame.quads[2] = Some(quad(9, AlphaMode::Straight));
        frame.quads[MAX_QUADS - 1] = Some(quad(2, AlphaMode::Premultiplied));
        for epoch in 1..100 {
            frame.epoch = epoch;
            slot.publish(&frame);
        }
        assert!(slot.has_content() && slot.take_latest(&mut out));
        assert_eq!(out, frame);

        // A cursor alone is something to draw; an empty frame is not.
        let mut frame = CompositeFrame::new(PixelSize::new(1280, 720));
        frame.cursor = Some((3, 4));
        slot.publish(&frame);
        assert!(slot.has_content() && slot.take_latest(&mut out));
        assert_eq!(out, frame);
        frame.cursor = None;
        slot.publish(&frame);
        assert!(!slot.has_content());
    }

    #[test]
    fn a_resize_is_reported_once() {
        let slot = Slot::new();
        assert_eq!(slot.take_resized(), None);
        slot.resized(PixelSize::new(320, 240));
        slot.resized(PixelSize::new(400, 300));
        assert_eq!(slot.take_resized(), Some(PixelSize::new(400, 300)));
        assert_eq!(slot.take_resized(), None);
    }
}
