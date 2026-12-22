// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells of more than one box: several locator leaves name one cell, whose box bounds its pieces.

use uvd::{CellRef, CellSpec, KdTree, LocatorTree, TomeSpec};

fn volume(c: &CellSpec) -> f32 {
    (0..3).map(|k| c.max[k] - c.min[k]).product()
}

/// Whether the box around `a` and `b` holds more than the two of them.
fn concave(a: &CellSpec, b: &CellSpec) -> bool {
    let whole: f32 = (0..3).map(|k| a.max[k].max(b.max[k]) - a.min[k].min(b.min[k])).product();
    whole > (volume(a) + volume(b)) * 1.001
}

fn renamed(tree: &LocatorTree, to: &[u16]) -> LocatorTree {
    match tree {
        KdTree::Leaf(c) => KdTree::Leaf(c.map(|c| u32::from(to[c as usize]))),
        KdTree::Split { axis, pos, lo, hi } => {
            KdTree::Split { axis: *axis, pos: *pos, lo: Box::new(renamed(lo, to)), hi: Box::new(renamed(hi, to)) }
        }
    }
}

/// Merges each cell with one neighbour of its tile, the first unmerged one its faces name, and returns how many pairs
/// it made. `only_concave` leaves pairs alone whose union is a box. Run before coarse blocks are added.
pub fn pair(spec: &mut TomeSpec, only_concave: bool) -> usize {
    let mut pairs = Vec::new();
    for (t, tile) in spec.tiles.iter().enumerate() {
        let mut taken = vec![false; tile.cells.len()];
        for i in 0..tile.cells.len() {
            if taken[i] {
                continue;
            }
            let found = tile.cells[i].faces.iter().filter_map(|f| f.neighbour).find_map(|r| {
                let j = usize::from(r.cell);
                (r.tile as usize == t && j > i && !taken[j] && (!only_concave || concave(&tile.cells[i], &tile.cells[j])))
                    .then_some(j)
            });
            if let Some(j) = found {
                (taken[i], taken[j]) = (true, true);
                pairs.push((t as u32, i as u16, j as u16));
            }
        }
    }
    join(spec, &pairs);
    pairs.len()
}

