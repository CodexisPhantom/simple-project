//! Threads and timeouts: what a script wants to go on with later (scripting.md §4.5).
//!
//! A thread is a coroutine and an entry in a queue, with no stack of the system behind it. The queue
//! is one for all resources of a side, so whoever has waited longest is next, also when a tick had no
//! time left for it.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mlua::{Function, Thread, Value};
use sixm_security::ResourceId;
use sixm_telemetry::{Clock, MonotonicUs};

use crate::call::{Caller, HostResult};
use crate::diagnostics::Origin;
use crate::generated::api::Timers;
use crate::generated::types::{ErrorKind, HandlerId, HostError, ThreadId, TimerId};

/// Timeouts one resource may have open. They are kept outside its memory.
const MAX_TIMEOUTS: usize = 1024;

/// Handlers of one resource that may wait for their turn, at least. An event in a loop makes more
/// in one tick than all ticks after it can run.
pub(crate) const LEAST_PENDING: usize = 1024;

/// When something is due in microseconds, and which was made first.
type Place = (i64, u64);

/// What is due.
pub(crate) enum Work {
    /// A coroutine that waits, or did not start yet.
    Thread(Thread),
    /// A function that becomes a coroutine when its time has come.
    Timeout(HandlerId),
    /// The handler of an event or a command, which becomes a coroutine and gets the values.
    Handler(Function, Arguments),
}

/// What a handler is called with, held inline: an event gives two values and a command three.
#[derive(Default)]
pub(crate) enum Arguments {
    #[default]
    Nothing,
    One(Value),
    Two([Value; 2]),
    Three([Value; 3]),
}

pub(crate) struct Entry {
    pub(crate) resource: ResourceId,
    pub(crate) work: Work,
    pub(crate) origin: Origin,
    /// Its place, which it keeps when a tick has no time for it.
    place: Place,
}

pub(crate) struct Scheduler {
    clock: Arc<dyn Clock>,
    started_us: i64,
    queue: Mutex<Queue>,
}

#[derive(Default)]
struct Queue {
    due: BTreeMap<Place, Entry>,
    /// Where the timeouts are, by the number their script knows.
    timeouts: BTreeMap<(ResourceId, TimerId), Place>,
    /// How many of them each resource has open.
    open_timeouts: BTreeMap<ResourceId, usize>,
    /// How many handlers wait for their turn.
    handlers: BTreeMap<ResourceId, usize>,
    made: u64,
    /// The time of the tick that runs. All of it happens at once, so a replay does the same.
    tick_us: Option<i64>,
    running: Option<Running>,
}

struct Running {
    resource: ResourceId,
    thread: Thread,
    origin: Origin,
    /// When it goes on, once it said so.
    due_us: Option<i64>,
}

impl Queue {
    fn now(&self, clock: &dyn Clock) -> i64 {
        self.tick_us.unwrap_or_else(|| clock.monotonic_us().0)
    }

    /// `milliseconds` from now, and never in the tick that runs.
    fn after(&self, clock: &dyn Clock, milliseconds: u32) -> i64 {
        let wait = i64::from(milliseconds) * 1000;
        match self.tick_us {
            Some(now) => now + wait.max(1),
            None => clock.monotonic_us().0 + wait,
        }
    }

    fn next_number(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    fn open_timeout(&mut self, timer: (ResourceId, TimerId), place: Place) {
        if self.timeouts.insert(timer, place).is_none() {
            *self.open_timeouts.entry(timer.0).or_default() += 1;
        }
    }

    fn close_timeout(&mut self, timer: (ResourceId, TimerId)) {
        if self.timeouts.remove(&timer).is_some() {
            *self.open_timeouts.entry(timer.0).or_default() -= 1;
        }
    }

    fn add(&mut self, place: Place, resource: ResourceId, work: Work, origin: Origin) {
        let entry = Entry {
            resource,
            work,
            origin,
            place,
        };
        self.due.insert(place, entry);
    }
}

/// The number a script gets. It repeats after 2^32 of them, long after the first is over.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a script has 32 bits for it"
)]
fn short(number: u64) -> u32 {
    number as u32
}

