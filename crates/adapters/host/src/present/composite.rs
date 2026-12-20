//! The composite command list and the lock-free single-slot frame handoff.
//!
//! One present attempt reads the latest [`CompositeFrame`], sets up the
//! swap chain's back-buffer views on first use or after a resize, records one
//! command list (upload the spike texture once, two barriers, one quad per
//! visible entry) and executes it on the queue recorded at swap-chain
//! creation. Every failure path draws nothing and lets the caller run the
//! original `Present` untouched.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sixm_ui::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, MAX_QUADS, PageId, PixelRect, PixelSize,
    TextureToken, UvRect,
};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::{IDXGISwapChain1, IDXGISwapChain3};
use windows::core::Interface;

use super::pipeline::{self, QuadPipeline};
use super::swap_chain::PresentState;

const HEADER_WORDS: usize = 2;
const QUAD_WORDS: usize = 6;
const FRAME_WORDS: usize = HEADER_WORDS + MAX_QUADS * QUAD_WORDS;

/// What one visible present attempt did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompositeOutcome {
    /// The command list was recorded and executed.
    Drew,
    /// Nothing was drawn (no frame, empty frame, stale slot or a busy ring).
    Nothing,
    /// The composite failed; the caller still runs the original present.
    Failed,
}

/// The lock-free single-slot handoff from the frame producer to the present
/// thread.
///
/// The frame is encoded into atomics, so a reader never races the writer's
/// bytes. A single writer publishes with an odd/even sequence; a reader
/// retries when the sequence changes during its copy. The writer never waits
/// for the reader; the reader spins only while a publish is in flight.
pub(crate) struct FrameSlot {
    seq: AtomicU64,
    words: [AtomicU64; FRAME_WORDS],
}

impl FrameSlot {
    pub(crate) const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            words: [const { AtomicU64::new(0) }; FRAME_WORDS],
        }
    }

    fn encode(frame: &CompositeFrame, out: &mut [u64; FRAME_WORDS]) {
        out[0] = pack2(frame.viewport.width, frame.viewport.height);
        out[1] = frame.epoch;
        for (index, quad) in frame.quads.iter().enumerate() {
            let base = HEADER_WORDS + index * QUAD_WORDS;
            let Some(quad) = quad else {
                for word in &mut out[base..base + QUAD_WORDS] {
                    *word = 0;
                }
                continue;
            };
            out[base] = 1
                | (u64::from(quad.z) << 1)
                | (u64::from(matches!(quad.alpha, AlphaMode::Straight)) << 9)
                | (u64::from(quad.page.get()) << 10);
            out[base + 1] = quad.texture.get();
            out[base + 2] = pack2(quad.dst.x as u32, quad.dst.y as u32);
            out[base + 3] = pack2(quad.dst.width, quad.dst.height);
            out[base + 4] = pack2(quad.src.u0.to_bits(), quad.src.v0.to_bits());
            out[base + 5] = pack2(quad.src.u1.to_bits(), quad.src.v1.to_bits());
        }
    }

    fn decode(words: &[u64; FRAME_WORDS], out: &mut CompositeFrame) {
        let viewport = unpack2(words[0]);
        *out = CompositeFrame::new(PixelSize::new(viewport.0, viewport.1));
        out.epoch = words[1];
        for index in 0..MAX_QUADS {
            let base = HEADER_WORDS + index * QUAD_WORDS;
            let marker = words[base];
            if marker & 1 == 0 {
                out.quads[index] = None;
                continue;
            }
            let page = PageId::new((marker >> 10) as u32);
            let z = ((marker >> 1) & 0xff) as u8;
            let alpha = if marker & (1 << 9) != 0 {
                AlphaMode::Straight
            } else {
                AlphaMode::Premultiplied
            };
            let dst_xy = unpack2(words[base + 2]);
            let dst_size = unpack2(words[base + 3]);
            let uv0 = unpack2(words[base + 4]);
            let uv1 = unpack2(words[base + 5]);
            out.quads[index] = Some(FrameQuad {
                page,
                texture: TextureToken::from_u64(words[base + 1])
                    .unwrap_or(TextureToken::new(std::num::NonZeroU64::MIN)),
                dst: PixelRect::new(dst_xy.0 as i32, dst_xy.1 as i32, dst_size.0, dst_size.1),
                src: UvRect::new(
                    f32::from_bits(uv0.0),
                    f32::from_bits(uv0.1),
                    f32::from_bits(uv1.0),
                    f32::from_bits(uv1.1),
                ),
                alpha,
                z,
            });
        }
    }

    /// Publish one frame. The caller is the single producer.
    pub(crate) fn publish(&self, frame: &CompositeFrame) {
        let mut words = [0_u64; FRAME_WORDS];
        Self::encode(frame, &mut words);
        let start = self.seq.load(Ordering::Relaxed);
        let odd = start.wrapping_add(1);
        self.seq.store(odd, Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Release);
        for (slot, value) in self.words.iter().zip(words.iter()) {
            slot.store(*value, Ordering::Relaxed);
        }
        self.seq.store(odd.wrapping_add(1), Ordering::Release);
    }

    /// Copy the latest published frame into `out`; `false` before the first
    /// publish.
    pub(crate) fn take_latest(&self, out: &mut CompositeFrame) -> bool {
        loop {
            let first = self.seq.load(Ordering::Acquire);
            if first == 0 {
                return false;
            }
            if first & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let mut words = [0_u64; FRAME_WORDS];
            for (slot, value) in self.words.iter().zip(words.iter_mut()) {
                *value = slot.load(Ordering::Relaxed);
            }
            std::sync::atomic::fence(Ordering::Acquire);
            let second = self.seq.load(Ordering::Relaxed);
            if first == second {
                Self::decode(&words, out);
                return true;
            }
            std::hint::spin_loop();
        }
    }
}