/// Makes one cell of each (tile, cell, cell) of `pairs`, in which no cell comes twice. The merged cell takes the lower
/// index, the faces of both but those between them, and both lists. Run before coarse blocks are added.
pub fn join(spec: &mut TomeSpec, pairs: &[(u32, u16, u16)]) {
    let mut with: Vec<Vec<Option<usize>>> = spec.tiles.iter().map(|t| vec![None; t.cells.len()]).collect();
    for &(t, a, b) in pairs {
        let (a, b) = (usize::from(a), usize::from(b));
        with[t as usize][a] = Some(b);
        with[t as usize][b] = Some(a);
    }
    let mut names: Vec<Vec<u16>> = Vec::with_capacity(spec.tiles.len());
    for (t, (tile, with)) in spec.tiles.iter_mut().zip(&with).enumerate() {
        let n = tile.cells.len();
        let mut to = vec![0u16; n];
        let mut kept = 0u16;
        for i in 0..n {
            match with[i] {
                Some(j) if j < i => to[i] = to[j],
                _ => {
                    to[i] = kept;
                    kept += 1;
                }
            }
        }
        let old = std::mem::take(&mut tile.cells);
        for (i, c) in old.iter().enumerate() {
            let Some(j) = with[i] else {
                tile.cells.push(c.clone());
                continue;
            };
            if j < i {
                continue;
            }
            let o = &old[j];
            let between = |r: CellRef, other: usize| r.tile as usize == t && usize::from(r.cell) == other;
            let mut targets: Vec<u32> = c.targets.iter().chain(&o.targets).copied().collect();
            targets.sort_unstable();
            targets.dedup();
            tile.cells.push(CellSpec {
                min: std::array::from_fn(|k| c.min[k].min(o.min[k])),
                max: std::array::from_fn(|k| c.max[k].max(o.max[k])),
                faces: c.faces.iter().filter(|f| !f.neighbour.is_some_and(|r| between(r, j)))
                    .chain(o.faces.iter().filter(|f| !f.neighbour.is_some_and(|r| between(r, i))))
                    .copied()
                    .collect(),
                targets,
            });
        }
        tile.locator = renamed(&tile.locator, &to);
        names.push(to);
    }
    for f in spec.tiles.iter_mut().flat_map(|t| &mut t.cells).flat_map(|c| &mut c.faces) {
        if let Some(r) = &mut f.neighbour {
            if let Some(to) = names.get(r.tile as usize) {
                r.cell = to[usize::from(r.cell)];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Aabb, FaceSpec, TileSpec};

    fn cell(min: [f32; 3], max: [f32; 3], to: &[(u8, u8, u16, f32)]) -> CellSpec {
        let faces = to
            .iter()
            .map(|&(axis, side, cell, plane)| FaceSpec {
                axis,
                side,
                neighbour: Some(CellRef { tile: 0, cell }),
                plane,
                rect: [(0.0, 1.0), (0.0, 1.0)],
            })
            .collect();
        CellSpec { min, max, faces, targets: vec![to.len() as u32] }
    }

    /// An L of three unit boxes: 0 at the corner, 1 beside it on x, 2 beside it on y.
    fn ell() -> TomeSpec {
        let cells = vec![
            cell([0.0; 3], [1.0; 3], &[(0, 1, 1, 1.0), (1, 1, 2, 1.0)]),
            cell([1.0, 0.0, 0.0], [2.0, 1.0, 1.0], &[(0, 0, 0, 1.0)]),
            cell([0.0, 1.0, 0.0], [1.0, 2.0, 1.0], &[(1, 0, 0, 1.0)]),
        ];
        let leaf = |c| Box::new(KdTree::Leaf(Some(c)));
        let locator = KdTree::Split {
            axis: 0,
            pos: 1.0,
            lo: Box::new(KdTree::Split { axis: 1, pos: 1.0, lo: leaf(0), hi: leaf(2) }),
            hi: leaf(1),
        };
        TomeSpec {
            aabb: Aabb { min: [0.0; 3], max: [2.0; 3] },
            tile_size: 2.0,
            settings: String::new(),
            targets: Vec::new(),
            tree: KdTree::Leaf(0),
            tiles: vec![TileSpec { cells, locator, block_scale: 0.0 }],
            coarse: Vec::new(),
            hints: Default::default(),
        }
    }

    #[test]
    fn a_pair_becomes_one_cell_that_two_leaves_name() {
        let mut spec = ell();
        assert_eq!(pair(&mut spec, false), 1);
        let tile = &spec.tiles[0];
        assert_eq!(tile.cells.len(), 2);
        // 0 and 1 are one cell now, open only to what was 2
        assert_eq!((tile.cells[0].min, tile.cells[0].max), ([0.0; 3], [2.0, 1.0, 1.0]));
        assert_eq!(tile.cells[0].faces.len(), 1);
        assert_eq!(tile.cells[0].faces[0].neighbour, Some(CellRef { tile: 0, cell: 1 }));
        assert_eq!(tile.cells[0].targets, vec![1, 2]);
        assert_eq!(tile.cells[1].faces[0].neighbour, Some(CellRef { tile: 0, cell: 0 }));
        let KdTree::Split { lo, hi, .. } = &tile.locator else { panic!("no split") };
        assert_eq!(**hi, KdTree::Leaf(Some(0)));
        let KdTree::Split { lo, hi, .. } = &**lo else { panic!("no split") };
        assert_eq!((&**lo, &**hi), (&KdTree::Leaf(Some(0)), &KdTree::Leaf(Some(1))));
    }

    #[test]
    fn a_pair_that_makes_a_box_is_left_when_only_concave_ones_are_wanted() {
        let mut spec = ell();
        assert_eq!(pair(&mut spec, true), 0);
        assert_eq!(spec.tiles[0].cells.len(), 3);
        // half as deep, the box beside the corner on x makes an L with it
        spec.tiles[0].cells[1].min = [1.0, 0.0, 0.0];
        spec.tiles[0].cells[1].max = [2.0, 0.5, 1.0];
        assert_eq!(pair(&mut spec, true), 1);
        assert_eq!(spec.tiles[0].cells[0].max, [2.0, 1.0, 1.0]);
    }
}
