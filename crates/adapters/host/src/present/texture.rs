//! Shared-texture cache for the present hook (ui.md §4).
//!
//! Opens the game's shared handle at most once per paint on the game's
//! device; every later paint for the same token is a hash lookup. The cache
//! is bounded to `2 * max_pages` entries (capped at the 64 heap slots) with
//! least-recently-used eviction.
//!
//! Whether paints are fenced by a keyed mutex or a fence comes from spike 8
//! (#20) and stays behind the [`PaintSync`] seam, so this module does not
//! change either way. The real `ID3D12Device::OpenSharedHandle` adapter
//! arrives with the pipeline/swap-chain work (#146/#148); this file owns
//! cache bookkeeping only and all device calls go through
//! [`SharedTextureDevice`].
//!
//! Lifetime assumption: a cached resource stays valid until evicted or
//! [`TextureCache::close_all`]; the game's texture outlives one paint and a
//! single timed-out acquire may re-display the previous paint (one-paint lag
//! tolerance, ui.md open question 2).
//!
//! [`TextureToken`] mirrors sixm-ui's planned
//! `#[repr(transparent)] struct TextureToken(NonZeroU64)` (ui.md §2
//! frame.rs) and is replaced by that import when sixm-ui lands.

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

/// Token identifying one shared game texture.
///
/// Mirrors sixm-ui's planned `#[repr(transparent)] struct
/// TextureToken(NonZeroU64)`; replaced by that import when sixm-ui lands.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextureToken(NonZeroU64);

impl TextureToken {
    /// Creates a token; returns `None` for zero.
    #[must_use]
    pub fn new(value: u64) -> Option<Self> {
        NonZeroU64::new(value).map(Self)
    }

    /// Returns the raw token value.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0.get()
    }
}

/// Pixel dimensions of a shared texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PixelSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Index into the 64-descriptor heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Slot(u32);

impl Slot {
    /// Returns the heap index.
    #[must_use]
    pub fn index(self) -> u32 {
        self.0
    }
}

/// Errors from opening or tracking a shared texture.
#[derive(Debug, PartialEq, Eq)]
pub enum TextureError {
    /// The device refused the shared handle; carries the HRESULT.
    OpenFailed {
        /// Raw device error code.
        code: i32,
    },
    /// All 64 heap descriptors are in use.
    HeapFull,
    /// No entry for this token.
    NotCached,
}

impl fmt::Display for TextureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenFailed { code } => write!(f, "open shared handle failed: {code}"),
            Self::HeapFull => write!(f, "descriptor heap full"),
            Self::NotCached => write!(f, "token not cached"),
        }
    }
}

impl std::error::Error for TextureError {}

/// Convenience alias for texture operations.
pub type Result<T> = std::result::Result<T, TextureError>;

/// Device calls the cache needs. The real impl wraps
/// `ID3D12Device::OpenSharedHandle`.
pub trait SharedTextureDevice: Send + Sync {
    /// Opens a shared NT handle; `handle` is the CEF shared NT handle as
    /// `usize`. Returns the opened resource id.
    fn open_shared_handle(&self, handle: usize) -> Result<usize>;
    /// Releases a previously opened resource (real impl drops the COM ref).
    fn close_resource(&self, resource: usize);
}

/// Paint synchronisation. Initial model is a keyed mutex
/// `AcquireSync(key, timeout = 0)` / `ReleaseSync(key)`; the fenced
/// alternative from spike 8 implements the same trait (acquire returns true
/// once the fence passed, release is a no-op). The cache always passes
/// [`Duration::ZERO`].
pub trait PaintSync: Send + Sync {
    /// Tries to acquire `key` within `timeout`; never blocks the caller when
    /// the cache passes [`Duration::ZERO`].
    fn acquire_sync(&self, key: u64, timeout: Duration) -> bool;
    /// Releases a previously acquired `key`.
    fn release_sync(&self, key: u64);
}

