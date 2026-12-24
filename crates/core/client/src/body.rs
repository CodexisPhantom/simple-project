//! How an entity of another player gets into this game, and out of it (networking.md §4 flows,
//! game-adapter.md §14).

use sixm_game_api::{
    EntityHandle, Heading, ModelKey, PedRequest, Result, SpawnId, SpawnStatus, Vec3,
    VehicleRequest, World,
};
use sixm_sync::EntityState;
use sixm_telemetry::MonotonicUs;

/// Spawns the game works on at once. More could fill its table of tasks.
const IN_FLIGHT: usize = 4;
/// How long a spawn may take. The game adapter gives up a little earlier.
const PATIENCE_US: i64 = 6_000_000;
/// How often a spawn that failed is tried again.
const RETRIES: u8 = 1;
/// Entities asked to leave in one frame when a session ends.
const CLEARED_PER_FRAME: usize = 32;

/// What an entity is in this game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Body {
    /// Nothing yet. This is how often it failed to appear.
    Absent { failures: u8 },
    /// Asked for. Nothing may be done with it before it is there.
    Coming {
        failures: u8,
        spawn: SpawnId,
        since: MonotonicUs,
    },
    /// It is there.
    There(EntityHandle),
    /// It is the ped of the player of this game, which the game made.
    Local,
    /// It does not appear, and the server was told so.
    Failed,
}

/// What a session that ended still has in the game, or on its way there.
#[must_use = "what a session spawned stays in the game until this has removed it"]
#[derive(Debug)]
pub struct Cleanup(pub(crate) Stage);

impl Cleanup {
    /// Removes some of it. To be called once per frame, on the thread of the game, until it gives
    /// `true`: everything is gone.
    pub fn step(&mut self, world: &dyn World) -> bool {
        self.0.clear(world, CLEARED_PER_FRAME)
    }
}

/// What came of one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// Nothing new.
    Same,
    /// It is in the game now.
    Appeared {
        /// From the request on.
        after_us: i64,
    },
    /// It is given up.
    Failed,
}

/// The spawns and deletions the game has not finished.
#[derive(Debug, Default)]
pub(crate) struct Stage {
    /// Spawns in flight for an entity that is still wanted, in this frame.
    in_flight: usize,
    /// Spawns nobody waits for any more. What comes of them is deleted.
    unwanted: Vec<SpawnId>,
    /// To be deleted in the next frame.
    leaving: Vec<EntityHandle>,
}

impl Stage {
    /// Begins a frame with `in_flight` spawns that are still wanted, and clears away what is not.
    pub(crate) fn begin(&mut self, world: &dyn World, in_flight: usize) {
        self.in_flight = in_flight;
        self.clear(world, usize::MAX);
    }

    /// Deletes at most `limit` of what is not wanted. `true` when nothing of it is left, and
    /// nothing is on its way.
    fn clear(&mut self, world: &dyn World, limit: usize) -> bool {
        let leaving = &mut self.leaving;
        self.unwanted
            .retain(|&spawn| match world.spawn_status(spawn) {
                SpawnStatus::Pending => true,
                SpawnStatus::Done(handle) => {
                    leaving.push(handle);
                    false
                }
                SpawnStatus::Failed => false,
            });
        let now = limit.min(self.leaving.len());
        for handle in self.leaving.drain(..now) {
            // The game may have deleted it by itself.
            if let Err(error) = world.delete(handle) {
                tracing::debug!(%error, "entity not deleted");
            }
        }
        self.unwanted.is_empty() && self.leaving.is_empty()
    }

    /// Whether one more spawn may be asked for in this frame.
    pub(crate) fn has_room(&self) -> bool {
        self.in_flight + self.unwanted.len() < IN_FLIGHT
    }

    /// Takes something out of the game, or sees to it that it does not get there.
    pub(crate) fn dismiss(&mut self, body: Body) {
        match body {
            Body::Coming { spawn, .. } => self.unwanted.push(spawn),
            Body::There(handle) => self.leaving.push(handle),
            Body::Absent { .. } | Body::Local | Body::Failed => {}
        }
    }

    /// Brings `body` one step closer to the game, where it appears as `state` says.
    pub(crate) fn step(
        &mut self,
        world: &dyn World,
        body: &mut Body,
        model: ModelKey,
        state: &EntityState,
        now: MonotonicUs,
    ) -> Step {
        let failures = match *body {
            Body::Absent { failures } => {
                if !self.has_room() {
                    return Step::Same;
                }
                match request(world, model, state) {
                    Ok(spawn) => {
                        self.in_flight += 1;
                        let since = now;
                        *body = Body::Coming {
                            failures,
                            spawn,
                            since,
                        };
                        return Step::Same;
                    }
                    Err(error) => {
                        tracing::warn!(?model, %error, "the game refuses a spawn");
                        failures
                    }
                }
            }
            Body::Coming {
                failures,
                spawn,
                since,
            } => match world.spawn_status(spawn) {
                SpawnStatus::Done(handle) => {
                    *body = Body::There(handle);
                    let after_us = now.0 - since.0;
                    return Step::Appeared { after_us };
                }
                SpawnStatus::Pending if now.0 - since.0 < PATIENCE_US => return Step::Same,
                status => {
                    tracing::warn!(?model, ?status, "a spawn did not complete");
                    if status == SpawnStatus::Pending {
                        self.unwanted.push(spawn);
                    }
                    failures
                }
            },
            Body::There(_) | Body::Local | Body::Failed => return Step::Same,
        };
        if failures < RETRIES {
            let failures = failures + 1;
            *body = Body::Absent { failures };
            Step::Same
        } else {
            *body = Body::Failed;
            Step::Failed
        }
    }
}

fn request(world: &dyn World, model: ModelKey, state: &EntityState) -> Result<SpawnId> {
    let place = |[x, y, z]: [f32; 3], yaw: f32| (Vec3 { x, y, z }, Heading(yaw.to_degrees()));
    match state {
        EntityState::Ped(ped) => {
            let (position, heading) = place(ped.position, ped.yaw);
            world.spawn_ped(PedRequest {
                model,
                position,
                heading,
            })
        }
        EntityState::Vehicle(car) => {
            let (position, heading) = place(car.position, car.rotation[0]);
            world.spawn_vehicle(VehicleRequest {
                model,
                position,
                heading,
            })
        }
    }
}
