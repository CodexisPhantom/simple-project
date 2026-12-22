//! What scripts reach of the server. The interfaces come with their issues; until then a script is
//! told that nobody serves them.
//!
//! A script runs while the simulation thread is in [`Resources::tick`](crate::resources::Resources),
//! which has no hand on the players. So the API answers from what it was told, and keeps what a
//! script wants done until the scripts are through.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_common::SessionId;
use sixm_resources::{KvpError, KvpStore};
use sixm_scripting::api::{
    Caller, Convars, Entities, ErrorKind, HostError, HostResult, Kvp, PlayerId, Players,
    ServerEntities, StateBags,
};
use sixm_security::{AcePolicy, AceSet};

use crate::link::{ClientLink, Ping};

/// Longest reason a player is kicked with. It has to fit in one packet with all around it.
const MAX_KICK_REASON: usize = 256;

/// A player that scripts see.
struct Known {
    session: SessionId,
    name: String,
    ping: Arc<Ping>,
    aces: AceSet,
}

#[derive(Default)]
struct State {
    /// In the order they came.
    players: Vec<Known>,
    kicks: Vec<(SessionId, String)>,
}

/// The API of the server. A clone shares its state.
#[derive(Clone)]
pub struct Api {
    state: Arc<Mutex<State>>,
    kvp: Arc<Mutex<KvpStore>>,
    aces: Arc<AcePolicy>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Api {
    /// An API without players, over what resources keep. `aces` says what players may do.
    pub fn new(kvp: KvpStore, aces: AcePolicy) -> Self {
        Self {
            state: Arc::default(),
            kvp: Arc::new(Mutex::new(kvp)),
            aces: Arc::new(aces),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// A player is there.
    pub fn join(&self, client: &ClientLink) {
        self.state().players.push(Known {
            session: client.session,
            name: client.name.clone(),
            ping: Arc::clone(&client.ping),
            aces: self.aces.resolve(&client.principal),
        });
    }

    /// A player is gone.
    pub fn leave(&self, session: SessionId) {
        self.state().players.retain(|it| it.session != session);
    }

    /// Who has to go since the last time, and why.
    pub fn take_kicks(&self) -> Vec<(SessionId, String)> {
        std::mem::take(&mut self.state().kicks)
    }
}

impl State {
    fn player(&self, player: PlayerId) -> HostResult<&Known> {
        let mut players = self.players.iter();
        let found = players.find(|it| it.session.0 == player.0);
        found.ok_or_else(|| {
            let why = format!("no player {} is connected", player.0);
            HostError::new(ErrorKind::NotFound, why)
        })
    }
}

impl Players for Api {
    fn get_all(&self, _: &Caller) -> HostResult<Vec<PlayerId>> {
        let state = self.state();
        let ids = state.players.iter().map(|it| PlayerId(it.session.0));
        Ok(ids.collect())
    }

    fn name(&self, _: &Caller, player: PlayerId) -> HostResult<String> {
        Ok(self.state().player(player)?.name.clone())
    }

    fn ping(&self, _: &Caller, player: PlayerId) -> HostResult<u32> {
        Ok(self.state().player(player)?.ping.ms())
    }

    fn is_player_ace_allowed(&self, _: &Caller, player: PlayerId, ace: &str) -> HostResult<bool> {
        Ok(self.state().player(player)?.aces.allows(ace))
    }

    fn kick(&self, caller: &Caller, player: PlayerId, reason: &str) -> HostResult<()> {
        if reason.len() > MAX_KICK_REASON {
            let why = format!("a reason has at most {MAX_KICK_REASON} bytes");
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        let mut state = self.state();
        let session = state.player(player)?.session;
        let by = caller.resource();
        tracing::info!(session = session.0, %by, reason, "player kicked");
        state.kicks.push((session, reason.to_owned()));
        Ok(())
    }
}

/// The resource that calls is the only one whose values it can name.
impl Kvp for Api {
    fn get(&self, caller: &Caller, key: &str) -> HostResult<Option<String>> {
        lock(&self.kvp).get(caller.resource(), key).map_err(kvp)
    }

    fn set(&self, caller: &Caller, key: &str, value: &str) -> HostResult<()> {
        let mut store = lock(&self.kvp);
        store.set(caller.resource(), key, value).map_err(kvp)
    }

    fn delete(&self, caller: &Caller, key: &str) -> HostResult<()> {
        lock(&self.kvp).delete(caller.resource(), key).map_err(kvp)
    }
}

fn kvp(error: KvpError) -> HostError {
    let kind = match &error {
        KvpError::LongKey(_) | KvpError::LongValue(_) => ErrorKind::InvalidArgument,
        KvpError::TooManyKeys(_) | KvpError::ResourceFull(_) | KvpError::ServerFull(_) => {
            ErrorKind::BudgetExceeded
        }
        KvpError::TooFast(_) => ErrorKind::RateLimited,
        KvpError::Damaged(_) | KvpError::Io { .. } | KvpError::Lost(_) => ErrorKind::StorageFailed,
    };
    if kind == ErrorKind::StorageFailed {
        tracing::error!(%error, "a resource cannot reach what it keeps");
    }
    HostError::new(kind, error.to_string())
}

impl Convars for Api {}
impl Entities for Api {}
impl ServerEntities for Api {}
impl StateBags for Api {}
