//! The detours on a swap chain of the test itself: WARP, and a window that nobody sees.
//! The detours and the frame source are one per process, so this is one test.

use std::num::NonZeroU64;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sixm_ui::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, PageId, PixelRect, PixelSize, TextureToken,
    UvRect,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE, D3D12CreateDevice, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_PRESENT_PARAMETERS,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIFactory4, IDXGIOutput, IDXGISwapChain1,
    IDXGISwapChain3,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{IUnknown, Interface, w};

use super::super::swap_chain::{PresentState, WindowFacts};
use super::super::{
    CREATE_INSTALLED, CREATE_ORIGINAL, PRESENT_INSTALLED, REGISTRY, attach_frame_source,
    install_create_detour, install_present_detours, set_overlay_visible,
};

#[derive(Default)]
struct Source(Mutex<Vec<PixelSize>>);

impl FrameSource for Source {
    fn take_latest(&self, out: &mut CompositeFrame) -> bool {
        *out = CompositeFrame::new(PixelSize::new(640, 480));
        out.quads[0] = Some(FrameQuad {
            page: PageId::new(1),
            texture: TextureToken::new(NonZeroU64::MIN),
            dst: PixelRect::new(32, 32, 64, 64),
            src: UvRect::new(0.0, 0.0, 1.0, 1.0),
            alpha: AlphaMode::Straight,
            z: 0,
        });
        true
    }

    fn resized(&self, size: PixelSize) {
        self.0.lock().expect("sizes").push(size);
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
    set_overlay_visible(true);
    // The first swap chain brings the other detours.
    let (window, chain) = gpu.chain();
    assert!(*PRESENT_INSTALLED.lock().expect("the flag"));
    // A window that is not shown is not the game's.
    present(&chain);
    let shown = WindowFacts::game_for_test(640, 480);
    let _ = REGISTRY.apply_window(chain.as_raw() as usize, window.0 as usize, shown);
    let state = state_of(&chain);

    // No frame source.
    present(&chain);
    assert!(lock(&state).rtv_heap.is_none());

    let source = Arc::new(Source::default());
    attach_frame_source(source.clone()).expect("the first source");
    // Drawn.
    present(&chain);
    assert!(lock(&state).pipeline.is_some());
    // SAFETY: `chain` is live.
    unsafe {
        let parameters = DXGI_PRESENT_PARAMETERS::default();
        chain
            .Present1(0, DXGI_PRESENT(0), &parameters)
            .ok()
            .expect("presented");
    }

    // A resize: one report, and a stale state until the next present.
    gpu.flush();
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    // SAFETY: nothing holds a back buffer.
    unsafe { chain.ResizeBuffers(2, 320, 240, format, DXGI_SWAP_CHAIN_FLAG(0)) }.expect("resized");
    assert_eq!(*source.0.lock().expect("sizes"), [PixelSize::new(320, 240)]);
    assert!(lock(&state).stale);
    present(&chain);
    assert!(!lock(&state).stale);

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
    assert_eq!(source.0.lock().expect("sizes").len(), 2);
    present(&chain);

    // A composite that fails.
    let queue = lock(&state).queue.take();
    present(&chain);
    lock(&state).queue = queue;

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

    set_overlay_visible(false);
    drop(other);
    // SAFETY: the windows were made above.
    unsafe {
        DestroyWindow(window).expect("closed");
        DestroyWindow(other_window).expect("closed");
    }
}
