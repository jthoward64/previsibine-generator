// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Coarse blocks for the internal tiles of a tome: the cells below a tile merged into fewer, which the runtime walks
//! in place of the tiles from afar. A merged cell draws what its cells draw and keeps their faces out of it, so it
//! hides nothing they show.

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use uvd::{Aabb, CellRef, CellSpec, CoarseSpec, FaceSpec, KdTree, TomeSpec};

/// An internal tile.
struct Level {
    region: Aabb,
    /// The internal tiles from the root down to this one.
    path: Vec<usize>,
    /// The merged cell of each cell below, by [`Cells::id`].
    group: FxHashMap<u32, u32>,
    groups: u32,
    /// Index into [`TomeSpec::coarse`].
    block: Option<u32>,
}

/// The cells below a tile, as its parent starts from them.
struct Below {
    cells: Vec<u32>,
    /// Merged cell of each of `cells`, numbered from 0.
    group: Vec<u32>,
    groups: u32,
    /// Cells of the nearest blocks at or below the tile.
    shown: usize,
}

struct Cells<'a> {
    spec: &'a TomeSpec,
    /// Id of each tile's first cell.
    first: Vec<u32>,
    /// Per tile, the internal tiles from the root down to its parent.
    paths: Vec<Vec<usize>>,
    levels: Vec<Level>,
    side: f32,
    extra: usize,
    fill: f32,
    gain: f32,
    /// Most cells a block may hold.
    cap: usize,
    /// What says which cells join in place of `side`, `extra` and `fill`.
    far: Option<&'a crate::meld::Far<'a>>,
    /// Cells no face leads into: the walk never reaches one, so they shape no merged cell and only follow one.
    apart: FxHashSet<u32>,
    /// Of the cells that list nothing and lead on to none but such, all of them in `apart` too, the one of their tile that leads to each.
    ends: FxHashMap<u32, u32>,
}

