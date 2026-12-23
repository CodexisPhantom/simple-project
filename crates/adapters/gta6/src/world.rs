//! The game as the core crates see it (game-adapter.md §11).

use std::sync::{Mutex, MutexGuard, PoisonError};

use sixm_game_api::{Camera, EntityHandle, Error, Player, PlayerState, Result, Seat, Vec3};

use crate::camera;
use crate::invoker::Invoker;
use crate::raw::Process;

/// The running game. It answers during a tick, on the script thread, and refuses at any other time.
pub struct Gta6Game<P> {
    /// Only the script thread takes it for longer than a refusal, so nobody waits.
    invoker: Mutex<Invoker<P>>,
}

impl<P: Process> Gta6Game<P> {
    /// The game that `invoker` calls.
    pub fn new(invoker: Invoker<P>) -> Self {
        Self {
            invoker: Mutex::new(invoker),
        }
    }

    /// The tick begins on this thread.
    ///
    /// # Safety
    /// As for [`Invoker::enter`].
    pub unsafe fn enter(&self) {
        // SAFETY: the caller is in the detour of the carrier.
        unsafe { self.invoker().enter() };
    }

    /// The tick ends.
    pub fn leave(&self) {
        self.invoker().leave();
    }

    fn invoker(&self) -> MutexGuard<'_, Invoker<P>> {
        self.invoker.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn local_ped<P: Process>(invoker: &mut Invoker<P>) -> Result<EntityHandle> {
    invoker
        .player_ped()?
        .ok_or(Error::NotReady("the local ped"))
}

impl<P: Process> Player for Gta6Game<P> {
    fn ped(&self) -> Result<EntityHandle> {
        local_ped(&mut self.invoker())
    }

    fn state(&self) -> Result<PlayerState> {
        let mut invoker = self.invoker();
        let ped = local_ped(&mut invoker)?;
        Ok(invoker.player_state(ped)?)
    }

    fn in_vehicle(&self) -> Result<Option<(EntityHandle, Seat)>> {
        let mut invoker = self.invoker();
        let ped = local_ped(&mut invoker)?;
        Ok(invoker.seat_of(ped)?)
    }
}

impl<P: Process> Camera for Gta6Game<P> {
    fn position(&self) -> Result<Vec3> {
        Ok(self.invoker().camera_coords()?)
    }

    fn forward(&self) -> Result<Vec3> {
        Ok(camera::direction(self.invoker().camera_rotation()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::vector;
    use crate::test_support::game;

    #[test]
    fn without_a_ped_or_a_tick_the_player_is_not_ready() {
        let game = Gta6Game::new(game(&[("PLAYER_PED_ID", |_, _| {})]));
        assert_eq!(game.state(), Err(Error::NotReady("the local ped")));
        assert_eq!(game.in_vehicle(), Err(Error::NotReady("the local ped")));
        game.leave();
        let error = Error::NotReady("the script thread of the game");
        assert_eq!(Player::ped(&game), Err(error));
    }

    #[test]
    fn the_camera_is_the_one_the_player_looks_through() {
        let game = Gta6Game::new(game(&[
            ("GET_FINAL_RENDERED_CAM_COORD", |args, ret| {
                assert!(args.is_empty());
                ret[..2].copy_from_slice(&vector(Vec3 {
                    x: 7.0,
                    y: 8.0,
                    z: 9.0,
                }));
            }),
            ("GET_FINAL_RENDERED_CAM_ROT", |args, ret| {
                assert_eq!(args, [2]);
                ret[..2].copy_from_slice(&vector(Vec3 {
                    x: 90.0,
                    ..Vec3::default()
                }));
            }),
        ]));
        assert_eq!(game.position().map(|it| it.z), Ok(9.0));
        assert_eq!(game.forward().map(|it| it.z), Ok(1.0));
    }
}
