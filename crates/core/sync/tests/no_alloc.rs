//! B8: building snapshots allocates nothing once the buffers of the client exist.

mod scene;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use scene::Scene;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with the same layout and pointer
// arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|count| count.set(count.get() + 1));
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged from this allocator method.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn no_alloc_in_a_hundred_ticks_of_snapshots() {
    let mut scene = Scene::acked(64, 16);
    let before = ALLOCATIONS.with(Cell::get);
    let mut bytes = 0;
    for tick in 1..=100 {
        scene.move_all(tick);
        bytes += scene
            .snapshot(|datagram| assert!(!datagram.is_empty()))
            .bytes;
        scene.ack();
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert!(bytes > 90_000, "{bytes} bytes: every tick moves everyone");
    assert_eq!(allocations, 0);
}
