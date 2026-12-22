//! B8: what runs in every tick allocates nothing once its buffers exist.

mod scene;
mod town;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use scene::Scene;
use sixm_proto::control::{Seat, TakebackReason};
use town::{ANA, BEN, CLEO, Town};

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

#[test]
fn no_alloc_in_the_ownership_pass() {
    let mut town = Town::new();
    let before = ALLOCATIONS.with(Cell::get);
    for _ in 0..100 {
        // In, along, out; one player who asks for a taken seat, and one who is frozen.
        town.request(ANA, Seat::Driver);
        town.request(BEN, Seat::Driver);
        town.ticks(2, &[ANA, BEN]);
        town.request(BEN, Seat::FrontRight);
        town.ticks(2, &[ANA, BEN]);
        town.freeze(town.ped(CLEO), TakebackReason::Silent);
        for (client, seat) in [(BEN, Seat::FrontRight), (ANA, Seat::Driver)] {
            town.table
                .release_seat(&mut town.world, client, town.car, seat);
        }
        assert!(!town.notices.is_empty());
        town.notices.clear();
    }
    let allocations = ALLOCATIONS.with(Cell::get) - before;
    assert_eq!(allocations, 0);
}