impl Cells<'_> {
    fn id(&self, r: CellRef) -> u32 {
        self.first[r.tile as usize] + u32::from(r.cell)
    }

    fn cell(&self, id: u32) -> (CellRef, &CellSpec) {
        let tile = self.first.partition_point(|&f| f <= id) - 1;
        let cell = (id - self.first[tile]) as usize;
        (CellRef { tile: tile as u32, cell: cell as u16 }, &self.spec.tiles[tile].cells[cell])
    }

    fn visit(&mut self, node: &KdTree<u32>, region: Aabb, path: &mut Vec<usize>) -> Below {
        let (axis, pos, children) = match node {
            KdTree::Leaf(tile) => {
                self.paths[*tile as usize] = path.clone();
                let n = self.spec.tiles[*tile as usize].cells.len() as u32;
                let first = self.first[*tile as usize];
                let shown = (first..first + n).filter(|id| !self.apart.contains(id)).count();
                return Below { cells: (first..first + n).collect(), group: (0..n).collect(), groups: n, shown };
            }
            KdTree::Split { axis, pos, lo, hi } => (usize::from(*axis), *pos, [lo, hi]),
        };
        let level = self.levels.len();
        path.push(level);
        self.levels.push(Level { region, path: path.clone(), group: FxHashMap::default(), groups: 0, block: None });
        let (mut lo, mut hi) = (region, region);
        lo.max[axis] = pos;
        hi.min[axis] = pos;
        let a = self.visit(children[0], lo, path);
        let b = self.visit(children[1], hi, path);
        path.pop();

        let start = (a.groups + b.groups) as usize;
        let cells: Vec<u32> = a.cells.iter().chain(&b.cells).copied().collect();
        let of: Vec<u32> = a.group.iter().copied().chain(b.group.iter().map(|g| g + a.groups)).collect();
        let at: FxHashMap<u32, u32> = cells.iter().copied().zip(of.iter().copied()).collect();
        let mut boxes = vec![([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]); start];
        let mut listed: Vec<Vec<u32>> = vec![Vec::new(); start];
        let mut filled = vec![0.0f32; start];
        let mut open: FxHashMap<(u32, u32), f32> = FxHashMap::default();
        for (&id, &g) in cells.iter().zip(&of).filter(|(id, _)| !self.apart.contains(id)) {
            let (_, c) = self.cell(id);
            let b = &mut boxes[g as usize];
            *b = (std::array::from_fn(|k| b.0[k].min(c.min[k])), std::array::from_fn(|k| b.1[k].max(c.max[k])));
            listed[g as usize].extend(&c.targets);
            filled[g as usize] += (0..3).map(|k| c.max[k] - c.min[k]).product::<f32>();
            for f in c.faces.iter().filter(|f| f.gate.is_none()) {
                let Some(&to) = f.neighbour.and_then(|n| at.get(&self.id(n))) else { continue };
                if to != g {
                    *open.entry((g.min(to), g.max(to))).or_default() += (f.rect[0].1 - f.rect[0].0) * (f.rect[1].1 - f.rect[1].0);
                }
            }
        }
        for l in &mut listed {
            l.sort_unstable();
            l.dedup();
        }
        // widest openings first, while the merged box stays within the limit and lists little more
        let limit = self.side * (0..3).map(|k| region.max[k] - region.min[k]).product::<f32>().cbrt();
        let mut open: Vec<((u32, u32), f32)> = open.into_iter().collect();
        open.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
        let mut parent: Vec<u32> = (0..start as u32).collect();
        fn root(p: &mut [u32], mut i: u32) -> u32 {
            while p[i as usize] != i {
                p[i as usize] = p[p[i as usize] as usize];
                i = p[i as usize];
            }
            i
        }
        let mut pays = true;
        if let Some(far) = self.far {
            let mut ids: Vec<Vec<u32>> = vec![Vec::new(); start];
            cells.iter().zip(&of).filter(|(id, _)| !self.apart.contains(id)).for_each(|(&id, &g)| ids[g as usize].push(id));
            let beside: Vec<(u32, u32)> = open.drain(..).map(|o| o.0).collect();
            let alike = |x: &[u32], y: &[u32]| {
                let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                let list = |s: &[u32]| s.iter().flat_map(|&id| self.cell(id).1.targets.iter().copied()).collect::<FxHashSet<u32>>();
                for &id in x.iter().chain(y) {
                    let c = self.cell(id).1;
                    lo = std::array::from_fn(|k| lo[k].min(c.min[k]));
                    hi = std::array::from_fn(|k| hi[k].max(c.max[k]));
                }
                let (a, b) = (list(x), list(y));
                (0..3).all(|k| hi[k] - lo[k] <= limit) && a.union(&b).count() <= a.len().max(b.len()) + self.extra
            };
            let (to, saved) = far.groups(&region, &ids, &beside, alike);
            parent = to;
            pays = saved > 0.0;
        }
        for ((x, y), _) in open {
            let (x, y) = (root(&mut parent, x), root(&mut parent, y));
            if x == y {
                continue;
            }
            let (p, q) = (boxes[x as usize], boxes[y as usize]);
            let merged: (_, [f32; 3]) = (std::array::from_fn(|k| p.0[k].min(q.0[k])), std::array::from_fn(|k| p.1[k].max(q.1[k])));
            if (0..3).any(|k| merged.1[k] - merged.0[k] > limit) {
                continue;
            }
            let both = filled[x as usize] + filled[y as usize];
            if both < self.fill * (0..3).map(|k| merged.1[k] - merged.0[k]).product::<f32>() {
                continue;
            }
            let (a, b) = (&listed[x as usize], &listed[y as usize]);
            let mut all: Vec<u32> = a.iter().chain(b).copied().collect();
            all.sort_unstable();
            all.dedup();
            if all.len() <= a.len().max(b.len()) + self.extra {
                parent[y as usize] = x;
                boxes[x as usize] = merged;
                listed[x as usize] = all;
                filled[x as usize] = both;
            }
        }
        // a cell apart follows the first cell it leads to here
        let held = |boxes: &[([f32; 3], [f32; 3])], g: u32| boxes[g as usize].0[0].is_finite();
        for (&id, &g) in cells.iter().zip(&of).filter(|(id, g)| self.apart.contains(id) && !self.ends.contains_key(id) && !held(&boxes, **g)) {
            let to = self.cell(id).1.faces.iter().find_map(|f| f.neighbour.and_then(|n| at.get(&self.id(n))).filter(|&&to| held(&boxes, to)));
            // one that leads nowhere here joins any merged cell, so it adds none to the block
            let to = to.copied().or_else(|| (0..start as u32).find(|&h| held(&boxes, h)));
            if let Some(to) = to {
                parent[g as usize] = root(&mut parent, to);
            }
        }
        for (&id, &g) in cells.iter().zip(&of) {
            if let Some(from) = self.ends.get(&id) {
                parent[g as usize] = root(&mut parent, at[from]);
            }
        }
        let merged = (0..start as u32).filter(|&g| parent[g as usize] == g && held(&boxes, g)).count();
        let mut number = vec![u32::MAX; start];
        let mut groups = 0;
        let group: Vec<u32> = of
            .iter()
            .map(|&g| {
                let r = root(&mut parent, g) as usize;
                if number[r] == u32::MAX {
                    number[r] = groups;
                    groups += 1;
                }
                number[r]
            })
            .collect();
        let below = a.shown + b.shown;
        // nothing links to a block on the root
        let write = pays && !path.is_empty() && merged as f32 <= self.gain * below as f32 && groups as usize <= self.cap;
        let l = &mut self.levels[level];
        l.group = cells.iter().copied().zip(group.iter().copied()).collect();
        l.groups = groups;
        l.block = write.then_some(0);
        Below { cells, group, groups, shown: if write { merged } else { below } }
    }

    /// The cell `to` as each block above it holds it, short of those that hold `from`'s tile too.
    fn above(&self, from: &[usize], to: CellRef) -> impl Iterator<Item = CellRef> + '_ {
        let path = &self.paths[to.tile as usize];
        let shared = from.iter().zip(path).take_while(|(a, b)| a == b).count();
        let id = self.id(to);
        path[shared..].iter().filter_map(move |&l| {
            let l = &self.levels[l];
            l.block.map(|b| CellRef { tile: self.spec.tiles.len() as u32 + b, cell: l.group[&id] as u16 })
        })
    }
}

