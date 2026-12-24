//! State bags: named values on an entity, on a player and on the server, which every resource of a
//! side shares (scripting.md §10.4).
//!
//! A value is local until a script says it is replicated. What is replicated goes out once per tick
//! and key, however often it was written. The server decides: a client writes only for an entity it
//! simulates, and hears back what the server made of it, so that both end with the same value.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_common::{EntityId, SessionId};
use sixm_proto::{BagScope, BagValue, ControlMessage};
use sixm_security::ResourceId;
use sixm_security::capability::Side;

use crate::call::{Caller, HostResult};
use crate::generated::api::StateBags;
use crate::generated::types::{BagKey, ErrorKind, HostError, Scalar};
use crate::net::{Audience, Outgoing};

mod values;
mod viewers;

use values::{check, read, scope, stored};
use viewers::Viewers;

/// Keys one bag may have.
const MAX_KEYS: usize = 64;
/// Bytes one bag may have, its keys included.
const MAX_BYTES: usize = 8 * 1024;
/// Bags one side may have, so that a script cannot fill the memory outside its state.
const MAX_BAGS: usize = 4_096;

struct Entry {
    /// `None` once it is cleared, until the other side knows.
    value: Option<BagValue>,
    /// The resource that wrote it, unless it came from the other side.
    by: Option<ResourceId>,
    is_replicated: bool,
    /// The other side has a value of it.
    is_known: bool,
    /// It is in the queue of what goes out.
    is_dirty: bool,
}

#[derive(Default)]
struct Bag {
    entries: BTreeMap<Arc<str>, Entry>,
    /// How many of them have a value, and what those and their keys take.
    keys: usize,
    bytes: usize,
}

#[derive(Default)]
struct State {
    bags: BTreeMap<BagScope, Bag>,
    /// What changed, in order. Each key is there once.
    dirty: Vec<(BagScope, Arc<str>)>,
    /// On a server: its clients.
    viewers: Viewers,
    /// For one client, which sees a bag from now on, or was wrong about one.
    outbox: Vec<Outgoing>,
}

/// Who writes.
#[derive(Clone, Copy)]
struct Author {
    side: Side,
    resource: Option<ResourceId>,
    is_replicated: bool,
}

/// Why the server does not take what a client wrote.
pub(crate) enum Refusal {
    /// The client does not simulate the entity, or there is no room for it.
    Declined,
    /// It is nothing a client may write.
    Malformed,
}

/// The bags of a side.
pub(crate) struct LocalBags {
    side: Side,
    state: Mutex<State>,
}

fn invalid(why: impl Into<String>) -> HostError {
    HostError::new(ErrorKind::InvalidArgument, why)
}

fn full(why: String) -> HostError {
    HostError::new(ErrorKind::BudgetExceeded, why)
}

fn message(bag: BagScope, key: &str, value: Option<BagValue>) -> ControlMessage {
    let key = key.to_owned();
    ControlMessage::StateBag { bag, key, value }
}

impl Bag {
    fn get(&self, key: &str) -> Option<&BagValue> {
        self.entries.get(key)?.value.as_ref()
    }

    /// What the clients of a server have of it.
    fn shared(&self) -> impl Iterator<Item = (&str, &BagValue)> {
        let entries = self.entries.iter().filter(|(_, it)| it.is_replicated);
        entries.filter_map(|(key, it)| Some((&**key, it.value.as_ref()?)))
    }

    /// Checks that `value` has room as `key`, and counts it in.
    fn count(&mut self, key: &str, value: Option<&BagValue>) -> HostResult<()> {
        let size = |value: &BagValue| key.len() + value.size();
        let (before, after) = (self.get(key).map(size), value.map(size));
        let keys = self.keys + usize::from(after.is_some()) - usize::from(before.is_some());
        let bytes = self.bytes + after.unwrap_or(0) - before.unwrap_or(0);
        if keys > MAX_KEYS {
            let why = format!("`{key}`: a state bag has at most {MAX_KEYS} keys");
            return Err(full(why));
        }
        if after > before && bytes > MAX_BYTES {
            let why = format!("`{key}`: a state bag has at most {MAX_BYTES} bytes");
            return Err(full(why));
        }
        (self.keys, self.bytes) = (keys, bytes);
        Ok(())
    }
}

