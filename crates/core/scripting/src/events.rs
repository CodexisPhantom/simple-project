//! The events of a resource: who handles them, and how they get there (scripting.md §4.7). What the
//! other side sends comes through [`NetEvents`].
//!
//! A handler is a thread that starts when its event fires. It is not called on the spot: it would run
//! inside a call of its own state to the host, where a guest in WebAssembly cannot be entered.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_proto::limits::MAX_NAME_BYTES;
use sixm_security::ResourceId;
use sixm_security::capability::Side;

use crate::call::{Caller, HostResult, too_much};
use crate::convert::IntoScript;
use crate::diagnostics::Origin;
use crate::generated::api::Events;
use crate::generated::types::{ErrorKind, HandlerId, HostError, Payload, PlayerId, Receipt};
use crate::net::NetEvents;
use crate::scheduler::{Arguments, Scheduler};

/// Handlers one resource may have. A script that adds one per tick finds out before it is slow.
const MAX_HANDLERS: usize = 1024;

/// The events of all resources of a side.
pub(crate) struct LocalEvents {
    net: NetEvents,
    scheduler: Arc<Scheduler>,
    handlers: Mutex<BTreeMap<ResourceId, Subscribed>>,
}

/// The handlers of one resource by the name of their event, in the order they came.
/// A list is shared with the event that fires, and made anew when a handler comes or goes.
type Subscribed = HashMap<String, Arc<[HandlerId]>>;

impl LocalEvents {
    pub(crate) fn new(net: NetEvents, scheduler: Arc<Scheduler>) -> Self {
        Self {
            net,
            scheduler,
            handlers: Mutex::default(),
        }
    }

    fn handlers(&self) -> MutexGuard<'_, BTreeMap<ResourceId, Subscribed>> {
        self.handlers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Those that go from one side to the other.
    pub(crate) fn net(&self) -> &NetEvents {
        &self.net
    }

    /// An event from the other side that a resource handles and does not receive.
    pub(crate) fn unregistered(&self, resource: ResourceId) -> Option<String> {
        let handlers = self.handlers();
        let mut events = handlers.get(&resource)?.keys();
        let event = events.find(|event| self.net.is_unheard(resource, event));
        event.cloned()
    }

    /// How many handlers a resource has.
    pub(crate) fn count(&self, resource: ResourceId) -> usize {
        self.handlers().get(&resource).map_or(0, count)
    }

    /// Drops the handlers of a resource.
    pub(crate) fn forget(&self, resource: ResourceId) {
        self.handlers().remove(&resource);
        self.net.forget(resource);
    }

    /// How many handlers `caller` has for `event`, when they have no room to wait for their turn.
    pub(crate) fn no_room_for(&self, caller: &Caller, event: &str) -> Option<usize> {
        let handlers = self.handlers();
        let ids = handlers.get(&caller.id()).and_then(|it| it.get(event));
        let more = ids.map_or(0, |ids| ids.len());
        let has_room = self
            .scheduler
            .has_room(caller.id(), more, caller.max_pending());
        (!has_room).then_some(more)
    }

    /// Fires `event` in the resource of `caller`. Its handlers are those of this moment, so one
    /// that goes now still gets this event. `source` is the client that sent it.
    pub(crate) fn fire(
        &self,
        caller: &Caller,
        event: &str,
        payload: &Payload,
        source: Option<PlayerId>,
    ) -> HostResult<()> {
        let ids = {
            let handlers = self.handlers();
            handlers
                .get(&caller.id())
                .and_then(|it| it.get(event))
                .cloned()
        };
        let Some(ids) = ids else {
            return Ok(());
        };
        let Some(lua) = caller.handlers().lua() else {
            return Ok(());
        };
        caller.meter().counts().events_in.add();
        // The tables are in the state, where they count, and each handler has its own.
        let mut runs = Vec::with_capacity(ids.len());
        for id in ids.iter() {
            let Some(function) = caller.handlers().get(*id).map_err(too_much)? else {
                continue;
            };
            let payload = payload.into_script(&lua).map_err(too_much)?;
            let source = source.into_script(&lua).map_err(too_much)?;
            runs.push((function, Arguments::Two([payload, source])));
        }
        let added =
            self.scheduler
                .add_handlers(caller.id(), &Origin::EVENT, runs, caller.max_pending());
        added.map(|_| ())
    }
}

fn count(handlers: &Subscribed) -> usize {
    handlers.values().map(|ids| ids.len()).sum()
}

impl Events for LocalEvents {
    fn add_handler(
        &self,
        caller: &Caller,
        event: &str,
        handler: HandlerId,
    ) -> HostResult<HandlerId> {
        let mut handlers = self.handlers();
        let handlers = handlers.entry(caller.id()).or_default();
        if handlers.values().any(|ids| ids.contains(&handler)) {
            let why = format!("handler {} has an event already", handler.0);
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        let refusal = if event.len() > MAX_NAME_BYTES {
            let why = format!("the name of an event is longer than {MAX_NAME_BYTES} bytes");
            Some(HostError::new(ErrorKind::InvalidArgument, why))
        } else if count(handlers) >= MAX_HANDLERS {
            let why = format!("{MAX_HANDLERS} handlers are there");
            Some(HostError::new(ErrorKind::BudgetExceeded, why))
        } else {
            None
        };
        if let Some(refusal) = refusal {
            caller.release(handler);
            return Err(refusal);
        }
        let ids = handlers.entry(event.to_owned()).or_default();
        *ids = ids.iter().copied().chain([handler]).collect();
        Ok(handler)
    }

    fn remove_handler(&self, caller: &Caller, handler: HandlerId) -> HostResult<()> {
        let mut handlers = self.handlers();
        let handlers = handlers.entry(caller.id()).or_default();
        let has = |(_, ids): &(&String, &Arc<[HandlerId]>)| ids.contains(&handler);
        let Some(event) = handlers.iter().find(has) else {
            let why = "RemoveEventHandler takes what AddEventHandler answered";
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        };
        let event = event.0.clone();
        if let Some(ids) = handlers.get_mut(&event) {
            *ids = ids.iter().copied().filter(|id| *id != handler).collect();
            if ids.is_empty() {
                handlers.remove(&event);
            }
        }
        caller.release(handler);
        Ok(())
    }

    fn trigger_local(&self, caller: &Caller, event: &str, payload: Payload) -> HostResult<()> {
        caller.meter().counts().events_out.add();
        self.fire(caller, event, &payload, None)
    }

    fn register_net_event(&self, caller: &Caller, event: &str) -> HostResult<()> {
        self.net.register(caller, event)
    }

    fn trigger_server_event(
        &self,
        caller: &Caller,
        event: &str,
        payload: Payload,
    ) -> HostResult<()> {
        if caller.side() == Side::Server {
            let why = "only a client sends events to the server";
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        caller.meter().counts().events_out.add();
        self.net.send_to_server(caller, event, &payload)
    }

    fn trigger_client_event(
        &self,
        caller: &Caller,
        event: &str,
        target: Option<PlayerId>,
        payload: Payload,
    ) -> HostResult<Receipt> {
        if caller.side() == Side::Client {
            let why = "only the server sends events to clients";
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        caller.meter().counts().events_out.add();
        self.net.send_to_clients(caller, event, target, &payload)
    }
}
