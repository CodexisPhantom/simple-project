//! Record and datagram codecs: exact sizes, golden bytes and hostile input
//! (networking.md §5.2–§5.4, §10).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f32::consts::{PI, TAU};

use sixm_common::Tick;
use sixm_proto::{
    AckWindow, Baseline, CoordCodec, DatagramKind, EchoDecoder, EchoEncoder, EchoHeader,
    EntityHandle, Error, InputFrame, MAX_RECORDS_PER_DATAGRAM, MovementState, Occupancy, PedFlags,
    PedState, Record, Result, Seat, SnapshotDecoder, SnapshotEncoder, SnapshotHeader, SnapshotSeq,
    StateUpdateDecoder, StateUpdateEncoder, StateUpdateHeader, TARGET_DATAGRAM_PAYLOAD,
    VehicleFlags, VehicleState,
};

/// Header 0x01020304 / seq 0x0a0b / baseline 0x0a08, then a relative ped, a
/// relative vehicle and an absolute ped. The bytes come from a separate bit
/// model of the plan's tables, not from this crate.
const GOLDEN_SNAPSHOT: &str = "2118100858504050001c0005201d8000fc010040033d00e80002c07f00002000fe\
                               87027b008a04783f20f1c003811d7d0000800a4016";
const GOLDEN_UPDATE: &str = "68020000f8ff0f0408400001e000c077df566f00";
const GOLDEN_ECHO: &str = "72020000a09178f70500";

const SNAPSHOT: SnapshotHeader = SnapshotHeader {
    tick: Tick(0x0102_0304),
    seq: SnapshotSeq(0x0a0b),
    baseline: Some(SnapshotSeq(0x0a08)),
    part: 0,
    is_last: true,
};
const ECHO: EchoHeader = EchoHeader {
    tick: Tick(78),
    ack_snapshot_seq: SnapshotSeq(0x1234),
    ack_input_seq: 0xbeef,
};
const UPDATE: StateUpdateHeader = StateUpdateHeader {
    tick: Tick(77),
    ack: AckWindow {
        newest: SnapshotSeq(0xffff),
        bits: 0b1000_0001,
    },
    input: InputFrame {
        move_axis: [0.5, -1.0],
        camera: [TAU / 4.0, -TAU / 2.0],
        buttons: 0x8001,
        tick: Tick(0xdead_beef),
    },
};

const PED_BASE: PedState = PedState {
    position: [100.0, 200.0, 30.0],
    yaw: 0.0,
    movement: MovementState::Idle,
    speed: 0.0,
    health: 200,
    flags: PedFlags::ON_FOOT,
};
/// [`PED_BASE`] after a sprint: every field of a moving ped changed.
const PED_MOVING: PedState = PedState {
    position: [101.0, 199.5, 30.0 + 1.0 / 128.0],
    yaw: PI / 2.0,
    movement: MovementState::Sprint,
    speed: 5.0,
    ..PED_BASE
};
const PED_SEATED: PedState = PedState {
    position: [1_234.56, -6_543.21, 10.0],
    yaw: PI,
    movement: MovementState::InVehicle,
    speed: 0.0,
    health: 200,
    flags: PedFlags::ATTACHED,
};
const VEHICLE_BASE: VehicleState = VehicleState {
    position: [500.0, -500.0, 20.0],
    rotation: [0.0; 3],
    velocity: [0.0; 3],
    flags: VehicleFlags::NONE,
    occupancy: Occupancy::EMPTY,
};
const VEHICLE_MOVING: VehicleState = VehicleState {
    position: [502.0, -501.0, 20.0],
    rotation: [PI / 2.0, 0.0, 1023.0 * TAU / 1024.0],
    velocity: [20.0, -10.0, 0.0],
    flags: VehicleFlags::ENGINE_ON.with(VehicleFlags::ROLLING),
    occupancy: Occupancy::EMPTY,
};