/// Faces of one cell, those to one neighbour on one plane, through one gate if any, as their bounding rect.
#[derive(Default)]
struct Faces {
    at: FxHashMap<(Option<CellRef>, u8, u8, u32, Option<u32>), usize>,
    faces: Vec<FaceSpec>,
}

impl Faces {
    fn add(&mut self, f: &FaceSpec, neighbour: Option<CellRef>) {
        match self.at.entry((neighbour, f.axis, f.side, f.plane.to_bits(), f.gate)) {
            std::collections::hash_map::Entry::Occupied(e) => {
                let r = &mut self.faces[*e.get()].rect;
                *r = std::array::from_fn(|i| (r[i].0.min(f.rect[i].0), r[i].1.max(f.rect[i].1)));
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(self.faces.len());
                self.faces.push(FaceSpec { neighbour, ..*f });
            }
        }
    }
}

/// Gives `spec` a coarse block on each internal tile where merging pays, and its tiles' faces the links to them.
/// Cells merge along their widest openings while the merged box is no longer than `side` times the cube root of
/// the tile's volume, lists at most `extra` targets more than the longer list of the two, and the two fill `fill`
/// of it. A tile gets a block when its merged cells are at most `gain` of the cells of the nearest blocks below it and
/// number at most `cap`. With `far`, cells merge as it says and only those it knows nothing of by these limits. The runtime opens every tile without one, two of its 4096 slots each, see docs/f4-runs.md.
pub fn add(spec: &mut TomeSpec, side: f32, extra: usize, fill: f32, gain: f32, cap: usize, far: Option<&crate::meld::Far>) {
    let mut first = Vec::with_capacity(spec.tiles.len());
    let mut n = 0;
    for t in &spec.tiles {
        first.push(n);
        n += t.cells.len() as u32;
    }
    let mut apart: FxHashSet<u32> = (0..n).collect();
    for f in spec.tiles.iter().flat_map(|t| &t.cells).flat_map(|c| &c.faces) {
        if let Some(to) = f.neighbour {
            apart.remove(&(first[to.tile as usize] + u32::from(to.cell)));
        }
    }
    let mut ends = FxHashMap::default();
    for (t, (tile, first)) in spec.tiles.iter().zip(&first).enumerate() {
        let mut to = FxHashSet::default();
        // what a cell of its own leads to is after it
        for (i, c) in tile.cells.iter().enumerate().rev() {
            if c.targets.is_empty() && c.faces.iter().all(|f| f.neighbour.is_some_and(|n| n.tile as usize == t && to.contains(&n.cell))) {
                to.insert(i as u16);
            }
        }
        for (i, c) in tile.cells.iter().enumerate() {
            for n in c.faces.iter().filter_map(|f| f.neighbour).filter(|n| n.tile as usize == t && usize::from(n.cell) > i && to.contains(&n.cell)) {
                ends.entry(first + u32::from(n.cell)).or_insert(first + i as u32);
            }
        }
    }
    apart.extend(ends.keys());
    let mut cells = Cells { spec, first, paths: vec![Vec::new(); spec.tiles.len()], levels: Vec::new(), side, extra, fill, gain, cap, far, apart, ends };
    cells.visit(&spec.tree, spec.aabb, &mut Vec::new());
    let mut blocks = 0;
    for l in &mut cells.levels {
        if l.block.is_some() {
            l.block = Some(blocks);
            blocks += 1;
        }
    }
    let tiles = spec.tiles.len() as u32;
    let block_scale = spec.tiles.first().map_or(16.0, |t| t.block_scale);
    let coarse: Vec<CoarseSpec> = cells
        .levels
        .par_iter()
        .filter_map(|l| l.block.map(|b| (l, tiles + b)))
        .map(|(l, own)| {
            let mut covers = vec![Vec::new(); l.groups as usize];
            let mut ids: Vec<(u32, u32)> = l.group.iter().map(|(&id, &g)| (id, g)).collect();
            ids.sort_unstable();
            for (id, g) in ids {
                covers[g as usize].push(id);
            }
            let merged = covers
                .iter()
                .enumerate()
                .map(|(g, ids)| {
                    let mut out = CellSpec { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3], faces: Vec::new(), targets: Vec::new() };
                    let mut faces = Faces::default();
                    let alone = ids.iter().all(|id| cells.apart.contains(id));
                    for &id in ids.iter().filter(|id| alone || !cells.apart.contains(id)) {
                        let (_, c) = cells.cell(id);
                        out.min = std::array::from_fn(|k| out.min[k].min(c.min[k]));
                        if alone {
                            continue;
                        }
                        out.max = std::array::from_fn(|k| out.max[k].max(c.max[k]));
                        out.targets.extend(&c.targets);
                        for f in &c.faces {
                            let Some(to) = f.neighbour else {
                                faces.add(f, None);
                                continue;
                            };
                            match l.group.get(&cells.id(to)) {
                                Some(&h) if h as usize == g => {}
                                Some(&h) => faces.add(f, Some(CellRef { tile: own, cell: h as u16 })),
                                None => {
                                    faces.add(f, Some(to));
                                    for r in cells.above(&l.path, to) {
                                        faces.add(f, Some(r));
                                    }
                                }
                            }
                        }
                    }
                    out.targets.sort_unstable();
                    out.targets.dedup();
                    out.faces = faces.faces;
                    out
                })
                .collect();
            let covers = covers.iter().map(|ids| ids.iter().map(|&id| cells.cell(id).0).collect()).collect();
            CoarseSpec { region: l.region, cells: merged, covers, block_scale, near: 1.0 }
        })
        .collect();
    let links: Vec<Vec<Vec<FaceSpec>>> = spec
        .tiles
        .par_iter()
        .enumerate()
        .map(|(t, tile)| {
            tile.cells
                .iter()
                .map(|c| {
                    let mut faces = Faces::default();
                    for f in &c.faces {
                        for r in f.neighbour.into_iter().flat_map(|to| cells.above(&cells.paths[t], to)) {
                            faces.add(f, Some(r));
                        }
                    }
                    faces.faces
                })
                .collect()
        })
        .collect();
    for (tile, links) in spec.tiles.iter_mut().zip(links) {
        for (c, links) in tile.cells.iter_mut().zip(links) {
            c.faces.extend(links);
        }
    }
    spec.coarse = coarse;
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Target, TileSpec};

    /// Three tiles of one cell in a row along X, the first two under one internal tile.
    fn row() -> TomeSpec {
        let aabb = Aabb { min: [0.0; 3], max: [1536.0, 512.0, 512.0] };
        let face = |side: u8, plane: f32, tile: Option<u32>| FaceSpec {
            axis: 0,
            side,
            neighbour: tile.map(|tile| CellRef { tile, cell: 0 }),
            plane,
            rect: [(0.0, 512.0), (0.0, 512.0)],
            gate: None,
        };
        let tiles = (0..3u32)
            .map(|t| {
                let x = 512.0 * t as f32;
                TileSpec {
                    cells: vec![CellSpec {
                        min: [x, 0.0, 0.0],
                        max: [x + 512.0, 512.0, 512.0],
                        faces: vec![face(0, x, t.checked_sub(1)), face(1, x + 512.0, (t < 2).then_some(t + 1))],
                        targets: vec![t],
                    }],
                    locator: KdTree::Leaf(Some(0)),
                    block_scale: 16.0,
                }
            })
            .collect();
        let targets = (0..3).map(|i| Target { aabb, id: i, cull_distance: None }).collect();
        let split = |pos, lo, hi| KdTree::Split { axis: 0, pos, lo: Box::new(lo), hi: Box::new(hi) };
        TomeSpec {
            tree: split(1024.0, split(512.0, KdTree::Leaf(0), KdTree::Leaf(1)), KdTree::Leaf(2)),
            tiles,
            ..TomeSpec::for_targets(targets, 512.0)
        }
    }

    #[test]
    fn a_tile_with_more_merged_cells_than_a_block_may_hold_gets_no_block() {
        let mut spec = row();
        add(&mut spec, 2.0, 4, 0.9, 0.5, 0, None);
        assert!(spec.coarse.is_empty());
    }

    #[test]
    fn two_tiles_merge_under_their_parent_and_the_third_links_to_it() {
        let mut spec = row();
        add(&mut spec, 2.0, 4, 0.9, 0.5, 95, None);
        let [block] = &spec.coarse[..] else { panic!("{} blocks", spec.coarse.len()) };
        assert_eq!(block.region, Aabb { min: [0.0; 3], max: [1024.0, 512.0, 512.0] });
        let [cell] = &block.cells[..] else { panic!("{} cells", block.cells.len()) };
        assert_eq!((cell.min, cell.max, &cell.targets[..]), ([0.0; 3], [1024.0, 512.0, 512.0], &[0, 1][..]));
        assert_eq!(block.covers, [[CellRef { tile: 0, cell: 0 }, CellRef { tile: 1, cell: 0 }]]);
        // the tome boundary at 0 and the way on to the third tile; the face between the two is gone
        let out: Vec<_> = cell.faces.iter().map(|f| (f.plane, f.neighbour.map(|n| n.tile))).collect();
        assert_eq!(out, [(0.0, None), (1024.0, Some(2))]);
        // the third tile leads to the second and to the block in its place
        let back: Vec<_> = spec.tiles[2].cells[0].faces.iter().map(|f| (f.plane, f.neighbour.map(|n| n.tile))).collect();
        assert_eq!(back, [(1024.0, Some(1)), (1536.0, None), (1024.0, Some(3))]);
        assert_eq!(spec.tiles[..2], row().tiles[..2]);
        uvd::encode(&spec).unwrap();
    }

    #[test]
    fn a_cell_that_lists_nothing_and_leads_nowhere_changes_no_block() {
        let mut spec = row();
        let end = CellSpec { min: [400.0, 0.0, 0.0], max: [1500.0, 512.0, 512.0], faces: Vec::new(), targets: Vec::new() };
        let to = FaceSpec { axis: 0, side: 1, neighbour: Some(CellRef { tile: 0, cell: 1 }), plane: 500.0, rect: [(0.0, 8.0); 2], gate: None };
        spec.tiles[0].cells.push(end);
        spec.tiles[0].cells[0].faces.push(to);
        let mut without = row();
        [&mut spec, &mut without].into_iter().for_each(|s| add(s, 2.0, 4, 0.9, 0.5, 95, None));
        assert_eq!((spec.coarse[0].cells.len(), &spec.coarse[0].cells), (1, &without.coarse[0].cells));
        assert_eq!(spec.coarse[0].covers[0].len(), 3);
    }

    #[test]
    fn cells_too_far_apart_stay_apart_and_no_block_is_written() {
        let mut spec = row();
        add(&mut spec, 1.0, 4, 0.9, 0.5, 95, None);
        assert_eq!((spec.coarse.len(), &spec.tiles), (0, &row().tiles));
    }
}