/// Per-cache event counts for the M7-010 sampler.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextureCounters {
    /// Successful device opens.
    pub opens: u64,
    /// Cache hits (no device call).
    pub hits: u64,
    /// LRU evictions.
    pub evictions: u64,
    /// Failed (timed-out) acquires.
    pub timeouts: u64,
}

/// Outcome of [`TextureCache::acquire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquireOutcome {
    /// Sync acquired; this token is the current paint.
    Acquired,
    /// Sync timed out; re-display the previous paint instead of blocking.
    TimedOut {
        /// Token of the previous successful paint, if any.
        kept_previous: Option<TextureToken>,
    },
    /// Token has no cache entry.
    NotCached,
}

struct DescriptorHeap {
    used: Vec<bool>,
}

impl DescriptorHeap {
    const CAPACITY: usize = 64;

    fn new() -> Self {
        Self {
            used: vec![false; Self::CAPACITY],
        }
    }

    fn alloc(&mut self) -> Option<Slot> {
        self.used.iter().position(|u| !u).map(|i| {
            self.used[i] = true;
            Slot(i as u32)
        })
    }

    fn free(&mut self, slot: Slot) {
        let i = slot.0 as usize;
        if i < self.used.len() {
            self.used[i] = false;
        }
    }

    fn occupied(&self) -> usize {
        self.used.iter().filter(|u| **u).count()
    }
}

struct Entry {
    size: PixelSize,
    handle: usize,
    resource: usize,
    slot: Slot,
    fence_value: u64,
    sync_key: Option<u64>,
    last_used: u64,
}

struct ClosingEntry {
    key: Option<u64>,
    fence_value: u64,
    resource: usize,
    slot: Slot,
}

/// LRU-bounded cache of opened shared textures.
pub struct TextureCache {
    entries: HashMap<TextureToken, Entry>,
    heap: DescriptorHeap,
    capacity: usize,
    tick: u64,
    counters: TextureCounters,
    last_acquired: Option<TextureToken>,
    pending_releases: Vec<(u64, u64)>,
    closing: Vec<ClosingEntry>,
    last_completed: u64,
}

impl TextureCache {
    /// Creates a cache holding at most `2 * max_pages` entries, capped at the
    /// 64 heap slots so capacity never exceeds descriptors (at least 1; zero
    /// would evict the just-opened entry).
    #[must_use]
    pub fn new(max_pages: u32) -> Self {
        Self {
            entries: HashMap::new(),
            heap: DescriptorHeap::new(),
            capacity: (max_pages as usize)
                .saturating_mul(2)
                .clamp(1, DescriptorHeap::CAPACITY),
            tick: 0,
            counters: TextureCounters::default(),
            last_acquired: None,
            pending_releases: Vec::new(),
            closing: Vec::new(),
            last_completed: 0,
        }
    }

    /// Maximum entries before LRU eviction.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `token` is cached.
    #[must_use]
    pub fn contains(&self, token: TextureToken) -> bool {
        self.entries.contains_key(&token)
    }

    /// Number of heap descriptors in use.
    #[must_use]
    pub fn occupied_slots(&self) -> usize {
        self.heap.occupied()
    }

    /// Number of retired entries waiting for their fence in the closing queue;
    /// the worker drains them via [`TextureCache::recycle_completed`].
    #[must_use]
    pub fn pending_closes(&self) -> usize {
        self.closing.len()
    }

    /// Retires `entry`: entries whose submitted fence has not passed yet move
    /// to the closing queue (no close/free/release until the fence passes);
    /// the rest release their sync hold and close immediately.
    fn retire(&mut self, device: &dyn SharedTextureDevice, sync: &dyn PaintSync, entry: Entry) {
        if entry.fence_value != 0 && entry.fence_value > self.last_completed {
            self.closing.push(ClosingEntry {
                key: entry.sync_key,
                fence_value: entry.fence_value,
                resource: entry.resource,
                slot: entry.slot,
            });
        } else {
            if let Some(key) = entry.sync_key {
                sync.release_sync(key);
            }
            device.close_resource(entry.resource);
            self.heap.free(entry.slot);
        }
    }