fn handle(index: u16, generation: u8) -> EntityHandle {
    EntityHandle::new(index, generation).unwrap()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn snapshot(write: impl FnOnce(&mut SnapshotEncoder<'_>)) -> Vec<u8> {
    let mut buf = [0xff; TARGET_DATAGRAM_PAYLOAD];
    let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    write(&mut out);
    out.finish().unwrap().to_vec()
}

/// Bits one ped record takes.
fn ped_bits(now: &PedState, base: Option<&PedState>) -> u32 {
    let mut buf = [0; 64];
    let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    let before = out.free_bits();
    out.write_ped(handle(1, 0), now, base).unwrap().unwrap();
    before - out.free_bits()
}

fn vehicle_bits(now: &VehicleState, base: Option<&VehicleState>) -> u32 {
    let mut buf = [0; 64];
    let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    let before = out.free_bits();
    out.write_vehicle(handle(1, 0), now, base).unwrap().unwrap();
    before - out.free_bits()
}

fn full_vehicle() -> Occupancy {
    Occupancy::EMPTY
        .with(Seat::Driver, handle(1, 0))
        .with(Seat::FrontRight, handle(2, 0))
        .with(Seat::RearLeft, handle(3, 0))
        .with(Seat::RearRight, handle(4, 0))
}

#[test]
fn record_sizes_match_the_plan_tables() {
    assert_eq!(ped_bits(&PED_BASE, Some(&PED_BASE)), 24);
    assert_eq!(ped_bits(&PED_MOVING, Some(&PED_BASE)), 83);
    let teleported = PedState {
        position: [9_000.0, 0.0, 0.0],
        ..PED_MOVING
    };
    assert_eq!(ped_bits(&teleported, Some(&PED_BASE)), 116);
    // No baseline: the absolute form plus health and flags.
    assert_eq!(ped_bits(&PED_MOVING, None), 116 + 8 + 4);

    assert_eq!(vehicle_bits(&VEHICLE_BASE, Some(&VEHICLE_BASE)), 24);
    assert_eq!(vehicle_bits(&VEHICLE_MOVING, Some(&VEHICLE_BASE)), 132);
    let boarded = VehicleState {
        occupancy: full_vehicle(),
        ..VEHICLE_BASE
    };
    assert_eq!(vehicle_bits(&boarded, Some(&VEHICLE_BASE)), 24 + 68);
    // Leaving costs the seat mask alone.
    assert_eq!(vehicle_bits(&VEHICLE_BASE, Some(&boarded)), 24 + 4);
}

#[test]
fn header_sizes_match_the_plan_table() {
    let mut buf = [0; 32];
    let snapshot = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    assert_eq!(snapshot.finish().unwrap().len() * 8, 88);
    let update = StateUpdateEncoder::new(&mut buf, &UPDATE).unwrap();
    assert_eq!(update.finish().unwrap().len() * 8, 160);
    let echo = EchoEncoder::new(&mut buf, &ECHO).unwrap();
    assert_eq!(echo.finish().unwrap().len() * 8, 80);
}

#[test]
fn golden_snapshot_decodes_and_encodes_to_the_same_bytes() {
    let golden = unhex(GOLDEN_SNAPSHOT);
    let mut input = SnapshotDecoder::new(&golden).unwrap();
    assert_eq!(*input.header(), SNAPSHOT);
    assert_eq!(input.remaining(), 3);
    let mut next = |base| {
        input
            .next(|_| Some(base))
            .unwrap()
            .expect("three records were announced")
    };
    let records = [
        next(Baseline::Ped(Some(&PED_BASE))),
        next(Baseline::Vehicle(Some(&VEHICLE_BASE))),
        next(Baseline::Ped(None)),
    ];
    assert_eq!(input.next(|_| None).unwrap(), None);
    // 1 cm codes: most centimetre values have no exact f32.
    let seated = PedState {
        position: [123_456, -654_321, 1_000].map(|code| CoordCodec::ABSOLUTE.decode(code)),
        ..PED_SEATED
    };
    assert_eq!(
        records,
        [
            Record::Ped(handle(5, 2), PED_MOVING),
            Record::Vehicle(handle(7, 0), VEHICLE_MOVING),
            Record::Ped(handle(9, 15), seated),
        ]
    );

    let encoded = snapshot(|out| {
        out.write_ped(handle(5, 2), &PED_MOVING, Some(&PED_BASE))
            .unwrap()
            .unwrap();
        out.write_vehicle(handle(7, 0), &VEHICLE_MOVING, Some(&VEHICLE_BASE))
            .unwrap()
            .unwrap();
        out.write_ped(handle(9, 15), &PED_SEATED, None)
            .unwrap()
            .unwrap();
    });
    assert_eq!(encoded, golden);
}

#[test]
fn golden_update_and_echo_headers_round_trip() {
    let mut buf = [0; 32];
    let golden = unhex(GOLDEN_UPDATE);
    let encoded = StateUpdateEncoder::new(&mut buf, &UPDATE).unwrap().finish();
    assert_eq!(encoded.unwrap(), golden);
    assert_eq!(*StateUpdateDecoder::new(&golden).unwrap().header(), UPDATE);

    let golden = unhex(GOLDEN_ECHO);
    let encoded = EchoEncoder::new(&mut buf, &ECHO).unwrap().finish();
    assert_eq!(encoded.unwrap(), golden);
    assert_eq!(*EchoDecoder::new(&golden).unwrap().header(), ECHO);
}

#[test]
fn a_full_snapshot_has_no_baseline_on_both_ends() {
    let full = SnapshotHeader {
        baseline: None,
        ..SNAPSHOT
    };
    let mut buf = [0; 16];
    let bytes = SnapshotEncoder::new(&mut buf, &full).unwrap().finish();
    let decoded = *SnapshotDecoder::new(bytes.unwrap()).unwrap().header();
    assert_eq!(decoded, full);

    let own = SnapshotHeader {
        baseline: Some(SNAPSHOT.seq),
        ..SNAPSHOT
    };
    assert_eq!(
        SnapshotEncoder::new(&mut buf, &own).unwrap_err(),
        Error::SelfBaseline { seq: 0x0a0b }
    );
}

#[test]
fn every_seat_combination_round_trips() {
    let seats = [
        Seat::Driver,
        Seat::FrontRight,
        Seat::RearLeft,
        Seat::RearRight,
    ];
    for taken in 0..16u16 {
        let occupancy = seats
            .into_iter()
            .enumerate()
            .filter(|(seat, _)| taken & (1 << seat) != 0)
            .fold(Occupancy::EMPTY, |occupancy, (index, seat)| {
                occupancy.with(seat, handle(100 + index as u16, 3))
            });
        let now = VehicleState {
            occupancy,
            ..VEHICLE_MOVING
        };
        let bytes = snapshot(|out| {
            out.write_vehicle(handle(1, 0), &now, None)
                .unwrap()
                .unwrap();
        });
        let mut input = SnapshotDecoder::new(&bytes).unwrap();
        let record = input.next(|_| Some(Baseline::Vehicle(None))).unwrap();
        assert_eq!(record, Some(Record::Vehicle(handle(1, 0), now)));
    }
}

/// The D1 case of networking.md §10.2: each message is within one byte per
/// record of the documented size.
#[test]
fn eight_player_messages_match_the_bandwidth_table() {
    let documented = |header: f32, peds: f32, vehicles: f32| header + peds * 10.4 + vehicles * 16.5;
    let close = |actual: usize, documented: f32, records: f32| {
        assert!(
            (actual as f32 - documented).abs() <= records,
            "{actual} B against {documented} B"
        );
    };

    let bytes = snapshot(|out| {
        for index in 0..7 {
            out.write_ped(handle(index, 0), &PED_MOVING, Some(&PED_BASE))
                .unwrap()
                .unwrap();
        }
        for index in 7..10 {
            out.write_vehicle(handle(index, 0), &VEHICLE_MOVING, Some(&VEHICLE_BASE))
                .unwrap()
                .unwrap();
        }
    });
    // 1 065 bits: the plan's "133 B" rounds down.
    assert_eq!(bytes.len(), 134);
    close(bytes.len(), documented(10.0, 7.0, 3.0), 10.0);

    let mut buf = [0; 64];
    let mut echo = EchoEncoder::new(&mut buf, &ECHO).unwrap();
    echo.write_ped(handle(0, 0), &PED_MOVING, Some(&PED_BASE))
        .unwrap()
        .unwrap();
    echo.write_vehicle(handle(1, 0), &VEHICLE_MOVING, Some(&VEHICLE_BASE))
        .unwrap()
        .unwrap();
    assert_eq!(echo.finish().unwrap().len(), 37);

    let mut update = StateUpdateEncoder::new(&mut buf, &UPDATE).unwrap();
    update
        .write_ped(handle(0, 0), &PED_MOVING, Some(&PED_BASE))
        .unwrap()
        .unwrap();
    update
        .write_vehicle(handle(1, 0), &VEHICLE_MOVING, Some(&VEHICLE_BASE))
        .unwrap()
        .unwrap();
    assert_eq!(update.finish().unwrap().len(), 47);
}

/// Encoding each step against the returned state keeps both ends bit-equal and
/// the error bounded; encoding against the raw state would accumulate it.
#[test]
fn ten_thousand_deltas_do_not_drift() {
    let mut rng = Rng(1);
    let mut now = PED_BASE;
    let mut sender = PED_BASE;
    let mut receiver = PED_BASE;
    let mut buf = [0; 32];
    for step in 0..10_000 {
        for axis in &mut now.position {
            *axis += rng.unit() * 0.3;
        }
        now.yaw = rng.unit() * PI;
        let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
        let sent = out.write_ped(handle(1, 0), &now, Some(&sender));
        sender = sent.unwrap().unwrap();
        let bytes = out.finish().unwrap();

        let mut input = SnapshotDecoder::new(bytes).unwrap();
        let record = input.next(|_| Some(Baseline::Ped(Some(&receiver))));
        let Some(Record::Ped(_, state)) = record.unwrap() else {
            panic!("a ped record was sent");
        };
        receiver = state;
        assert_eq!(receiver, sender, "step {step}");
        for axis in 0..3 {
            // Half a 7.8125 mm step, plus f32 rounding at this distance.
            let error = (receiver.position[axis] - now.position[axis]).abs();
            assert!(error <= 0.004, "step {step}: {error} m");
        }
    }
}

#[test]
fn offsets_out_of_range_switch_to_the_absolute_form() {
    let at = |x: f32| PedState {
        position: [100.0 + x, 200.0, 30.0],
        ..PED_BASE
    };
    let largest = 16.0 - 16.0 / 2048.0;
    assert_eq!(ped_bits(&at(largest), Some(&PED_BASE)), 24 + 36);
    assert_eq!(ped_bits(&at(-16.0), Some(&PED_BASE)), 24 + 36);
    assert_eq!(ped_bits(&at(16.0), Some(&PED_BASE)), 24 + 69);
    assert_eq!(ped_bits(&at(-16.1), Some(&PED_BASE)), 24 + 69);
    assert_eq!(ped_bits(&at(f32::NAN), Some(&PED_BASE)), 24 + 69);
}

#[test]
fn a_record_that_does_not_fit_leaves_the_datagram_intact() {
    // One bit short of a second moving ped.
    let mut buf = [0xff; 11 + 20];
    let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    let write = |out: &mut SnapshotEncoder<'_>| {
        out.write_ped(handle(1, 0), &PED_MOVING, Some(&PED_BASE))
            .unwrap()
    };
    assert_eq!(write(&mut out), Some(PED_MOVING));
    let free = out.free_bits();
    assert_eq!(write(&mut out), None);
    assert_eq!(out.free_bits(), free);

    let bytes = out.finish().unwrap();
    assert_eq!(bytes.len(), 22);
    let mut input = SnapshotDecoder::new(bytes).unwrap();
    assert_eq!(input.remaining(), 1);
    input
        .next(|_| Some(Baseline::Ped(Some(&PED_BASE))))
        .unwrap()
        .unwrap();
    assert_eq!(input.next(|_| None), Ok(None));
}

#[test]
fn the_record_cap_holds_on_both_ends() {
    let mut buf = [0; 1152];
    let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT).unwrap();
    let mut written = 0;
    while out
        .write_ped(handle(1, 0), &PED_BASE, Some(&PED_BASE))
        .unwrap()
        .is_some()
    {
        written += 1;
    }
    assert_eq!(written, MAX_RECORDS_PER_DATAGRAM);

    let mut bytes = snapshot(|_| {});
    // The count sits at bits 75..87; 211 is one more than the cap.
    let count = (MAX_RECORDS_PER_DATAGRAM as u16 + 1) << 3;
    bytes[9] |= count as u8;
    bytes[10] |= (count >> 8) as u8;
    assert_eq!(
        SnapshotDecoder::new(&bytes).unwrap_err(),
        Error::TooManyRecords {
            count: 211,
            max: 210
        }
    );
}