const fn pack2(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

const fn unpack2(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

/// Try to composite `source`'s latest frame on the swap chain behind `state`.
///
/// Locks the per-swap-chain state only after a non-empty frame exists; a
/// hidden path never reaches this function.
pub(crate) fn attempt(
    state: &Mutex<PresentState>,
    swap_chain: &IDXGISwapChain1,
    source: Option<&Arc<dyn FrameSource>>,
    frame: &mut CompositeFrame,
) -> CompositeOutcome {
    let Some(source) = source else {
        return CompositeOutcome::Nothing;
    };
    if !source.take_latest(frame) || frame.quad_count() == 0 {
        return CompositeOutcome::Nothing;
    }
    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.is_active() {
        return CompositeOutcome::Nothing;
    }
    match draw_frame(&mut state, swap_chain, frame) {
        Ok(true) => CompositeOutcome::Drew,
        Ok(false) => CompositeOutcome::Nothing,
        Err(error) => {
            tracing::warn!(%error, "present composite failed; calling the original present");
            CompositeOutcome::Failed
        }
    }
}

fn draw_frame(
    state: &mut PresentState,
    swap_chain: &IDXGISwapChain1,
    frame: &CompositeFrame,
) -> Result<bool, String> {
    let device = state.ensure_device()?;
    // SAFETY: the swap chain is a live COM interface passed by the hook.
    let desc = unsafe { swap_chain.GetDesc1() }
        .map_err(|error| format!("swap chain GetDesc1 failed: {error}"))?;
    let width = desc.Width.max(1);
    let height = desc.Height.max(1);
    if state.rtv_heap.is_none()
        || state.format != desc.Format
        || state.width != width
        || state.height != height
        || state.buffer_count != desc.BufferCount.max(2)
    {
        state.stale = true;
    }
    if state.rtv_heap.is_none() || state.stale {
        if let Some(pipeline) = state.pipeline.as_mut() {
            pipeline.drain();
        }
        ensure_render_targets(state, &device, swap_chain, &desc, width, height)?;
        state.stale = false;
    }
    if state.pipeline.is_none() || state.pipeline_format != desc.Format {
        if let Some(pipeline) = state.pipeline.as_mut() {
            pipeline.drain();
        }
        let texture = pipeline::texture_data();
        let made = QuadPipeline::new(&device, desc.Format, texture)?;
        state.pipeline = Some(made);
        state.pipeline_format = desc.Format;
    }
    let index = swap_chain
        .cast::<IDXGISwapChain3>()
        .map(|chain| {
            // SAFETY: `chain` is a live COM interface of this swap chain.
            unsafe { chain.GetCurrentBackBufferIndex() }
        })
        .unwrap_or(0);
    if index >= state.buffer_count {
        return Err(format!(
            "swap chain reported back buffer {index} of {}",
            state.buffer_count
        ));
    }
    // SAFETY: the swap chain is live and `index` is one of its buffers.
    let back_buffer: ID3D12Resource = unsafe { swap_chain.GetBuffer(index) }
        .map_err(|error| format!("swap chain GetBuffer({index}) failed: {error}"))?;
    let rtv = windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: state.rtv_start + index as usize * state.rtv_step as usize,
    };
    let Some(pipeline) = state.pipeline.as_mut() else {
        return Ok(false);
    };
    let queue = state
        .queue
        .as_ref()
        .ok_or_else(|| "command queue already released".to_owned())?;
    pipeline.draw(queue, &back_buffer, rtv, width, height, frame)
}

fn ensure_render_targets(
    state: &mut PresentState,
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    swap_chain: &IDXGISwapChain1,
    desc: &windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_DESC1,
    width: u32,
    height: u32,
) -> Result<(), String> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        D3D12_DESCRIPTOR_HEAP_TYPE_RTV, ID3D12DescriptorHeap,
    };

    let buffer_count = desc.BufferCount.max(2);
    // SAFETY: the device is the live device the queue belongs to and the heap
    // description is a valid local value.
    let heap: ID3D12DescriptorHeap = unsafe {
        device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: buffer_count,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })
            .map_err(|error| format!("CreateDescriptorHeap(RTV) failed: {error}"))?
    };
    // SAFETY: the heap is live and the device is its creator.
    let (start, step) = unsafe {
        (
            heap.GetCPUDescriptorHandleForHeapStart(),
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
        )
    };
    for index in 0..buffer_count {
        // SAFETY: the swap chain is live and `index` is within `buffer_count`.
        let buffer: ID3D12Resource = unsafe { swap_chain.GetBuffer(index) }
            .map_err(|error| format!("swap chain GetBuffer({index}) failed: {error}"))?;
        let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + index as usize * step as usize,
        };
        // SAFETY: the buffer is a live back-buffer resource and the descriptor
        // handle points into the RTV heap created above.
        unsafe {
            device.CreateRenderTargetView(&buffer, None, handle);
        }
    }
    state.rtv_heap = Some(heap);
    state.rtv_start = start.ptr;
    state.rtv_step = step;
    state.buffer_count = buffer_count;
    state.width = width;
    state.height = height;
    state.format = desc.Format;
    state.stale = false;
    Ok(())
}