impl Scheduler {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            started_us: clock.monotonic_us().0,
            clock,
            queue: Mutex::default(),
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a tick, and returns when. What waits from here on waits from this moment.
    pub(crate) fn begin(&self) -> MonotonicUs {
        let now = self.clock.monotonic_us();
        self.queue().tick_us = Some(now.0);
        now
    }

    /// How many threads and timeouts of a resource wait.
    pub(crate) fn waiting(&self, resource: ResourceId) -> usize {
        let queue = self.queue();
        let of_resource = queue.due.values().filter(|it| it.resource == resource);
        of_resource.count()
    }

    pub(crate) fn end(&self) {
        self.queue().tick_us = None;
    }

    /// Takes the next entry that is due in this tick.
    pub(crate) fn next(&self) -> Option<Entry> {
        let mut queue = self.queue();
        let now = queue.tick_us?;
        let (place, _) = queue.due.first_key_value()?;
        if place.0 > now {
            return None;
        }
        let (_, entry) = queue.due.pop_first()?;
        match entry.work {
            Work::Thread(_) => {}
            Work::Timeout(_) => queue.close_timeout(entry.timer()),
            Work::Handler(..) => *queue.handlers.entry(entry.resource).or_default() -= 1,
        }
        Some(entry)
    }

    /// Gives an entry back that the tick had no time for. It is still the next one.
    pub(crate) fn put_back(&self, entry: Entry) {
        let mut queue = self.queue();
        match entry.work {
            Work::Thread(_) => {}
            Work::Timeout(_) => queue.open_timeout(entry.timer(), entry.place),
            Work::Handler(..) => *queue.handlers.entry(entry.resource).or_default() += 1,
        }
        queue.due.insert(entry.place, entry);
    }

    /// Notes that `thread` runs, so that it can wait.
    pub(crate) fn enter(&self, entry: &Entry, thread: &Thread) {
        self.queue().running = Some(Running {
            resource: entry.resource,
            thread: thread.clone(),
            origin: entry.origin.clone(),
            due_us: None,
        });
    }

    /// Notes that it stopped. One that `yielded` goes on when it said, or in the next tick when a
    /// script yielded by itself.
    pub(crate) fn leave(&self, entry: &Entry, yielded: bool) {
        let mut queue = self.queue();
        let Some(running) = queue.running.take().filter(|_| yielded) else {
            return;
        };
        let due = running.due_us;
        let due = due.unwrap_or_else(|| queue.after(&*self.clock, 0));
        let place = (due, entry.place.1);
        let work = Work::Thread(running.thread);
        queue.add(place, entry.resource, work, running.origin);
    }

    /// Where a coroutine comes from that `caller` makes now.
    fn origin(&self, caller: &Caller, body: &'static str) -> Origin {
        let maker = {
            let queue = self.queue();
            let running = queue.running.as_ref();
            running
                .filter(|it| it.resource == caller.id())
                .map(|it| it.origin.clone())
        };
        let maker = match maker {
            _ if caller.is_answering() => Origin::EXPORT,
            Some(maker) => maker,
            None => Origin::CHUNK,
        };
        caller.origin(body, &maker)
    }

    /// Drops everything of a resource.
    pub(crate) fn forget(&self, resource: ResourceId) {
        let mut queue = self.queue();
        queue.due.retain(|_, entry| entry.resource != resource);
        queue.timeouts.retain(|(of, _), _| *of != resource);
        queue.open_timeouts.remove(&resource);
        queue.handlers.remove(&resource);
    }

    /// Whether `more` handlers of a resource that may have `most` waiting have room.
    pub(crate) fn has_room(&self, resource: ResourceId, more: usize, most: usize) -> bool {
        let open = self.queue().handlers.get(&resource).copied();
        open.unwrap_or(0).saturating_add(more) <= most
    }

