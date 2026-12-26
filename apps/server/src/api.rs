//! What scripts reach of the server. The interfaces come with their issues; until then a script is
//! told that nobody serves them.
//!
//! A script runs while the simulation thread is in [`Resources::tick`](crate::resources::Resources),
//! which has no hand on the players. So the API answers from what it was told, and keeps what a
//! script wants done until the scripts are through.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_common::{EntityId, SessionId};
use sixm_proto::ControlMessage;
use sixm_resources::{ConvarSet, KvpStore};
use sixm_scripting::api::{
    BanDuration, Caller, Convars, ErrorKind, HostError, HostResult, Kvp, PlayerId, Players,
};
use sixm_scripting::convar::ConvarView;
use sixm_security::{AcePolicy, AceSet, BanError, Bans, ResourceId};
use sixm_sync::Creator;
use sixm_world::World;

use crate::bans;
use crate::link::{ClientLink, Ping};

mod entities;

/// Longest reason a player is kicked with. It has to fit in one packet with all around it.
const MAX_KICK_REASON: usize = 256;
/// Players that left and can still be banned or let in again by their number.
const REMEMBERED: usize = 256;

/// A player that is here, or was a while ago.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub session: SessionId,
    pub name: String,
    /// `None` for who joined without one.
    pub account: Option<u128>,
}

/// A player that scripts see.
struct Known {
    seen: Seen,
    ping: Arc<Ping>,
    aces: AceSet,
    bucket: u16,
    ped: Option<EntityId>,
}

#[derive(Default)]
struct State {
    /// In the order they came.
    players: Vec<Known>,
    /// Who left, the last one at the end.
    left: VecDeque<Seen>,
    kicks: Vec<(SessionId, String)>,
    /// Players that go to another routing bucket.
    moves: Vec<(SessionId, u16)>,
    convars: ConvarSet,
    /// Those the clients have to hear of.
    changed_convars: BTreeSet<String>,
    /// The world of the server while the scripts run, an empty one otherwise.
    world: World,
    /// What scripts may make. `None` makes nothing.
    creator: Option<Creator>,
    /// What scripts made that is still there, and which resource did.
    made: Vec<(EntityId, ResourceId)>,
}

