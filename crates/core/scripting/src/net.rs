//! Net events: what the scripts of one side send to the other, and the checks an event passes before
//! a script gets it (scripting.md §10.1, security.md §5.1).
//!
//! Both sides go by the manifest: it says which side sends an event, how often, and what is in it.
//! What is refused gets no answer, which would tell an attacker what the server checks.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_common::SessionId;
use sixm_proto::ControlMessage;
use sixm_resources::{Manifest, ResourceName};
use sixm_security::capability::Side;
use sixm_security::{
    BucketKey, DeclaredEvents, Direction, EventId, EventSchema, Limits, RateLimiter, RatePolicy,
    ResourceId,
};
use sixm_telemetry::Clock;

use crate::call::{Caller, HostResult};
use crate::error::{Error, Result};
use crate::generated::types::{ErrorKind, HostError, Payload, PlayerId, Receipt};
use crate::typed;

mod strikes;

use strikes::Strikes;

/// Who a client host talks to, as the subject of a bucket.
const SERVER: SessionId = SessionId(0);

/// A message for the other side. The program around the host sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Outgoing {
    /// Who it is for.
    pub to: Audience,
    /// What to send, on the reliable stream and in this order.
    pub message: ControlMessage,
}

/// Who a message is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// On a client: the server.
    Server,
    One(SessionId),
    /// All of these get the same message, so that it is packed once.
    Many(Vec<SessionId>),
}

impl Audience {
    /// `None` when nobody is meant.
    pub(crate) fn of(clients: Vec<SessionId>) -> Option<Self> {
        match clients[..] {
            [] => None,
            [client] => Some(Self::One(client)),
            _ => Some(Self::Many(clients)),
        }
    }

    /// The clients of a server it is for.
    pub fn clients(&self) -> &[SessionId] {
        match self {
            Self::Server => &[],
            Self::One(client) => std::slice::from_ref(client),
            Self::Many(clients) => clients,
        }
    }

    /// Takes a client that left off the list; `false` when it was for that client alone.
    pub(crate) fn forget(&mut self, client: SessionId) -> bool {
        match self {
            Self::Server => true,
            Self::One(one) => *one != client,
            Self::Many(clients) => {
                clients.retain(|it| *it != client);
                !clients.is_empty()
            }
        }
    }
}

/// The rule a client broke with a net event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Violation {
    /// It sends more than it may.
    Rate,
    /// It sends what is not declared.
    Schema,
}

/// What became of a net event of a client, or of state it wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received {
    /// The handlers of the event run in the next tick, or the state has its new value.
    Delivered,
    /// Nobody wants it, which is no fault of the client.
    Dropped,
    /// It is state of an entity the client does not simulate, or there is no room for it. Both can
    /// happen to an honest client, so this never ends a session.
    Declined,
    /// It breaks a rule. It counts against the client.
    Refused(Violation),
    /// It breaks a rule once too often: the client has to go.
    Disconnect(Violation),
}

/// An event that passed, for the handlers of `resource`.
pub(crate) struct Passed {
    pub(crate) resource: ResourceId,
    pub(crate) event: Arc<str>,
    pub(crate) payload: Payload,
}

/// The net events of one resource.
struct Declared {
    name: ResourceName,
    events: DeclaredEvents,
    /// Which of them the resource receives, by index.
    registered: Vec<bool>,
}

struct Client {
    session: SessionId,
    rate: Strikes,
    schema: Strikes,
}

struct State {
    resources: BTreeMap<ResourceId, Declared>,
    /// The newest resource. An event for an older one that is gone was on its way.
    newest: ResourceId,
    /// The clients of a server.
    clients: Vec<Client>,
    /// On a client: the resources of the server by the id it gave them.
    remote: Vec<(ResourceId, String)>,
    inbound: RateLimiter,
    outbound: RateLimiter,
    outbox: Vec<Outgoing>,
}

