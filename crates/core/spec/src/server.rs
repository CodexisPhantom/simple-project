//! The server of a test: the host of its scripts with one player, and no network.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use sixm_common::SessionId;
use sixm_resources::{ConvarSet, KvpLimits, KvpStore};
use sixm_scripting::LuaHost;
use sixm_scripting::api::{
    Caller, Convars, CreateRequest, Entities, EntityId, ErrorKind, HostError, HostResult, Kvp,
    PlayerId, Players, ServerEntities, Vector3,
};
use sixm_scripting::convar::ConvarView;
use sixm_scripting::test::Mock;

use crate::clock::SkippingClock;
use crate::run::{World, budget};

/// The one player, whom every event of a client comes from.
pub const PLAYER: SessionId = SessionId(1);
const NAME: &str = "player";
/// The ped of the player, which stands at the start of the world.
const PED: u64 = 1;

/// A folder that goes with the server.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        // What stays is in the folder for such things.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where something is, and its heading.
type Place = (Vector3, f32);

struct Api {
    /// The routing bucket of the player, while it is there.
    player: Mutex<Option<u32>>,
    kvp: Mutex<KvpStore>,
    convars: Mutex<ConvarSet>,
    /// The last id, and what the script made. There is no world to move in.
    made: Mutex<(u64, BTreeMap<u64, Place>)>,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Api {
    /// Does something with the bucket of the player.
    fn with<T>(&self, player: PlayerId, work: impl FnOnce(&mut u32) -> T) -> HostResult<T> {
        let mut here = lock(&self.player);
        let here = here.as_mut().filter(|_| player.0 == PLAYER.0);
        here.map(work).ok_or_else(|| {
            let why = format!("no player {} is connected", player.0);
            HostError::new(ErrorKind::NotFound, why)
        })
    }
}

impl Players for Api {
    fn get_all(&self, _: &Caller) -> HostResult<Vec<PlayerId>> {
        let here = lock(&self.player).is_some();
        Ok(here.then_some(PlayerId(PLAYER.0)).into_iter().collect())
    }

    fn name(&self, _: &Caller, player: PlayerId) -> HostResult<String> {
        self.with(player, |_| NAME.to_owned())
    }

    fn ping(&self, _: &Caller, player: PlayerId) -> HostResult<u32> {
        self.with(player, |_| 0)
    }

    /// It may do everything: who may do what is for the operator of a server.
    fn is_player_ace_allowed(&self, _: &Caller, player: PlayerId, _: &str) -> HostResult<bool> {
        self.with(player, |_| true)
    }

    fn routing_bucket(&self, _: &Caller, player: PlayerId) -> HostResult<u32> {
        self.with(player, |bucket| *bucket)
    }

    fn set_routing_bucket(&self, _: &Caller, player: PlayerId, bucket: u32) -> HostResult<()> {
        if bucket > u16::MAX.into() {
            let why = format!("the last routing bucket is {}, got {bucket}", u16::MAX);
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        self.with(player, |it| *it = bucket)
    }

    fn kick(&self, _: &Caller, player: PlayerId, _reason: &str) -> HostResult<()> {
        self.with(player, |_| ())?;
        *lock(&self.player) = None;
        Ok(())
    }
}

impl Kvp for Api {
    fn get(&self, caller: &Caller, key: &str) -> HostResult<Option<String>> {
        Ok(lock(&self.kvp).get(caller.resource(), key)?)
    }

    fn set(&self, caller: &Caller, key: &str, value: &str) -> HostResult<()> {
        Ok(lock(&self.kvp).set(caller.resource(), key, value)?)
    }

    fn delete(&self, caller: &Caller, key: &str) -> HostResult<()> {
        Ok(lock(&self.kvp).delete(caller.resource(), key)?)
    }
}

impl Convars for Api {
    fn get(&self, caller: &Caller, name: &str) -> HostResult<Option<String>> {
        let convars = lock(&self.convars);
        let value = ConvarView::of(caller).get(&convars, name);
        Ok(value.map(str::to_owned))
    }

    fn get_int(&self, caller: &Caller, name: &str, default: i64) -> HostResult<i64> {
        Ok(ConvarView::of(caller).get_int(&lock(&self.convars), name, default))
    }

    fn set(&self, caller: &Caller, name: &str, value: &str) -> HostResult<()> {
        let view = ConvarView::of(caller);
        Ok(view.set(&mut lock(&self.convars), name, value)?)
    }

