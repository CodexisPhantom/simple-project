//! The spatial grid behind interest selection (networking.md §8).
//!
//! The ground plane is cut into square cells, and every entity is linked into the list of its
//! cell and kind. A query only walks the 3x3 block of cells around its centre. Cells are found by hashing
//! their coordinates into a fixed table, so the world needs no declared bounds; the links are
//! arrays indexed by slot, so moving an entity never allocates.
//!
//! Neither the hash nor the order of a list can reach a result: `nearest` returns a total order
//! by distance, then by [`EntityId`].

use std::cmp::Ordering;

use sixm_common::EntityId;

use crate::entity::EntityKind;

/// Side of a cell in metres (networking.md §8: `cell_size_m`, initial).
pub const DEFAULT_CELL_SIZE_M: f32 = 100.0;

/// Hash table size per kind: twice the entity cap, so most lists hold a single cell.
const TABLE_BITS: u32 = 12;

/// The end of a list.
const NIL: u32 = u32::MAX;

/// One result of [`SpatialGrid::nearest`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Neighbor {
    /// The entity found.
    pub entity: EntityId,
    /// Its squared distance to the query centre, in square metres.
    pub distance_sq: f32,
}

impl Eq for Neighbor {}

impl Ord for Neighbor {
    fn cmp(&self, other: &Self) -> Ordering {
        self.distance_sq
            .total_cmp(&other.distance_sq)
            .then_with(|| self.entity.cmp(&other.entity))
    }
}

impl PartialOrd for Neighbor {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

type Cell = [i32; 2];

/// One slot's place in the grid.
#[derive(Clone, Copy, Debug)]
struct Node {
    entity: Option<EntityId>,
    kind: EntityKind,
    position: [f32; 3],
    cell: Cell,
    previous: u32,
    next: u32,
}

const EMPTY: Node = Node {
    entity: None,
    kind: EntityKind::Ped,
    position: [0.0; 3],
    cell: [0; 2],
    previous: NIL,
    next: NIL,
};

/// What a query has so far: the best `want` of what it saw and up to as many again, in no order.
struct Found<'a> {
    entries: &'a mut Vec<Neighbor>,
    /// Once some were cut off, the farthest of those kept: nothing beyond it can be among them.
    worst: Option<Neighbor>,
}

/// Cuts `entries`, more than `want` of them, down to its `want` nearest, and returns the farthest
/// of those. A heap would keep them in order at every step, for a result that is sorted once.
fn cut(entries: &mut Vec<Neighbor>, want: usize) -> Neighbor {
    let (_, &mut worst, _) = entries.select_nth_unstable(want - 1);
    entries.truncate(want);
    worst
}

/// A bucketed index of entity positions.
#[derive(Debug)]
pub struct SpatialGrid {
    cell_size_m: f32,
    /// First slot of each hash list. Peds and vehicles have lists of their own: a query is for one
    /// kind, and would walk past all of the other.
    heads: Vec<u32>,
    /// One node per entity slot.
    nodes: Vec<Node>,
}

impl SpatialGrid {
    /// Creates an empty grid with room for `capacity` entity slots.
    ///
    /// # Panics
    /// If `cell_size_m` is not a positive number.
    pub fn new(cell_size_m: f32, capacity: usize) -> Self {
        assert!(
            cell_size_m.is_finite() && cell_size_m > 0.0,
            "a grid cell needs a positive size"
        );
        Self {
            cell_size_m,
            heads: vec![NIL; 2 << TABLE_BITS],
            nodes: vec![EMPTY; capacity],
        }
    }

    /// Side of a cell in metres.
    pub fn cell_size_m(&self) -> f32 {
        self.cell_size_m
    }

    /// Adds an entity, or moves it when it is already there.
    ///
    /// A slot holds one entity: inserting a reused slot replaces its previous generation.
    pub fn insert(&mut self, entity: EntityId, kind: EntityKind, position: [f32; 3]) {
        let slot = entity.index() as usize;
        if slot >= self.nodes.len() {
            self.nodes.resize(slot + 1, EMPTY);
        }
        let cell = self.cell_of(position);
        let relink = match self.nodes[slot].entity {
            Some(_) if self.nodes[slot].cell == cell && self.nodes[slot].kind == kind => false,
            Some(_) => {
                self.unlink(slot);
                true
            }
            None => true,
        };
        let node = &mut self.nodes[slot];
        node.entity = Some(entity);
        node.kind = kind;
        node.position = position;
        node.cell = cell;
        if relink {
            self.link(slot);
        }
    }

    /// Removes an entity. A handle that is not in the grid, or is stale, changes nothing.
    pub fn remove(&mut self, entity: EntityId) {
        let slot = entity.index() as usize;
        if self.nodes.get(slot).and_then(|node| node.entity) == Some(entity) {
            self.unlink(slot);
            self.nodes[slot].entity = None;
        }
    }

