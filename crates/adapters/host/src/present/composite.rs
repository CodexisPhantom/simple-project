//! The composite command list.
//!
//! One present attempt reads the latest [`CompositeFrame`], sets up the
//! swap chain's back-buffer views on first use or after a resize, records one
//! command list (upload our own textures once, two barriers, one quad per
//! page, the cursor last) and executes it on the queue recorded at swap-chain
//! creation. Every failure path draws nothing and lets the caller run the
//! original `Present` untouched.

use std::sync::{Arc, Mutex, PoisonError};

use sixm_ui::{AlphaMode, CompositeFrame, FrameSource};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::{IDXGISwapChain1, IDXGISwapChain3};
use windows::core::Interface;

use super::pipeline::{self, QuadPipeline};
use super::swap_chain::PresentState;
use super::{count_textures, dev_overlay_on};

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
    let is_empty = |frame: &CompositeFrame| frame.quad_count() == 0 && frame.cursor.is_none();
    let has_frame = source.is_some_and(|it| it.take_latest(frame) && !is_empty(frame));
    // The developer overlay is drawn with no page as well.
    if !has_frame && !dev_overlay_on() {
        return CompositeOutcome::Nothing;
    }
    let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
    if !state.is_active() {
        return CompositeOutcome::Nothing;
    }
    let textures = |state: &PresentState| {
        let pipeline = state.pipeline.as_ref();
        pipeline.map_or_else(Default::default, |it| it.pages.counts())
    };
    let before = textures(&state);
    let drawn = draw_frame(&mut state, swap_chain, frame);
    count_textures(before, textures(&state));
    if let (Some(source), Some(pipeline)) = (source, &state.pipeline) {
        source.drawn(pipeline.drawn_epoch());
    }
    match drawn {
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
        ensure_render_targets(state, &device, swap_chain, &desc, width, height)?;
        state.stale = false;
    }
    if state.pipeline.is_none() || state.pipeline_format != desc.Format {
        if let Some(old) = state.pipeline.take() {
            pipeline::release(old);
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
    use super::alpha_index;
    use sixm_ui::AlphaMode;

    #[test]
    fn alpha_modes_map_to_their_pipeline() {
        assert_eq!(alpha_index(AlphaMode::Premultiplied), 0);
        assert_eq!(alpha_index(AlphaMode::Straight), 1);
    }
}
