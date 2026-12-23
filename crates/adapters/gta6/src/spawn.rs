//! Creating peds and vehicles, one step in each tick (game-adapter.md §14).
//!
//! The game creates them in a task that takes some frames. The script that asked has to hold the
//! task until it is over: the game takes away a task that nobody holds, and releasing one that still
//! runs corrupts its script heap. So a task is released once, when it is done, and never before.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use sixm_game_api::{EntityHandle, EntityKind, Heading, ModelKey, SpawnId, SpawnStatus, Vec3};
use sixm_telemetry::Clock;
use sixm_telemetry::metrics::{Counter, Gauge, Histogram, Registry, names};

use crate::build_data::{BuildData, CreateData, ProgramData, SpawnData, TemplateCell};
use crate::cell::{Cell, float, vector};
use crate::error::{Error, Result};
use crate::invoker::Invoker;
use crate::memory::Memory;
use crate::program::Program;
use crate::raw::Process;

/// Spawns that are worked on at once (initial). The others wait for their turn.
pub const AT_ONCE: usize = 4;
/// Spawns there is room for, with those that wait and those that are late.
const ROOM: usize = 128;
/// Results kept for whoever asks. That happens in the next frame, so this is plenty.
const RESULTS: usize = 256;
/// Ticks in which a new entity has to be found in the world (initial).
const ARRIVAL: u64 = 60;
/// After this many times the timeout a late task counts as leaked. It is looked at still.
const LEAKED_AFTER: u64 = 10;
/// The status of a task that is over.
const DONE: u8 = 5;
/// Bounds of the time a spawn takes, in milliseconds. A task takes about 200 (SPAWNING.md of the
/// reference), and a player may take 2,000 to appear (D1).
pub const LATENCY_BOUNDS_MS: &[u64] = &[
    25, 50, 100, 150, 200, 300, 400, 600, 800, 1_000, 1_500, 2_000, 5_000,
];

/// What is to be created.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpawnRequest {
    /// A ped or a vehicle.
    pub kind: EntityKind,
    /// Its model.
    pub model: ModelKey,
    /// Where.
    pub position: Vec3,
    /// Where it looks.
    pub heading: Heading,
}

/// The tasks SixM holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinLedger {
    /// Those that run and have time left.
    pub in_flight: usize,
    /// Those that should be over and are not.
    pub late: usize,
    /// How many were late for so long that they will never end.
    pub leaked: u64,
}

/// The metrics of the spawns.
#[derive(Clone, Copy, Debug)]
pub struct SpawnMetrics {
    in_flight: Gauge,
    leaked: Counter,
    latency: Histogram,
}

impl SpawnMetrics {
    /// Registers them.
    pub fn register(registry: &Registry) -> sixm_telemetry::Result<Self> {
        Ok(Self {
            in_flight: registry.gauge(names::CLIENT_SPAWN_PINS_IN_FLIGHT)?,
            leaked: registry.counter(names::CLIENT_SPAWN_PINS_LEAKED_TOTAL)?,
            latency: registry.histogram(names::CLIENT_SPAWN_LATENCY_MS, LATENCY_BOUNDS_MS)?,
        })
    }
}

/// What the helper of the game writes into to hold a task. It stays where it is until the task is
/// released, because the game may know its address.
type Holder = Box<[u64; 4]>;

#[derive(Debug)]
enum State {
    /// Waits until fewer are worked on.
    Waiting,
    /// The model was asked for.
    Loading { since: u64 },
    /// The game works on it, and SixM holds the task.
    Running {
        holder: Holder,
        since: u64,
        is_late: bool,
        is_leaked: bool,
    },
    /// The game says it is done. The task is released.
    Arriving { entity: EntityHandle, since: u64 },
}

#[derive(Debug)]
struct Spawn {
    id: SpawnId,
    request: SpawnRequest,
    asked_us: i64,
    state: State,
}