    /// Queues handlers with what they get, all or none, and returns their numbers. They run in this
    /// tick, after what is due already, and an endless chain of events takes the slice but no turn of anybody else.
    pub(crate) fn add_handlers(
        &self,
        resource: ResourceId,
        origin: &Origin,
        runs: Vec<(Function, Arguments)>,
        most: usize,
    ) -> HostResult<Range<u64>> {
        let mut queue = self.queue();
        let open = queue.handlers.entry(resource).or_default();
        if *open + runs.len() > most {
            let why = format!("{open} handlers wait for their turn already");
            return Err(HostError::new(ErrorKind::BudgetExceeded, why));
        }
        *open += runs.len();
        let now = queue.now(&*self.clock);
        let first = queue.made + 1;
        for (function, values) in runs {
            let place = (now, queue.next_number());
            let work = Work::Handler(function, values);
            queue.add(place, resource, work, origin.clone());
        }
        Ok(first..queue.made + 1)
    }
}

impl Entry {
    /// The number it was queued with, which it keeps while it waits.
    pub(crate) fn number(&self) -> u64 {
        self.place.1
    }

    fn timer(&self) -> (ResourceId, TimerId) {
        (self.resource, TimerId(short(self.place.1)))
    }
}

impl Timers for Scheduler {
    fn create_thread(&self, caller: &Caller, handler: HandlerId) -> HostResult<ThreadId> {
        // Made at once, so that one too many fails here and not in a later tick.
        let thread = caller.thread(handler)?;
        let origin = self.origin(caller, "function 'CreateThread body'");
        let mut queue = self.queue();
        let place = (queue.after(&*self.clock, 0), queue.next_number());
        queue.add(place, caller.id(), Work::Thread(thread), origin);
        Ok(ThreadId(short(place.1)))
    }

    /// The glue yields once this has answered.
    fn wait(&self, caller: &Caller, milliseconds: u32) -> HostResult<()> {
        let mut queue = self.queue();
        let due = queue.after(&*self.clock, milliseconds);
        let running = queue.running.as_mut();
        // A coroutine a thread made is not known here: its yield goes to whoever resumed it.
        // The resource comes first: Lua panics when coroutines of two states are compared.
        let is_caller = |it: &&mut Running| it.resource == caller.id() && caller.runs(&it.thread);
        match running.filter(is_caller) {
            Some(running) => {
                running.due_us = Some(due);
                Ok(())
            }
            None if caller.is_answering() => {
                let why = "Wait in an export: whoever called it waits for the answer";
                Err(HostError::new(ErrorKind::ExportYielded, why))
            }
            None => {
                let why = "Wait works in a thread only; make one with CreateThread";
                Err(HostError::new(ErrorKind::InvalidArgument, why))
            }
        }
    }

    fn set_timeout(
        &self,
        caller: &Caller,
        milliseconds: u32,
        handler: HandlerId,
    ) -> HostResult<TimerId> {
        let of = caller.id();
        let origin = self.origin(caller, "function 'SetTimeout body'");
        let mut queue = self.queue();
        if queue.open_timeouts.get(&of).copied().unwrap_or(0) >= MAX_TIMEOUTS {
            let why = format!("{MAX_TIMEOUTS} timeouts are open");
            return Err(HostError::new(ErrorKind::BudgetExceeded, why));
        }
        let place = (queue.after(&*self.clock, milliseconds), queue.next_number());
        let timer = TimerId(short(place.1));
        queue.add(place, of, Work::Timeout(handler), origin);
        queue.open_timeout((of, timer), place);
        Ok(timer)
    }

    /// One that is over, or was never there, is no error: a script cannot know which came first.
    fn clear_timeout(&self, caller: &Caller, timer: TimerId) -> HostResult<()> {
        let mut queue = self.queue();
        let key = (caller.id(), timer);
        let entry = queue.timeouts.get(&key).copied();
        queue.close_timeout(key);
        if let Some(Entry {
            work: Work::Timeout(handler),
            ..
        }) = entry.and_then(|place| queue.due.remove(&place))
        {
            caller.release(handler);
        }
        Ok(())
    }

    fn now(&self, _: &Caller) -> HostResult<u64> {
        let since = self.clock.monotonic_us().0.saturating_sub(self.started_us);
        Ok(u64::try_from(since).unwrap_or(0) / 1000)
    }
}
