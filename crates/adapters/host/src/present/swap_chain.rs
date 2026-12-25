//! Per-swap-chain state, the game-window predicate and the registry.
//!
//! A real DXGI swap chain is tracked by `(swap chain, command queue, hwnd)`.
//! Only a swap chain whose window passes [`is_game_window`] is registered and
//! presented to; auxiliary swap chains (tool windows, tiny overlays, foreign
//! process windows) are ignored and call through untouched.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
#[cfg(test)]
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIObject;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClientRect, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindowVisible,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{GUID, IUnknown, Interface};

use super::pipeline::{self, QuadPipeline};

/// The private data of a swap chain under which it holds our fence.
const ALIVE: GUID = GUID::from_u128(0x6f1d_6f1e_9a57_4a0e_b7d5_5158_4d50_0146);

/// Smallest client area a window not known to be the title's must have.
pub(crate) const MIN_GAME_CLIENT: (i32, i32) = (320, 200);

/// The window facts the predicate needs; a plain copy keeps the rule testable
/// without a Win32 window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowFacts {
    pub(crate) belongs_to_process: bool,
    pub(crate) visible: bool,
    pub(crate) ex_style: u32,
    pub(crate) client_width: i32,
    pub(crate) client_height: i32,
}

impl WindowFacts {
    /// A plausible game window used by registry tests.
    #[cfg(test)]
    pub(crate) fn game_for_test(width: i32, height: i32) -> Self {
        Self {
            belongs_to_process: true,
            visible: true,
            ex_style: 0,
            client_width: width,
            client_height: height,
        }
    }
}

/// The permanent creation filter: same process and no auxiliary overlay
/// extended style. Visibility and client size are checked separately because a
/// game window can still be hidden or unsized when its swap chain is created.
pub(crate) fn is_candidate_window(facts: WindowFacts) -> bool {
    facts.belongs_to_process
        && facts.ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) == 0
}

/// The game-window predicate: in this process, visible, not a tool/overlay
/// window and at least `MIN_GAME_CLIENT`. The layer's own auxiliary swap
/// chains fail one of these tests and are ignored.
pub(crate) fn is_game_window(facts: WindowFacts) -> bool {
    is_candidate_window(facts)
        && facts.visible
        && facts.client_width >= MIN_GAME_CLIENT.0
        && facts.client_height >= MIN_GAME_CLIENT.1
}

/// Read the Win32 facts for `hwnd`; a destroyed or foreign handle returns a
/// record the predicate rejects.
pub(crate) fn probe_window(hwnd: HWND) -> WindowFacts {
    let mut process = 0_u32;
    // SAFETY: `hwnd` is a window handle supplied by DXGI and `process` is a
    // valid output pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut process));
    }
    // SAFETY: the Win32 calls inspect the handle and write to valid locals.
    let (visible, ex_style, client_width, client_height) = unsafe {
        let mut rect = RECT::default();
        let client_ok = GetClientRect(hwnd, &mut rect).is_ok();
        (
            IsWindowVisible(hwnd).as_bool(),
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            if client_ok { rect.right - rect.left } else { 0 },
            if client_ok { rect.bottom - rect.top } else { 0 },
        )
    };
    WindowFacts {
        // SAFETY: GetCurrentProcessId has no preconditions.
        belongs_to_process: process == unsafe { GetCurrentProcessId() },
        visible,
        ex_style,
        client_width,
        client_height,
    }
}

/// The registry key of one real swap chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SwapChainKey {
    pub(crate) swap_chain: usize,
    pub(crate) command_queue: usize,
    pub(crate) hwnd: usize,
}

impl SwapChainKey {
    pub(crate) const fn new(swap_chain: usize, command_queue: usize, hwnd: usize) -> Self {
        Self {
            swap_chain,
            command_queue,
            hwnd,
        }
    }
}

/// One swap chain's mutable D3D12 state, behind its own mutex.
pub(crate) struct PresentState {
    pub(crate) key: SwapChainKey,
    pub(crate) queue: Option<ID3D12CommandQueue>,
    pub(crate) device: Option<ID3D12Device>,
    pub(crate) format: DXGI_FORMAT,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) buffer_count: u32,
    pub(crate) rtv_heap: Option<ID3D12DescriptorHeap>,
    pub(crate) rtv_start: usize,
    pub(crate) rtv_step: u32,
    pub(crate) pipeline: Option<QuadPipeline>,
    pub(crate) pipeline_format: DXGI_FORMAT,
    pub(crate) stale: bool,
    pub(crate) retired: bool,
    /// Held by the swap chain too, until it is destroyed.
    alive: Option<ID3D12Fence>,
}