/// The API of the server. A clone shares its state.
#[derive(Clone)]
pub struct Api {
    state: Arc<Mutex<State>>,
    kvp: Arc<Mutex<KvpStore>>,
    aces: Arc<AcePolicy>,
    bans: Bans,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Api {
    /// An API without players, over what resources keep and the `convars` of the operator.
    /// `aces` says what players may do, and `bans` who does not get in.
    pub fn new(kvp: KvpStore, aces: AcePolicy, bans: Bans, convars: ConvarSet) -> Self {
        let state = State {
            convars,
            ..State::default()
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            kvp: Arc::new(Mutex::new(kvp)),
            aces: Arc::new(aces),
            bans,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// A player is there, in routing bucket `bucket`, and `ped` is what it is in the world.
    pub fn join(&self, client: &ClientLink, bucket: u16, ped: Option<EntityId>) {
        self.state().players.push(Known {
            seen: Seen {
                session: client.session,
                name: client.name.clone(),
                account: client.principal.account_id(),
            },
            ping: Arc::clone(&client.ping),
            aces: self.aces.resolve(&client.principal),
            bucket,
            ped,
        });
    }

    /// A player is gone.
    pub fn leave(&self, session: SessionId) {
        let mut state = self.state();
        let place = state
            .players
            .iter()
            .position(|it| it.seen.session == session);
        let Some(place) = place else { return };
        let gone = state.players.remove(place).seen;
        if state.left.len() == REMEMBERED {
            state.left.pop_front();
        }
        state.left.push_back(gone);
    }

    /// The players that are here, and then those that left, the last one first.
    pub fn seen(&self) -> Vec<Seen> {
        self.state().seen().cloned().collect()
    }

    /// The ban list of the server.
    pub fn bans(&self) -> &Bans {
        &self.bans
    }

    /// Who has to go since the last time, and why.
    pub fn take_kicks(&self) -> Vec<(SessionId, String)> {
        std::mem::take(&mut self.state().kicks)
    }

    /// What a client that joins is told of the convars.
    pub fn replicated_convars(&self) -> Vec<ControlMessage> {
        let state = self.state();
        let all = state.convars.replicated();
        all.map(|(name, value)| convar_message(name, Some(value)))
            .collect()
    }

    /// What the clients are told of those that changed since the last time.
    pub fn take_convars(&self) -> Vec<ControlMessage> {
        let mut state = self.state();
        let changed = std::mem::take(&mut state.changed_convars);
        let messages = changed
            .iter()
            .map(|name| convar_message(name, state.replicated_value(name)));
        messages.collect()
    }

    fn write_convar(
        &self,
        caller: &Caller,
        name: &str,
        value: &str,
        replicated: bool,
    ) -> HostResult<()> {
        let view = ConvarView::of(caller);
        let state = &mut *self.state();
        let before = state.replicated_value(name).map(str::to_owned);
        if replicated {
            view.set_replicated(&mut state.convars, name, value)?;
        } else {
            view.set(&mut state.convars, name, value)?;
        }
        if state.replicated_value(name) != before.as_deref() {
            state.changed_convars.insert(name.to_owned());
        }
        Ok(())
    }

    /// Who goes to which routing bucket since the last time, in order.
    pub fn take_moves(&self) -> Vec<(SessionId, u16)> {
        std::mem::take(&mut self.state().moves)
    }
}

fn convar_message(name: &str, value: Option<&str>) -> ControlMessage {
    let (name, value) = (name.to_owned(), value.map(str::to_owned));
    ControlMessage::Convar { name, value }
}

impl State {
    /// What clients have of a convar.
    fn replicated_value(&self, name: &str) -> Option<&str> {
        let value = self.convars.get(name);
        value.filter(|_| self.convars.is_replicated(name))
    }

    fn player(&self, player: PlayerId) -> HostResult<&Known> {
        let mut players = self.players.iter();
        let found = players.find(|it| it.seen.session.0 == player.0);
        found.ok_or_else(|| gone(player))
    }

    fn seen(&self) -> impl Iterator<Item = &Seen> {
        let here = self.players.iter().map(|it| &it.seen);
        here.chain(self.left.iter().rev())
    }

    /// The account of a player that is or was here.
    fn account(&self, player: PlayerId) -> HostResult<u128> {
        let found = self.seen().find(|it| it.session.0 == player.0);
        let seen = found.ok_or_else(|| gone(player))?;
        seen.account.ok_or_else(|| {
            let why = format!("player {} has no account: {}", player.0, bans::NO_ACCOUNTS);
            HostError::new(ErrorKind::NotFound, why)
        })
    }
}

fn gone(player: PlayerId) -> HostError {
    let why = format!("no player {} is connected", player.0);
    HostError::new(ErrorKind::NotFound, why)
}

impl Players for Api {
    fn get_all(&self, _: &Caller) -> HostResult<Vec<PlayerId>> {
        let state = self.state();
        let ids = state.players.iter().map(|it| PlayerId(it.seen.session.0));
        Ok(ids.collect())
    }

    fn name(&self, _: &Caller, player: PlayerId) -> HostResult<String> {
        Ok(self.state().player(player)?.seen.name.clone())
    }

    fn ping(&self, _: &Caller, player: PlayerId) -> HostResult<u32> {
        Ok(self.state().player(player)?.ping.ms())
    }

    fn is_player_ace_allowed(&self, _: &Caller, player: PlayerId, ace: &str) -> HostResult<bool> {
        Ok(self.state().player(player)?.aces.allows(ace))
    }

    fn routing_bucket(&self, _: &Caller, player: PlayerId) -> HostResult<u32> {
        Ok(self.state().player(player)?.bucket.into())
    }

    /// The player moves once the scripts are through, and a script that asks before that hears where
    /// it goes.
    fn set_routing_bucket(&self, _: &Caller, player: PlayerId, bucket: u32) -> HostResult<()> {
        let bucket = u16::try_from(bucket).map_err(|_| {
            let why = format!("the last routing bucket is {}, got {bucket}", u16::MAX);
            HostError::new(ErrorKind::InvalidArgument, why)
        })?;
        let mut state = self.state();
        let mut players = state.players.iter_mut();
        let known = players.find(|it| it.seen.session.0 == player.0);
        let known = known.ok_or_else(|| gone(player))?;
        known.bucket = bucket;
        let session = known.seen.session;
        state.moves.push((session, bucket));
        Ok(())
    }

    /// Whoever left already is kept out all the same.
    fn ban(
        &self,
        caller: &Caller,
        player: PlayerId,
        duration: BanDuration,
        reason: &str,
    ) -> HostResult<()> {
        let mut state = self.state();
        let account = state.account(player)?;
        let ban = bans::entry(
            account,
            bans::lasting(duration),
            reason,
            caller.resource().as_str(),
        );
        self.bans.ban(ban).map_err(|error| {
            let kind = match error {
                BanError::Full => ErrorKind::StorageFailed,
                _ => ErrorKind::InvalidArgument,
            };
            HostError::new(kind, error.to_string())
        })?;
        bans::save_soon(&self.bans);
        if let Ok(known) = state.player(player) {
            let session = known.seen.session;
            state.kicks.push((session, reason.to_owned()));
        }
        Ok(())
    }

    fn unban(&self, caller: &Caller, player: PlayerId) -> HostResult<()> {
        let account = self.state().account(player)?;
        let by = caller.resource().as_str();
        if !self.bans.unban(account, by, bans::unix_now()) {
            let why = format!("player {} is not banned", player.0);
            return Err(HostError::new(ErrorKind::NotFound, why));
        }
        bans::save_soon(&self.bans);
        Ok(())
    }

    fn kick(&self, caller: &Caller, player: PlayerId, reason: &str) -> HostResult<()> {
        if reason.len() > MAX_KICK_REASON {
            let why = format!("a reason has at most {MAX_KICK_REASON} bytes");
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        let mut state = self.state();
        let session = state.player(player)?.seen.session;
        let by = caller.resource();
        tracing::info!(session = session.0, %by, reason, "player kicked");
        state.kicks.push((session, reason.to_owned()));
        Ok(())
    }
}

/// The resource that calls is the only one whose values it can name.
impl Kvp for Api {
    fn get(&self, caller: &Caller, key: &str) -> HostResult<Option<String>> {
        lock(&self.kvp)
            .get(caller.resource(), key)
            .map_err(HostError::from)
    }

    fn set(&self, caller: &Caller, key: &str, value: &str) -> HostResult<()> {
        let mut store = lock(&self.kvp);
        store
            .set(caller.resource(), key, value)
            .map_err(HostError::from)
    }

    fn delete(&self, caller: &Caller, key: &str) -> HostResult<()> {
        lock(&self.kvp)
            .delete(caller.resource(), key)
            .map_err(HostError::from)
    }
}

impl Convars for Api {
    fn get(&self, caller: &Caller, name: &str) -> HostResult<Option<String>> {
        let state = self.state();
        let value = ConvarView::of(caller).get(&state.convars, name);
        Ok(value.map(str::to_owned))
    }

    fn get_int(&self, caller: &Caller, name: &str, default: i64) -> HostResult<i64> {
        let state = self.state();
        Ok(ConvarView::of(caller).get_int(&state.convars, name, default))
    }

    fn set(&self, caller: &Caller, name: &str, value: &str) -> HostResult<()> {
        self.write_convar(caller, name, value, false)
    }

    fn set_replicated(&self, caller: &Caller, name: &str, value: &str) -> HostResult<()> {
        self.write_convar(caller, name, value, true)
    }
}
