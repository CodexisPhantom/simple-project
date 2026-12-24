//! The spatial grid against a brute-force search over the same entities.

use sixm_common::EntityId;
use sixm_world::{DEFAULT_CELL_SIZE_M, EntityKind, Neighbor, SpatialGrid, StateClaim, World};

const CELL: f32 = DEFAULT_CELL_SIZE_M;

/// xorshift64*: enough randomness for a layout, and the same one on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() >> 33) as usize % bound
    }

    /// A position within `half` metres of the origin, on a 0.5 m lattice so ties are common.
    fn position(&mut self, half: usize) -> [f32; 3] {
        let mut axis = |half: usize| self.below(half * 4 + 1) as f32 * 0.5 - half as f32;
        [axis(half), axis(half), axis(10)]
    }

    fn kind(&mut self) -> EntityKind {
        if self.below(4) == 0 {
            EntityKind::Vehicle
        } else {
            EntityKind::Ped
        }
    }
}

type Entry = (EntityId, EntityKind, [f32; 3]);

fn cell(position: [f32; 3]) -> [i64; 2] {
    [position[0], position[1]].map(|axis| (axis / CELL).floor() as i64)
}

/// The nearest `want` of the 3x3 block of cells, found by sorting every entity.
fn brute_force(
    entries: &[Entry],
    center: [f32; 3],
    kind: EntityKind,
    want: usize,
) -> Vec<Neighbor> {
    let middle = cell(center);
    let mut found: Vec<Neighbor> = entries
        .iter()
        .filter(|(_, other, position)| {
            let at = cell(*position);
            *other == kind && (0..2).all(|axis| (at[axis] - middle[axis]).abs() <= 1)
        })
        .map(|&(entity, _, position)| Neighbor {
            entity,
            distance_sq: (0..3).map(|i| (center[i] - position[i]).powi(2)).sum(),
        })
        .collect();
    found.sort_by(|a, b| {
        a.distance_sq
            .total_cmp(&b.distance_sq)
            .then(a.entity.cmp(&b.entity))
    });
    found.truncate(want);
    found
}

fn assert_matches(
    grid: &SpatialGrid,
    entries: &[Entry],
    center: [f32; 3],
    out: &mut Vec<Neighbor>,
) {
    for (kind, want) in [
        (EntityKind::Ped, 64),
        (EntityKind::Vehicle, 16),
        (EntityKind::Ped, 1),
    ] {
        let count = grid.nearest(center, kind, want, out);
        assert_eq!(count, out.len());
        assert_eq!(
            *out,
            brute_force(entries, center, kind, want),
            "{want} nearest {kind:?} around {center:?}"
        );
    }
}

fn id(index: u32, generation: u16) -> EntityId {
    EntityId::new(index, generation).expect("valid id")
}

#[test]
fn grid_nearest_matches_bruteforce() {
    let mut rng = Rng(0x51A7_0001);
    let mut out = Vec::new();
    // From everyone in one cell to a sparse map.
    for half in [40, 150, 600, 4_000] {
        let entries: Vec<Entry> = (0..2_048)
            .map(|index| (id(index, 0), rng.kind(), rng.position(half)))
            .collect();
        let mut grid = SpatialGrid::new(CELL, 0);
        for &(entity, kind, position) in &entries {
            grid.insert(entity, kind, position);
        }
        for _ in 0..50 {
            let center = rng.position(half);
            assert_matches(&grid, &entries, center, &mut out);
        }
        // Exactly on a corner shared by four cells.
        assert_matches(&grid, &entries, [0.0; 3], &mut out);
        assert_matches(&grid, &entries, [-CELL, CELL, 0.0], &mut out);
    }
}

/// Those that are left out take no place, and the buffer never outgrows twice what was asked for.
#[test]
fn a_filtered_query_finds_the_nearest_that_pass() {
    let mut rng = Rng(0x51A7_0002);
    let entries: Vec<Entry> = (0..2_048)
        .map(|index| (id(index, 0), EntityKind::Ped, rng.position(90)))
        .collect();
    let mut grid = SpatialGrid::new(CELL, 2_048);
    for &(entity, kind, position) in &entries {
        grid.insert(entity, kind, position);
    }
    let passes = |entity: EntityId| entity.index() % 16 == 3;
    let few: Vec<Entry> = (entries.iter().copied())
        .filter(|(entity, ..)| passes(*entity))
        .collect();
    let mut out = Vec::with_capacity(2 * 64);
    let room = out.capacity();
    for _ in 0..50 {
        let center = rng.position(90);
        let found = grid.nearest_where(center, EntityKind::Ped, 64, passes, &mut out);
        assert_eq!((found, out.capacity()), (64, room));
        assert_eq!(out, brute_force(&few, center, EntityKind::Ped, 64));
    }
}

/// Whatever the centre's place in its cell, nothing closer than one cell size is missed.
#[test]
fn everything_within_one_cell_size_is_found() {
    for offset in [0.0, 0.5, 50.0, 99.5] {
        let center = [offset, offset, 0.0];
        let mut grid = SpatialGrid::new(CELL, 8);
        let reach = CELL - 0.25;
        for (index, [dx, dy]) in [[reach, 0.0], [-reach, 0.0], [0.0, reach], [0.0, -reach]]
            .into_iter()
            .enumerate()
        {
            let position = [center[0] + dx, center[1] + dy, 0.0];
            grid.insert(id(index as u32, 0), EntityKind::Ped, position);
        }
        let mut out = Vec::new();
        assert_eq!(grid.nearest(center, EntityKind::Ped, 8, &mut out), 4);
    }
}