/// The net events of all resources of a side.
pub(crate) struct NetEvents {
    side: Side,
    limits: Limits,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

/// What the state holds about an event, or why it cannot go anywhere.
fn find<'a>(state: &'a State, of: &Caller, event: &str) -> HostResult<(EventId, &'a EventSchema)> {
    let events = state.resources.get(&of.id()).map(|it| &it.events);
    let found = events.and_then(|events| {
        let id = events.id(event).ok()?;
        Some((id, &events.events()[id.0 as usize]))
    });
    found.ok_or_else(|| {
        let why = format!("the manifest declares no net event `{event}`");
        HostError::new(ErrorKind::NotFound, why)
    })
}

fn write(event: &str, schema: &EventSchema, payload: &Payload) -> HostResult<Vec<u8>> {
    let encoded = typed::encode(schema.fields(), &payload.fields, |it| schema.encode(it));
    let encoded = encoded.map_err(|why| {
        let why = format!("{event}: {why}");
        HostError::new(ErrorKind::SchemaMismatch, why)
    })?;
    Ok(encoded.as_bytes().to_vec())
}

fn one_way(event: &str, direction: Direction) -> HostError {
    let sender = match direction {
        Direction::ClientToServer => "client_to_server: only a client sends it",
        Direction::ServerToClient => "server_to_client: only the server sends it",
    };
    let why = format!("`{event}` is declared {sender}");
    HostError::new(ErrorKind::InvalidArgument, why)
}

impl State {
    fn started(&mut self, to: Audience, resource: ResourceId, name: &ResourceName) {
        let message = ControlMessage::ResourceStarted {
            resource: resource.0,
            name: name.to_string(),
        };
        self.outbox.push(Outgoing { to, message });
    }

    /// Takes a permit to send one more `event` to `client`: of this event, and of all together.
    fn may_send(
        &mut self,
        client: SessionId,
        (resource, event): (ResourceId, EventId),
        rate: &RatePolicy,
        all: &RatePolicy,
    ) -> bool {
        let one = BucketKey::Event {
            resource,
            event,
            client,
        };
        let together = BucketKey::Client { session: client };
        self.outbound.take(one, rate).is_ok() && self.outbound.take(together, all).is_ok()
    }
}

