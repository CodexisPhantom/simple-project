//! The detours on a swap chain of the test itself: WARP, and a window that nobody sees.
//! The detours and the frame source are one per process, and WARP has one device, so this is one test.

use std::mem::ManuallyDrop;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sixm_game_api::Frame;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, MonotonicUs, SystemClock};
use sixm_ui::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, PageId, Paint, PixelRect, PixelSize,
    TextureToken, UvRect,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12CommandAllocator, ID3D12CommandList,
    ID3D12CommandQueue, ID3D12Device, ID3D12Device5, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_PRESENT_PARAMETERS, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIAdapter, IDXGIFactory4, IDXGIOutput, IDXGISwapChain1, IDXGISwapChain3,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{IUnknown, Interface, w};

use super::super::composite::{self, CompositeOutcome};
use super::super::pipeline;
use super::super::swap_chain::{PresentState, WindowFacts};
use super::super::{
    CREATE_INSTALLED, CREATE_ORIGINAL, PRESENT_INSTALLED, REGISTRY, attach_frame_source,
    game_adapter, init_spike_overlay, install_create_detour, install_present_detours,
    measure_presents,
};
use super::maker::{COLOUR, Maker, SIDE};
use crate::metrics;
use crate::tick::FrameCost;

const EPOCH: u64 = 9;

/// The system's clock, and how often it was read.
#[derive(Default)]
struct Reads(AtomicU64);

impl Clock for Reads {
    fn monotonic_us(&self) -> MonotonicUs {
        self.0.fetch_add(1, Ordering::Relaxed);
        SystemClock.monotonic_us()
    }

    fn unix_ms(&self) -> i64 {
        SystemClock.unix_ms()
    }
}

/// The test picture at (32, 32) and the cursor at (200, 100), while it is switched on.
#[derive(Default)]
struct Source {
    is_shown: AtomicBool,
    sizes: Mutex<Vec<PixelSize>>,
    /// What the present thread reports as drawn.
    drawn: AtomicU64,
    /// Handles of textures to draw side by side in place of the test picture.
    handles: Mutex<Vec<u32>>,
}

impl FrameSource for Source {
    fn has_content(&self) -> bool {
        self.is_shown.load(Ordering::Relaxed)
    }

    fn take_latest(&self, out: &mut CompositeFrame) -> bool {
        *out = CompositeFrame::new(PixelSize::new(640, 480));
        out.quads[0] = Some(FrameQuad {
            page: PageId::new(1),
            paint: Paint {
                texture: TextureToken::new(NonZeroU64::MIN),
                handle: 0,
                number: 0,
            },
            dst: PixelRect::new(32, 32, 64, 64),
            src: UvRect::new(0.0, 0.0, 1.0, 1.0),
            alpha: AlphaMode::Straight,
            z: 0,
        });
        out.cursor = Some((200, 100));
        out.epoch = EPOCH;
        let handles = self.handles.lock().expect("handles");
        for (index, &handle) in (0_u32..).zip(handles.iter()) {
            out.quads[index as usize] = Some(FrameQuad {
                page: PageId::new(index + 1),
                paint: Paint {
                    texture: TextureToken::from_u64(u64::from(index) + 2).expect("not zero"),
                    handle,
                    number: 1,
                },
                dst: PixelRect::new(32 + 96 * index as i32, 160, SIDE, SIDE),
                src: UvRect::new(0.0, 0.0, 1.0, 1.0),
                alpha: AlphaMode::Premultiplied,
                z: 0,
            });
        }
        true
    }

    fn drawn(&self, epoch: u64) {
        self.drawn.fetch_max(epoch, Ordering::Relaxed);
    }

    fn resized(&self, size: PixelSize) {
        self.sizes.lock().expect("sizes").push(size);
    }
}

struct Gpu {
    factory: IDXGIFactory4,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

impl Gpu {
    fn new() -> Self {
        // SAFETY: plain creation calls with valid out pointers.
        unsafe {
            let factory: IDXGIFactory4 =
                CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let queue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .expect("a queue");
            Self {
                factory,
                device,
                queue,
            }
        }
    }

    /// A window that is not shown, and a swap chain on it.
    fn chain(&self) -> (HWND, IDXGISwapChain1) {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 640,
            Height: 480,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        // SAFETY: a window of the system's own class, and a swap chain on it.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("sixm present test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )
            .expect("a window");
            let chain = self
                .factory
                .CreateSwapChainForHwnd(&self.queue, window, &desc, None, None::<&IDXGIOutput>)
                .expect("a swap chain");
            (window, chain)
        }
    }

    /// A swap chain for composition, on no window.
    fn composition_chain(&self) -> IDXGISwapChain1 {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 640,
            Height: 480,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        // SAFETY: a plain creation call on our own queue.
        unsafe {
            self.factory
                .CreateSwapChainForComposition(&self.queue, &desc, None::<&IDXGIOutput>)
                .expect("a composition swap chain")
        }
    }