impl State {
    /// Drops a bag that holds nothing: it would count against the bags a side may have.
    fn prune(&mut self, bag: BagScope) {
        if self.bags.get(&bag).is_some_and(|it| it.entries.is_empty()) {
            self.bags.remove(&bag);
        }
    }

    fn write(
        &mut self,
        bag: BagScope,
        key: &str,
        value: Option<BagValue>,
        author: Author,
    ) -> HostResult<()> {
        let written = self.put(bag, key, value, author);
        self.prune(bag);
        written
    }

    fn put(
        &mut self,
        bag: BagScope,
        key: &str,
        value: Option<BagValue>,
        author: Author,
    ) -> HostResult<()> {
        let is_there = self.bags.contains_key(&bag);
        if !is_there && value.is_none() {
            return Ok(());
        }
        if !is_there && self.bags.len() >= MAX_BAGS {
            return Err(full(format!("`{key}`: there are {MAX_BAGS} state bags")));
        }
        let held = self.bags.entry(bag).or_default();
        held.count(key, value.as_ref())?;
        let Author {
            side,
            resource: by,
            is_replicated,
        } = author;
        let Some((name, entry)) = held.entries.get_key_value(key) else {
            if value.is_none() {
                return Ok(());
            }
            let name: Arc<str> = key.into();
            let entry = Entry {
                value,
                by,
                is_replicated,
                is_known: false,
                is_dirty: is_replicated,
            };
            held.entries.insert(Arc::clone(&name), entry);
            if is_replicated {
                self.dirty.push((bag, name));
            }
            return Ok(());
        };
        if entry.value == value && entry.is_replicated == is_replicated {
            return Ok(());
        }
        // A client that puts a local value over a replicated one keeps that to itself.
        let has_news =
            is_replicated || (entry.is_known && (side == Side::Server || value.is_none()));
        let has_news = has_news && (side == Side::Server || matches!(bag, BagScope::Entity(_)));
        let name = Arc::clone(name);
        if value.is_none() && !has_news && !entry.is_dirty {
            held.entries.remove(key);
            return Ok(());
        }
        let Some(entry) = held.entries.get_mut(key) else {
            return Ok(());
        };
        (entry.value, entry.by, entry.is_replicated) = (value, by, is_replicated);
        if has_news && !entry.is_dirty {
            entry.is_dirty = true;
            self.dirty.push((bag, name));
        }
        Ok(())
    }

    /// Moves what changed to the outbox, for as long as `may_send` says so.
    fn flush(&mut self, side: Side, mut may_send: impl FnMut() -> bool) {
        let mut done = 0;
        for (bag, key) in &self.dirty {
            let entry = self
                .bags
                .get_mut(bag)
                .and_then(|bag| bag.entries.get_mut(key));
            // Its bag went with its owner.
            let Some(entry) = entry else {
                done += 1;
                continue;
            };
            let value = entry.value.as_ref().filter(|_| entry.is_replicated);
            if value.is_some() || entry.is_known {
                if side == Side::Client {
                    if !may_send() {
                        break;
                    }
                    let message = message(*bag, key, value.cloned());
                    let to = Audience::Server;
                    self.outbox.push(Outgoing { to, message });
                }
                if let Some(to) = Audience::of(self.viewers.of(*bag).collect()) {
                    let message = message(*bag, key, value.cloned());
                    self.outbox.push(Outgoing { to, message });
                }
            }
            entry.is_known = value.is_some();
            entry.is_dirty = false;
            if entry.value.is_none()
                && let Some(held) = self.bags.get_mut(bag)
            {
                held.entries.remove(key);
                if held.entries.is_empty() {
                    self.bags.remove(bag);
                }
            }
            done += 1;
        }
        self.dirty.drain(..done);
    }

    /// Tells one client all of a bag, or that nothing of it is left.
    fn retell(&mut self, to: SessionId, scope: BagScope, is_shown: bool) {
        let Some(bag) = self.bags.get(&scope) else {
            return;
        };
        let messages = bag.shared().map(|(key, value)| Outgoing {
            to: Audience::One(to),
            message: message(scope, key, is_shown.then(|| value.clone())),
        });
        self.outbox.extend(messages);
    }
}