    /// Evicts the least-recently-used entry via [`TextureCache::retire`].
    fn evict_lru(&mut self, device: &dyn SharedTextureDevice, sync: &dyn PaintSync) {
        let victim = self
            .entries
            .iter()
            .min_by_key(|(_, e)| e.last_used)
            .map(|(t, _)| *t);
        if let Some(victim) = victim
            && let Some(old) = self.entries.remove(&victim)
        {
            self.retire(device, sync, old);
            self.counters.evictions += 1;
        }
    }

    /// Opens `token` or returns the cached slot on a hit (no device call). A
    /// token reused with a different size/handle is treated as stale and
    /// reopened. `sync` releases and closes fence-0/passed retirements
    /// immediately; entries whose fence has not passed defer to the closing
    /// queue drained by [`TextureCache::recycle_completed`].
    pub fn open(
        &mut self,
        device: &dyn SharedTextureDevice,
        sync: &dyn PaintSync,
        token: TextureToken,
        handle: usize,
        size: PixelSize,
    ) -> Result<Slot> {
        let stale = match self.entries.get(&token) {
            Some(entry) => entry.size != size || entry.handle != handle,
            None => false,
        };
        if stale {
            if let Some(old) = self.entries.remove(&token) {
                self.retire(device, sync, old);
            }
        } else if let Some(entry) = self.entries.get_mut(&token) {
            self.tick = self.tick.wrapping_add(1);
            entry.last_used = self.tick;
            self.counters.hits += 1;
            return Ok(entry.slot);
        }
        let resource = device.open_shared_handle(handle)?;
        let mut slot = self.heap.alloc();
        if slot.is_none() && self.entries.len() >= self.capacity {
            self.evict_lru(device, sync);
            slot = self.heap.alloc();
        }
        let Some(slot) = slot else {
            device.close_resource(resource);
            return Err(TextureError::HeapFull);
        };
        self.tick = self.tick.wrapping_add(1);
        self.entries.insert(
            token,
            Entry {
                size,
                handle,
                resource,
                slot,
                fence_value: 0,
                sync_key: None,
                last_used: self.tick,
            },
        );
        self.counters.opens += 1;
        while self.entries.len() > self.capacity {
            self.evict_lru(device, sync);
        }
        Ok(slot)
    }

    /// Acquires the sync for `token`, always with [`Duration::ZERO`] so the
    /// caller never blocks; on timeout the previous paint is kept.
    pub fn acquire(
        &mut self,
        sync: &dyn PaintSync,
        token: TextureToken,
        key: u64,
    ) -> AcquireOutcome {
        let Some(entry) = self.entries.get_mut(&token) else {
            return AcquireOutcome::NotCached;
        };
        if sync.acquire_sync(key, Duration::ZERO) {
            if let Some(old) = entry.sync_key
                && old != key
            {
                if entry.fence_value == 0 {
                    sync.release_sync(old);
                } else {
                    self.pending_releases.push((old, entry.fence_value));
                }
            }
            entry.sync_key = Some(key);
            self.last_acquired = Some(token);
            AcquireOutcome::Acquired
        } else {
            self.counters.timeouts += 1;
            AcquireOutcome::TimedOut {
                kept_previous: self.last_acquired,
            }
        }
    }

    /// Records the submitted fence value for `token`.
    pub fn record_submitted(&mut self, token: TextureToken, fence_value: u64) -> Result<()> {
        let Some(entry) = self.entries.get_mut(&token) else {
            return Err(TextureError::NotCached);
        };
        entry.fence_value = fence_value;
        Ok(())
    }