impl Drop for PresentState {
    fn drop(&mut self) {
        if let Some(pipeline) = self.pipeline.take() {
            pipeline::release(pipeline);
        }
    }
}

impl PresentState {
    pub(crate) fn new(
        key: SwapChainKey,
        queue: ID3D12CommandQueue,
        format: DXGI_FORMAT,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            key,
            queue: Some(queue),
            device: None,
            format,
            width,
            height,
            buffer_count: 0,
            rtv_heap: None,
            rtv_start: 0,
            rtv_step: 0,
            pipeline: None,
            pipeline_format: format,
            stale: true,
            retired: false,
            alive: None,
        }
    }

    /// Gives the swap chain a fence of ours to hold. It lets go of it when it is destroyed, which
    /// no detour of ours sees. We hold nothing of the chain itself, so that the game can make a
    /// new one for its window.
    pub(crate) fn watch(&mut self, chain: &IDXGIObject) -> Result<(), String> {
        let device = self.ensure_device()?;
        // SAFETY: `device` is live.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }
            .map_err(|error| format!("CreateFence failed: {error}"))?;
        // SAFETY: `chain` and `fence` are live, and DXGI takes its own reference.
        unsafe { chain.SetPrivateDataInterface(&ALIVE, &fence) }
            .map_err(|error| format!("SetPrivateDataInterface failed: {error}"))?;
        self.alive = Some(fence);
        Ok(())
    }

    /// Whether the swap chain is destroyed: ours is the last reference to the fence.
    pub(crate) fn is_gone(&self) -> bool {
        let Some(fence) = &self.alive else {
            return false;
        };
        let raw = fence.as_raw();
        // SAFETY: `raw` is the live fence, borrowed as its `IUnknown` base.
        let Some(unknown) = (unsafe { IUnknown::from_raw_borrowed(&raw) }) else {
            return false;
        };
        let count = Interface::vtable(unknown);
        // SAFETY: a reference is added and released again, so the count is read and left as it is.
        unsafe {
            (count.AddRef)(raw);
            (count.Release)(raw) == 1
        }
    }

    /// Resolve and cache the device the queue belongs to.
    pub(crate) fn ensure_device(&mut self) -> Result<ID3D12Device, String> {
        if let Some(device) = &self.device {
            return Ok(device.clone());
        }
        let queue = self
            .queue
            .as_ref()
            .ok_or_else(|| "command queue already released".to_owned())?;
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: `queue` is a live command queue; `GetDevice` writes an
        // owned device interface into the out parameter.
        unsafe {
            queue
                .GetDevice(&mut device)
                .map_err(|error| format!("command queue GetDevice failed: {error}"))?;
        }
        let device = device.ok_or_else(|| "command queue returned no device".to_owned())?;
        self.device = Some(device.clone());
        Ok(device)
    }

    /// Drop the back-buffer views before or after a resize; only `rtv_heap` holds them, and a
    /// CPU descriptor heap may go while the GPU works. The pipeline stays for the next present
    /// unless the format changed.
    pub(crate) fn mark_stale(&mut self) {
        self.rtv_heap = None;
        self.rtv_start = 0;
        self.rtv_step = 0;
        self.stale = true;
        // The pictures of pages have the old size.
        if let Some(pipeline) = &mut self.pipeline {
            pipeline.drop_pictures();
        }
    }

    /// Permanently retire this swap chain state: let go of the pipeline and release the old
    /// device and queue interfaces.
    pub(crate) fn retire(&mut self) {
        self.mark_stale();
        if let Some(pipeline) = self.pipeline.take() {
            pipeline::release(pipeline);
        }
        self.queue = None;
        self.device = None;
        self.alive = None;
        self.retired = true;
    }

    /// Whether the composite may still draw on this state.
    pub(crate) fn is_active(&self) -> bool {
        !self.retired
    }

    #[cfg(test)]
    fn fake_for_test(key: SwapChainKey) -> Self {
        Self {
            key,
            queue: None,
            device: None,
            format: DXGI_FORMAT_R8G8B8A8_UNORM,
            width: 0,
            height: 0,
            buffer_count: 0,
            rtv_heap: None,
            rtv_start: 0,
            rtv_step: 0,
            pipeline: None,
            pipeline_format: DXGI_FORMAT_R8G8B8A8_UNORM,
            stale: true,
            retired: false,
            alive: None,
        }
    }
}

