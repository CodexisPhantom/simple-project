//! A program around the host that says yes to everything, so that each answer has to be made into a
//! value of Luau.

use sixm_scripting::api::*;

pub(crate) struct World;

const AT: Vector3 = Vector3 {
    x: 1.0,
    y: f32::NAN,
    z: f32::MAX,
};

impl Convars for World {
    fn get(&self, _: &Caller, name: &str) -> HostResult<Option<String>> {
        Ok(Some(name.to_owned()))
    }
    fn get_int(&self, _: &Caller, _: &str, default: i64) -> HostResult<i64> {
        Ok(default)
    }
    fn set(&self, _: &Caller, _: &str, _: &str) -> HostResult<()> {
        Ok(())
    }
    fn set_replicated(&self, _: &Caller, _: &str, _: &str) -> HostResult<()> {
        Ok(())
    }
}

impl Entities for World {
    fn coords(&self, _: &Caller, _: EntityId) -> HostResult<Vector3> {
        Ok(AT)
    }
    fn delete(&self, _: &Caller, _: EntityId) -> HostResult<()> {
        Ok(())
    }
    fn get_spawn_status(&self, _: &Caller, ticket: SpawnTicket) -> HostResult<SpawnStatus> {
        Ok(match ticket.0 {
            0 => SpawnStatus::Pending,
            1 => SpawnStatus::Ready(u32::MAX),
            _ => SpawnStatus::Failed("no\0model".to_owned()),
        })
    }
    fn heading(&self, _: &Caller, _: EntityId) -> HostResult<f32> {
        Ok(f32::INFINITY)
    }
    fn health(&self, _: &Caller, _: EntityId) -> HostResult<f32> {
        Ok(-0.0)
    }
    fn invoke_native(&self, _: &Caller, native: u64, cells: &[i64]) -> HostResult<Vec<i64>> {
        Ok(cells.iter().copied().chain([native as i64]).collect())
    }
    fn player_ped(&self, _: &Caller) -> HostResult<EntityId> {
        Ok(EntityId(u64::MAX))
    }
    fn player_position(&self, _: &Caller) -> HostResult<Vector3> {
        Ok(AT)
    }
    fn player_vehicle(&self, _: &Caller) -> HostResult<Option<EntityId>> {
        Ok(None)
    }
    fn put_in_vehicle(&self, _: &Caller, _: EntityId, _: EntityId, _: u8) -> HostResult<()> {
        Ok(())
    }
    fn set_coords(&self, _: &Caller, _: EntityId, _: Vector3) -> HostResult<()> {
        Ok(())
    }
    fn set_heading(&self, _: &Caller, _: EntityId, _: f32) -> HostResult<()> {
        Ok(())
    }
    fn set_health(&self, _: &Caller, _: EntityId, _: f32) -> HostResult<()> {
        Ok(())
    }
    fn spawn(&self, _: &Caller, _: SpawnRequest) -> HostResult<SpawnTicket> {
        Ok(SpawnTicket(2))
    }
    fn velocity(&self, _: &Caller, _: EntityId) -> HostResult<Vector3> {
        Ok(AT)
    }
}

impl Kvp for World {
    fn get(&self, _: &Caller, key: &str) -> HostResult<Option<String>> {
        Ok(Some(key.to_owned()))
    }
    fn set(&self, _: &Caller, _: &str, _: &str) -> HostResult<()> {
        Ok(())
    }
    fn delete(&self, _: &Caller, _: &str) -> HostResult<()> {
        Ok(())
    }
}

impl Players for World {
    fn ban(&self, _: &Caller, _: PlayerId, _: BanDuration, _: &str) -> HostResult<()> {
        Ok(())
    }
    fn get_all(&self, _: &Caller) -> HostResult<Vec<PlayerId>> {
        Ok(vec![PlayerId(1), PlayerId(u32::MAX)])
    }
    fn is_player_ace_allowed(&self, _: &Caller, _: PlayerId, ace: &str) -> HostResult<bool> {
        Ok(ace.len().is_multiple_of(2))
    }
    fn kick(&self, _: &Caller, _: PlayerId, _: &str) -> HostResult<()> {
        Ok(())
    }
    fn name(&self, _: &Caller, player: PlayerId) -> HostResult<String> {
        Ok(format!("\0é\"{}", player.0))
    }
    fn ping(&self, _: &Caller, _: PlayerId) -> HostResult<u32> {
        Ok(u32::MAX)
    }
    fn routing_bucket(&self, _: &Caller, _: PlayerId) -> HostResult<u32> {
        Ok(0)
    }
    fn set_routing_bucket(&self, _: &Caller, _: PlayerId, _: u32) -> HostResult<()> {
        Ok(())
    }
    fn unban(&self, _: &Caller, _: PlayerId) -> HostResult<()> {
        Ok(())
    }
}

impl ServerEntities for World {
    fn create(&self, _: &Caller, _: CreateRequest) -> HostResult<EntityId> {
        Ok(EntityId(7))
    }
    fn delete(&self, _: &Caller, _: EntityId) -> HostResult<()> {
        Ok(())
    }
}

impl Ui for World {
    fn register_callback(&self, _: &Caller, _: &str, _: HandlerId) -> HostResult<CallbackId> {
        Ok(CallbackId(1))
    }
    fn send(&self, _: &Caller, _: Payload) -> HostResult<()> {
        Ok(())
    }
    fn set_focus(&self, _: &Caller, _: bool, _: bool) -> HostResult<()> {
        Ok(())
    }
    fn set_page_visible(&self, _: &Caller, _: bool) -> HostResult<()> {
        Ok(())
    }
}