#[test]
fn malformed_datagrams_name_what_is_wrong() {
    let ped = |_| Some(Baseline::Ped(Some(&PED_BASE)));
    let one_ped = snapshot(|out| {
        out.write_ped(handle(1, 0), &PED_MOVING, Some(&PED_BASE))
            .unwrap()
            .unwrap();
    });
    let first = |bytes: &[u8], base: Option<Baseline<'_>>| {
        SnapshotDecoder::new(bytes).unwrap().next(|_| base)
    };

    assert_eq!(
        EchoDecoder::new(&one_ped).unwrap_err(),
        Error::WrongDatagramKind {
            expected: DatagramKind::Echo,
            found: DatagramKind::Snapshot
        }
    );
    assert_eq!(
        DatagramKind::of(&[3]),
        Err(Error::UnknownDatagramKind { found: 3 })
    );
    assert_eq!(
        first(&one_ped, None),
        Err(Error::UnknownHandle {
            handle: handle(1, 0)
        })
    );
    assert_eq!(
        first(&one_ped, Some(Baseline::Ped(None))),
        Err(Error::MissingBaseline {
            handle: handle(1, 0)
        })
    );

    // The mask is the third record byte, after the 11-byte header.
    for (mask, base) in [
        (0b1000_0000, Baseline::Ped(Some(&PED_BASE))),
        (0b0000_0011, Baseline::Ped(Some(&PED_BASE))),
        (0b0100_0000, Baseline::Vehicle(Some(&VEHICLE_BASE))),
        (0b1000_0000, Baseline::Vehicle(Some(&VEHICLE_BASE))),
    ] {
        let mut bytes = one_ped.clone();
        bytes[13] = mask;
        assert_eq!(
            first(&bytes, Some(base)),
            Err(Error::InvalidRecordMask { mask })
        );
    }

    let mut trailing = one_ped.clone();
    trailing.push(0);
    let mut input = SnapshotDecoder::new(&trailing).unwrap();
    input.next(ped).unwrap().unwrap();
    assert_eq!(input.next(ped), Err(Error::TrailingBits { bits: 8 }));

    let mut padded = one_ped;
    *padded.last_mut().unwrap() |= 0x80;
    let mut input = SnapshotDecoder::new(&padded).unwrap();
    input.next(ped).unwrap().unwrap();
    assert_eq!(input.next(ped), Err(Error::TrailingBits { bits: 5 }));
}