    /// First drains the closing queue for entries whose fence has passed
    /// (releasing their sync, closing the resource, freeing the slot), then
    /// releases the sync hold for cached entries whose submitted fence has
    /// passed (worker-thread deferred `ReleaseSync`, ui.md §4 step 3). Entries
    /// STAY cached for re-display; freeing the resource here would force a
    /// re-open per present and defeat the step 2 lookup. Returns total sync
    /// releases. Fence values are monotonic u64 with no wrap handling (values
    /// issued per present cannot wrap in practice).
    ///
    /// Deviation from ui.md §2 signature (which passes `&ID3D12Fence`): the
    /// seam takes the completed value plus [`PaintSync`] because no windows
    /// crate/pipeline exists yet; name and role are unchanged.
    pub fn recycle_completed(
        &mut self,
        device: &dyn SharedTextureDevice,
        sync: &dyn PaintSync,
        completed: u64,
    ) -> Result<usize> {
        self.last_completed = self.last_completed.max(completed);
        let mut released = 0;
        let closing = std::mem::take(&mut self.closing);
        for entry in closing {
            if entry.fence_value == 0 || entry.fence_value <= completed {
                if let Some(key) = entry.key {
                    sync.release_sync(key);
                    released += 1;
                }
                device.close_resource(entry.resource);
                self.heap.free(entry.slot);
            } else {
                self.closing.push(entry);
            }
        }
        for entry in self.entries.values_mut() {
            if entry.fence_value != 0
                && entry.fence_value <= completed
                && let Some(key) = entry.sync_key.take()
            {
                sync.release_sync(key);
                released += 1;
            }
        }
        let pending = std::mem::take(&mut self.pending_releases);
        for (key, fence) in pending {
            if fence == 0 || fence <= completed {
                sync.release_sync(key);
                released += 1;
            } else {
                self.pending_releases.push((key, fence));
            }
        }
        Ok(released)
    }

    /// Retires every entry. Entries whose fence has not passed yet move to the
    /// closing queue and are closed+released by the `recycle_completed` drain
    /// (no leak as long as the worker keeps calling `recycle_completed`,
    /// the existing contract); fence-0/passed entries close+release
    /// immediately inside `close_all`. Called on swap-chain re-creation (ui.md
    /// §4 DPI/resize) and when pages are destroyed; the next open re-calls the
    /// device exactly once.
    pub fn close_all(&mut self, device: &dyn SharedTextureDevice, sync: &dyn PaintSync) {
        for entry in std::mem::take(&mut self.entries).into_values() {
            self.retire(device, sync, entry);
        }
        self.last_acquired = None;
    }

    /// Returns a copy of the event counters.
    #[must_use]
    pub fn counters(&self) -> TextureCounters {
        self.counters
    }

    /// Takes the counters, resetting them; for the per-second M7-010 sampler.
    pub fn take_counters(&mut self) -> TextureCounters {
        std::mem::take(&mut self.counters)
    }

    #[cfg(test)]
    fn resource_of(&self, token: TextureToken) -> Option<usize> {
        self.entries.get(&token).map(|e| e.resource)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    struct FakeDeviceState {
        next_id: usize,
        open_resources: HashSet<usize>,
        closed: Vec<usize>,
        open_calls: usize,
    }

    struct FakeDevice {
        state: Mutex<FakeDeviceState>,
        fail: AtomicBool,
    }

    impl FakeDevice {
        fn new() -> Self {
            Self {
                state: Mutex::new(FakeDeviceState {
                    next_id: 1,
                    open_resources: HashSet::new(),
                    closed: Vec::new(),
                    open_calls: 0,
                }),
                fail: AtomicBool::new(false),
            }
        }

        fn lock(&self) -> std::sync::MutexGuard<'_, FakeDeviceState> {
            self.state.lock().expect("lock")
        }
    }

