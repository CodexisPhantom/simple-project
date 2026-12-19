//! B8: encoding and decoding one value of each codec into a caller-provided buffer makes
//! no heap allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use sixm_proto::{AngleCodec, BitReader, BitWriter, CoordCodec, MovementState, VelocityCodec};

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
fn encoding_and_decoding_each_codec_allocates_nothing() {
    let mut buf = [0u8; 32];
    let (decoded, allocations) = count_allocations(|| {
        let ped = CoordCodec::PED_REL;
        let vehicle = CoordCodec::VEHICLE_REL;
        let absolute = CoordCodec::ABSOLUTE;
        let yaw = AngleCodec::PED_YAW;
        let rotation = AngleCodec::VEHICLE;
        let velocity = VelocityCodec::VEHICLE;

        let mut writer = BitWriter::new(&mut buf);
        writer
            .write_signed(ped.encode(1.25), ped.bits)
            .expect("ped axis fits");
        writer
            .write_signed(vehicle.encode(-12.5), vehicle.bits)
            .expect("vehicle axis fits");
        writer
            .write_signed(absolute.encode(12_345.5), absolute.bits)
            .expect("absolute axis fits");
        writer
            .write_bits(yaw.encode(1.0), yaw.bits)
            .expect("yaw fits");
        writer
            .write_bits(rotation.encode(5.5), rotation.bits)
            .expect("rotation fits");
        writer
            .write_signed(velocity.encode(20.0), velocity.bits)
            .expect("velocity fits");
        writer
            .write_bits(u32::from(MovementState::Sprint.wire()), MovementState::BITS)
            .expect("movement fits");
        let bytes = writer.finish().expect("finish succeeds");

        let mut reader = BitReader::new(bytes);
        let ped_q = reader.read_signed(ped.bits).expect("ped bits");
        let vehicle_q = reader.read_signed(vehicle.bits).expect("vehicle bits");
        let absolute_q = reader.read_signed(absolute.bits).expect("absolute bits");
        let yaw_q = reader.read_bits(yaw.bits).expect("yaw bits");
        let rotation_q = reader.read_bits(rotation.bits).expect("rotation bits");
        let velocity_q = reader.read_signed(velocity.bits).expect("velocity bits");
        let movement_raw = reader
            .read_bits(MovementState::BITS)
            .expect("movement bits");
        (
            ped.decode(ped_q),
            vehicle.decode(vehicle_q),
            absolute.decode(absolute_q),
            yaw.decode(yaw_q),
            rotation.decode(rotation_q),
            velocity.decode(velocity_q),
            MovementState::from_wire(movement_raw as u8),
        )
    });

    assert_eq!(
        allocations, 0,
        "codec encode/decode must not allocate on the wire path"
    );
    assert!((decoded.0 - 1.25).abs() <= CoordCodec::PED_REL.step());
    assert!((decoded.1 - -12.5).abs() <= CoordCodec::VEHICLE_REL.step());
    assert!((decoded.2 - 12_345.5).abs() <= CoordCodec::ABSOLUTE.step());
    assert!((decoded.3 - 1.0).abs() <= AngleCodec::PED_YAW.step());
    assert!((decoded.4 - 5.5).abs() <= AngleCodec::VEHICLE.step());
    assert!((decoded.5 - 20.0).abs() <= VelocityCodec::VEHICLE.step());
    assert_eq!(decoded.6, Some(MovementState::Sprint));
}
