//! How the entities of other players come into the game of a client, and leave it (networking.md
//! §7.6, §8 and §4 flows).

mod scene;

use std::sync::atomic::{AtomicU32, Ordering};

use scene::{Scene, TICK_US, car, ped};
use sixm_client_core::Change;
use sixm_common::EntityId;
use sixm_game_api::{
    EntityHandle, EntityKind as GameKind, Error, Game, ModelKey, Ped, PedRequest, Result, SpawnId,
    SpawnStatus, Vec3, Vehicle, VehicleRequest, World,
};
use sixm_proto::ControlMessage;
use sixm_proto::control::EntityKind;
use sixm_sync::EntityState;
use sixm_telemetry::Clock;

/// A world where every spawn has the same `fate`.
struct Moody<'a> {
    world: &'a dyn World,
    fate: SpawnStatus,
    asked: AtomicU32,
}

impl World for Moody<'_> {
    fn entity(&self, handle: EntityHandle) -> Option<GameKind> {
        self.world.entity(handle)
    }
    fn ped(&self, handle: EntityHandle) -> Result<&dyn Ped> {
        self.world.ped(handle)
    }
    fn vehicle(&self, handle: EntityHandle) -> Result<&dyn Vehicle> {
        self.world.vehicle(handle)
    }
    fn request_model(&self, model: ModelKey) -> Result<()> {
        self.world.request_model(model)
    }
    fn spawn_ped(&self, request: PedRequest) -> Result<SpawnId> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        match self.fate {
            SpawnStatus::Failed => Ok(SpawnId(0)),
            _ => self.world.spawn_ped(request),
        }
    }
    fn spawn_vehicle(&self, request: VehicleRequest) -> Result<SpawnId> {
        self.world.spawn_vehicle(request)
    }
    fn spawn_status(&self, _: SpawnId) -> SpawnStatus {
        self.fate
    }
    fn delete(&self, handle: EntityHandle) -> Result<()> {
        self.world.delete(handle)
    }
    fn request_collision(&self, _: Vec3) -> Result<()> {
        Ok(())
    }

    fn restore_single_player_state(&self) {}
    fn suppress_single_player_state(&self) -> Result<()> {
        Err(Error::NotInBuild { native: "none" })
    }
    fn set_time_of_day(&self, _: u16) -> Result<()> {
        Err(Error::NotInBuild { native: "none" })
    }
    fn set_weather(&self, _: u16) -> Result<()> {
        Err(Error::NotInBuild { native: "none" })
    }
}

/// Peds and vehicles in the game besides the ped of the player.
fn others(scene: &Scene) -> usize {
    scene.game.entity_count() - 1
}

fn walk(scene: &mut Scene, entity: EntityId, ticks: u32) {
    for _ in 0..ticks {
        scene.tick(&[(entity, ped(3.0))], &[]);
    }
}

#[test]
fn an_entity_appears_once_and_where_it_is() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Ped);
    scene.tick(&[], &[]);
    assert_eq!(others(&scene), 0, "nobody knows where it is yet");

    let moves = scene.tick(&[(entity, ped(3.0))], &[]);
    assert_eq!(moves.moved, 0, "it is asked for, and not to be touched");
    assert_eq!(scene.there(entity), None);
    walk(&mut scene, entity, 10);
    assert_eq!(others(&scene), 1);
    let there = scene.there(entity).expect("visible");
    assert_eq!(scene.place(there).0.x, 3.0);
    let after_us = TICK_US;
    assert_eq!(scene.changes(), [Change::Appeared { entity, after_us }]);
}

#[test]
fn an_exit_takes_out_exactly_one() {
    let mut scene = Scene::new();
    let (leaver, stayer) = (
        scene.announce(1, EntityKind::Ped),
        scene.announce(2, EntityKind::Ped),
    );
    for _ in 0..3 {
        scene.tick(&[(leaver, ped(1.0)), (stayer, ped(2.0))], &[]);
    }
    let there = scene.there(leaver).expect("visible");
    scene.changes();

    scene.exit(leaver);
    scene.tick(&[(stayer, ped(2.0))], &[]);
    assert_eq!(scene.changes(), [Change::Vanished(leaver)]);
    assert_eq!(scene.world().entity(there), None);
    assert_eq!(others(&scene), 1);
    assert!(scene.there(stayer).is_some());
    // Said twice, it is still one.
    scene.session.exited(leaver);
    assert_eq!(scene.changes(), []);
}

/// The place in the handle table goes to the next entity. That is somebody else, and not the ped
/// that was there with another face.
#[test]
fn a_handle_used_again_is_a_new_ped() {
    let mut scene = Scene::new();
    let first = scene.announce(1, EntityKind::Ped);
    walk(&mut scene, first, 3);
    let (wire, there) = (scene.handles.lookup(first), scene.there(first));
    scene.changes();

    scene.exit(first);
    let second = scene.announce(1_000, EntityKind::Ped);
    let index = |handle: Option<sixm_proto::EntityHandle>| handle.map(|handle| handle.index());
    assert_eq!(index(scene.handles.lookup(second)), index(wire));
    walk(&mut scene, second, 3);
    assert_eq!(scene.world().entity(there.expect("visible")), None);
    assert_eq!(others(&scene), 1);
    let changes = scene.changes();
    assert_eq!(changes[0], Change::Vanished(first));
    assert!(matches!(changes[1], Change::Appeared { entity, .. } if entity == second));
}

