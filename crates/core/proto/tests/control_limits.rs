//! Proves oversized control frames and names are rejected before allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sixm_proto::{ControlMessage, Error, MAX_CONTROL_FRAME, MAX_NAME_BYTES, read_control};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with the same layout
// and pointer arguments.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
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

fn count_allocations<T>(f: impl FnOnce() -> T) -> (T, usize) {
    // Touch the TLS cells before arming the counter so their initialization is
    // not counted.
    ALLOCATIONS.with(|_| {});
    COUNTING.with(|_| {});
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|counting| counting.set(true));
    let result = f();
    COUNTING.with(|counting| counting.set(false));
    let allocations = ALLOCATIONS.with(Cell::get);
    (result, allocations)
}

#[test]
fn oversized_name_is_rejected_before_allocation() {
    let long_name = "x".repeat(MAX_NAME_BYTES + 1);
    // Build the wire bytes that bypass the outgoing validator; this encoding
    // may allocate, so it happens outside the measured region.
    // Full-width session id so the pinned codec stores it unpacked; the only
    // allocation the decoder could make on this frame would be the name.
    let bytes = bitcode::encode(&ControlMessage::PlayerJoined {
        session: 0x1122_3344,
        name: long_name,
    });
    let (result, allocations) = count_allocations(|| read_control(&bytes));
    assert_eq!(
        result,
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );
    assert_eq!(
        allocations, 0,
        "rejected name allocated before the cap check"
    );
}

#[test]
fn oversized_frame_is_rejected_before_allocation() {
    let bytes = vec![0u8; MAX_CONTROL_FRAME + 1];
    let (result, allocations) = count_allocations(|| read_control(&bytes));
    assert_eq!(
        result,
        Err(Error::ControlFrameTooLarge {
            len: MAX_CONTROL_FRAME + 1,
            max: MAX_CONTROL_FRAME,
        })
    );
    assert_eq!(
        allocations, 0,
        "oversized frame allocated before the cap check"
    );
}