/// Everything that is being created.
pub struct Spawner {
    data: SpawnData,
    layout: ProgramData,
    late_poll_ticks: u64,
    /// Address of the image of the game.
    image: usize,
    memory: Memory,
    /// The slot of the thread local storage in which the game was found last.
    slot: Option<usize>,
    spawns: VecDeque<Spawn>,
    /// How many of them have no step in this tick yet.
    left: usize,
    results: VecDeque<(SpawnId, SpawnStatus)>,
    tick: u64,
    last_id: u32,
    leaked: u64,
    metrics: SpawnMetrics,
    clock: Arc<dyn Clock>,
}

impl Spawner {
    /// One for the game whose image is mapped at `image`.
    pub fn new(
        data: &BuildData,
        image: Range<usize>,
        metrics: SpawnMetrics,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            data: data.spawn.clone(),
            layout: data.program,
            late_poll_ticks: data.tick.late_poll_frames.max(1),
            image: image.start,
            memory: Memory::new(image),
            slot: None,
            spawns: VecDeque::with_capacity(ROOM),
            left: 0,
            results: VecDeque::with_capacity(RESULTS),
            tick: 0,
            last_id: 0,
            leaked: 0,
            metrics,
            clock,
        }
    }

    /// Asks for an entity, which takes some ticks. `None` when there is no room for another.
    pub fn spawn(&mut self, request: SpawnRequest) -> Option<SpawnId> {
        if self.spawns.len() == ROOM {
            return None;
        }
        self.last_id = self.last_id.wrapping_add(1);
        let id = SpawnId(self.last_id);
        self.spawns.push_back(Spawn {
            id,
            request,
            asked_us: self.clock.monotonic_us().0,
            state: State::Waiting,
        });
        Some(id)
    }

    /// How far a spawn is. One that nobody knows any more has failed.
    pub fn status(&self, id: SpawnId) -> SpawnStatus {
        if self.spawns.iter().any(|spawn| spawn.id == id) {
            return SpawnStatus::Pending;
        }
        let found = self.results.iter().find(|(known, _)| *known == id);
        found.map_or(SpawnStatus::Failed, |(_, status)| *status)
    }

    /// The tasks SixM holds.
    pub fn pins(&self) -> PinLedger {
        let count = |late: bool| {
            let is_one = |spawn: &&Spawn| matches!(spawn.state, State::Running { is_late, .. } if is_late == late);
            self.spawns.iter().filter(is_one).count()
        };
        PinLedger {
            in_flight: count(false),
            late: count(true),
            leaked: self.leaked,
        }
    }

    /// A tick begins: everything may do another step.
    pub fn next_tick(&mut self) {
        self.tick += 1;
        self.left = self.spawns.len();
        self.memory.next_tick();
    }

    /// How many still have to do their step in this tick.
    pub fn waiting(&self) -> usize {
        self.left
    }

    /// How many there are that have no result yet.
    pub fn len(&self) -> usize {
        self.spawns.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.spawns.is_empty()
    }

    /// The next one does its step. Those a tick had no time for are the first in the next. Gives the
    /// entity if it is in the world now.
    pub fn step_next<P: Process>(
        &mut self,
        invoker: &mut Invoker<P>,
    ) -> Option<(EntityKind, EntityHandle)> {
        self.left = self.left.saturating_sub(1);
        let mut spawn = self.spawns.pop_front()?;
        let kind = spawn.request.kind;
        let status = match self.step(invoker, &mut spawn) {
            Ok(None) => {
                self.spawns.push_back(spawn);
                self.publish();
                return None;
            }
            Ok(Some(entity)) => {
                let took_us = self.clock.monotonic_us().0.saturating_sub(spawn.asked_us);
                let took_ms = u64::try_from(took_us / 1_000).unwrap_or(0);
                self.metrics.latency.record(took_ms);
                tracing::info!(id = spawn.id.0, kind = ?spawn.request.kind, took_ms, "spawned");
                SpawnStatus::Done(entity)
            }
            Err(error) => {
                let SpawnRequest { kind, model, .. } = spawn.request;
                let model = format_args!("{:#018x}", model.0);
                tracing::warn!(id = spawn.id.0, ?kind, %model, %error, "not spawned");
                SpawnStatus::Failed
            }
        };
        if self.results.len() == RESULTS {
            self.results.pop_front();
        }
        self.results.push_back((spawn.id, status));
        self.publish();
        let is_loading =
            |other: &Spawn| other.request.model == spawn.request.model && other.is_active();
        // The model was asked for, unless it failed before its turn.
        if !matches!(spawn.state, State::Waiting) && !self.spawns.iter().any(is_loading) {
            let released = invoker.release_model(spawn.request.model);
            released.unwrap_or_else(|error| tracing::debug!(%error, "the model stays loaded"));
        }
        match status {
            SpawnStatus::Done(entity) => Some((kind, entity)),
            _ => None,
        }
    }

    fn publish(&self) {
        let in_flight = self.pins().in_flight;
        self.metrics
            .in_flight
            .set(i64::try_from(in_flight).unwrap_or(i64::MAX));
    }

    /// One step. An entity when there is nothing left to do, an error when there never will be one.
    /// While the task is held nothing may be an error: whoever fails here is forgotten, and its task
    /// would be held forever.
    fn step<P: Process>(
        &mut self,
        invoker: &mut Invoker<P>,
        spawn: &mut Spawn,
    ) -> Result<Option<EntityHandle>> {
        let (tick, timeout) = (self.tick, self.data.timeout_frames);
        let model = spawn.request.model;
        match &mut spawn.state {
            State::Waiting => {
                if self.spawns.iter().filter(|it| it.is_active()).count() < AT_ONCE {
                    invoker.request_model(model)?;
                    spawn.state = State::Loading { since: tick };
                }
            }
            State::Loading { since } => {
                let is_over = tick - *since >= timeout;
                if !invoker.has_model_loaded(model)? {
                    return if is_over {
                        Err(Error::ModelNotLoaded)
                    } else {
                        Ok(None)
                    };
                }
                match self.create(invoker, &spawn.request) {
                    Ok(holder) => {
                        spawn.state = State::Running {
                            holder,
                            since: tick,
                            is_late: false,
                            is_leaked: false,
                        };
                    }
                    // Nothing was called yet. The next tick may find the program.
                    Err(Error::NoProgram | Error::BadRead { .. }) if !is_over => {}
                    Err(error) => return Err(error),
                }
            }
            State::Running {
                holder,
                since,
                is_late,
                is_leaked,
            } => {
                let age = tick - *since;
                if *is_late && age % self.late_poll_ticks != 0 {
                    return Ok(None);
                }
                let Some(result) = read_result(
                    invoker.process(),
                    &mut self.memory,
                    &self.data,
                    &self.layout,
                    &mut self.slot,
                    holder[0] as u32,
                ) else {
                    if age >= timeout && !*is_late {
                        *is_late = true;
                        tracing::warn!(id = spawn.id.0, "a spawn is late");
                    }
                    if age >= timeout * LEAKED_AFTER && !*is_leaked {
                        *is_leaked = true;
                        self.leaked += 1;
                        self.metrics.leaked.add(1);
                        tracing::error!(id = spawn.id.0, "a spawn never ends and is held forever");
                    }
                    return Ok(None);
                };
                let unpin = self.image + self.data.unpin_rva;
                let holder = holder.as_mut_ptr() as usize;
                // SAFETY: the helper of the game that releases what `holder` holds. The task is over,
                // and this state, which is the only one with a holder, ends here.
                unsafe { invoker.process().call(unpin, holder, 0) };
                let entity = result?;
                spawn.state = State::Arriving {
                    entity,
                    since: tick,
                };
                return self.arrive(invoker, entity, tick);
            }
            &mut State::Arriving { entity, since } => return self.arrive(invoker, entity, since),
        }
        Ok(None)
    }

    fn arrive<P: Process>(
        &self,
        invoker: &mut Invoker<P>,
        entity: EntityHandle,
        since: u64,
    ) -> Result<Option<EntityHandle>> {
        if invoker.exists(entity)? {
            return Ok(Some(entity));
        }
        if self.tick - since >= ARRIVAL {
            return Err(Error::NotInWorld);
        }
        Ok(None)
    }

    /// Calls the native that creates it, and holds the task it returns.
    fn create<P: Process>(
        &mut self,
        invoker: &mut Invoker<P>,
        request: &SpawnRequest,
    ) -> Result<Holder> {
        let (process, memory) = (invoker.process(), &mut self.memory);
        let (how, native, name) = match request.kind {
            EntityKind::Ped => (
                &self.data.ped,
                invoker.natives().create_ped,
                "the native that creates peds",
            ),
            EntityKind::Vehicle => (
                &self.data.vehicle,
                invoker.natives().create_vehicle,
                "the native that creates vehicles",
            ),
        };
        let program = Program::current(process, memory, &self.layout, &mut self.slot)?;
        let token = program.task_token(process, memory, &self.layout, how.task_type)?;
        // With a wrong token the game crashes some time later, so there is no guess.
        let token = token.ok_or(Error::NoTaskType)?;
        let cells = cells(how, request, token);
        // SAFETY: the build data says what these cells are, and the token is one of this program.
        let task = unsafe { invoker.call_handler(name, native, &cells) }?;
        let task = task.first().map_or(0, |task| *task as usize);
        let len = self.data.entity_offset + size_of::<EntityHandle>();
        if task == 0 || !self.memory.region_readable(invoker.process(), task, len) {
            return Err(Error::NoTask);
        }
        let mut holder = Holder::default();
        let pin = self.image + self.data.pin_rva;
        // SAFETY: the helper of the game that takes a strong handle, with room for it and the object
        // the native just returned.
        unsafe {
            invoker
                .process()
                .call(pin, holder.as_mut_ptr() as usize, task)
        };
        if holder[0] as u32 == 0 {
            return Err(Error::NoTask);
        }
        Ok(holder)
    }
}