#[test]
fn ties_are_broken_by_entity_id_whatever_the_insertion_order() {
    let corners = [
        [3.0, 4.0, 0.0],
        [-3.0, 4.0, 0.0],
        [5.0, 0.0, 0.0],
        [0.0, -5.0, 0.0],
    ];
    for order in [[0, 1, 2, 3], [3, 1, 0, 2], [2, 3, 1, 0]] {
        let mut grid = SpatialGrid::new(CELL, 8);
        for index in order {
            grid.insert(id(index, 0), EntityKind::Ped, corners[index as usize]);
        }
        let mut out = Vec::new();
        grid.nearest([0.0; 3], EntityKind::Ped, 3, &mut out);
        let found: Vec<u32> = out.iter().map(|near| near.entity.index()).collect();
        assert_eq!(found, [0, 1, 2]);
    }
}

#[test]
fn grid_churn() {
    const SLOTS: usize = 512;
    let mut rng = Rng(0x51A7_0002);
    let mut grid = SpatialGrid::new(CELL, SLOTS);
    let mut live: Vec<Entry> = Vec::new();
    let mut free: Vec<EntityId> = (0..SLOTS as u32).map(|index| id(index, 0)).collect();
    let mut out = Vec::new();
    // Starting half full keeps the balanced random walk below away from an empty grid.
    for entity in free.drain(SLOTS / 2..) {
        let entry = (entity, rng.kind(), rng.position(250));
        grid.insert(entry.0, entry.1, entry.2);
        live.push(entry);
    }

    for operation in 0..10_000 {
        match rng.below(3) {
            0 if !free.is_empty() => {
                let entry = (
                    free.swap_remove(rng.below(free.len())),
                    rng.kind(),
                    rng.position(250),
                );
                grid.insert(entry.0, entry.1, entry.2);
                live.push(entry);
            }
            1 if !live.is_empty() => {
                let (entity, ..) = live.swap_remove(rng.below(live.len()));
                grid.remove(entity);
                grid.remove(entity);
                free.push(id(entity.index(), (entity.generation() + 1) % 4_096));
            }
            _ if !live.is_empty() => {
                let moved = rng.below(live.len());
                live[moved].2 = rng.position(250);
                grid.insert(live[moved].0, live[moved].1, live[moved].2);
            }
            _ => {}
        }
        if operation % 20 == 0 {
            assert_matches(&grid, &live, rng.position(250), &mut out);
        }
    }
    assert!(live.len() > 50, "the run kept a crowd to check against");
}

#[test]
fn a_stale_handle_neither_removes_nor_survives_its_successor() {
    let mut grid = SpatialGrid::new(CELL, 4);
    let mut out = Vec::new();
    grid.insert(id(1, 0), EntityKind::Ped, [0.0; 3]);
    grid.insert(id(1, 1), EntityKind::Ped, [500.0, 0.0, 0.0]);
    assert_eq!(grid.nearest([0.0; 3], EntityKind::Ped, 4, &mut out), 0);
    grid.remove(id(1, 0));
    assert_eq!(
        grid.nearest([500.0, 0.0, 0.0], EntityKind::Ped, 4, &mut out),
        1
    );
    assert_eq!(
        grid.nearest([500.0, 0.0, 0.0], EntityKind::Ped, 0, &mut out),
        0
    );
    assert!(out.is_empty());
}

/// Each kind has lists of its own, so a slot that changes kind where it is has to change list.
#[test]
fn a_slot_taken_by_the_other_kind_moves_to_its_list() {
    let mut grid = SpatialGrid::new(CELL, 4);
    let mut out = Vec::new();
    grid.insert(id(1, 0), EntityKind::Ped, [0.0; 3]);
    grid.insert(id(1, 1), EntityKind::Vehicle, [0.0; 3]);
    assert_eq!(grid.nearest([0.0; 3], EntityKind::Ped, 4, &mut out), 0);
    assert_eq!(grid.nearest([0.0; 3], EntityKind::Vehicle, 4, &mut out), 1);
    grid.remove(id(1, 1));
    assert_eq!(grid.nearest([0.0; 3], EntityKind::Vehicle, 4, &mut out), 0);
}

/// The world keeps its grid current by itself; a rebuild changes no answer.
#[test]
fn the_world_grid_tracks_spawn_apply_and_despawn() {
    let mut rng = Rng(0x51A7_0003);
    let mut world = World::new();
    for _ in 0..600 {
        let (kind, position) = (rng.kind(), rng.position(300));
        world
            .spawn(kind, 1, position, 0.0, 0)
            .expect("below the cap");
    }
    let ids: Vec<EntityId> = world.entities().collect();
    for (index, &entity) in ids.iter().enumerate() {
        if index % 5 == 0 {
            assert!(world.despawn(entity));
        } else {
            let claim = StateClaim {
                position: Some(rng.position(300)),
                ..StateClaim::default()
            };
            world.apply(entity, &claim, world.now()).expect("live");
        }
    }

    let entries: Vec<Entry> = world
        .entities()
        .map(|entity| {
            let kind = world.kind(entity).expect("live");
            (entity, kind, world.position(entity).expect("live"))
        })
        .collect();
    let centers: Vec<[f32; 3]> = (0..40).map(|_| rng.position(300)).collect();
    let mut out = Vec::new();
    for &center in &centers {
        assert_matches(world.grid(), &entries, center, &mut out);
    }
    world.rebuild_grid();
    for &center in &centers {
        assert_matches(world.grid(), &entries, center, &mut out);
    }
}
