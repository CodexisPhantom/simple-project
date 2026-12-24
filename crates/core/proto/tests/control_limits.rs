//! Proves oversized control frames are rejected before decode and oversized
//! names are rejected before the wire message is converted to owned data.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sixm_proto::limits::{MAX_BAG_VALUE, MAX_EVENT_PAYLOAD};
use sixm_proto::{
    AdvertisedFile, AdvertisedResource, BagScope, BagValue, ControlMessage, Error,
    MAX_CONTROL_FRAME, MAX_NAME_BYTES, ResourceWant, TransferFailReason, TransferFailure, WantFile, read_control,
};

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

fn wire_bytes(message: &ControlMessage) -> Vec<u8> {
    let bytes = bitcode::encode(message);
    assert!(
        bytes.len() <= MAX_CONTROL_FRAME,
        "test frame is {} bytes",
        bytes.len()
    );
    bytes
}

#[test]
fn oversized_player_names_are_rejected_before_owned_conversion() {
    for session in [1, 0x1122_3344] {
        for len in [MAX_NAME_BYTES + 1, 255, 256, 300] {
            let bytes = wire_bytes(&ControlMessage::PlayerJoined {
                session,
                name: "x".repeat(len),
            });
            let (result, allocations) = count_allocations(|| read_control(&bytes));
            assert_eq!(
                result,
                Err(Error::NameTooLong {
                    len,
                    max: MAX_NAME_BYTES,
                }),
                "session {session:#x}, name length {len}"
            );
            assert!(
                allocations <= 8,
                "session {session:#x}, name length {len} made {allocations} allocations"
            );
        }
    }
}

#[test]
fn oversized_resource_names_are_rejected_before_owned_conversion() {
    for len in [MAX_NAME_BYTES + 1, 256] {
        let bytes = wire_bytes(&ControlMessage::ResourceAdvertisement(Box::new(
            AdvertisedResource {
                name: "r".repeat(len),
                version: "1.0.0".to_owned(),
                package_digest: [1; 32],
                key_id: None,
                signature: None,
                capabilities: vec!["game.read".to_owned()],
                files: vec![AdvertisedFile {
                    path: "client.lua".to_owned(),
                    size: 10,
                    sha256: [2; 32],
                }],
                part: 1,
                parts: 1,
                withheld: Vec::new(),
                statement: None,
            },
        )));
        let (result, allocations) = count_allocations(|| read_control(&bytes));
        assert_eq!(
            result,
            Err(Error::NameTooLong {
                len,
                max: MAX_NAME_BYTES,
            }),
            "resource name length {len}"
        );
        assert!(
            allocations <= 16,
            "resource name length {len} made {allocations} allocations"
        );
    }

    let long_capability = "c".repeat(MAX_NAME_BYTES + 1);
    let bytes = wire_bytes(&ControlMessage::ResourceAdvertisement(Box::new(
        AdvertisedResource {
            name: "core".to_owned(),
            version: "1.0.0".to_owned(),
            package_digest: [1; 32],
            key_id: None,
            signature: None,
            capabilities: vec![long_capability],
            files: Vec::new(),
            part: 1,
            parts: 1,
            withheld: Vec::new(),
            statement: None,
        },
    )));
    assert_eq!(
        read_control(&bytes),
        Err(Error::NameTooLong {
            len: MAX_NAME_BYTES + 1,
            max: MAX_NAME_BYTES,
        })
    );
}

#[test]
fn oversized_want_paths_are_not_names_and_stay_frame_bounded() {
    let long_path = "p".repeat(1024);
    let message = ControlMessage::ResourceWantList {
        wants: vec![ResourceWant {
            package_digest: [3; 32],
            files: vec![WantFile {
                path: long_path.clone(),
                have: 7,
            }],
        }],
    };
    let bytes = wire_bytes(&message);
    assert!(long_path.len() > MAX_NAME_BYTES);
    assert_eq!(read_control(&bytes), Ok(message));

    let oversized = "p".repeat(MAX_CONTROL_FRAME);
    let bytes = bitcode::encode(&ControlMessage::ResourceWantList {
        wants: vec![ResourceWant {
            package_digest: [3; 32],
            files: vec![WantFile {
                path: oversized,
                have: 0,
            }],
        }],
    });
    assert!(bytes.len() > MAX_CONTROL_FRAME);
    let (result, allocations) = count_allocations(|| read_control(&bytes));
    assert_eq!(
        result,
        Err(Error::ControlFrameTooLarge {
            len: bytes.len(),
            max: MAX_CONTROL_FRAME,
        })
    );
    assert_eq!(
        allocations, 0,
        "oversized frame allocated before the cap check"
    );

    let failed = ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
            resource: "core".to_owned(),
            digest: [4; 32],
            file: Some(long_path),
            reason: TransferFailReason::Truncated,
    }));
    let bytes = wire_bytes(&failed);
    assert_eq!(read_control(&bytes), Ok(failed));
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

#[test]
fn an_event_payload_has_its_own_cap() {
    let event = |len| ControlMessage::NetEvent {
        resource: 1,
        event: 0,
        payload: vec![7; len],
    };
    let largest = event(MAX_EVENT_PAYLOAD);
    assert_eq!(read_control(&wire_bytes(&largest)), Ok(largest));
    let too_large = Err(Error::EventTooLarge {
        len: MAX_EVENT_PAYLOAD + 1,
        max: MAX_EVENT_PAYLOAD,
    });
    let bytes = bitcode::encode(&event(MAX_EVENT_PAYLOAD + 1));
    let (result, allocations) = count_allocations(|| read_control(&bytes));
    assert_eq!(result, too_large);
    assert!(allocations <= 16, "{allocations} allocations");
}

#[test]
fn a_state_bag_has_a_cap_on_keys_and_on_values() {
    let bag = |key: usize, text: usize| ControlMessage::StateBag {
        bag: BagScope::Player(1),
        key: "k".repeat(key),
        value: Some(BagValue::Text("v".repeat(text))),
    };
    let largest = bag(MAX_NAME_BYTES, MAX_BAG_VALUE);
    assert_eq!(read_control(&wire_bytes(&largest)), Ok(largest));
    let long_key = read_control(&bitcode::encode(&bag(MAX_NAME_BYTES + 1, 1)));
    assert!(
        matches!(long_key, Err(Error::NameTooLong { .. })),
        "{long_key:?}"
    );
    let long_value = read_control(&bitcode::encode(&bag(1, MAX_BAG_VALUE + 1)));
    let too_large = Error::BagValueTooLarge {
        len: MAX_BAG_VALUE + 1,
        max: MAX_BAG_VALUE,
    };
    assert_eq!(long_value, Err(too_large));
}