    /// Removes every entity.
    pub fn clear(&mut self) {
        self.heads.fill(NIL);
        self.nodes.fill(EMPTY);
    }

    /// Fills `out` with the `want` entities of `kind` nearest to `center`, nearest first and ties
    /// broken by [`EntityId`], and returns how many there are.
    ///
    /// Only the 3x3 block of cells around `center` is searched. Every entity within
    /// [`SpatialGrid::cell_size_m`] is therefore considered, and none beyond the block is: past one
    /// cell size, whether an entity is seen depends on where `center` lies in its own cell.
    ///
    /// `out` never holds more than twice `want` entries, so a caller that reuses it with room for
    /// those does not allocate.
    pub fn nearest(
        &self,
        center: [f32; 3],
        kind: EntityKind,
        want: usize,
        out: &mut Vec<Neighbor>,
    ) -> usize {
        self.nearest_where(center, kind, want, |_| true, out)
    }

    /// Like [`SpatialGrid::nearest`], for the entities that `accept` lets through.
    ///
    /// The others take no place in `out`, so its size does not depend on how many there are.
    /// `accept` may or may not be asked about one that is too far to matter.
    pub fn nearest_where(
        &self,
        center: [f32; 3],
        kind: EntityKind,
        want: usize,
        accept: impl Fn(EntityId) -> bool,
        out: &mut Vec<Neighbor>,
    ) -> usize {
        out.clear();
        if want == 0 {
            return 0;
        }
        let mut best = Found {
            entries: out,
            worst: None,
        };
        let [x, y] = self.cell_of(center);
        for dy in -1..=1 {
            for dx in -1..=1 {
                // Wrapping keeps the nine cells distinct even at the edge of the integer range.
                let cell = [x.wrapping_add(dx), y.wrapping_add(dy)];
                self.scan(cell, center, kind, want, &accept, &mut best);
            }
        }
        if out.len() > want {
            cut(out, want);
        }
        out.sort_unstable();
        out.len()
    }

    fn scan(
        &self,
        cell: Cell,
        center: [f32; 3],
        kind: EntityKind,
        want: usize,
        accept: &impl Fn(EntityId) -> bool,
        best: &mut Found<'_>,
    ) {
        let mut slot = self.heads[list_of(cell, kind)];
        while slot != NIL {
            let node = &self.nodes[slot as usize];
            slot = node.next;
            // Other cells can share this list, so the coordinates decide, not the hash.
            let Some(entity) = node.entity.filter(|_| node.cell == cell) else {
                continue;
            };
            let found = Neighbor {
                entity,
                distance_sq: distance_sq(center, node.position),
            };
            // Distance first: in a crowd most are too far, and `accept` costs more.
            if best.worst.is_some_and(|worst| found >= worst) || !accept(entity) {
                continue;
            }
            best.entries.push(found);
            if best.entries.len() >= want.saturating_mul(2) {
                best.worst = Some(cut(best.entries, want));
            }
        }
    }

    fn cell_of(&self, position: [f32; 3]) -> Cell {
        // A float to integer cast saturates, so no position is out of range.
        let axis = |value: f32| (value / self.cell_size_m).floor() as i32;
        [axis(position[0]), axis(position[1])]
    }

    fn link(&mut self, slot: usize) {
        let list = list_of(self.nodes[slot].cell, self.nodes[slot].kind);
        let head = std::mem::replace(&mut self.heads[list], slot as u32);
        self.nodes[slot].previous = NIL;
        self.nodes[slot].next = head;
        if head != NIL {
            self.nodes[head as usize].previous = slot as u32;
        }
    }

    fn unlink(&mut self, slot: usize) {
        let Node {
            kind,
            cell,
            previous,
            next,
            ..
        } = self.nodes[slot];
        if previous == NIL {
            self.heads[list_of(cell, kind)] = next;
        } else {
            self.nodes[previous as usize].next = next;
        }
        if next != NIL {
            self.nodes[next as usize].previous = previous;
        }
    }
}

fn distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [dx, dy, dz] = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    dx * dx + dy * dy + dz * dz
}

/// The list of one kind in one cell.
fn list_of(cell: Cell, kind: EntityKind) -> usize {
    bucket_of(cell) << 1 | kind as usize
}

/// Multiplicative hash of a cell onto the table; neighbouring cells land in different lists.
fn bucket_of(cell: Cell) -> usize {
    let mixed =
        (cell[0] as u32).wrapping_mul(0x9E37_79B1) ^ (cell[1] as u32).wrapping_mul(0x85EB_CA77);
    (mixed.wrapping_mul(0xC2B2_AE3D) >> (u32::BITS - TABLE_BITS)) as usize
}
