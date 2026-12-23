//! Where the camera of the game looks.

use sixm_game_api::Vec3;

/// The direction of a camera that is turned by `rotation`, in degrees: `x` up, `z` to the left. A roll
/// does not change it.
pub fn direction(rotation: Vec3) -> Vec3 {
    let (up, ahead) = rotation.x.to_radians().sin_cos();
    let (left, north) = rotation.z.to_radians().sin_cos();
    Vec3 {
        x: -left * ahead,
        y: north * ahead,
        z: up,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_to_the_left_and_a_pitch_is_up() {
        let look = |x, z| {
            let Vec3 { x, y, z } = direction(Vec3 { x, y: 30.0, z });
            [x, y, z].map(|it| (it * 1000.0).round() / 1000.0 + 0.0)
        };
        assert_eq!(look(0.0, 0.0), [0.0, 1.0, 0.0]);
        assert_eq!(look(0.0, 90.0), [-1.0, 0.0, 0.0]);
        assert_eq!(look(90.0, 45.0), [0.0, 0.0, 1.0]);
        assert_eq!(look(-30.0, 180.0), [0.0, -0.866, -0.5]);
    }
}