/// Every truncation of a valid datagram and a million random bytes: decoding
/// ends with an error or a clean end, never a panic or an endless loop.
#[test]
fn hostile_bytes_never_panic() {
    let drain = |bytes: &[u8]| -> Result<usize> {
        let mut records = 0;
        let mut input = SnapshotDecoder::new(bytes)?;
        while input
            .next(|handle| {
                Some(match handle.index() % 4 {
                    0 => Baseline::Ped(None),
                    1 => Baseline::Vehicle(None),
                    2 => Baseline::Ped(Some(&PED_BASE)),
                    _ => Baseline::Vehicle(Some(&VEHICLE_BASE)),
                })
            })?
            .is_some()
        {
            records += 1;
        }
        Ok(records)
    };

    let golden = unhex(GOLDEN_SNAPSHOT);
    for len in 0..golden.len() {
        assert!(drain(&golden[..len]).is_err(), "{len} bytes");
    }

    let mut rng = Rng(7);
    for round in 0..20_000 {
        let mut bytes: Vec<u8> = (0..round % 100).map(|_| rng.next() as u8).collect();
        if let Some(first) = bytes.first_mut() {
            // Always a snapshot, so the records are reached.
            *first = *first & !0b111 | DatagramKind::Snapshot as u8;
        }
        if let Ok(records) = drain(&bytes) {
            assert!(records <= MAX_RECORDS_PER_DATAGRAM);
        }
        let _ = StateUpdateDecoder::new(&bytes);
        let _ = EchoDecoder::new(&bytes);
    }
}

