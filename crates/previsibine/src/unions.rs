// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells of more than one box: several locator leaves name one cell, whose box bounds its pieces.

use rayon::prelude::*;
use uvd::{CellSpec, FaceSpec, KdTree, LocatorTree, TomeSpec};

use crate::sight::Glance;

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
            let found = tile.cells[i].faces.iter().filter(|f| f.gate.is_none()).filter_map(|f| f.neighbour).find_map(|r| {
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
    let mut of: Vec<Vec<usize>> = spec.tiles.iter().map(|t| (0..t.cells.len()).collect()).collect();
    for &(t, a, b) in pairs {
        of[t as usize][usize::from(a.max(b))] = usize::from(a.min(b));
    }
    group(spec, &of, None);
}

/// Joins faces of one cell that lead to the same cell across the same plane while the box around two of them is at
/// most `waste` of its area larger than what they cover, so faces that meet along a whole edge always join.
pub(crate) fn fused(faces: &mut Vec<FaceSpec>, waste: f32) {
    let area = |r: &[(f32, f32); 2]| (r[0].1 - r[0].0) * (r[1].1 - r[1].0);
    let key = |f: &FaceSpec| (f.neighbour.map(|r| (r.tile, r.cell)), f.axis, f.side, f.plane.to_bits(), f.gate);
    // the box around both and the area they cover, if it wastes little enough
    let join = |a: &(FaceSpec, f32), b: &(FaceSpec, f32)| {
        let around: [(f32, f32); 2] = std::array::from_fn(|k| (a.0.rect[k].0.min(b.0.rect[k].0), a.0.rect[k].1.max(b.0.rect[k].1)));
        let whole = area(&around);
        (whole - (a.1 + b.1) <= waste * whole + whole * 1e-5).then_some((around, a.1 + b.1))
    };
    faces.sort_by_key(key);
    let mut out: Vec<FaceSpec> = Vec::with_capacity(faces.len());
    let mut start = 0;
    while start < faces.len() {
        let end = start + faces[start..].iter().take_while(|f| key(f) == key(&faces[start])).count();
        // with the area each covers, which is exact as a cell's openings do not overlap
        let mut run: Vec<(FaceSpec, f32)> = faces[start..end].iter().map(|f| (*f, area(&f.rect))).collect();
        let (mut i, mut grown) = (0, false);
        while i < run.len() {
            // no two before `i` join, nor one of them and one past it, so of those only what `i` has grown to is new
            let before = (0..if grown { i } else { 0 }).find_map(|a| join(&run[a], &run[i]).map(|j| (a, i, j)));
            let found = before.or_else(|| (i + 1..run.len()).find_map(|b| join(&run[i], &run[b]).map(|j| (i, b, j))));
            grown = found.is_some();
            match found {
                Some((a, b, (around, covered))) => {
                    run[a].0.rect = around;
                    run[a].1 = covered;
                    run.swap_remove(b);
                    i = a;
                }
                None => i += 1,
            }
        }
        out.extend(run.into_iter().map(|r| r.0));
        start = end;
    }
    *faces = out;
}

/// Makes one cell of the cells of a tile that `of` gives the same value, a cell's index in it. A cell keeps the order
/// of its first part, the faces of all its parts but those between them, and all their lists. With `waste`, the faces of the
/// cells it made and of those leading to them are joined as [`fused`] does. Run before coarse blocks are added.
pub fn group(spec: &mut TomeSpec, of: &[Vec<usize>], waste: Option<f32>) {
    let mut names: Vec<Vec<u16>> = Vec::with_capacity(spec.tiles.len());
    let mut made: Vec<Vec<bool>> = Vec::with_capacity(spec.tiles.len());
    for (t, (tile, of)) in spec.tiles.iter_mut().zip(of).enumerate() {
        let n = tile.cells.len();
        let mut to = vec![u16::MAX; n];
        let mut kept = 0u16;
        for i in 0..n {
            if to[of[i]] == u16::MAX {
                to[of[i]] = kept;
                kept += 1;
            }
            to[i] = to[of[i]];
        }
        let old = std::mem::take(&mut tile.cells);
        let mut parts = vec![0u32; usize::from(kept)];
        for (i, c) in old.into_iter().enumerate() {
            let g = usize::from(to[i]);
            parts[g] += 1;
            if g == tile.cells.len() {
                tile.cells.push(c);
                continue;
            }
            let m = &mut tile.cells[g];
            m.min = std::array::from_fn(|k| m.min[k].min(c.min[k]));
            m.max = std::array::from_fn(|k| m.max[k].max(c.max[k]));
            m.faces.extend(c.faces);
            m.targets.extend(c.targets);
        }
        for (g, c) in tile.cells.iter_mut().enumerate().filter(|(g, _)| parts[*g] > 1) {
            c.faces.retain(|f| !f.neighbour.is_some_and(|r| r.tile as usize == t && usize::from(to[usize::from(r.cell)]) == g));
            c.targets.sort_unstable();
            c.targets.dedup();
        }
        made.push(parts.iter().map(|&n| n > 1).collect::<Vec<bool>>());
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
    let Some(waste) = waste else { return };
    for t in 0..spec.tiles.len() {
        for g in 0..spec.tiles[t].cells.len() {
            let near = spec.tiles[t].cells[g].faces.iter().filter_map(|f| f.neighbour).any(|r| made[r.tile as usize][usize::from(r.cell)]);
            if made[t][g] || near {
                fused(&mut spec.tiles[t].cells[g].faces, waste);
            }
        }
    }
}

/// What the leaf of `p` holds, with `end` lowered to how far a ray from `at` along `dir` stays in the leaf of `p`.
fn leaf_along<V: Copy>(mut tree: &KdTree<V>, p: [f32; 3], at: [f32; 3], dir: [f32; 3], end: &mut f32) -> V {
    loop {
        match tree {
            KdTree::Leaf(v) => return *v,
            KdTree::Split { axis, pos, lo, hi } => {
                let k = usize::from(*axis);
                let low = p[k] < *pos;
                if dir[k] != 0.0 && low == (dir[k] > 0.0) {
                    *end = end.min((pos - at[k]) / dir[k]);
                }
                tree = if low { lo } else { hi };
            }
        }
    }
}

/// How far along a ray the cells it crosses are looked for.
const REACH: f32 = 4096.0;

/// Per cell of each tile, the views of `glances` with a ray across it, in order. Rays are followed `step` at a time.
pub fn crossed(spec: &TomeSpec, glances: &[Glance], step: f32) -> Vec<Vec<Vec<u32>>> {
    let inside = |p: [f32; 3]| (0..3).all(|k| p[k] >= spec.aabb.min[k] && p[k] < spec.aabb.max[k]);
    // an eye's rays follow each other, so what each eye finds is in the order of its views
    let eyes: Vec<&[Glance]> = glances.chunk_by(|a, b| a.view / 8 == b.view / 8).collect();
    let all: Vec<Vec<(u32, u32, u32)>> = eyes
        .par_iter()
        .map(|rays| {
            let mut out: Vec<(u32, u32, u32)> = Vec::new();
            for g in *rays {
                let last = (g.t.min(REACH) / step) as usize;
                let mut next = 0;
                while next <= last {
                    let n = next;
                    let p: [f32; 3] = std::array::from_fn(|k| g.at[k] + g.dir[k] * n as f32 * step);
                    if !inside(p) {
                        break;
                    }
                    let mut end = f32::MAX;
                    let t = leaf_along(&spec.tree, p, g.at, g.dir, &mut end);
                    let c = spec.tiles.get(t as usize).and_then(|tile| leaf_along(&tile.locator, p, g.at, g.dir, &mut end));
                    // the last step sure to be in the same leaf is passed over
                    next = (n + 1).max((end / step) as usize);
                    if let Some(c) = c {
                        out.push((t, c, g.view));
                    }
                }
            }
            out.sort_unstable();
            out.dedup();
            out
        })
        .collect();
    let mut views: Vec<Vec<Vec<u32>>> = spec.tiles.iter().map(|t| vec![Vec::new(); t.cells.len()]).collect();
    for (t, c, v) in all.into_iter().flatten() {
        if let Some(of) = views[t as usize].get_mut(c as usize) {
            of.push(v);
        }
    }
    views
}

/// How many values two rising lists share.
fn common(a: &[u32], b: &[u32]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => (i, j, n) = (i + 1, j + 1, n + 1),
        }
    }
    n
}