struct Entry {
    key: SwapChainKey,
    window: WindowFacts,
    state: Option<Arc<Mutex<PresentState>>>,
    retired: bool,
}

impl Entry {
    fn is_game(&self) -> bool {
        !self.retired && is_game_window(self.window)
    }

    fn is_candidate(&self) -> bool {
        !self.retired && is_candidate_window(self.window)
    }
}

struct RegistryInner {
    entries: Vec<Entry>,
}

/// The per-swap-chain registry. The lock is uncontended in the steady state
/// (one present thread and rarely a creation or resize), and held only for
/// the vector scan or insert, never across a D3D call.
pub(crate) struct Registry {
    inner: Mutex<RegistryInner>,
}

impl Registry {
    pub(crate) const fn new() -> Self {
        Self {
            inner: Mutex::new(RegistryInner {
                entries: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, RegistryInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Register `state` for a game window, retiring any older state registered
    /// for the same window. Returns the retired old state handles.
    pub(crate) fn register(
        &self,
        key: SwapChainKey,
        window: WindowFacts,
        state: Arc<Mutex<PresentState>>,
    ) -> Vec<Arc<Mutex<PresentState>>> {
        let retired = {
            let mut inner = self.lock();
            let mut retired = Vec::new();
            for entry in &mut inner.entries {
                if !entry.retired && entry.key.hwnd == key.hwnd {
                    if let Some(old) = entry.state.take() {
                        retired.push(old);
                    }
                    entry.retired = true;
                }
            }
            inner.entries.retain(|entry| !entry.retired);
            inner.entries.push(Entry {
                key,
                window,
                state: Some(state),
                retired: false,
            });
            retired
        };
        for old in &retired {
            old.lock().unwrap_or_else(PoisonError::into_inner).retire();
        }
        retired
    }

    /// Retires the states whose swap chain is destroyed.
    pub(crate) fn reap(&self) {
        let is_gone = |entry: &mut Entry| {
            let state = entry.state.as_ref();
            // One that is being drawn on is not gone.
            state.is_some_and(|state| state.try_lock().is_ok_and(|state| state.is_gone()))
        };
        let gone: Vec<Entry> = self.lock().entries.extract_if(.., is_gone).collect();
        for state in gone.iter().filter_map(|entry| entry.state.as_ref()) {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            tracing::info!(
                swap_chain = state.key.swap_chain,
                "a swap chain was destroyed"
            );
            state.retire();
        }
    }

    /// The swap chains whose state is held.
    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        let inner = self.lock();
        inner.entries.iter().filter(|it| it.state.is_some()).count()
    }

    /// The active state for `swap_chain`, if it is a game swap chain.
    pub(crate) fn state_for(&self, swap_chain: usize) -> Option<Arc<Mutex<PresentState>>> {
        let inner = self.lock();
        inner
            .entries
            .iter()
            .rev()
            .find(|entry| entry.is_game() && entry.key.swap_chain == swap_chain)
            .and_then(|entry| entry.state.clone())
    }

    /// The active state for `swap_chain` at present time. A same-process,
    /// non-excluded candidate that was hidden or too small at creation is
    /// re-probed through `probe` until it passes the game-window predicate.
    pub(crate) fn state_for_present<F>(
        &self,
        swap_chain: usize,
        probe: F,
    ) -> Option<Arc<Mutex<PresentState>>>
    where
        F: FnOnce(HWND) -> WindowFacts,
    {
        let unconfirmed_hwnd = {
            let inner = self.lock();
            if let Some(entry) = inner
                .entries
                .iter()
                .rev()
                .find(|entry| entry.is_game() && entry.key.swap_chain == swap_chain)
            {
                return entry.state.clone();
            }
            inner
                .entries
                .iter()
                .rev()
                .find(|entry| entry.is_candidate() && entry.key.swap_chain == swap_chain)
                .map(|entry| entry.key.hwnd)
        }?;
        let window = probe(HWND(unconfirmed_hwnd as *mut std::ffi::c_void));
        self.apply_window(swap_chain, unconfirmed_hwnd, window)
    }

    pub(super) fn apply_window(
        &self,
        swap_chain: usize,
        hwnd: usize,
        window: WindowFacts,
    ) -> Option<Arc<Mutex<PresentState>>> {
        let mut inner = self.lock();
        let entry = inner.entries.iter_mut().rev().find(|entry| {
            !entry.retired && entry.key.swap_chain == swap_chain && entry.key.hwnd == hwnd
        })?;
        entry.window = window;
        entry.is_game().then(|| entry.state.clone()).flatten()
    }

    /// Retire one swap chain (for example when its window is replaced). The
    /// state drops its views and pipeline and is not acted on again.
    #[cfg(test)]
    pub(crate) fn retire_swap_chain(&self, swap_chain: usize) {
        let mut inner = self.lock();
        for entry in &mut inner.entries {
            if !entry.retired && entry.key.swap_chain == swap_chain {
                if let Some(state) = entry.state.take() {
                    state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .retire();
                }
                entry.retired = true;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn register_fake(&self, key: SwapChainKey, window: WindowFacts) {
        let mut inner = self.lock();
        inner.entries.push(Entry {
            key,
            window,
            state: Some(Arc::new(Mutex::new(PresentState::fake_for_test(key)))),
            retired: false,
        });
    }

    #[cfg(test)]
    pub(crate) fn game_swap_chains(&self) -> Vec<SwapChainKey> {
        let inner = self.lock();
        inner
            .entries
            .iter()
            .filter(|entry| entry.is_game())
            .map(|entry| entry.key)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn acts_on(&self, swap_chain: usize) -> bool {
        let inner = self.lock();
        inner
            .entries
            .iter()
            .any(|entry| entry.is_game() && entry.key.swap_chain == swap_chain)
    }
}

#[cfg(test)]
mod tests {
    use super::{PresentState, Registry, SwapChainKey, WindowFacts};
    use std::sync::{Arc, Mutex, PoisonError};
    use windows::Win32::UI::WindowsAndMessaging::{
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    };

    #[test]
    fn register_retires_the_replaced_hwnd_state() {
        let registry = Registry::new();
        let game = WindowFacts::game_for_test(1920, 1080);
        registry.register_fake(SwapChainKey::new(7, 1, 100), game);
        let old_state = registry.state_for(7).expect("old game state");
        let new_key = SwapChainKey::new(8, 1, 100);
        let new_state = Arc::new(Mutex::new(PresentState::fake_for_test(new_key)));
        let retired = registry.register(new_key, game, new_state);
        assert_eq!(retired.len(), 1);
        assert!(
            old_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retired
        );
        assert!(registry.state_for(7).is_none());
        assert!(registry.state_for(8).is_some());
    }

    #[test]
    fn registry_retires_old_entries_when_retired() {
        let registry = Registry::new();
        let game = WindowFacts::game_for_test(1920, 1080);
        let key = SwapChainKey::new(7, 1, 100);
        registry.register_fake(key, game);
        assert!(registry.acts_on(7));
        registry.retire_swap_chain(7);
        assert!(!registry.acts_on(7));
        assert!(registry.game_swap_chains().is_empty());
    }

    #[test]
    fn registry_keeps_only_the_game_window_among_fixtures() {
        let registry = Registry::new();
        let game = WindowFacts::game_for_test(1920, 1080);
        let aux = WindowFacts {
            ex_style: WS_EX_TOOLWINDOW.0,
            ..game
        };
        registry.register_fake(SwapChainKey::new(1, 1, 10), game);
        registry.register_fake(SwapChainKey::new(2, 1, 11), aux);
        assert_eq!(
            registry.game_swap_chains(),
            vec![SwapChainKey::new(1, 1, 10)]
        );
    }

    #[test]
    fn hidden_candidate_is_reprobed_until_it_becomes_the_game_window() {
        let registry = Registry::new();
        let hidden = WindowFacts {
            visible: false,
            ..WindowFacts::game_for_test(1920, 1080)
        };
        registry.register_fake(SwapChainKey::new(9, 1, 100), hidden);
        assert!(!registry.acts_on(9));
        let _ = registry.apply_window(9, 100, WindowFacts::game_for_test(1280, 720));
        assert!(registry.acts_on(9));
    }

    #[test]
    fn candidate_filter_rejects_only_foreign_or_excluded_windows() {
        let game = WindowFacts::game_for_test(1920, 1080);
        let hidden_and_small = WindowFacts {
            visible: false,
            client_width: 64,
            client_height: 64,
            ..game
        };
        assert!(super::is_candidate_window(game));
        assert!(super::is_candidate_window(hidden_and_small));
        assert!(!super::is_game_window(hidden_and_small));
        assert!(!super::is_candidate_window(WindowFacts {
            belongs_to_process: false,
            ..game
        }));
        for ex_style in [WS_EX_TOOLWINDOW.0, WS_EX_NOACTIVATE.0, WS_EX_TRANSPARENT.0] {
            assert!(!super::is_candidate_window(WindowFacts {
                ex_style,
                ..game
            }));
        }
    }
}
