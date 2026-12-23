//! Saying no costs a page more than it costs the client: nothing is allocated.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sixm_telemetry::MonotonicUs;
use sixm_ui::bridge::Kind;
use sixm_ui::{Bridge, CallbackName, Envelope, PageDescriptor, PageId, UiConfig};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

// SAFETY: every method forwards to the system allocator with unchanged layout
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

#[test]
fn a_refusal_allocates_nothing() {
    let mut bridge = Bridge::new(&UiConfig::default());
    let close = CallbackName::new("close").expect("a name");
    let page = PageDescriptor::new("hud", "index.html", Vec::new(), vec![close], false);
    bridge.open(PageId::new(1), &page.expect("valid"), MonotonicUs(0));
    let (deep, long) = ("[".repeat(33) + &"]".repeat(33), vec![b' '; 65_537]);
    let call = Envelope::from_request("hud.sixm", "close", b"{}");
    let with = |payload| Envelope { payload, ..call };
    let wrong = [
        Envelope {
            kind: Kind::Send,
            ..call
        },
        Envelope { version: 2, ..call },
        Envelope {
            resource: "phone",
            ..call
        },
        Envelope {
            name: Some("a name that is none"),
            ..call
        },
        with(deep.as_bytes()),
        with(&long),
        with(b"NaN"),
        with(b"{\"seq\":1}"),
        with(b"{\"resource\":\"phone\"}"),
    ];
    let refused = |bridge: &mut Bridge| {
        let refused = wrong
            .iter()
            .filter(|it| bridge.call(it, MonotonicUs(0)).is_err());
        assert_eq!(refused.count(), wrong.len());
    };
    // The first one is told to the log.
    refused(&mut bridge);
    COUNTING.set(true);
    refused(&mut bridge);
    COUNTING.set(false);
    assert_eq!(ALLOCATIONS.get(), 0);
}
