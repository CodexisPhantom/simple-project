use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use sixm_telemetry::MonotonicUs;

use super::*;
use crate::test_support::script::{HEAP, IMAGE, Script, hash};
use crate::test_support::{FakeProcess, RAW, game_in, native_address};

const TASKS: usize = HEAP + 0xa000;
const TASK_SIZE: usize = 0x40;
const TIMEOUT: u64 = 300;
const PED: EntityHandle = EntityHandle { a: 0x77, b: 0x88 };
const REQUEST: SpawnRequest = SpawnRequest {
    kind: EntityKind::Ped,
    model: ModelKey(0x6b13_b6b4_3f95_9856),
    position: Vec3 {
        x: 1.0,
        y: 2.0,
        z: 3.0,
    },
    heading: Heading(90.0),
};

/// What the game was asked for, and how it answers.
#[derive(Default)]
struct Told {
    creates: AtomicU32,
    pins: AtomicU32,
    unpins: AtomicU32,
    requests: AtomicU32,
    releases: AtomicU32,
    model_is_missing: AtomicBool,
    pin_fails: AtomicBool,
    entity_is_missing: AtomicBool,
}

impl Told {
    fn count(counter: &AtomicU32) -> u32 {
        counter.load(Ordering::Relaxed)
    }
}

struct Still;

impl Clock for Still {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(0)
    }

    fn unix_ms(&self) -> i64 {
        0
    }
}

struct Stage {
    invoker: Invoker<FakeProcess>,
    spawner: Spawner,
    data: BuildData,
    told: Arc<Told>,
}

impl Stage {
    fn new() -> Self {
        let mut data = BuildData::parse(RAW).expect("the committed file");
        data.spawn.ped.task_type = hash(1, 7);
        Self::with(data)
    }

    fn with(data: BuildData) -> Self {
        let mut script = Script::new(16);
        // The task number n has the strong handle number n.
        for index in 1..=2 * AT_ONCE {
            script.pin(TASKS + index * TASK_SIZE);
        }
        let mut invoker = game_in(
            script.process,
            &[
                ("REQUEST_MODEL", |_, _| {}),
                ("HAS_MODEL_LOADED", |_, _| {}),
                ("SET_MODEL_AS_NO_LONGER_NEEDED", |_, _| {}),
                ("DOES_ENTITY_EXIST", |_, _| {}),
            ],
        );
        let told = Arc::new(Told::default());
        let process = invoker.process_mut();
        let mut native = |name: &str, answer: fn(&Told, &mut [Cell], &mut [Cell])| {
            let told = Arc::clone(&told);
            let answer = move |_: &_, args: &mut [Cell], ret: &mut [Cell]| answer(&told, args, ret);
            process
                .natives
                .insert(native_address(name), Box::new(answer));
        };
        native("REQUEST_MODEL", |told, args, _| {
            assert_eq!(args, [REQUEST.model.0, 0]);
            told.requests.fetch_add(1, Ordering::Relaxed);
        });
        native("HAS_MODEL_LOADED", |told, _, ret| {
            ret[0] = u64::from(!told.model_is_missing.load(Ordering::Relaxed));
        });
        native("SET_MODEL_AS_NO_LONGER_NEEDED", |told, _, _| {
            told.releases.fetch_add(1, Ordering::Relaxed);
        });
        native("DOES_ENTITY_EXIST", |told, args, ret| {
            assert_eq!(args, [PED.a, PED.b]);
            ret[0] = u64::from(!told.entity_is_missing.load(Ordering::Relaxed));
        });
        native("VI_CREATE_PED_ASYNC", |told, args, ret| {
            let [xy, z] = vector(REQUEST.position);
            assert_eq!(args[..4], [REQUEST.model.0, xy, z, float(90.0)]);
            // Type 7 of the second range, whose first token is 0x400.
            assert_eq!(args[13], 0x407);
            let number = told.creates.fetch_add(1, Ordering::Relaxed) + 1;
            ret[0] = (TASKS + number as usize * TASK_SIZE) as u64;
        });
        let pinned = Arc::clone(&told);
        let pin = move |holder: usize, task: usize| {
            pinned.pins.fetch_add(1, Ordering::Relaxed);
            let number = (task - TASKS) / TASK_SIZE;
            let handle = if pinned.pin_fails.load(Ordering::Relaxed) {
                0
            } else {
                0x8000_0000 | (number as u64) << 4
            };
            // SAFETY: the holder of the spawner, with room for four numbers.
            unsafe { *(holder as *mut u64) = handle };
            0
        };
        let released = Arc::clone(&told);
        let unpin = move |holder: usize, _: usize| {
            // SAFETY: as above.
            assert_ne!(unsafe { *(holder as *const u64) }, 0, "it holds something");
            released.unpins.fetch_add(1, Ordering::Relaxed);
            0
        };
        process
            .helpers
            .insert(IMAGE + data.spawn.pin_rva, Box::new(pin));
        process
            .helpers
            .insert(IMAGE + data.spawn.unpin_rva, Box::new(unpin));
        let metrics = SpawnMetrics::register(&Registry::new()).expect("new names");
        let spawner = Spawner::new(&data, IMAGE..IMAGE + 0x1000, metrics, Arc::new(Still));
        Self {
            invoker,
            spawner,
            data,
            told,
        }
    }

