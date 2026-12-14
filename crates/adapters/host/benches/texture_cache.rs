//! Bench: open (hit) + acquire + submit + recycle throughput for the shared-texture cache.

#[cfg(windows)]
use sixm_host::{
    PaintSync, PixelSize, SharedTextureDevice, TextureCache, TextureResult, TextureToken,
};
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
struct FakeDevice {
    next_id: AtomicUsize,
    opens: AtomicUsize,
}

#[cfg(windows)]
impl SharedTextureDevice for FakeDevice {
    fn open_shared_handle(&self, _handle: usize) -> TextureResult<usize> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.opens.fetch_add(1, Ordering::Relaxed);
        Ok(id)
    }

    fn close_resource(&self, _resource: usize) {}
}

#[cfg(windows)]
struct FakeSync {
    ok: AtomicBool,
}

#[cfg(windows)]
impl PaintSync for FakeSync {
    fn acquire_sync(&self, _key: u64, _timeout: std::time::Duration) -> bool {
        self.ok.load(Ordering::Relaxed)
    }

    fn release_sync(&self, _key: u64) {}
}

#[cfg(windows)]
fn token(n: u64) -> TextureToken {
    TextureToken::new(n).expect("nonzero")
}

#[cfg(windows)]
fn main() {
    let device = FakeDevice {
        next_id: AtomicUsize::new(1),
        opens: AtomicUsize::new(0),
    };
    let sync = FakeSync {
        ok: AtomicBool::new(true),
    };
    let size = PixelSize {
        width: 1280,
        height: 720,
    };
    let mut cache = TextureCache::new(4);
    for n in 1..=8u64 {
        cache
            .open(&device, &sync, token(n), n as usize, size)
            .expect("open");
    }
    let iters = 20_000u64;
    let per_iter = 8u64;
    let start = Instant::now();
    for i in 0..iters {
        let fence = i + 1;
        for n in 1..=8u64 {
            let _ = std::hint::black_box(cache.open(&device, &sync, token(n), n as usize, size));
            let _ = std::hint::black_box(cache.acquire(&sync, token(n), n));
            let _ = std::hint::black_box(cache.record_submitted(token(n), fence));
        }
        let _ = std::hint::black_box(cache.recycle_completed(&device, &sync, fence));
    }
    let elapsed = start.elapsed();
    let micros = elapsed.as_secs_f64() * 1e6;
    println!(
        "texture_cache/open_recycle: {:.3} us/entry",
        micros / (iters * per_iter) as f64
    );
    std::hint::black_box(device.opens.load(Ordering::Relaxed));
}

#[cfg(not(windows))]
fn main() {}