    fn set_replicated(&self, caller: &Caller, name: &str, value: &str) -> HostResult<()> {
        let view = ConvarView::of(caller);
        Ok(view.set_replicated(&mut lock(&self.convars), name, value)?)
    }
}
impl Api {
    fn entity(&self, id: EntityId) -> HostResult<(Vector3, f32)> {
        let at_start = (
            Vector3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            0.0,
        );
        let found = lock(&self.made).1.get(&id.0).copied();
        let ped = (id.0 == PED && lock(&self.player).is_some()).then_some(at_start);
        found.or(ped).ok_or_else(|| no_entity(id))
    }
}

fn no_entity(id: EntityId) -> HostError {
    HostError::new(ErrorKind::NotFound, format!("there is no entity {}", id.0))
}

impl Entities for Api {
    fn coords(&self, _: &Caller, id: EntityId) -> HostResult<Vector3> {
        Ok(self.entity(id)?.0)
    }

    fn velocity(&self, _: &Caller, id: EntityId) -> HostResult<Vector3> {
        self.entity(id)?;
        Ok(Vector3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        })
    }

    fn heading(&self, _: &Caller, id: EntityId) -> HostResult<f32> {
        Ok(self.entity(id)?.1)
    }

    fn health(&self, _: &Caller, id: EntityId) -> HostResult<f32> {
        self.entity(id)?;
        Ok(u8::MAX.into())
    }
}

impl ServerEntities for Api {
    /// Any model: a test has no build data to know them by.
    fn create(&self, _: &Caller, request: CreateRequest) -> HostResult<EntityId> {
        let (last, made) = &mut *lock(&self.made);
        *last += 1;
        let id = PED + *last;
        made.insert(id, (request.at, request.heading.rem_euclid(360.0)));
        Ok(EntityId(id))
    }

    fn delete(&self, _: &Caller, id: EntityId) -> HostResult<()> {
        let removed = lock(&self.made).1.remove(&id.0);
        removed.map(drop).ok_or_else(|| no_entity(id))
    }

    fn player_ped(&self, _: &Caller, player: PlayerId) -> HostResult<EntityId> {
        self.with(player, |_| EntityId(PED))
    }

    fn player_vehicle(&self, _: &Caller, player: PlayerId) -> HostResult<Option<EntityId>> {
        self.with(player, |_| None)
    }
}

pub struct Server {
    host: LuaHost,
    api: Arc<Api>,
    is_here: bool,
    /// Last, so that nothing writes there any more.
    _folder: Folder,
}

impl Server {
    pub fn new(clock: &Arc<SkippingClock>) -> Result<Self, String> {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        let name = format!("sixm-test-{}-{number}", std::process::id());
        let folder = Folder(std::env::temp_dir().join(name));
        let kvp = KvpStore::open(&folder.0, KvpLimits::default(), Arc::clone(clock) as _);
        let api = Arc::new(Api {
            player: Mutex::new(Some(0)),
            kvp: Mutex::new(kvp.map_err(|error| error.to_string())?),
            convars: Mutex::default(),
            made: Mutex::default(),
        });
        let mut host = LuaHost::server(budget(), Arc::clone(clock) as _, Arc::clone(&api) as _);
        host.join(PLAYER);
        host.set_bucket(PLAYER, 0);
        Ok(Self {
            host,
            api,
            is_here: true,
            _folder: folder,
        })
    }
}

impl World for Server {
    const TICKS_PER_SECOND: i64 = 30;

    fn host(&mut self) -> &mut LuaHost {
        &mut self.host
    }

    fn tick(&mut self) {
        self.host.tick();
        let bucket = *lock(&self.api.player);
        match bucket {
            Some(bucket) => self
                .host
                .set_bucket(PLAYER, u16::try_from(bucket).unwrap_or(0)),
            None if self.is_here => {
                self.is_here = false;
                self.host.leave(PLAYER);
            }
            None => {}
        }
        // Nobody is at the other end.
        self.host.take_outgoing();
        self.host.take_orders();
    }

    fn set_convar(&mut self, name: &str, value: &str) -> Result<(), String> {
        let set = lock(&self.api.convars).set(name, value, false, None);
        set.map_err(|error| error.to_string())
    }

    fn ask_for_page(&mut self, _: &str, _: &Mock) -> Option<Result<u32, String>> {
        None
    }
}