#[test]
fn an_entity_that_leaves_before_it_appears_is_not_left_behind() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Vehicle);
    scene.tick(&[], &[(entity, car(3.0))]);
    scene.exit(entity);
    for _ in 0..3 {
        scene.tick(&[], &[]);
    }
    assert_eq!(others(&scene), 0);
    assert_eq!(scene.changes(), [], "nobody saw it");
}

#[test]
fn a_model_of_another_build_is_reported_and_never_spawned() {
    let mut scene = Scene::new();
    scene.session.allow_only([ModelKey(1), ModelKey(2)]);
    let known = scene.announce_as(EntityId::new(1, 1).expect("an id"), EntityKind::Vehicle, 2);
    let unknown = scene.announce_as(EntityId::new(2, 1).expect("an id"), EntityKind::Vehicle, 3);
    let now = scene.clock.monotonic_us();
    let entity = unknown.bits();
    let failed = ControlMessage::SpawnFailed { entity };
    assert_eq!(scene.session.report(now), Some(failed));
    assert_eq!(scene.session.report(now), None, "once");
    for _ in 0..5 {
        scene.tick(&[], &[(known, car(1.0)), (unknown, car(2.0))]);
    }
    assert_eq!(scene.there(unknown), None);
    assert_eq!(others(&scene), 1);
    let there = scene.there(known).expect("visible");
    assert_eq!(scene.game.model(there), Ok(ModelKey(2)));
}

#[test]
fn a_spawn_that_fails_is_tried_twice_and_then_reported() {
    for (fate, frames) in [(SpawnStatus::Failed, 4), (SpawnStatus::Pending, 400)] {
        let mut scene = Scene::new();
        let entity = scene.announce(1, EntityKind::Ped);
        let (mut asked, mut reported) = (0, 0);
        for _ in 0..frames + 40 {
            scene.receive(&[(entity, ped(1.0))], &[]);
            let now = scene.clock.monotonic_us();
            let moody = Moody {
                world: scene.game.world(),
                fate,
                asked: AtomicU32::new(0),
            };
            scene.session.show(Some(&moody), now);
            asked += moody.asked.into_inner();
            if let Some(message) = scene.session.report(now) {
                let entity = entity.bits();
                assert_eq!(message, ControlMessage::SpawnFailed { entity });
                assert_eq!(asked, 2);
                reported += 1;
            }
        }
        assert_eq!((asked, reported), (2, 1), "{fate:?}");
        assert_eq!(scene.there(entity), None);

        // The server leaves it out for a while, then announces it again.
        scene.exit(entity);
        scene.announce(1, EntityKind::Ped);
        walk(&mut scene, entity, 3);
        assert!(scene.there(entity).is_some(), "{fate:?}");
        assert_eq!(others(&scene), 1, "what came too late is gone, {fate:?}");
    }
}

/// More than one report per second would count as an attack.
#[test]
fn reports_are_one_second_apart() {
    let mut scene = Scene::new();
    scene.session.allow_only([]);
    for index in 0..5 {
        scene.announce(index, EntityKind::Vehicle);
    }
    let mut at = Vec::new();
    for tick in 0..200 {
        scene.tick(&[], &[]);
        if scene.session.report(scene.clock.monotonic_us()).is_some() {
            at.push(tick);
        }
    }
    assert_eq!(at.len(), 5);
    assert!(at.windows(2).all(|pair| pair[1] - pair[0] >= 30), "{at:?}");
}

/// The game has a table of the spawns it works on, and it is small.
#[test]
fn a_crowd_comes_a_few_at_a_time() {
    let mut scene = Scene::new();
    let crowd: Vec<_> = (0..20)
        .map(|index| (scene.announce(index, EntityKind::Ped), ped(index as f32)))
        .collect();
    let mut before = 0;
    for _ in 0..20 {
        scene.tick(&crowd, &[]);
        let now = others(&scene);
        assert!(now - before <= 4, "{before} and then {now}");
        before = now;
    }
    assert_eq!(before, 20);
}

/// `EntityExit` got lost with whatever sent it.
#[test]
fn an_entity_nobody_mentions_any_more_goes_after_three_seconds() {
    let mut scene = Scene::new();
    let entity = scene.announce(1, EntityKind::Ped);
    walk(&mut scene, entity, 3);
    scene.changes();
    let mut ticks = 0;
    while scene.there(entity).is_some() {
        scene.tick(&[], &[]);
        ticks += 1;
    }
    assert_eq!(ticks, 91, "60 snapshots at 20 Hz");
    assert_eq!(scene.changes(), [Change::Vanished(entity)]);
    assert_eq!(others(&scene), 0);

    walk(&mut scene, entity, 3);
    assert_eq!(others(&scene), 1, "it was there after all");
}

/// The game made the ped of its player. A second one would follow it around.
#[test]
fn the_ped_of_the_player_is_never_spawned() {
    for says_echo in [true, false] {
        let mut scene = Scene::new();
        let own = scene.announce(1, EntityKind::Ped);
        scene.tick(&[], &[]);
        if says_echo {
            scene.echo(own, &EntityState::Ped(ped(1.0)));
        } else {
            scene.session.revoked(own);
        }
        // The server takes it back, so it comes in snapshots like the ped of anybody.
        let mut moves = scene.tick(&[(own, ped(1.0))], &[]);
        for _ in 0..5 {
            moves = scene.tick(&[(own, ped(1.0))], &[]);
        }
        assert_eq!((moves.shown, moves.moved), (1, 0));
        assert_eq!(others(&scene), 0);
    }
}
