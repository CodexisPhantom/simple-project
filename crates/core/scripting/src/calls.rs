//! Functions of a script that somebody outside waits for: what a page asks, and a test. They are
//! threads like any other, so they may wait too.

use std::collections::BTreeMap;

use mlua::{Function, MultiValue};
use sixm_security::ResourceId;

use crate::budget::TickBudget;
use crate::call::{Caller, HostResult};
use crate::diagnostics::Origin;
use crate::error::ScriptError;
use crate::host::{LuaHost, Stopped};
use crate::scheduler::Arguments;
use crate::scheduler::Entry;
use crate::vm::Outcome;

/// A call that has no answer yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ticket(pub(crate) u64);

/// What the function returned, or what stopped it.
pub(crate) type Ended = Result<MultiValue, ScriptError>;

/// The calls somebody waits for.
#[derive(Default)]
pub(crate) struct Calls {
    /// `None` until the thread is over.
    calls: BTreeMap<Ticket, (ResourceId, Option<Ended>)>,
}

impl Calls {
    /// Takes the end of a call. The error is that of a thread nobody waits for.
    fn end(&mut self, entry: &Entry, ended: Ended) -> Option<ScriptError> {
        let error = ended.as_ref().err().cloned();
        if let Some((_, end)) = self.calls.get_mut(&Ticket(entry.number())) {
            *end = Some(ended);
        }
        error
    }

    /// The end of a call, once.
    pub(crate) fn take(&mut self, ticket: Ticket) -> Option<Ended> {
        self.calls.get(&ticket)?.1.as_ref()?;
        self.calls.remove(&ticket)?.1
    }

    /// Whether a call can still end. One of a resource that stopped cannot.
    pub(crate) fn is_open(&self, ticket: Ticket) -> bool {
        self.calls.contains_key(&ticket)
    }

    pub(crate) fn forget(&mut self, resource: ResourceId) {
        self.calls.retain(|_, (of, _)| *of != resource);
    }
}

impl LuaHost {
    /// Starts a function of `caller`, which runs in the next tick.
    pub(crate) fn call_later(
        &mut self,
        caller: &Caller,
        origin: &Origin,
        function: Function,
        arguments: Arguments,
    ) -> HostResult<Ticket> {
        let timers = &self.served.timers;
        let runs = vec![(function, arguments)];
        let numbers = timers.add_handlers(caller.id(), origin, runs, caller.max_pending())?;
        let ticket = Ticket(numbers.start);
        self.calls.calls.insert(ticket, (caller.id(), None));
        Ok(ticket)
    }

    /// Runs what is due. An error ends the thread, and the resource goes on.
    pub(crate) fn run_entry(&mut self, budget: &mut TickBudget, entry: &mut Entry) {
        let ended = match self.go_on(budget, entry) {
            Ok((Outcome::Finished, returned)) => Ok(returned),
            Ok(_) => return self.take_faults(),
            Err(Stopped::Failed(error)) => Err(*error),
            // Counted and told once for all of them. Whoever waits for this one hears it now.
            Err(Stopped::NoRoom(error)) => {
                self.drop_runs(entry.resource, 1);
                self.calls.end(entry, Err(*error));
                return;
            }
        };
        // Of the exports it called, which failed first.
        self.take_faults();
        if let Some(error) = self.calls.end(entry, ended) {
            self.failed(entry.resource, error);
        }
    }
}