    impl SharedTextureDevice for FakeDevice {
        fn open_shared_handle(&self, _handle: usize) -> Result<usize> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(TextureError::OpenFailed { code: -1 });
            }
            let mut s = self.state.lock().expect("lock");
            let id = s.next_id;
            s.next_id += 1;
            s.open_resources.insert(id);
            s.open_calls += 1;
            Ok(id)
        }

        fn close_resource(&self, resource: usize) {
            let mut s = self.state.lock().expect("lock");
            s.open_resources.remove(&resource);
            s.closed.push(resource);
        }
    }

    struct FakeSync {
        ok: AtomicBool,
        timeouts: Mutex<Vec<Duration>>,
        released: Mutex<Vec<u64>>,
    }

    impl FakeSync {
        fn new(ok: bool) -> Self {
            Self {
                ok: AtomicBool::new(ok),
                timeouts: Mutex::new(Vec::new()),
                released: Mutex::new(Vec::new()),
            }
        }
    }

    impl PaintSync for FakeSync {
        fn acquire_sync(&self, _key: u64, timeout: Duration) -> bool {
            self.timeouts.lock().expect("lock").push(timeout);
            self.ok.load(Ordering::SeqCst)
        }

        fn release_sync(&self, key: u64) {
            self.released.lock().expect("lock").push(key);
        }
    }

    fn token(n: u64) -> TextureToken {
        TextureToken::new(n).expect("nonzero")
    }

    fn size() -> PixelSize {
        PixelSize {
            width: 1280,
            height: 720,
        }
    }

    #[test]
    fn open_same_token_twice_calls_device_once() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        let first = cache
            .open(&device, &sync, token(1), 100, size())
            .expect("open");
        let second = cache
            .open(&device, &sync, token(1), 100, size())
            .expect("hit");
        assert_eq!(first, second);
        assert_eq!(device.lock().open_calls, 1);
        assert_eq!(cache.counters().opens, 1);
        assert_eq!(cache.counters().hits, 1);
    }

    #[test]
    fn token_reused_with_different_size_or_handle_reopens() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        let size_a = size();
        let size_b = PixelSize {
            width: 1920,
            height: 1080,
        };
        cache
            .open(&device, &sync, token(1), 100, size_a)
            .expect("open");
        let old_resource = cache.resource_of(token(1)).expect("t1 cached");
        cache
            .open(&device, &sync, token(1), 200, size_b)
            .expect("reopen");
        assert_eq!(device.lock().open_calls, 2);
        assert!(device.lock().closed.contains(&old_resource));
        assert!(cache.contains(token(1)));
        assert_eq!(cache.counters().opens, 2);
        assert_eq!(cache.counters().hits, 0);
    }

    #[test]
    fn ninth_token_evicts_least_recently_used_and_closes_it() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        for n in 1..=8 {
            cache
                .open(&device, &sync, token(n), n as usize, size())
                .expect("open");
        }
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("touch t1");
        let t2_resource = cache.resource_of(token(2)).expect("t2 cached");
        cache
            .open(&device, &sync, token(9), 9, size())
            .expect("open t9");
        assert_eq!(cache.counters().evictions, 1);
        assert_eq!(device.lock().closed, vec![t2_resource]);
        assert!(cache.contains(token(1)));
        assert!(!cache.contains(token(2)));
        assert_eq!(cache.len(), 8);
    }

    #[test]
    fn eviction_of_held_entry_defers_close_until_fence_passes() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(1);
        assert_eq!(cache.capacity(), 2);
        cache.open(&device, &sync, token(1), 1, size()).expect("t1");
        assert_eq!(cache.acquire(&sync, token(1), 11), AcquireOutcome::Acquired);
        cache.record_submitted(token(1), 10).expect("submit t1");
        cache.open(&device, &sync, token(2), 2, size()).expect("t2");
        assert_eq!(cache.acquire(&sync, token(2), 22), AcquireOutcome::Acquired);
        cache.record_submitted(token(2), 10).expect("submit t2");
        let t1_resource = cache.resource_of(token(1)).expect("t1 cached");
        cache.open(&device, &sync, token(3), 3, size()).expect("t3");
        assert_eq!(cache.counters().evictions, 1);
        assert!(device.lock().open_resources.contains(&t1_resource));
        assert!(device.lock().closed.is_empty());
        assert_eq!(cache.pending_closes(), 1);
        assert_eq!(cache.occupied_slots(), 3);
        let released = cache
            .recycle_completed(&device, &sync, 10)
            .expect("recycle");
        assert_eq!(released, 2);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11, 22]);
        assert_eq!(device.lock().closed, vec![t1_resource]);
        assert_eq!(cache.occupied_slots(), 2);
        assert_eq!(cache.pending_closes(), 0);
    }

    #[test]
    fn timed_out_acquire_keeps_previous_paint_without_blocking() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("open t1");
        cache
            .open(&device, &sync, token(2), 2, size())
            .expect("open t2");
        assert_eq!(cache.acquire(&sync, token(1), 11), AcquireOutcome::Acquired);
        cache.record_submitted(token(1), 5).expect("submit t1");
        sync.ok.store(false, Ordering::SeqCst);
        sync.timeouts.lock().expect("lock").clear();
        let start = Instant::now();
        let outcome = cache.acquire(&sync, token(2), 22);
        let elapsed = start.elapsed();
        assert!(elapsed < Duration::from_millis(5), "elapsed: {elapsed:?}");
        assert_eq!(
            outcome,
            AcquireOutcome::TimedOut {
                kept_previous: Some(token(1)),
            }
        );
        assert_eq!(cache.counters().timeouts, 1);
        assert_eq!(*sync.timeouts.lock().expect("lock"), vec![Duration::ZERO]);
        let released = cache
            .recycle_completed(&device, &sync, u64::MAX)
            .expect("recycle");
        assert_eq!(released, 1);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11]);
    }

    #[test]
    fn superseded_acquire_with_unsubmitted_fence_releases_immediately() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("open");
        assert_eq!(cache.acquire(&sync, token(1), 11), AcquireOutcome::Acquired);
        assert_eq!(cache.acquire(&sync, token(1), 12), AcquireOutcome::Acquired);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11]);
        let released = cache.recycle_completed(&device, &sync, 0).expect("recycle");
        assert_eq!(released, 0);
        assert!(cache.contains(token(1)));
    }

    #[test]
    fn recycle_completed_releases_only_paints_whose_fence_has_passed() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("open old");
        cache
            .open(&device, &sync, token(2), 2, size())
            .expect("open new");
        assert_eq!(cache.acquire(&sync, token(1), 11), AcquireOutcome::Acquired);
        assert_eq!(cache.acquire(&sync, token(2), 22), AcquireOutcome::Acquired);
        cache.record_submitted(token(2), 9).expect("submit new");
        cache.record_submitted(token(1), 5).expect("submit old");
        let released = cache
            .recycle_completed(&device, &sync, 7)
            .expect("recycle 7");
        assert_eq!(released, 1);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11]);
        assert!(cache.contains(token(1)));
        assert!(cache.contains(token(2)));
        let released = cache
            .recycle_completed(&device, &sync, 9)
            .expect("recycle 9");
        assert_eq!(released, 1);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11, 22]);
    }

    #[test]
    fn close_all_closes_every_token_and_frees_every_slot() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        for n in 1..=3 {
            cache
                .open(&device, &sync, token(n), n as usize, size())
                .expect("open");
        }
        assert_eq!(cache.acquire(&sync, token(1), 11), AcquireOutcome::Acquired);
        cache.record_submitted(token(1), 3).expect("submit");
        let calls_before = device.lock().open_calls;
        cache.close_all(&device, &sync);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.pending_closes(), 1);
        assert_eq!(device.lock().closed.len(), 2);
        assert_eq!(device.lock().open_resources.len(), 1);
        assert_eq!(cache.occupied_slots(), 1);
        let released = cache.recycle_completed(&device, &sync, 3).expect("recycle");
        assert_eq!(released, 1);
        assert_eq!(*sync.released.lock().expect("lock"), vec![11]);
        assert_eq!(cache.pending_closes(), 0);
        assert_eq!(cache.occupied_slots(), 0);
        assert!(device.lock().open_resources.is_empty());
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("reopen");
        assert_eq!(device.lock().open_calls, calls_before + 1);
        assert_eq!(cache.counters().opens as usize, calls_before + 1);
        cache
            .open(&device, &sync, token(4), 4, size())
            .expect("open t4");
        let t4_resource = cache.resource_of(token(4)).expect("t4 cached");
        assert_eq!(cache.acquire(&sync, token(4), 44), AcquireOutcome::Acquired);
        cache.close_all(&device, &sync);
        assert!(sync.released.lock().expect("lock").contains(&44));
        assert!(!device.lock().open_resources.contains(&t4_resource));
        assert!(device.lock().closed.contains(&t4_resource));
    }

    #[test]
    fn swap_chain_recreation_reopens_each_visible_token_exactly_once() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("open t1");
        cache
            .open(&device, &sync, token(2), 2, size())
            .expect("open t2");
        cache.close_all(&device, &sync);
        assert!(!cache.contains(token(1)));
        assert!(!cache.contains(token(2)));
        assert_eq!(cache.len(), 0);
        let hits_before = cache.counters().hits;
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("reopen t1");
        cache
            .open(&device, &sync, token(2), 2, size())
            .expect("reopen t2");
        assert_eq!(device.lock().open_calls, 4);
        assert_eq!(cache.counters().hits, hits_before);
    }

    #[test]
    fn device_open_failure_inserts_nothing() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        device.fail.store(true, Ordering::SeqCst);
        let mut cache = TextureCache::new(4);
        let err = cache
            .open(&device, &sync, token(1), 1, size())
            .expect_err("must fail");
        assert!(matches!(err, TextureError::OpenFailed { .. }));
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.occupied_slots(), 0);
        assert_eq!(cache.counters(), TextureCounters::default());
    }

    #[test]
    fn heap_full_closes_the_opened_resource() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(64);
        assert_eq!(cache.capacity(), 64);
        for n in 1..=64u64 {
            cache
                .open(&device, &sync, token(n), n as usize, size())
                .expect("heap has room");
            assert_eq!(cache.acquire(&sync, token(n), n), AcquireOutcome::Acquired);
            cache.record_submitted(token(n), 10).expect("submit");
        }
        let err = cache
            .open(&device, &sync, token(65), 65, size())
            .expect_err("heap full");
        assert_eq!(err, TextureError::HeapFull);
        {
            let s = device.lock();
            assert_eq!(s.open_resources.len(), 64);
            assert_eq!(s.closed.len(), 1);
            assert!(!s.open_resources.contains(&s.closed[0]));
        }
        assert_eq!(cache.occupied_slots(), 64);
        assert_eq!(cache.counters().opens, 64);
        assert_eq!(cache.counters().evictions, 1);
        assert_eq!(cache.pending_closes(), 1);
        let released = cache
            .recycle_completed(&device, &sync, 10)
            .expect("recycle");
        assert_eq!(released, 64);
        assert_eq!(cache.pending_closes(), 0);
        assert_eq!(cache.occupied_slots(), 63);
    }

    #[test]
    fn hit_lookup_stays_within_five_microseconds_per_entry() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(true);
        let mut cache = TextureCache::new(4);
        for n in 1..=8u64 {
            cache
                .open(&device, &sync, token(n), n as usize, size())
                .expect("open");
        }
        let outer_iters = 10_000u32;
        let tokens_per_iter = 8u32;
        let total_opens = outer_iters * tokens_per_iter;
        let start = Instant::now();
        for _ in 0..outer_iters {
            for n in 1..=8u64 {
                let _ =
                    std::hint::black_box(cache.open(&device, &sync, token(n), n as usize, size()));
            }
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed / total_opens < Duration::from_micros(5),
            "too slow: {elapsed:?}"
        );
    }

    #[test]
    fn take_counters_resets_for_per_second_sampling() {
        let device = FakeDevice::new();
        let sync = FakeSync::new(false);
        let mut cache = TextureCache::new(4);
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("open");
        cache
            .open(&device, &sync, token(1), 1, size())
            .expect("hit");
        assert_eq!(
            cache.acquire(&sync, token(1), 7),
            AcquireOutcome::TimedOut {
                kept_previous: None,
            }
        );
        let taken = cache.take_counters();
        assert_eq!(
            taken,
            TextureCounters {
                opens: 1,
                hits: 1,
                evictions: 0,
                timeouts: 1,
            }
        );
        assert_eq!(cache.counters(), TextureCounters::default());
    }
}