/// Whether a quad's alpha mode selects the straight-alpha pipeline.
pub(crate) fn alpha_index(alpha: AlphaMode) -> usize {
    match alpha {
        AlphaMode::Premultiplied => 0,
        AlphaMode::Straight => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameSlot, alpha_index};
    use sixm_ui::{
        AlphaMode, CompositeFrame, FrameQuad, MAX_QUADS, PageId, PixelRect, PixelSize,
        TextureToken, UvRect,
    };
    use std::num::NonZeroU64;

    fn sample_frame() -> CompositeFrame {
        let mut frame = CompositeFrame::new(PixelSize::new(1280, 720));
        frame.epoch = 42;
        frame.quads[2] = Some(FrameQuad {
            page: PageId::new(7),
            texture: TextureToken::new(NonZeroU64::new(9).unwrap()),
            dst: PixelRect::new(32, 48, 256, 192),
            src: UvRect::new(0.125, 0.25, 0.875, 0.75),
            alpha: AlphaMode::Straight,
            z: 5,
        });
        frame.quads[MAX_QUADS - 1] = Some(FrameQuad {
            page: PageId::new(3),
            texture: TextureToken::new(NonZeroU64::new(2).unwrap()),
            dst: PixelRect::new(-4, 0, 64, 64),
            src: UvRect::new(0.0, 0.0, 1.0, 1.0),
            alpha: AlphaMode::Premultiplied,
            z: 0,
        });
        frame
    }

    #[test]
    fn single_slot_round_trips_every_frame_field() {
        let slot = FrameSlot::new();
        let mut out = CompositeFrame::default();
        assert!(!slot.take_latest(&mut out));
        let frame = sample_frame();
        slot.publish(&frame);
        assert!(slot.take_latest(&mut out));
        assert_eq!(out.viewport, frame.viewport);
        assert_eq!(out.epoch, frame.epoch);
        for index in 0..MAX_QUADS {
            assert_eq!(out.quads[index], frame.quads[index], "slot {index}");
        }
    }

    #[test]
    fn single_slot_latest_publish_wins_and_never_tears() {
        let slot = std::sync::Arc::new(FrameSlot::new());
        let mut frame = sample_frame();
        slot.publish(&frame);
        for epoch in 1..200_u64 {
            frame.epoch = epoch;
            slot.publish(&frame);
        }
        let mut out = CompositeFrame::default();
        assert!(slot.take_latest(&mut out));
        assert_eq!(out.epoch, 199);
        assert_eq!(out.quads[2], frame.quads[2]);
    }

    #[test]
    fn alpha_modes_map_to_their_pipeline() {
        assert_eq!(alpha_index(AlphaMode::Premultiplied), 0);
        assert_eq!(alpha_index(AlphaMode::Straight), 1);
    }
}