#[test]
fn encoding_and_decoding_allocate_nothing() {
    let mut buf = [0; TARGET_DATAGRAM_PAYLOAD];
    let boarded = VehicleState {
        occupancy: full_vehicle(),
        ..VEHICLE_MOVING
    };
    let (records, allocations) = count_allocations(|| -> Result<usize> {
        let mut out = SnapshotEncoder::new(&mut buf, &SNAPSHOT)?;
        out.write_ped(handle(0, 0), &PED_MOVING, Some(&PED_BASE))?;
        out.write_vehicle(handle(1, 0), &boarded, None)?;
        let bytes = out.finish()?;
        let mut input = SnapshotDecoder::new(bytes)?;
        let mut records = 0;
        while input
            .next(|handle| {
                Some(match handle.index() {
                    0 => Baseline::Ped(Some(&PED_BASE)),
                    _ => Baseline::Vehicle(None),
                })
            })?
            .is_some()
        {
            records += 1;
        }
        Ok(records)
    });
    assert_eq!(records, Ok(2));
    assert_eq!(allocations, 0);
}

/// xorshift64*: enough to vary the inputs without a dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32
    }

    /// A value in `-1.0..=1.0`.
    fn unit(&mut self) -> f32 {
        self.next() as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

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

fn count_allocations<T>(run: impl FnOnce() -> T) -> (T, usize) {
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|counting| counting.set(true));
    let result = run();
    COUNTING.with(|counting| counting.set(false));
    (result, ALLOCATIONS.with(Cell::get))
}