/// Joins the cells of each tile across their openings, widest first, while the joined cell's box is no longer than
/// `side` on any axis and the opening is at least `open` of the area the two boxes share on its plane: what a flood
/// of the free space within a box of that size would reach. With `extra`, only while the joined list has at most
/// that many targets more than the longer of the two: cells of one room list much the same, cells either side of a
/// wall do not. With `seen`, the views across each cell as [`crossed`] gives them and a cost, a view across both of
/// two cells is a cell less to walk once they are one, and a view across one of them has every target only the
/// other lists drawn for nothing: they are joined while those targets times the cost are no more than the cells
/// saved. Cells no face leads into stay as they are, and so do two with a gate between them. Returns how many cells it took away. Faces of the joined cells that lead to one cell across one plane are joined within `waste`,
/// see [`fused`], and left as they are when it is negative. Run before coarse blocks are added.
pub fn rooms(spec: &mut TomeSpec, side: f32, open: f32, extra: Option<usize>, waste: f32, seen: Option<(&[Vec<Vec<u32>>], f32)>) -> usize {
    let mut led: Vec<Vec<bool>> = spec.tiles.iter().map(|t| vec![false; t.cells.len()]).collect();
    for r in spec.tiles.iter().flat_map(|t| &t.cells).flat_map(|c| &c.faces).filter_map(|f| f.neighbour) {
        led[r.tile as usize][usize::from(r.cell)] = true;
    }
    let mut of = Vec::with_capacity(spec.tiles.len());
    let mut gone = 0;
    for (t, tile) in spec.tiles.iter().enumerate() {
        // open area between each two cells, by the axis it is across
        let mut between: std::collections::BTreeMap<(usize, usize, usize), f32> = Default::default();
        // cells a gate is between stay apart, by whatever way they could be joined
        let mut shut: Vec<(usize, usize)> = Vec::new();
        for (i, c) in tile.cells.iter().enumerate() {
            for f in &c.faces {
                let Some(j) = f.neighbour.filter(|r| r.tile as usize == t).map(|r| usize::from(r.cell)) else { continue };
                if f.gate.is_some() {
                    shut.push((i, j));
                    continue;
                }
                if j != i && led[t][i] && led[t][j] {
                    let area = (f.rect[0].1 - f.rect[0].0) * (f.rect[1].1 - f.rect[1].0);
                    let e = between.entry((i.min(j), i.max(j), usize::from(f.axis))).or_default();
                    // both cells may hold the same opening
                    *e = e.max(area);
                }
            }
        }
        let mut found: Vec<(f32, f32, usize, usize)> = between
            .into_iter()
            .map(|((i, j, axis), area)| {
                let (a, b) = (&tile.cells[i], &tile.cells[j]);
                let shared: f32 = (0..3).filter(|&k| k != axis).map(|k| (a.max[k].min(b.max[k]) - a.min[k].max(b.min[k])).max(0.0)).product();
                (if shared > 0.0 { area / shared } else { 0.0 }, area, i, j)
            })
            .filter(|f| f.0 >= open)
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.total_cmp(&a.0)).then((a.2, a.3).cmp(&(b.2, b.3))));
        let mut root: Vec<usize> = (0..tile.cells.len()).collect();
        let mut boxes: Vec<([f32; 3], [f32; 3])> = tile.cells.iter().map(|c| (c.min, c.max)).collect();
        let mut lists: Vec<std::collections::BTreeSet<u32>> = tile.cells.iter().map(|c| c.targets.iter().copied().collect()).collect();
        let mut views: Vec<Vec<u32>> = seen.map(|(v, _)| v[t].clone()).unwrap_or_default();
        fn top(root: &mut [usize], mut i: usize) -> usize {
            while root[i] != i {
                root[i] = root[root[i]];
                i = root[i];
            }
            i
        }
        for (_, _, i, j) in found {
            let (x, y) = (top(&mut root, i), top(&mut root, j));
            if x == y {
                continue;
            }
            let (p, q) = (boxes[x], boxes[y]);
            let merged: ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| p.0[k].min(q.0[k])), std::array::from_fn(|k| p.1[k].max(q.1[k])));
            if (0..3).any(|k| merged.1[k] - merged.0[k] > side) {
                continue;
            }
            if shut.iter().any(|&(a, b)| [(x, y), (y, x)].contains(&(top(&mut root, a), top(&mut root, b)))) {
                continue;
            }
            if extra.is_some_and(|e| lists[x].union(&lists[y]).count() > lists[x].len().max(lists[y].len()) + e) {
                continue;
            }
            if let Some((_, cost)) = seen {
                let both = common(&views[x], &views[y]);
                let only = [views[x].len() - both, views[y].len() - both];
                let more = [lists[y].difference(&lists[x]).count(), lists[x].difference(&lists[y]).count()];
                if (only[0] * more[0] + only[1] * more[1]) as f32 * cost > both as f32 {
                    continue;
                }
            }
            let (lo, hi) = (x.min(y), x.max(y));
            root[hi] = lo;
            boxes[lo] = merged;
            let other = std::mem::take(&mut lists[hi]);
            lists[lo].extend(other);
            if seen.is_some() {
                let mut all = std::mem::take(&mut views[hi]);
                all.extend(&views[lo]);
                all.sort_unstable();
                all.dedup();
                views[lo] = all;
            }
            gone += 1;
        }
        of.push((0..tile.cells.len()).map(|i| top(&mut root, i)).collect());
    }
    group(spec, &of, (waste >= 0.0).then_some(waste));
    gone
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Aabb, CellRef, FaceSpec, TileSpec};

    fn cell(min: [f32; 3], max: [f32; 3], to: &[(u8, u8, u16, f32)]) -> CellSpec {
        let faces = to
            .iter()
            .map(|&(axis, side, cell, plane)| FaceSpec {
                axis,
                side,
                neighbour: Some(CellRef { tile: 0, cell }),
                plane,
                rect: [(0.0, 1.0), (0.0, 1.0)],
                gate: None,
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
            doors: Vec::new(),
            gates: Vec::new(),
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

    #[test]
    fn rooms_join_what_fits_the_side() {
        let mut spec = ell();
        // the L is 2 long both ways: at 1.5 nothing fits, at 2 all three are one cell with no faces left
        assert_eq!(rooms(&mut spec, 1.5, 0.0, None, 0.0, None), 0);
        // the corner lists another target than the two beside it
        assert_eq!(rooms(&mut spec.clone(), 2.0, 0.0, Some(0), 0.0, None), 0);
        // the corner and the cell on x are crossed by the same views, the cell on y by another
        let seen = vec![vec![vec![0, 1], vec![0, 1], vec![5]]];
        assert_eq!(rooms(&mut spec.clone(), 2.0, 0.0, None, 0.0, Some((&seen, 1.0))), 1);
        assert_eq!(rooms(&mut spec, 2.0, 0.0, None, 0.0, None), 2);
        let tile = &spec.tiles[0];
        assert_eq!(tile.cells.len(), 1);
        assert_eq!((tile.cells[0].min, tile.cells[0].max), ([0.0; 3], [2.0, 2.0, 1.0]));
        assert!(tile.cells[0].faces.is_empty());
        assert_eq!(tile.cells[0].targets, vec![1, 2]);
        fn leaves(t: &LocatorTree, out: &mut Vec<Option<u32>>) {
            match t {
                KdTree::Leaf(c) => out.push(*c),
                KdTree::Split { lo, hi, .. } => {
                    leaves(lo, out);
                    leaves(hi, out);
                }
            }
        }
        let mut named = Vec::new();
        leaves(&tile.locator, &mut named);
        assert_eq!(named, vec![Some(0); 3]);
    }

    #[test]
    fn faces_to_one_cell_across_one_plane_join_within_the_waste() {
        let face = |lo: f32, hi: f32, v: (f32, f32)| FaceSpec { axis: 0, side: 1, neighbour: Some(CellRef { tile: 0, cell: 3 }), plane: 4.0, rect: [(lo, hi), v], gate: None };
        // two that meet along an edge, and a third a gap away and half as tall
        let all = vec![face(0.0, 1.0, (0.0, 1.0)), face(1.0, 2.0, (0.0, 1.0)), face(2.5, 3.0, (0.0, 0.5))];
        let mut exact = all.clone();
        fused(&mut exact, 0.0);
        assert_eq!(exact.iter().map(|f| f.rect).collect::<Vec<_>>(), vec![[(0.0, 2.0), (0.0, 1.0)], [(2.5, 3.0), (0.0, 0.5)]]);
        let mut loose = all;
        fused(&mut loose, 0.3);
        assert_eq!(loose.iter().map(|f| f.rect).collect::<Vec<_>>(), vec![[(0.0, 3.0), (0.0, 1.0)]]);
    }

    /// Joins the first two of `faces` that may, over again from the first.
    fn fused_from_the_first(faces: &[FaceSpec], waste: f32) -> Vec<FaceSpec> {
        let area = |r: &[(f32, f32); 2]| (r[0].1 - r[0].0) * (r[1].1 - r[1].0);
        let mut run: Vec<(FaceSpec, f32)> = faces.iter().map(|f| (*f, area(&f.rect))).collect();
        while let Some((i, j, around, covered)) = (0..run.len()).flat_map(|i| (i + 1..run.len()).map(move |j| (i, j))).find_map(|(i, j)| {
            let (a, b) = (&run[i], &run[j]);
            let around: [(f32, f32); 2] = std::array::from_fn(|k| (a.0.rect[k].0.min(b.0.rect[k].0), a.0.rect[k].1.max(b.0.rect[k].1)));
            let whole = area(&around);
            (whole - (a.1 + b.1) <= waste * whole + whole * 1e-5).then_some((i, j, around, a.1 + b.1))
        }) {
            run[i].0.rect = around;
            run[i].1 = covered;
            run.swap_remove(j);
        }
        run.into_iter().map(|r| r.0).collect()
    }

    #[test]
    fn faces_join_in_the_order_of_a_search_from_the_first() {
        let mut state = 1u64;
        let mut below = |n: u64| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        let mut joined = 0;
        for round in 0..2000 {
            let side = 4 + below(28);
            let faces: Vec<FaceSpec> = (0..2 + below(40))
                .map(|_| {
                    let rect = [(); 2].map(|()| {
                        let lo = below(side) as f32 * 16.0;
                        (lo, lo + (1 + below(4)) as f32 * 16.0)
                    });
                    FaceSpec { axis: 0, side: 1, neighbour: Some(CellRef { tile: 0, cell: 3 }), plane: 4.0, rect, gate: None }
                })
                .collect();
            let waste = [0.0, 0.1, 0.3, 0.5, 1.0][round % 5];
            let mut got = faces.clone();
            fused(&mut got, waste);
            let rects = |f: &[FaceSpec]| f.iter().map(|f| f.rect).collect::<Vec<_>>();
            assert_eq!(rects(&got), rects(&fused_from_the_first(&faces, waste)), "round {round}");
            joined += faces.len() - got.len();
        }
        assert!(joined > 2000, "{joined} joined");
    }

    #[test]
    fn a_ray_names_its_view_in_the_cells_it_crosses() {
        let spec = ell();
        let along_x = Glance { view: 3, at: [0.5; 3], dir: [1.0, 0.0, 0.0], t: 1.0 };
        let out = Glance { view: 4, at: [0.5; 3], dir: [0.0, -1.0, 0.0], t: 9.0 };
        assert_eq!(crossed(&spec, &[along_x, out], 0.25), vec![vec![vec![3, 4], vec![3], vec![]]]);
    }

    #[test]
    fn rooms_stay_apart_across_a_gate() {
        let mut spec = ell();
        // a gate between the corner and the cell on x: the cell on y may join the corner, and then not the third
        for (c, f) in [(0, 0), (1, 0)] {
            spec.tiles[0].cells[c].faces[f].gate = Some(0);
        }
        assert_eq!(rooms(&mut spec, 2.0, 0.0, None, 0.0, None), 1);
        assert_eq!(spec.tiles[0].cells.len(), 2);
        assert!(spec.tiles[0].cells.iter().all(|c| c.faces.len() == 1 && c.faces[0].gate == Some(0)));
    }
}
