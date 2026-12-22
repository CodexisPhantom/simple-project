//! What the server world knows about one connected player.

use sixm_common::{ClientId, EntityId, SessionId};

use crate::store::World;

/// What a player looks at, and therefore what interest selection measures distance from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Focus {
    /// The player's ped.
    #[default]
    Ped,
    /// A camera detached from the ped, at this absolute position in metres.
    Camera([f32; 3]),
}

/// The binding between a session and its place in the world (networking.md §7.5, §8).
///
/// The record outlives the ped: after a disconnect it keeps the last position for the rejoin
/// window, which `sixm-sync` times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerRecord {
    /// The player's client id.
    pub client: ClientId,
    /// The session the player is connected through.
    pub session: SessionId,
    /// The player's ped, while it has one.
    pub ped: Option<EntityId>,
    /// What the player looks at.
    pub focus: Focus,
    /// The routing bucket the player is in; always 0 in v1.
    pub bucket: u16,
    /// Where the ped was last seen, for a rejoin.
    pub last_position: [f32; 3],
}

impl PlayerRecord {
    /// A record for a player who has no ped yet and will appear at `position`.
    pub fn new(client: ClientId, session: SessionId, position: [f32; 3]) -> Self {
        Self {
            client,
            session,
            ped: None,
            focus: Focus::Ped,
            bucket: 0,
            last_position: position,
        }
    }

    /// Copies the ped's position into the record. Keeps the previous one when the ped is gone.
    pub fn remember_position(&mut self, world: &World) {
        self.last_position = self.ped_position(world);
    }

    /// The point interest selection measures from: the camera when it is detached, else the ped,
    /// else where the ped was last seen.
    pub fn focus_point(&self, world: &World) -> [f32; 3] {
        match self.focus {
            Focus::Camera(position) => position,
            Focus::Ped => self.ped_position(world),
        }
    }

    fn ped_position(&self, world: &World) -> [f32; 3] {
        self.ped
            .and_then(|ped| world.position(ped))
            .unwrap_or(self.last_position)
    }
}

#[cfg(test)]
mod tests {
    use sixm_common::{ClientId, SessionId};

    use super::{Focus, PlayerRecord};
    use crate::{EntityKind, World};

    #[test]
    fn focus_follows_the_ped_the_camera_and_the_stored_position() {
        let mut world = World::new();
        let mut player = PlayerRecord::new(ClientId(1), SessionId(9), [1.0, 1.0, 1.0]);
        assert_eq!(player.focus_point(&world), [1.0; 3], "no ped yet");

        let ped = world
            .spawn(EntityKind::Ped, 1, [5.0, 6.0, 7.0], 0.0, 0)
            .expect("spawn the ped");
        player.ped = Some(ped);
        assert_eq!(player.focus_point(&world), [5.0, 6.0, 7.0]);

        player.focus = Focus::Camera([50.0, 0.0, 9.0]);
        assert_eq!(player.focus_point(&world), [50.0, 0.0, 9.0]);
        player.remember_position(&world);
        assert_eq!(player.last_position, [5.0, 6.0, 7.0], "never the camera");

        player.focus = Focus::Ped;
        assert!(world.despawn(ped));
        player.remember_position(&world);
        assert_eq!(
            player.focus_point(&world),
            [5.0, 6.0, 7.0],
            "kept for a rejoin"
        );
    }
}
