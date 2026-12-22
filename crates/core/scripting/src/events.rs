//! The events of a resource: who handles them, and how they get there (scripting.md §4.7).
//!
//! A handler is a thread that starts when its event fires. It is not called on the spot: it would run
//! inside a call of its own state to the host, where a guest in WebAssembly cannot be entered.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mlua::{Function, MultiValue};
use sixm_proto::limits::MAX_NAME_BYTES;
use sixm_security::ResourceId;

use crate::call::{Caller, HostResult, too_much};
use crate::convert::IntoScript;
use crate::generated::api::Events;
use crate::generated::types::{ErrorKind, HandlerId, HostError, Payload, PlayerId, Receipt};
use crate::scheduler::Scheduler;

/// Handlers one resource may have. A script that adds one per tick finds out before it is slow.
const MAX_HANDLERS: usize = 1024;

/// The events of all resources of a side. The network ones go to the program around the host.
pub(crate) struct LocalEvents {
    network: Arc<dyn Events>,
    scheduler: Arc<Scheduler>,
    handlers: Mutex<BTreeMap<ResourceId, Subscribed>>,
}

/// The handlers of one resource by the name of their event, in the order they came.
type Subscribed = HashMap<String, Vec<HandlerId>>;

impl LocalEvents {
    pub(crate) fn new(network: Arc<dyn Events>, scheduler: Arc<Scheduler>) -> Self {
        Self {
            network,
            scheduler,
            handlers: Mutex::default(),
        }
    }

    fn handlers(&self) -> MutexGuard<'_, BTreeMap<ResourceId, Subscribed>> {
        self.handlers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many handlers a resource has.
    pub(crate) fn count(&self, resource: ResourceId) -> usize {
        self.handlers().get(&resource).map_or(0, count)
    }

    /// Drops the handlers of a resource.
    pub(crate) fn forget(&self, resource: ResourceId) {
        self.handlers().remove(&resource);
    }

    /// Fires `event` in the resource of `caller`. Its handlers are those of this moment, so one
    /// that goes now still gets this event.
    pub(crate) fn fire(&self, caller: &Caller, event: &str, payload: &Payload) -> HostResult<()> {
        let functions = {
            let handlers = self.handlers();
            let Some(ids) = handlers.get(&caller.id()).and_then(|it| it.get(event)) else {
                return Ok(());
            };
            let functions = ids.iter().map(|id| caller.handlers().get(*id));
            functions.collect::<mlua::Result<Vec<_>>>()
        };
        let functions: Vec<Function> = functions.map_err(too_much)?.into_iter().flatten().collect();
        let Some(lua) = caller.handlers().lua() else {
            return Ok(());
        };
        // The tables are in the state, where they count, and each handler has its own.
        let runs = functions.into_iter().map(|function| {
            let payload = payload.clone().into_script(&lua)?;
            Ok((function, MultiValue::from_vec(vec![payload])))
        });
        let runs: Vec<(Function, MultiValue)> =
            runs.collect::<mlua::Result<_>>().map_err(too_much)?;
        self.scheduler.add_handlers(caller.id(), runs)
    }
}

fn count(handlers: &Subscribed) -> usize {
    handlers.values().map(Vec::len).sum()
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
        if handlers.values().flatten().any(|id| *id == handler) {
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
        handlers.entry(event.to_owned()).or_default().push(handler);
        Ok(handler)
    }

    fn remove_handler(&self, caller: &Caller, handler: HandlerId) -> HostResult<()> {
        let mut handlers = self.handlers();
        let handlers = handlers.entry(caller.id()).or_default();
        let has = |ids: &Vec<HandlerId>| ids.contains(&handler);
        let Some(event) = handlers.iter().find(|(_, ids)| has(ids)) else {
            let why = "RemoveEventHandler takes what AddEventHandler answered";
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        };
        let event = event.0.clone();
        if let Some(ids) = handlers.get_mut(&event) {
            ids.retain(|id| *id != handler);
            if ids.is_empty() {
                handlers.remove(&event);
            }
        }
        caller.release(handler);
        Ok(())
    }

    fn trigger_local(&self, caller: &Caller, event: &str, payload: Payload) -> HostResult<()> {
        self.fire(caller, event, &payload)
    }

    fn register_net_event(&self, caller: &Caller, event: &str) -> HostResult<()> {
        self.network.register_net_event(caller, event)
    }

    fn trigger_server_event(
        &self,
        caller: &Caller,
        event: &str,
        payload: Payload,
    ) -> HostResult<()> {
        self.network.trigger_server_event(caller, event, payload)
    }

    fn trigger_client_event(
        &self,
        caller: &Caller,
        event: &str,
        target: Option<PlayerId>,
        payload: Payload,
    ) -> HostResult<Receipt> {
        let network = &self.network;
        network.trigger_client_event(caller, event, target, payload)
    }
}