    /// The back buffer that is presented next, as rows of RGBA.
    fn read_back(&self, chain: &IDXGISwapChain1) -> Picture {
        let chain3: IDXGISwapChain3 = chain.cast().expect("IDXGISwapChain3");
        // SAFETY: the chain is live, the buffer is copied and left as it was, and the copy is
        // waited for before it is mapped.
        unsafe {
            let index = chain3.GetCurrentBackBufferIndex();
            let buffer: ID3D12Resource = chain.GetBuffer(index).expect("a back buffer");
            let desc = chain.GetDesc1().expect("a description");
            let pitch = (desc.Width * 4).next_multiple_of(256);
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            };
            let size = u64::from(pitch) * u64::from(desc.Height);
            let linear = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_UNKNOWN,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut copy: Option<ID3D12Resource> = None;
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &linear,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut copy,
                )
                .expect("a buffer");
            let copy = copy.expect("a buffer");
            let allocator: ID3D12CommandAllocator = self
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("an allocator");
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("a list");
            list.ResourceBarrier(&[barrier(
                &buffer,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(std::ptr::read(&buffer))),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: ManuallyDrop::new(Some(std::ptr::read(&copy))),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: desc.Format,
                            Width: desc.Width,
                            Height: desc.Height,
                            Depth: 1,
                            RowPitch: pitch,
                        },
                    },
                },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[barrier(
                &buffer,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_PRESENT,
            )]);
            list.Close().expect("closed");
            let list: ID3D12CommandList = list.cast().expect("a list");
            self.queue.ExecuteCommandLists(&[Some(list)]);
            self.flush();
            let mut mapped = std::ptr::null_mut();
            copy.Map(0, None, Some(&mut mapped)).expect("mapped");
            let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), size as usize).to_vec();
            copy.Unmap(0, None);
            Picture {
                bytes,
                pitch: pitch as usize,
            }
        }
    }

    /// What a game does before it resizes: waits for its queue.
    fn flush(&self) {
        // SAFETY: the fence and the queue are live.
        unsafe {
            let fence: ID3D12Fence = self
                .device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("a fence");
            self.queue.Signal(&fence, 1).expect("signalled");
            let start = Instant::now();
            while fence.GetCompletedValue() < 1 {
                assert!(start.elapsed() < Duration::from_secs(10), "the queue hangs");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

struct Picture {
    bytes: Vec<u8>,
    pitch: usize,
}

impl Picture {
    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        let at = y * self.pitch + x * 4;
        self.bytes[at..at + 4].try_into().expect("four bytes")
    }
}

fn barrier(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: the caller keeps `resource` alive while the barrier is recorded.
                pResource: ManuallyDrop::new(Some(unsafe { std::ptr::read(resource) })),
                Subresource: 0,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    }
}

/// The developer overlay is drawn with no page at all, and only where its panel is.
#[cfg(feature = "dev-tools")]
fn developer_overlay(
    gpu: &Gpu,
    state: &Arc<Mutex<PresentState>>,
    chain: &IDXGISwapChain1,
    source: &Source,
) {
    source.is_shown.store(false, Ordering::Relaxed);
    super::super::dev_tools::set_enabled(true);
    gpu.flush();
    let before = gpu.read_back(chain);
    let mut frame = CompositeFrame::default();
    // Twice: the second list takes the buffer of the first.
    for _ in 0..2 {
        let outcome = composite::attempt(state, chain, None, &mut frame);
        assert_eq!(outcome, CompositeOutcome::Drew);
        gpu.flush();
    }
    let after = gpu.read_back(chain);
    let has_text = (0..200).any(|x| {
        (0..40).any(|y| {
            let [red, green, blue, _] = after.at(x, y);
            after.at(x, y) != before.at(x, y) && red.min(green).min(blue) >= 100
        })
    });
    assert!(has_text, "no glyph on the panel");
    assert_eq!(after.at(398, 298), before.at(398, 298));
    present(chain);
    gpu.flush();
    super::super::dev_tools::set_enabled(false);
    source.is_shown.store(true, Ordering::Relaxed);
}

/// Presents, and fails if DXGI did not get the call.
fn present(chain: &IDXGISwapChain1) {
    // SAFETY: `chain` is live.
    unsafe {
        let before = chain.GetLastPresentCount().expect("a count");
        chain.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
        assert_eq!(chain.GetLastPresentCount().expect("a count"), before + 1);
    }
}

fn state_of(chain: &IDXGISwapChain1) -> Arc<Mutex<PresentState>> {
    REGISTRY
        .state_for(chain.as_raw() as usize)
        .expect("a game swap chain")
}

fn lock(state: &Mutex<PresentState>) -> std::sync::MutexGuard<'_, PresentState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn the_original_is_called_on_every_path_and_a_dead_swap_chain_is_let_go() {
    // Its swap chains set the game's window, which the input's tests set too.
    let _input = crate::input::TEST_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    // Nothing to install from: the flag stays clear.
    assert!(install_present_detours(std::ptr::null_mut()).is_err());
    assert!(!*PRESENT_INSTALLED.lock().expect("the flag"));

    // The creation detour goes in before any device exists, once.
    install_create_detour().expect("the detour of CreateSwapChainForHwnd installs");
    assert!(CREATE_INSTALLED.load(Ordering::SeqCst));
    assert!(CREATE_ORIGINAL.load(Ordering::Acquire) != 0);
    assert!(matches!(
        install_create_detour(),
        Err(crate::Error::Unavailable(_))
    ));

    let gpu = Gpu::new();
    // The first swap chain brings the other detours.
    let (window, chain) = gpu.chain();
    assert!(*PRESENT_INSTALLED.lock().expect("the flag"));
    // The browser makes its textures on the adapter of the device that was seen.
    // SAFETY: the device is live.
    let luid = unsafe { gpu.device.GetAdapterLuid() };
    let luid = (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart);
    assert_eq!(game_adapter(), Some(luid));
    // A window that is not shown is not the game's.
    present(&chain);
    let shown = WindowFacts::game_for_test(640, 480);
    let _ = REGISTRY.apply_window(chain.as_raw() as usize, window.0 as usize, shown);
    let state = state_of(&chain);

    // No frame source.
    present(&chain);
    assert!(lock(&state).rtv_heap.is_none());

    // After a normal start the one place for a source is free.
    init_spike_overlay().expect("started");
    let source = Arc::new(Source::default());
    attach_frame_source(source.clone()).expect("the first source");
    // The swap chain was there before the source, which hears its size all the same.
    assert_eq!(
        *source.sizes.lock().expect("sizes"),
        [PixelSize::new(640, 480)]
    );
    let reads = Arc::new(Reads::default());
    let cost = FrameCost::register(&Registry::new(), reads.clone()).expect("registered");
    let cost = Arc::new(cost);
    measure_presents(cost.clone());

    // Nothing to see: the device is not called, so nothing is made, no list is recorded and no
    // clock is read.
    for _ in 0..1_000 {
        present(&chain);
    }
    assert!(lock(&state).rtv_heap.is_none() && lock(&state).pipeline.is_none());
    assert_eq!((cost.presented(), reads.0.load(Ordering::Relaxed)), (0, 0));

    // Drawn.
    source.is_shown.store(true, Ordering::Relaxed);
    present(&chain);
    assert!(lock(&state).pipeline.is_some());
    assert_eq!(cost.presented(), 1);
    // SAFETY: `chain` is live.
    unsafe {
        let parameters = DXGI_PRESENT_PARAMETERS::default();
        chain
            .Present1(0, DXGI_PRESENT(0), &parameters)
            .ok()
            .expect("presented");
    }
    assert_eq!(cost.presented(), 2);

    // A resize: one report, and a stale state until the next present.
    gpu.flush();
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    // SAFETY: nothing holds a back buffer.
    unsafe { chain.ResizeBuffers(2, 320, 240, format, DXGI_SWAP_CHAIN_FLAG(0)) }.expect("resized");
    assert_eq!(
        source.sizes.lock().expect("sizes")[1..],
        [PixelSize::new(320, 240)]
    );
    assert!(lock(&state).stale);
    present(&chain);
    assert!(!lock(&state).stale);
    // The GPU had run the lists before the resize, which this present saw.
    assert_eq!(source.drawn.load(Ordering::Relaxed), EPOCH);

    gpu.flush();
    let chain3: IDXGISwapChain3 = chain.cast().expect("IDXGISwapChain3");
    let queue: IUnknown = gpu.queue.cast().expect("IUnknown");
    let queues = [Some(queue.clone()), Some(queue)];
    let nodes = [1u32, 1];
    // SAFETY: one node mask and one queue for each of the two buffers.
    unsafe {
        chain3.ResizeBuffers1(
            2,
            400,
            300,
            format,
            DXGI_SWAP_CHAIN_FLAG(0),
            nodes.as_ptr(),
            queues.as_ptr(),
        )
    }
    .expect("resized");
    drop(chain3);
    assert_eq!(source.sizes.lock().expect("sizes").len(), 3);
    present(&chain);

    // What is drawn, read before it is presented.
    let drawn: Arc<dyn FrameSource> = source.clone();
    let mut frame = CompositeFrame::default();
    let before = gpu.read_back(&chain);
    let outcome = composite::attempt(&state, &chain, Some(&drawn), &mut frame);
    assert_eq!(outcome, CompositeOutcome::Drew);
    let after = gpu.read_back(&chain);
    // The first pixel of the test picture, one to one.
    assert_eq!(after.at(32, 32), [255, 80, 0, 255]);
    // The tip of the cursor is black, and it is white inside.
    assert_eq!(after.at(200, 100), [0, 0, 0, 255]);
    assert_eq!(after.at(201, 102), [255, 255, 255, 255]);
    for (x, y) in [(31, 32), (96, 96), (211, 100), (300, 50)] {
        assert_eq!(after.at(x, y), before.at(x, y), "({x}, {y}) is not ours");
    }

    // What another process shares: its picture is drawn, what is no picture of a page is not, and
    // neither is asked for again.
    let maker = Maker::start();
    let [picture, float] = maker.handles;
    let no_handle = 0x7fff_fff0;
    *source.handles.lock().expect("handles") = vec![picture, float, no_handle];
    let counts = || {
        let state = lock(&state);
        state.pipeline.as_ref().expect("a pipeline").pages.counts()
    };
    let before = gpu.read_back(&chain);
    for _ in 0..2 {
        let outcome = composite::attempt(&state, &chain, Some(&drawn), &mut frame);
        assert_eq!(outcome, CompositeOutcome::Drew);
        gpu.flush();
    }
    let after = gpu.read_back(&chain);
    let [blue, green, red, alpha] = COLOUR;
    assert_eq!(after.at(40, 170), [red, green, blue, alpha]);
    for x in [136, 232] {
        assert_eq!(after.at(x, 170), before.at(x, 170), "nothing at {x}");
    }
    assert_eq!((counts().opens, counts().refusals), (1, 2));

    // A resize lets the pictures go, and the next frame opens what it shows once.
    gpu.flush();
    // SAFETY: nothing holds a back buffer.
    unsafe { chain.ResizeBuffers(2, 400, 300, format, DXGI_SWAP_CHAIN_FLAG(0)) }.expect("resized");
    for _ in 0..2 {
        present(&chain);
        gpu.flush();
    }
    assert_eq!((counts().opens, counts().refusals), (2, 4));
    source.handles.lock().expect("handles").clear();

    #[cfg(feature = "dev-tools")]
    developer_overlay(&gpu, &state, &chain, &source);

    // A composite that fails.
    let queue = lock(&state).queue.take();
    present(&chain);
    lock(&state).queue = queue;

    // A composition swap chain, which a layer shows its splash screen with, is not the game's:
    // it goes through the same Present detour and is let through.
    let splash = gpu.composition_chain();
    let tracked = REGISTRY.tracked();
    present(&splash);
    assert!(REGISTRY.state_for(splash.as_raw() as usize).is_none());
    assert_eq!(REGISTRY.tracked(), tracked);
    gpu.flush();
    drop(splash);

    // A swap chain destroyed without a word to us goes at the next present.
    let (other_window, other) = gpu.chain();
    let _ = REGISTRY.apply_window(other.as_raw() as usize, other_window.0 as usize, shown);
    assert_eq!(REGISTRY.tracked(), 2);
    assert!(!lock(&state).is_gone());
    gpu.flush();
    drop(chain);
    present(&other);
    assert_eq!(REGISTRY.tracked(), 1);
    assert!(lock(&state).retired);

    // The present above may still be running. Once the device is removed, nothing waits for it
    // when its swap chain goes, and WARP then reads buffers that are freed.
    gpu.flush();

    // A lost device: the composite fails and counts it, and the original Present runs and says so.
    let device: ID3D12Device5 = gpu.device.cast().expect("ID3D12Device5");
    // SAFETY: the device is our own.
    unsafe { device.RemoveDevice() };
    let other_state = state_of(&other);
    let outcome = composite::attempt(&other_state, &other, Some(&drawn), &mut frame);
    assert_eq!(outcome, CompositeOutcome::Failed);
    let failures = metrics::window().counters_snapshot().composite_failures;
    // SAFETY: `other` is live.
    let result = unsafe { other.Present(0, DXGI_PRESENT(0)) };
    assert!(
        result == DXGI_ERROR_DEVICE_REMOVED || result == DXGI_ERROR_DEVICE_RESET,
        "{result:?}"
    );
    assert!(metrics::window().counters_snapshot().composite_failures > failures);

    // What we drew with is kept: a removed device's fence does not say that it was run.
    let parked = pipeline::parked();
    lock(&other_state).retire();
    assert_eq!(pipeline::parked(), parked + 1);

    source.is_shown.store(false, Ordering::Relaxed);
    drop(other);
    // SAFETY: the windows were made above.
    unsafe {
        DestroyWindow(window).expect("closed");
        DestroyWindow(other_window).expect("closed");
    }
}