impl LocalBags {
    pub(crate) fn new(side: Side) -> Self {
        let state = Mutex::default();
        Self { side, state }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Clears what a resource wrote.
    pub(crate) fn forget(&self, resource: ResourceId) {
        let state = &mut *self.state();
        let bags = state.bags.iter();
        let written = bags.flat_map(|(bag, held)| {
            let entries = held.entries.iter();
            let of_it = entries.filter(|(_, it)| it.by == Some(resource) && it.value.is_some());
            of_it.map(|(key, _)| (*bag, Arc::clone(key)))
        });
        let written: Vec<_> = written.collect();
        let author = Author {
            side: self.side,
            resource: None,
            is_replicated: false,
        };
        for (bag, key) in written {
            let cleared = state.write(bag, &key, None, author);
            debug_assert!(cleared.is_ok(), "{cleared:?}");
        }
    }

    /// A client of the server is there, and learns what it may see.
    pub(crate) fn join(&self, session: SessionId) {
        let state = &mut *self.state();
        state.viewers.join(session);
        state.retell(session, BagScope::Global, true);
        for other in state.viewers.beside(session) {
            state.retell(session, BagScope::Player(other.0), true);
        }
    }

    /// A client is gone, and its state with it. The other ones drop it when they hear of that.
    pub(crate) fn leave(&self, session: SessionId) {
        let mut state = self.state();
        state.viewers.leave(session);
        state.bags.remove(&BagScope::Player(session.0));
        state.outbox.retain_mut(|sent| sent.to.forget(session));
    }

    /// A client is in another routing bucket: it does not see the players it left, nor they it.
    pub(crate) fn set_bucket(&self, session: SessionId, bucket: u16) {
        let state = &mut *self.state();
        // Or it would hear of all it left, and of it again.
        if state.viewers.bucket(session.0) == Some(bucket) {
            return;
        }
        let before = state.viewers.beside(session);
        state.viewers.set_bucket(session, bucket);
        let after = state.viewers.beside(session);
        for (others, is_shown) in [(before, false), (after, true)] {
            for other in others {
                state.retell(session, BagScope::Player(other.0), is_shown);
                state.retell(other, BagScope::Player(session.0), is_shown);
            }
        }
    }

    /// A client was told of an entity, or that it is out of its sight.
    pub(crate) fn show(&self, session: SessionId, entity: EntityId, is_shown: bool) {
        let state = &mut *self.state();
        if state.viewers.show(session, entity, is_shown) && is_shown {
            state.retell(session, BagScope::Entity(entity.bits()), true);
        }
    }

    /// Drops the bags of entities that are gone.
    pub(crate) fn sweep(&self, is_live: impl Fn(EntityId) -> bool) {
        self.state().bags.retain(|bag, _| match bag {
            BagScope::Entity(entity) => is_live(EntityId::from_bits(*entity)),
            BagScope::Global | BagScope::Player(_) => true,
        });
    }

    /// Writes what a client says about an entity, which it has to simulate. `may_send_on` is asked
    /// whether that many bytes may go to those who see the entity.
    pub(crate) fn receive(
        &self,
        session: SessionId,
        bag: BagScope,
        key: &str,
        value: Option<BagValue>,
        simulates: bool,
        may_send_on: impl FnOnce(usize) -> bool,
    ) -> Result<(), Refusal> {
        let BagScope::Entity(entity) = bag else {
            return Err(Refusal::Malformed);
        };
        if check(key, value.as_ref(), true).is_err() {
            return Err(Refusal::Malformed);
        }
        let mut state = self.state();
        let author = Author {
            side: self.side,
            resource: None,
            is_replicated: true,
        };
        let held = state.bags.get(&bag).and_then(|it| it.entries.get(key));
        // What is there already goes to nobody.
        let is_news = held.is_none_or(|it| !it.is_replicated || it.value != value);
        let may_go = || {
            let size = key.len() + value.as_ref().map_or(0, BagValue::size);
            may_send_on(size * state.viewers.of(bag).count())
        };
        if simulates && (!is_news || may_go()) && state.write(bag, key, value, author).is_ok() {
            return Ok(());
        }
        // It may have lost the entity a moment ago, and would keep a value nobody else has.
        if state.viewers.is_shown(session, entity) {
            let held = state.bags.get(&bag);
            let entry = held.and_then(|it| it.entries.get(key));
            let value = entry.filter(|it| it.is_replicated);
            let message = message(bag, key, value.and_then(|it| it.value.clone()));
            let to = Audience::One(session);
            state.outbox.push(Outgoing { to, message });
        }
        Err(Refusal::Declined)
    }

    /// Takes what a client hears from the server.
    pub(crate) fn hear(&self, message: &ControlMessage) {
        let mut state = self.state();
        match message {
            ControlMessage::StateBag { bag, key, value } => {
                if value.is_none() && !state.bags.contains_key(bag) {
                    return;
                }
                let held = state.bags.entry(*bag).or_default();
                let entry = held.entries.get(key.as_str());
                if entry.is_some_and(|it| it.is_dirty) {
                    // The server has not seen what goes out next. It will answer that.
                    return;
                }
                // Its caps hold on the server, and what this side adds is no reason to lose one.
                let size = |value: &BagValue| key.len() + value.size();
                let before = held.get(key).map(size);
                let after = value.as_ref().map(size);
                held.keys =
                    held.keys + usize::from(after.is_some()) - usize::from(before.is_some());
                held.bytes = held.bytes + after.unwrap_or(0) - before.unwrap_or(0);
                if value.is_none() {
                    held.entries.remove(key.as_str());
                    state.prune(*bag);
                    return;
                }
                let entry = Entry {
                    value: value.clone(),
                    by: None,
                    is_replicated: true,
                    is_known: true,
                    is_dirty: false,
                };
                held.entries.insert(key.as_str().into(), entry);
            }
            ControlMessage::EntityExit { entity } => {
                state.bags.remove(&BagScope::Entity(*entity));
            }
            ControlMessage::PlayerLeft { session, .. } => {
                state.bags.remove(&BagScope::Player(*session));
            }
            _ => {}
        }
    }

    /// Adds what the other side has to know to `out`. A client asks `may_send` for each message:
    /// what has to wait goes out later, with the value it has then.
    pub(crate) fn take_outgoing(&self, out: &mut Vec<Outgoing>, may_send: impl FnMut() -> bool) {
        let mut state = self.state();
        state.flush(self.side, may_send);
        out.append(&mut state.outbox);
    }
}

impl StateBags for LocalBags {
    fn get(&self, _: &Caller, bag: BagKey, key: &str) -> HostResult<Option<Scalar>> {
        let state = self.state();
        let bag = state.bags.get(&scope(&bag)?);
        Ok(bag.and_then(|it| it.get(key)).map(read))
    }