impl Spawn {
    /// Whether it counts as one of those that are worked on.
    fn is_active(&self) -> bool {
        match self.state {
            State::Waiting => false,
            State::Running { is_late, .. } => !is_late,
            State::Loading { .. } | State::Arriving { .. } => true,
        }
    }
}

/// The argument cells of a create native.
fn cells(how: &CreateData, request: &SpawnRequest, token: u32) -> Vec<Cell> {
    let [xy, z] = vector(request.position);
    let cell = |cell: &TemplateCell| match *cell {
        TemplateCell::Model => request.model.0,
        TemplateCell::PositionXy => xy,
        TemplateCell::PositionZ => z,
        TemplateCell::Heading => float(request.heading.0),
        TemplateCell::TaskToken => u64::from(token),
        TemplateCell::Literal(bits) => bits,
    };
    how.template.iter().map(cell).collect()
}

/// What a task has to say. `None` while it runs, and while it cannot be found.
fn read_result(
    process: &impl Process,
    memory: &mut Memory,
    data: &SpawnData,
    layout: &ProgramData,
    slot: &mut Option<usize>,
    handle: u32,
) -> Option<Result<EntityHandle>> {
    let program = Program::current(process, memory, layout, slot).ok()?;
    // The game moves its objects, so this is asked each time.
    let task = program.resolve_strong(process, memory, layout, handle)?;
    let [status] = memory
        .read_array(process, task.wrapping_add(data.status_offset))
        .ok()?;
    if status != DONE {
        return None;
    }
    let mut read = |offset: usize| memory.read_u64(process, task.wrapping_add(offset)).ok();
    let error = read(data.error_offset)?;
    let (a, b) = (read(data.entity_offset)?, read(data.entity_offset + 8)?);
    let entity = EntityHandle { a, b };
    Some(if error != 0 || entity == EntityHandle::default() {
        Err(Error::SpawnRefused)
    } else {
        Ok(entity)
    })
}

#[cfg(test)]
mod tests;