    fn spawn(&mut self) -> SpawnId {
        self.spawner.spawn(REQUEST).expect("there is room")
    }

    /// Ticks with time for everything.
    fn ticks(&mut self, count: u64) {
        for _ in 0..count {
            self.spawner.next_tick();
            while self.spawner.waiting() > 0 {
                self.spawner.step_next(&mut self.invoker);
            }
        }
    }

    /// The game is done with task number `number`.
    fn end(&mut self, number: usize, error: usize, entity: EntityHandle) {
        let task = TASKS + number * TASK_SIZE;
        let (data, process) = (&self.data.spawn, self.invoker.process_mut());
        process.write_u64(task + data.error_offset, error);
        process.write_u64(task + data.entity_offset, entity.a as usize);
        process.write_u64(task + data.entity_offset + 8, entity.b as usize);
        process.write(task + data.status_offset, &[DONE]);
    }

    fn counts(&self) -> [u32; 3] {
        [&self.told.creates, &self.told.pins, &self.told.unpins].map(Told::count)
    }

    fn pins(&self) -> (usize, usize, u64) {
        let PinLedger {
            in_flight,
            late,
            leaked,
        } = self.spawner.pins();
        (in_flight, late, leaked)
    }
}

#[test]
fn poll_advances_one_step_per_tick() {
    let mut stage = Stage::new();
    let id = stage.spawn();
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
    stage.ticks(1);
    assert_eq!((stage.counts(), stage.pins()), ([0, 0, 0], (0, 0, 0)));
    assert_eq!(Told::count(&stage.told.requests), 1);
    stage.ticks(1);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (1, 0, 0)));
    stage.ticks(5);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (1, 0, 0)));
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);

    stage.end(1, 0, PED);
    stage.ticks(1);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 1], (0, 0, 0)));
    assert_eq!(stage.spawner.status(id), SpawnStatus::Done(PED));
    assert_eq!(Told::count(&stage.told.releases), 1);
}

#[test]
fn unpin_is_called_exactly_once() {
    let mut stage = Stage::new();
    stage.spawn();
    stage.ticks(2);
    stage.end(1, 0, PED);
    stage.ticks(50);
    assert_eq!(stage.counts(), [1, 1, 1]);
}

#[test]
fn handle_reaches_the_caller_only_after_unpin_and_exists() {
    let mut stage = Stage::new();
    stage.told.entity_is_missing.store(true, Ordering::Relaxed);
    let id = stage.spawn();
    stage.ticks(2);
    stage.end(1, 0, PED);
    stage.ticks(3);
    assert_eq!(stage.counts(), [1, 1, 1]);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
    stage.told.entity_is_missing.store(false, Ordering::Relaxed);
    stage.ticks(1);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Done(PED));

    stage.told.entity_is_missing.store(true, Ordering::Relaxed);
    let id = stage.spawn();
    stage.ticks(2);
    stage.end(2, 0, PED);
    stage.ticks(ARRIVAL);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
    stage.ticks(1);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Failed);
    assert_eq!(stage.counts(), [2, 2, 2]);
}

#[test]
fn model_timeout_fails_without_calling_create() {
    let mut stage = Stage::new();
    stage.told.model_is_missing.store(true, Ordering::Relaxed);
    let id = stage.spawn();
    stage.ticks(TIMEOUT);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
    stage.ticks(1);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Failed);
    assert_eq!(stage.counts(), [0, 0, 0]);
    assert_eq!(Told::count(&stage.told.releases), 1);
}

#[test]
fn no_task_token_never_calls_create() {
    let mut data = BuildData::parse(RAW).expect("the committed file");
    data.spawn.ped.task_type = 0xbad;
    let mut stage = Stage::with(data);
    let id = stage.spawn();
    stage.ticks(2);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Failed);
    assert_eq!(stage.counts(), [0, 0, 0]);
}