impl NetEvents {
    pub(crate) fn new(side: Side, clock: Arc<dyn Clock>) -> Self {
        let limits = Limits::default();
        let limiter = || RateLimiter::with_limits(Arc::clone(&clock), &limits);
        let state = State {
            resources: BTreeMap::new(),
            newest: ResourceId(0),
            clients: Vec::new(),
            remote: Vec::new(),
            inbound: limiter(),
            outbound: limiter(),
            outbox: Vec::new(),
        };
        Self {
            side,
            state: Mutex::new(state),
            limits,
            clock,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The limit on all events of one client together.
    fn all(&self) -> RatePolicy {
        let limits = &self.limits;
        RatePolicy::new(limits.client_event_rate_per_sec, limits.client_event_burst)
    }

    fn outbound(&self) -> Direction {
        match self.side {
            Side::Server => Direction::ServerToClient,
            Side::Client => Direction::ClientToServer,
        }
    }

    fn inbound(&self) -> Direction {
        match self.side {
            Side::Server => Direction::ClientToServer,
            Side::Client => Direction::ServerToClient,
        }
    }

    /// Reads what a manifest declares, before the scripts of the resource run. A server tells its
    /// clients, so that they know the resource before its first event.
    pub(crate) fn add(&self, id: ResourceId, manifest: &Manifest) -> Result<()> {
        let mut state = self.state();
        state.newest = state.newest.max(id);
        if manifest.events.is_empty() {
            return Ok(());
        }
        let declarations = manifest.events.iter().map(|event| event.declaration());
        let declarations = declarations.collect::<std::result::Result<Vec<_>, _>>()?;
        let events = DeclaredEvents::declare(id, declarations, &self.limits);
        let events = events.map_err(|source| Error::Events {
            resource: manifest.name.clone(),
            source: Box::new(source),
        })?;
        let name = manifest.name.clone();
        if let Some(to) = Audience::of(state.clients.iter().map(|client| client.session).collect())
        {
            state.started(to, id, &name);
        }
        let registered = vec![false; events.events().len()];
        let declared = Declared {
            name,
            events,
            registered,
        };
        state.resources.insert(id, declared);
        Ok(())
    }

    /// Drops the events of a resource.
    pub(crate) fn forget(&self, id: ResourceId) {
        let mut state = self.state();
        if state.resources.remove(&id).is_none() {
            return;
        }
        let State {
            clients, outbox, ..
        } = &mut *state;
        if let Some(to) = Audience::of(clients.iter().map(|client| client.session).collect()) {
            let message = ControlMessage::ResourceStopped { resource: id.0 };
            outbox.push(Outgoing { to, message });
        }
    }

    /// Marks the calling resource as a receiver of `event`.
    pub(crate) fn register(&self, caller: &Caller, event: &str) -> HostResult<()> {
        let mut state = self.state();
        let (id, schema) = find(&state, caller, event)?;
        if schema.direction() != self.inbound() {
            return Err(one_way(event, schema.direction()));
        }
        if let Some(declared) = state.resources.get_mut(&caller.id()) {
            declared.registered[id.0 as usize] = true;
        }
        Ok(())
    }

    /// Whether `event` comes from the other side and the resource did not say that it receives it. A
    /// handler of it would never run.
    pub(crate) fn is_unheard(&self, resource: ResourceId, event: &str) -> bool {
        let state = self.state();
        let Some(declared) = state.resources.get(&resource) else {
            return false;
        };
        declared.events.id(event).is_ok_and(|id| {
            let index = id.0 as usize;
            let schema = &declared.events.events()[index];
            schema.direction() == self.inbound() && !declared.registered[index]
        })
    }

    /// Checks `payload` against the declaration and writes it as it travels.
    fn encode(&self, event: &str, schema: &EventSchema, payload: &Payload) -> HostResult<Vec<u8>> {
        if schema.direction() != self.outbound() {
            return Err(one_way(event, schema.direction()));
        }
        write(event, schema, payload)
    }

    /// What the other side would send for an event a resource declares, so that a test can say it.
    pub(crate) fn encode_inbound(
        &self,
        caller: &Caller,
        event: &str,
        payload: &Payload,
    ) -> HostResult<(EventId, Vec<u8>)> {
        let state = self.state();
        let (id, schema) = find(&state, caller, event)?;
        if schema.direction() != self.inbound() {
            return Err(one_way(event, schema.direction()));
        }
        Ok((id, write(event, schema, payload)?))
    }

    /// Queues an event of a client for the server.
    pub(crate) fn send_to_server(
        &self,
        caller: &Caller,
        event: &str,
        payload: &Payload,
    ) -> HostResult<()> {
        let mut state = self.state();
        let (id, schema) = find(&state, caller, event)?;
        let payload = self.encode(event, schema, payload)?;
        let rate = *schema.rate();
        let mut remote = state.remote.iter();
        let remote = remote.find(|(_, name)| name == caller.resource().as_str());
        let Some(&(resource, _)) = remote else {
            let why = format!("the server does not run `{}`", caller.resource());
            return Err(HostError::new(ErrorKind::NotFound, why));
        };
        // Those of the server, so that an honest client never sends what it would drop.
        if !state.may_send(SERVER, (resource, id), &rate, &self.all()) {
            let why = format!("`{event}` is sent more often than the manifest declares");
            return Err(HostError::new(ErrorKind::RateLimited, why));
        }
        let message = ControlMessage::NetEvent {
            resource: resource.0,
            event: id.0,
            payload,
        };
        let to = Audience::Server;
        state.outbox.push(Outgoing { to, message });
        Ok(())
    }

    /// Queues an event of the server for one client, or for all.
    pub(crate) fn send_to_clients(
        &self,
        caller: &Caller,
        event: &str,
        target: Option<PlayerId>,
        payload: &Payload,
    ) -> HostResult<Receipt> {
        let mut state = self.state();
        let (id, schema) = find(&state, caller, event)?;
        let payload = self.encode(event, schema, payload)?;
        let rate = *schema.rate();
        let mut receipt = Receipt {
            accepted: 0,
            refused: 0,
        };
        let mut accepted = Vec::new();
        for index in 0..state.clients.len() {
            let client = state.clients[index].session;
            if target.is_some_and(|target| target.0 != client.0) {
                continue;
            }
            if !state.may_send(client, (caller.id(), id), &rate, &self.all()) {
                receipt.refused += 1;
                continue;
            }
            accepted.push(client);
            receipt.accepted += 1;
        }
        if let Some(to) = Audience::of(accepted) {
            let message = ControlMessage::NetEvent {
                resource: caller.id().0,
                event: id.0,
                payload,
            };
            state.outbox.push(Outgoing { to, message });
        }
        // It may have left a moment ago, which no script can know.
        if target.is_some() && receipt.accepted == 0 {
            receipt.refused = 1;
        }
        Ok(receipt)
    }

    /// A client of the server is there, and learns which resources have net events.
    pub(crate) fn join(&self, session: SessionId) {
        let mut state = self.state();
        state.clients.push(Client {
            session,
            rate: Strikes::new(self.limits.rate_violation_limit),
            schema: Strikes::new(self.limits.schema_violation_limit),
        });
        let running = state.resources.iter();
        let running: Vec<_> = running.map(|(id, it)| (*id, it.name.clone())).collect();
        for (id, name) in running {
            state.started(Audience::One(session), id, &name);
        }
    }

    pub(crate) fn leave(&self, session: SessionId) {
        let mut state = self.state();
        state.clients.retain(|client| client.session != session);
        state.outbox.retain_mut(|sent| sent.to.forget(session));
    }

    /// Counts a message of a client that is no event against the limit on all of them together.
    pub(crate) fn admit(&self, session: SessionId) -> std::result::Result<(), Received> {
        let mut state = self.state();
        let State {
            clients, inbound, ..
        } = &mut *state;
        let client = clients.iter_mut().find(|client| client.session == session);
        let client = client.ok_or(Received::Dropped)?;
        let taken = inbound.take(BucketKey::Client { session }, &self.all());
        taken.map_err(|_| self.strike(client, Violation::Rate, "all events", "too many"))
    }

    /// Whether what a client wrote may be sent on, `bytes` to all who see it together. No
    /// violation when not: a client cannot know how many those are.
    pub(crate) fn may_send_on(&self, session: SessionId, bytes: usize) -> bool {
        let burst = self.limits.client_state_bytes_burst;
        let policy = RatePolicy::new(self.limits.client_state_bytes_per_sec, burst);
        // One write that is larger than a burst goes when nothing else did for a while.
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX).min(burst);
        let key = BucketKey::State { session };
        self.state().inbound.take_many(key, &policy, bytes).is_ok()
    }

    /// Counts state that no client of ours would send.
    pub(crate) fn malformed(&self, session: SessionId) -> Received {
        let mut state = self.state();
        let client = state.clients.iter_mut().find(|it| it.session == session);
        client.map_or(Received::Dropped, |client| {
            self.strike(
                client,
                Violation::Schema,
                "state",
                "not for a client to write",
            )
        })
    }

    /// Whether a client may send the server one more message now.
    pub(crate) fn may_send_to_server(&self) -> bool {
        let all = BucketKey::Client { session: SERVER };
        self.state().outbound.take(all, &self.all()).is_ok()
    }

    /// Checks an event of a client, cheapest first.
    pub(crate) fn receive(
        &self,
        session: SessionId,
        resource: ResourceId,
        event: EventId,
        payload: &[u8],
    ) -> std::result::Result<Passed, Received> {
        let mut state = self.state();
        let State {
            resources,
            newest,
            clients,
            inbound,
            ..
        } = &mut *state;
        let client = clients.iter_mut().find(|client| client.session == session);
        let Some(client) = client else {
            return Err(Received::Dropped);
        };
        let all = BucketKey::Client { session };
        if inbound.take(all, &self.all()).is_err() {
            return Err(self.strike(client, Violation::Rate, "all events", "too many"));
        }
        let Some(declared) = resources.get(&resource) else {
            if resource <= *newest {
                return Err(Received::Dropped);
            }
            let why = format_args!("the client was told of no resource {}", resource.0);
            return Err(self.strike(client, Violation::Schema, "", why));
        };
        let found = declared.events.lookup(event, self.inbound(), session);
        let found = match found {
            Ok(found) => found,
            Err(error) => {
                let resource = declared.name.as_str();
                return Err(self.strike(client, Violation::Schema, resource, error));
            }
        };
        let name = found.schema.name();
        if inbound.take(found.bucket, found.schema.rate()).is_err() {
            return Err(self.strike(client, Violation::Rate, name, "too many"));
        }
        let checked = match found.schema.validate(payload) {
            Ok(checked) => checked,
            Err(violation) => {
                return Err(self.strike(client, Violation::Schema, name, violation));
            }
        };
        if !declared.registered[event.0 as usize] {
            return Err(Received::Dropped);
        }
        Ok(Passed {
            resource,
            event: Arc::clone(found.schema.shared_name()),
            payload: typed::decoded(found.schema, &checked),
        })
    }

    /// Counts a violation of a client, and logs it unless the log had one a moment ago.
    fn strike(
        &self,
        client: &mut Client,
        violation: Violation,
        event: &str,
        why: impl std::fmt::Display,
    ) -> Received {
        let now = self.clock.monotonic_us().0;
        let (strikes, limit) = match violation {
            Violation::Rate => (&mut client.rate, self.limits.rate_violation_limit),
            Violation::Schema => (&mut client.schema, self.limits.schema_violation_limit),
        };
        let window = Duration::from_secs(self.limits.violation_window_secs);
        let is_last = strikes.note(now, limit, window.as_micros() as i64);
        if let Some(count) = strikes.unlogged(now) {
            let session = client.session.0;
            tracing::warn!(session, event, count, "net event refused: {why}");
        }
        if is_last {
            Received::Disconnect(violation)
        } else {
            Received::Refused(violation)
        }
    }

    /// What a client hears from the server about resources, or an event for its own.
    pub(crate) fn hear(&self, message: &ControlMessage) -> Option<Passed> {
        let mut state = self.state();
        match message {
            ControlMessage::ResourceStarted { resource, name } => {
                let resource = ResourceId(*resource);
                state.remote.push((resource, name.clone()));
                None
            }
            ControlMessage::ResourceStopped { resource } => {
                state.remote.retain(|(id, _)| id.0 != *resource);
                None
            }
            ControlMessage::NetEvent {
                resource,
                event,
                payload,
            } => {
                let name = state.remote.iter().find(|(id, _)| id.0 == *resource)?;
                let mut here = state.resources.iter();
                let (id, declared) = here.find(|(_, it)| it.name.as_str() == name.1)?;
                let event = EventId(*event);
                let refused = |error: &dyn std::fmt::Display| {
                    tracing::warn!(
                        resource = name.1,
                        "net event of the server refused: {error}"
                    );
                };
                let found = declared.events.lookup(event, self.inbound(), SERVER);
                let schema = found.map_err(|error| refused(&error)).ok()?.schema;
                let checked = schema.validate(payload);
                let checked = checked.map_err(|violation| {
                    refused(&format_args!("{}: {violation}", schema.name()));
                });
                let checked = checked.ok()?;
                declared.registered[event.0 as usize].then(|| Passed {
                    resource: *id,
                    event: Arc::clone(schema.shared_name()),
                    payload: typed::decoded(schema, &checked),
                })
            }
            _ => None,
        }
    }

    pub(crate) fn take_outgoing(&self, out: &mut Vec<Outgoing>) {
        out.append(&mut self.state().outbox);
    }

    /// Forgets the buckets nobody used for a while.
    pub(crate) fn sweep(&self) {
        let mut state = self.state();
        state.inbound.sweep();
        state.outbound.sweep();
    }
}
