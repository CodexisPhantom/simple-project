//! The cells of the native calling convention (game-adapter.md §9). A cell has 8 bytes; an entity and
//! a vector are two. Nothing else in the workspace knows this.

use sixm_game_api::{EntityHandle, Vec3};

/// One argument or return value, or half of a large one.
pub type Cell = u64;

/// Cells an argument list or a return buffer has at most.
pub const MAX_CELLS: usize = 32;

/// A number with a fraction as an argument.
pub fn float(value: f32) -> Cell {
    u64::from(value.to_bits())
}

/// A signed number as an argument.
pub fn int(value: i32) -> Cell {
    u64::from(value as u32)
}

/// A returned signed number.
pub fn as_int(cell: Cell) -> i32 {
    cell as u32 as i32
}

/// A vector as an argument: `x` and `y` in the first cell, `z` in the second.
pub fn vector(value: Vec3) -> [Cell; 2] {
    [float(value.x) | float(value.y) << 32, float(value.z)]
}

/// A returned number with a fraction.
pub fn as_float(cell: Cell) -> f32 {
    f32::from_bits(cell as u32)
}

/// A returned yes or no. The game returns 32 bits and leaves the rest of the cell as it was.
pub fn as_bool(cell: Cell) -> bool {
    cell as u32 != 0
}

/// A returned vector.
pub fn as_vector([xy, z]: [Cell; 2]) -> Vec3 {
    Vec3 {
        x: as_float(xy),
        y: as_float(xy >> 32),
        z: as_float(z),
    }
}

/// A returned entity. `None` is what the game returns for "no entity": two empty cells.
pub fn as_entity([a, b]: [Cell; 2]) -> Option<EntityHandle> {
    let entity = EntityHandle { a, b };
    (entity != EntityHandle::default()).then_some(entity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vector_is_two_cells_and_comes_back() {
        let position = Vec3 {
            x: 1.5,
            y: -2.25,
            z: 300.0,
        };
        assert_eq!(
            vector(position),
            [0xc010_0000_3fc0_0000, 0x0000_0000_4396_0000]
        );
        assert_eq!(as_vector(vector(position)), position);
        // The game leaves its fourth lane behind `z`.
        let [xy, z] = vector(position);
        assert_eq!(as_vector([xy, z | 7 << 32]), position);
    }

    #[test]
    fn a_small_value_fills_the_lower_half_of_its_cell() {
        assert_eq!(int(-1), 0xffff_ffff);
        assert_eq!(float(-1.0), 0xbf80_0000);
        assert!(as_bool(1) && !as_bool(1 << 32));
    }

    #[test]
    fn two_empty_cells_are_no_entity() {
        assert_eq!(as_entity([0, 0]), None);
        assert_eq!(as_entity([0, 9]), Some(EntityHandle { a: 0, b: 9 }));
    }
}