/// Between two scripts no program runs. That is no reason to give up.
#[test]
fn without_a_program_a_spawn_waits() {
    let mut stage = Stage::new();
    let slots = stage.invoker.process().slots;
    stage.invoker.process_mut().slots = 0;
    let id = stage.spawn();
    stage.ticks(20);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
    assert_eq!(stage.counts(), [0, 0, 0]);
    stage.invoker.process_mut().slots = slots;
    stage.ticks(1);
    assert_eq!(stage.counts(), [1, 1, 0]);
    // A task that runs is not lost either.
    stage.invoker.process_mut().slots = 0;
    stage.end(1, 0, PED);
    stage.ticks(5);
    assert_eq!(stage.counts(), [1, 1, 0]);
    stage.invoker.process_mut().slots = slots;
    stage.ticks(1);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Done(PED));
}

#[test]
fn pin_returning_zero_is_pin_failed() {
    let mut stage = Stage::new();
    stage.told.pin_fails.store(true, Ordering::Relaxed);
    let id = stage.spawn();
    stage.ticks(2);
    assert_eq!(stage.spawner.status(id), SpawnStatus::Failed);
    // There is nothing to release.
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (0, 0, 0)));
}

#[test]
fn error_object_fails_the_task() {
    for (error, entity) in [(0x99, PED), (0, EntityHandle::default())] {
        let mut stage = Stage::new();
        let id = stage.spawn();
        stage.ticks(2);
        stage.end(1, error, entity);
        stage.ticks(1);
        assert_eq!(stage.spawner.status(id), SpawnStatus::Failed);
        assert_eq!((stage.counts(), stage.pins()), ([1, 1, 1], (0, 0, 0)));
    }
}

#[test]
fn task_past_timeout_moves_to_the_late_list() {
    let mut stage = Stage::new();
    let id = stage.spawn();
    stage.ticks(1 + TIMEOUT);
    assert_eq!(stage.pins(), (1, 0, 0));
    stage.ticks(1);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (0, 1, 0)));
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
}

#[test]
fn late_task_completing_is_read_and_unpinned() {
    let mut stage = Stage::new();
    let id = stage.spawn();
    stage.ticks(2 + TIMEOUT);
    stage.end(1, 0, PED);
    // It is looked at every 30 ticks.
    stage.ticks(29);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (0, 1, 0)));
    stage.ticks(1);
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 1], (0, 0, 0)));
    assert_eq!(stage.spawner.status(id), SpawnStatus::Done(PED));
}

#[test]
fn late_task_never_completing_counts_a_leaked_pin() {
    let mut stage = Stage::new();
    let id = stage.spawn();
    stage.ticks(1 + TIMEOUT * LEAKED_AFTER);
    assert_eq!(stage.pins(), (0, 1, 0));
    stage.ticks(1000);
    // Counted once, and never released.
    assert_eq!((stage.counts(), stage.pins()), ([1, 1, 0], (0, 1, 1)));
    assert_eq!(stage.spawner.status(id), SpawnStatus::Pending);
}

#[test]
fn rate_limit_bounds_spawns_per_tick() {
    let mut stage = Stage::new();
    let ids: Vec<_> = (0..AT_ONCE + 2).map(|_| stage.spawn()).collect();
    stage.ticks(10);
    assert_eq!(stage.pins(), (AT_ONCE, 0, 0));
    // One that is done makes room for the next one, and so does one that is late.
    stage.end(1, 0, PED);
    stage.ticks(3);
    assert_eq!(stage.spawner.status(ids[0]), SpawnStatus::Done(PED));
    assert_eq!((stage.counts(), stage.pins()), ([5, 5, 1], (AT_ONCE, 0, 0)));
    // The others still need the model.
    assert_eq!(Told::count(&stage.told.releases), 0);
    stage.ticks(TIMEOUT);
    assert_eq!(stage.counts()[0], 6);
}

#[test]
fn what_a_tick_has_no_time_for_comes_first_in_the_next() {
    let mut stage = Stage::new();
    let ids = [stage.spawn(), stage.spawn()];
    for _ in 0..4 {
        stage.spawner.next_tick();
        assert_eq!(stage.spawner.waiting(), 2);
        stage.spawner.step_next(&mut stage.invoker);
        assert_eq!(stage.spawner.waiting(), 1);
    }
    // Two steps each.
    assert_eq!(stage.counts(), [2, 2, 0]);
    stage.end(1, 0, PED);
    stage.end(2, 0, PED);
    stage.ticks(1);
    for id in ids {
        assert_eq!(stage.spawner.status(id), SpawnStatus::Done(PED));
    }
}

#[test]
fn there_is_an_end_to_what_waits() {
    let mut stage = Stage::new();
    for _ in 0..ROOM {
        stage.spawn();
    }
    assert_eq!(stage.spawner.spawn(REQUEST), None);
    assert_eq!(stage.spawner.status(SpawnId(9_999)), SpawnStatus::Failed);
}