    fn keys(&self, _: &Caller, bag: BagKey) -> HostResult<Vec<String>> {
        let state = self.state();
        let Some(bag) = state.bags.get(&scope(&bag)?) else {
            return Ok(Vec::new());
        };
        let there = bag.entries.iter().filter(|(_, it)| it.value.is_some());
        Ok(there.map(|(key, _)| key.to_string()).collect())
    }

    fn set(
        &self,
        caller: &Caller,
        bag: BagKey,
        key: &str,
        value: Option<Scalar>,
        replicated: bool,
    ) -> HostResult<()> {
        let bag = scope(&bag)?;
        let value = value.map(stored).transpose()?;
        check(key, value.as_ref(), replicated)?;
        let mut state = self.state();
        match (self.side, bag) {
            (Side::Client, BagScope::Global | BagScope::Player(_)) if replicated => {
                let why = format!("`{key}`: a client replicates only the state of an entity");
                return Err(invalid(why));
            }
            (Side::Server, BagScope::Player(player)) if !state.viewers.is_here(player) => {
                let why = format!("no player {player} is connected");
                return Err(HostError::new(ErrorKind::NotFound, why));
            }
            _ => {}
        }
        let author = Author {
            side: self.side,
            resource: Some(caller.id()),
            is_replicated: replicated,
        };
        state.write(bag, key, value, author)
    }
}
