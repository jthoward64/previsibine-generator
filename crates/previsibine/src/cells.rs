// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells: a kd partition of the voxel grid whose split planes follow walls, so a wall is a shared cell boundary with
//! no portal across it, and portals: the open parts of each shared boundary.

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::gates::Gates;
use crate::sight::{Geometry, NONE};
use crate::voxel::Grid;

/// Voxel index box, `lo` inclusive, `hi` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct VBox {
    pub lo: [usize; 3],
    pub hi: [usize; 3],
}

impl VBox {
    pub fn extent(&self, k: usize) -> usize {
        self.hi[k] - self.lo[k]
    }

    pub fn volume(&self) -> usize {
        (0..3).map(|k| self.extent(k)).product()
    }

    pub(crate) fn with(&self, k: usize, lo: usize, hi: usize) -> Self {
        let mut b = *self;
        b.lo[k] = lo;
        b.hi[k] = hi;
        b
    }
}

/// Solid voxel counts over any box in O(1).
pub struct SolidSum {
    dims: [usize; 3],
    sum: Vec<u32>,
    /// The grid's bits when summed, as [`Grid::words`] has them
    solid: Vec<u32>,
}

/// Per byte, how many of its bits are set up to each, low first.
const RUNNING: [[u8; 8]; 256] = {
    let mut t = [[0; 8]; 256];
    let mut b = 0;
    while b < 256 {
        let (mut i, mut n) = (0, 0);
        while i < 8 {
            n += (b >> i & 1) as u8;
            t[b][i] = n;
            i += 1;
        }
        b += 1;
    }
    t
};

impl SolidSum {
    /// Of a grid of `dims` with nothing solid.
    pub fn free(dims: [usize; 3]) -> Self {
        let d = dims.map(|n| n + 1);
        Self { dims: d, sum: vec![0; d.iter().product()], solid: vec![0; dims.iter().product::<usize>().div_ceil(32)] }
    }

    pub fn new(g: &Grid) -> Self {
        let d = g.dims.map(|n| n + 1);
        let (row, plane) = (d[0], d[0] * d[1]);
        let mut out = Self { dims: d, sum: vec![0u32; plane * d[2]], solid: g.words() };
        let mut sum = std::mem::take(&mut out.sum);
        // separable: running sums along x and y per plane, then z
        sum.par_chunks_mut(plane).enumerate().skip(1).for_each(|(z, p)| {
            for y in 1..d[1] {
                let (prev, cur) = p.split_at_mut(y * row);
                let (above, cur) = (&prev[(y - 1) * row + 1..], &mut cur[1..row]);
                let mut acc = 0;
                for (x, (cur, above)) in cur.chunks_mut(64).zip(above.chunks(64)).enumerate() {
                    let bits = out.row([64 * x, y - 1, z - 1], cur.len()).to_le_bytes();
                    for ((cur, above), b) in cur.chunks_mut(8).zip(above.chunks(8)).zip(bits) {
                        for ((c, a), n) in cur.iter_mut().zip(above).zip(RUNNING[usize::from(b)]) {
                            *c = a + acc + u32::from(n);
                        }
                        acc += b.count_ones();
                    }
                }
            }
        });
        // each task runs the z sums of one range of every plane
        const C: usize = 4096;
        let mut columns: Vec<Vec<&mut [u32]>> = (0..plane.div_ceil(C)).map(|_| Vec::with_capacity(d[2])).collect();
        for p in sum.chunks_mut(plane) {
            for (col, part) in columns.iter_mut().zip(p.chunks_mut(C)) {
                col.push(part);
            }
        }
        columns.par_iter_mut().for_each(|col| {
            for z in 1..col.len() {
                let (prev, cur) = col.split_at_mut(z);
                for (c, a) in cur[0].iter_mut().zip(prev[z - 1].iter()) {
                    *c += a;
                }
            }
        });
        out.sum = sum;
        out
    }

    /// The solid bits of the `n` voxels from `v` along x, low first; `n` at most 64.
    fn row(&self, v: [usize; 3], n: usize) -> u64 {
        let i = v[0] + (self.dims[0] - 1) * (v[1] + (self.dims[1] - 1) * v[2]);
        let word = |k: usize| u128::from(self.solid.get(i / 32 + k).copied().unwrap_or(0)) << (32 * k);
        let bits = ((word(0) | word(1) | word(2)) >> (i % 32)) as u64;
        if n == 64 { bits } else { bits & ((1 << n) - 1) }
    }

    /// Whether voxel `v` was solid.
    pub fn get(&self, v: [usize; 3]) -> bool {
        let i = v[0] + (self.dims[0] - 1) * (v[1] + (self.dims[1] - 1) * v[2]);
        self.solid[i / 32] >> (i % 32) & 1 != 0
    }

    pub fn count(&self, b: &VBox) -> u32 {
        if b.volume() == 0 {
            return 0;
        }
        let d = self.dims;
        let s = |x: usize, y: usize, z: usize| i64::from(self.sum[x + d[0] * (y + d[1] * z)]);
        let ([x0, y0, z0], [x1, y1, z1]) = (b.lo, b.hi);
        (s(x1, y1, z1) - s(x0, y1, z1) - s(x1, y0, z1) - s(x1, y1, z0) + s(x0, y0, z1) + s(x0, y1, z0) + s(x1, y0, z0)
            - s(x0, y0, z0)) as u32
    }
}

/// A node of the partition: a split of `bounds` at voxel plane `at` along `axis`, or a leaf.
#[derive(Debug, Clone)]
pub enum Node {
    Split { axis: usize, at: usize, children: [Box<Node>; 2] },
    Leaf { cell: usize },
}

#[derive(Debug, Clone)]
pub struct Cell {
    pub bounds: VBox,
    /// Every voxel inside is solid: a mass, not space a camera or a view can be in.
    pub solid: bool,
    /// Solid, but sight lines pass: only its opened faces lead in and out, and no camera starts there.
    pub sealed: bool,
}

/// An opening between two cells on the plane `at` of `axis`, as a voxel rect on the other two axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portal {
    pub cells: [usize; 2],
    pub axis: usize,
    pub at: usize,
    pub lo: [usize; 2],
    pub hi: [usize; 2],
    /// The doors over all of it, see [`Gates::parts`].
    pub gate: Option<u32>,
}

impl Portal {
    /// The rect along axes `ax`, grown by `grow` within the part the two cells' boxes `a` and `b` share.
    pub fn world(&self, g: &Grid, a: &VBox, b: &VBox, ax: [usize; 2], grow: f32) -> ([f32; 2], [f32; 2]) {
        let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
        let lo = std::array::from_fn(|i| (w(ax[i], self.lo[i]) - grow).max(w(ax[i], a.lo[ax[i]].max(b.lo[ax[i]]))));
        let hi = std::array::from_fn(|i| (w(ax[i], self.hi[i]) + grow).min(w(ax[i], a.hi[ax[i]].min(b.hi[ax[i]]))));
        (lo, hi)
    }
}

#[derive(Clone)]
pub struct Partition {
    pub root: Node,
    pub cells: Vec<Cell>,
    /// Voxel faces that are open whatever the voxels.
    opened: std::collections::HashSet<crate::repair::Face>,
    /// Those opened since [`Partition::portals_memo`] last ran.
    fresh: Vec<crate::repair::Face>,
    pub gates: std::sync::Arc<Gates>,
}

impl Partition {
    /// Splits `region` until at most `speck` solid voxels are left inside a cell, away from its outer voxel layer.
    /// Specks left inside are treated as open, which only adds visibility. With `cube`, see [`split`].
    pub fn build(sum: &SolidSum, region: VBox, speck: u32, cube: Option<(usize, f32)>) -> Self {
        let mut cells = Vec::new();
        let root = split(sum, region, speck, cube, &mut cells);
        Self { root, cells, opened: Default::default(), fresh: Vec::new(), gates: Default::default() }
    }

    /// Partitions of the tiles of tile tree `tiles`, by tile index, as one: every cell lies in one tile and each tile is
    /// a subtree of the root.
    pub fn join(tiles: &Node, parts: Vec<Self>) -> Self {
        fn shift(n: &mut Node, by: usize) {
            match n {
                Node::Leaf { cell } => *cell += by,
                Node::Split { children, .. } => children.iter_mut().for_each(|c| shift(c, by)),
            }
        }
        fn walk(t: &Node, roots: &mut [Option<Node>]) -> Node {
            match t {
                Node::Leaf { cell } => roots[*cell].take().expect("one leaf per tile"),
                Node::Split { axis, at, children } => {
                    Node::Split { axis: *axis, at: *at, children: children.each_ref().map(|c| Box::new(walk(c, roots))) }
                }
            }
        }
        let mut cells = Vec::with_capacity(parts.iter().map(|p| p.cells.len()).sum());
        let mut roots = Vec::with_capacity(parts.len());
        for mut p in parts {
            shift(&mut p.root, cells.len());
            cells.extend(p.cells);
            roots.push(Some(p.root));
        }
        Self { root: walk(tiles, &mut roots), cells, opened: Default::default(), fresh: Vec::new(), gates: Default::default() }
    }

    /// Cells that are not solid.
    pub fn open_cells(&self) -> usize {
        self.cells.iter().filter(|c| !c.solid).count()
    }

    /// The subtree of the root for each tile of `tiles`, the tile tree it was built with, by tile index.
    pub fn tile_roots<'a>(&'a self, tiles: &Node) -> Vec<&'a Node> {
        fn walk<'a>(n: &'a Node, t: &Node, out: &mut Vec<(usize, &'a Node)>) {
            match (t, n) {
                (Node::Leaf { cell }, _) => out.push((*cell, n)),
                (Node::Split { children: tc, .. }, Node::Split { children, .. }) => {
                    walk(&children[0], &tc[0], out);
                    walk(&children[1], &tc[1], out);
                }
                (Node::Split { .. }, Node::Leaf { .. }) => unreachable!("partition built with another tile tree"),
            }
        }
        let mut out = Vec::new();
        walk(&self.root, tiles, &mut out);
        out.sort_by_key(|x| x.0);
        out.into_iter().map(|x| x.1).collect()
    }

    /// Splits cell `ci` at the middle of its longest axis: `ci` keeps the low half, the high half is appended. False
    /// if the cell is one voxel thick everywhere.
    pub fn halve(&mut self, ci: usize) -> bool {
        let b = self.cells[ci].bounds;
        let axis = (0..3).max_by_key(|&k| b.extent(k)).expect("three axes");
        if b.extent(axis) < 2 {
            return false;
        }
        let at = b.lo[axis] + b.extent(axis) / 2;
        let centre: [usize; 3] = std::array::from_fn(|k| b.lo[k] + b.extent(k) / 2);
        let mut n = &mut self.root;
        while let Node::Split { axis: a, at: s, children } = n {
            n = &mut children[usize::from(centre[*a] >= *s)];
        }
        debug_assert!(matches!(n, Node::Leaf { cell } if *cell == ci));
        let hi = self.cells.len();
        *n = Node::Split {
            axis,
            at,
            children: [Box::new(Node::Leaf { cell: ci }), Box::new(Node::Leaf { cell: hi })],
        };
        let Cell { solid, sealed, .. } = self.cells[ci];
        self.cells[ci].bounds = b.with(axis, b.lo[axis], at);
        self.cells.push(Cell { bounds: b.with(axis, at, b.hi[axis]), solid, sealed });
        true
    }

    /// Follows tile tree `tiles` where it was split since the partition was built with it: cells a new tile plane
    /// crosses are cut there, the high side appended and solid or sealed as the cell was.
    pub fn conform(&mut self, tiles: &Node) {
        fn join(axis: usize, at: usize, l: Option<Node>, h: Option<Node>) -> Option<Node> {
            match (l, h) {
                (Some(l), Some(h)) => Some(Node::Split { axis, at, children: [Box::new(l), Box::new(h)] }),
                (l, h) => l.or(h),
            }
        }
        fn cut(n: Node, axis: usize, at: usize, cells: &mut Vec<Cell>) -> (Option<Node>, Option<Node>) {
            match n {
                Node::Leaf { cell } => {
                    let b = cells[cell].bounds;
                    if b.hi[axis] <= at {
                        return (Some(n), None);
                    }
                    if b.lo[axis] >= at {
                        return (None, Some(n));
                    }
                    let hi = cells.len();
                    cells[cell].bounds = b.with(axis, b.lo[axis], at);
                    cells.push(Cell { bounds: b.with(axis, at, b.hi[axis]), ..cells[cell] });
                    (Some(n), Some(Node::Leaf { cell: hi }))
                }
                Node::Split { axis: a, at: s, children: [l, h] } if a == axis && s <= at => {
                    let (hl, hh) = cut(*h, axis, at, cells);
                    (join(a, s, Some(*l), hl), hh)
                }
                Node::Split { axis: a, at: s, children: [l, h] } if a == axis => {
                    let (ll, lh) = cut(*l, axis, at, cells);
                    (ll, join(a, s, lh, Some(*h)))
                }
                Node::Split { axis: a, at: s, children: [l, h] } => {
                    let ((ll, lh), (hl, hh)) = (cut(*l, axis, at, cells), cut(*h, axis, at, cells));
                    (join(a, s, ll, hl), join(a, s, lh, hh))
                }
            }
        }
        fn walk(n: &mut Node, t: &Node, cells: &mut Vec<Cell>) {
            let Node::Split { axis, at, children: tc } = t else { return };
            if !matches!(n, Node::Split { axis: a, at: s, .. } if a == axis && s == at) {
                let (l, h) = cut(std::mem::replace(n, Node::Leaf { cell: 0 }), *axis, *at, cells);
                let side = |n: Option<Node>| Box::new(n.expect("a tile plane lies inside its tile"));
                *n = Node::Split { axis: *axis, at: *at, children: [side(l), side(h)] };
            }
            let Node::Split { children, .. } = n else { unreachable!("made a split above") };
            walk(&mut children[0], &tc[0], cells);
            walk(&mut children[1], &tc[1], cells);
        }
        walk(&mut self.root, tiles, &mut self.cells);
    }

    /// Opens voxel faces, and boxes of voxels in solid cells for sight lines only: each is cut out of its cell, the
    /// rest of which stays solid.
    pub fn open(&mut self, faces: impl IntoIterator<Item = crate::repair::Face>, solid: impl IntoIterator<Item = crate::repair::Crossed>) {
        for f in faces {
            if self.opened.insert(f) {
                self.fresh.push(f);
            }
        }
        for (lo, hi) in solid {
            let b = VBox { lo: lo.map(|c| c as usize), hi: hi.map(|c| c as usize + 1) };
            carve(&mut self.root, &b, true, &mut self.cells);
        }
    }

    /// Opens, in each solid cell, the box of those of `voxels` in it: a camera there starts in it. Returns how many.
    pub fn open_around(&mut self, voxels: impl Iterator<Item = [usize; 3]>) -> usize {
        let mut boxes: std::collections::BTreeMap<usize, VBox> = Default::default();
        for v in voxels {
            let c = self.cell_at(v);
            if self.cells[c].solid {
                let b = boxes.entry(c).or_insert(VBox { lo: v, hi: v.map(|c| c + 1) });
                *b = VBox { lo: std::array::from_fn(|k| b.lo[k].min(v[k])), hi: std::array::from_fn(|k| b.hi[k].max(v[k] + 1)) };
            }
        }
        boxes.values().for_each(|b| carve(&mut self.root, b, false, &mut self.cells));
        boxes.len()
    }

    /// The cell holding voxel `v`.
    pub fn cell_at(&self, v: [usize; 3]) -> usize {
        tile_of(&self.root, v)
    }
}

impl Partition {
    /// Free voxels of open cells at most two voxels thick that form a free component (6-connected, within the cell) of
    /// at most `max` voxels and do not reach the cell's sides along its other axes: pinholes in a wall or floor.
    pub fn small_holes(&self, g: &Grid, max: usize) -> Vec<[usize; 3]> {
        self.cells.par_iter().filter(|c| !c.solid).flat_map_iter(|c| {
            let mut out = Vec::new();
            let b = c.bounds;
            let Some(thin) = (0..3).filter(|&k| b.extent(k) <= 2).min_by_key(|&k| b.extent(k)) else { return out };
            let (nx, ny) = (b.extent(0), b.extent(1));
            let at = |v: [usize; 3]| (v[0] - b.lo[0]) + nx * ((v[1] - b.lo[1]) + ny * (v[2] - b.lo[2]));
            let mut seen = vec![false; b.volume()];
            for z in b.lo[2]..b.hi[2] {
                for y in b.lo[1]..b.hi[1] {
                    for x in b.lo[0]..b.hi[0] {
                        let v0 = [x, y, z];
                        if seen[at(v0)] || g.get(v0) {
                            continue;
                        }
                        seen[at(v0)] = true;
                        let (mut comp, mut stack, mut edge) = (vec![v0], vec![v0], false);
                        while let Some(v) = stack.pop() {
                            for k in 0..3 {
                                if k != thin && (v[k] == b.lo[k] || v[k] + 1 == b.hi[k]) {
                                    edge = true;
                                }
                                for n in [v[k].wrapping_sub(1), v[k] + 1] {
                                    if n < b.lo[k] || n >= b.hi[k] {
                                        continue;
                                    }
                                    let mut w = v;
                                    w[k] = n;
                                    if !seen[at(w)] && !g.get(w) {
                                        seen[at(w)] = true;
                                        if !edge && comp.len() <= max {
                                            comp.push(w);
                                        }
                                        stack.push(w);
                                    }
                                }
                            }
                        }
                        if !edge && comp.len() <= max {
                            out.extend(comp);
                        }
                    }
                }
            }
            out
        }).collect()
    }

    /// Splits cell `ci` at `at` on `axis`: `ci` keeps the low side, the high side is appended. A side is solid when
    /// every voxel in it is.
    fn split_cell(&mut self, sum: &SolidSum, ci: usize, axis: usize, at: usize) -> usize {
        let b = self.cells[ci].bounds;
        let centre: [usize; 3] = std::array::from_fn(|k| b.lo[k] + b.extent(k) / 2);
        let mut n = &mut self.root;
        while let Node::Split { axis: a, at: s, children } = n {
            n = &mut children[usize::from(centre[*a] >= *s)];
        }
        let hi = self.cells.len();
        *n = Node::Split {
            axis,
            at,
            children: [Box::new(Node::Leaf { cell: ci }), Box::new(Node::Leaf { cell: hi })],
        };
        let full = |v: &VBox| sum.count(v) as usize == v.volume();
        let (l, h) = (b.with(axis, b.lo[axis], at), b.with(axis, at, b.hi[axis]));
        self.cells[ci] = Cell { bounds: l, solid: full(&l), sealed: false };
        self.cells.push(Cell { bounds: h, solid: full(&h), sealed: false });
        hi
    }

    /// Cuts open cells while more than `limit` of the lines between their openings pass through solid inside them,
    /// each at its [`blocked_cut`]: the walk takes such a cell for empty and carries sight across it.
    pub fn cut_blocked(&mut self, sum: &SolidSum, limit: f32) {
        let mut todo: Vec<usize> = (0..self.cells.len()).filter(|&c| !self.cells[c].solid && !self.cells[c].sealed).collect();
        while !todo.is_empty() {
            let cuts: Vec<(usize, usize, usize)> = todo
                .par_iter()
                .filter_map(|&ci| {
                    let b = self.cells[ci].bounds;
                    let (share, axis, at) = blocked_cut(sum, &b).filter(|_| sum.count(&b) > 0)?;
                    (share > limit).then_some((ci, axis, at))
                })
                .collect();
            todo = cuts.into_iter().flat_map(|(ci, axis, at)| [ci, self.split_cell(sum, ci, axis, at)]).collect();
            todo.retain(|&c| !self.cells[c].solid);
        }
    }

    /// Cuts each open cell of `which` at its [`blocked_cut`]; how many could be.
    pub fn cut_at_blocks(&mut self, sum: &SolidSum, which: &[usize]) -> usize {
        let cuts: Vec<(usize, usize, usize)> = which
            .par_iter()
            .filter(|&&ci| !self.cells[ci].solid && !self.cells[ci].sealed)
            .filter_map(|&ci| blocked_cut(sum, &self.cells[ci].bounds).map(|(_, axis, at)| (ci, axis, at)))
            .collect();
        for &(ci, axis, at) in &cuts {
            self.split_cell(sum, ci, axis, at);
        }
        cuts.len()
    }

    /// Cuts off the layers of solid voxels at the sides of open cells, down to the box of their free voxels: a face
    /// opened into such a layer would lead to the free voxels beyond it.
    pub fn peel(&mut self, sum: &SolidSum) {
        let mut todo: Vec<usize> = (0..self.cells.len()).filter(|&c| !self.cells[c].solid && !self.cells[c].sealed).collect();
        while let Some(ci) = todo.pop() {
            let b = self.cells[ci].bounds;
            let full = |v: VBox| sum.count(&v) as usize == v.volume();
            let cut = (0..3).filter(|&k| b.extent(k) > 1).find_map(|k| {
                if full(b.with(k, b.lo[k], b.lo[k] + 1)) {
                    let at = (b.lo[k] + 1..b.hi[k]).find(|&at| !full(b.with(k, at, at + 1)))?;
                    return Some((k, at, true));
                }
                if full(b.with(k, b.hi[k] - 1, b.hi[k])) {
                    let at = (b.lo[k] + 1..b.hi[k]).rev().find(|&at| !full(b.with(k, at - 1, at)))?;
                    return Some((k, at, false));
                }
                None
            });
            if let Some((k, at, high)) = cut {
                let hi = self.split_cell(sum, ci, k, at);
                todo.push(if high { hi } else { ci });
            }
        }
    }

    /// Cuts the cells that are on both sides of a door at the plane of its gate, and those just beside it that hold solid
    /// voxels: their free ones can lead around it.
    pub fn cut_gates(&mut self, sum: &SolidSum) {
        const AROUND: usize = 4;
        let gates = self.gates.clone();
        let mut near = Vec::new();
        for (axis, at, door) in gates.planes() {
            let mut around = door;
            for k in (0..3).filter(|&k| k != axis) {
                around.lo[k] = around.lo[k].saturating_sub(AROUND);
                around.hi[k] = (around.hi[k] + AROUND).min(sum.dims[k] - 1);
            }
            near.clear();
            self.cells_in(&around, &mut near);
            for &c in &near {
                let Cell { bounds: b, solid, sealed } = self.cells[c];
                let across = b.lo[axis] < at && b.hi[axis] > at;
                let on = (0..3).all(|k| b.lo[k] < door.hi[k] && b.hi[k] > door.lo[k]);
                if solid || !across || !(on || sum.count(&b) > 0) {
                    continue;
                }
                let hi = self.split_cell(sum, c, axis, at);
                if sealed {
                    for c in [c, hi] {
                        (self.cells[c].solid, self.cells[c].sealed) = (false, true);
                    }
                }
            }
        }
    }

    /// Halves open cells longer than `most` voxels that hold solid voxels at an [`even_cut`], until none is or has
    /// one. Empty ones stay whole: most are the void outside the walls.
    pub fn halve_long(&mut self, sum: &SolidSum, most: usize) {
        let mut todo: Vec<usize> = (0..self.cells.len()).filter(|&c| !self.cells[c].solid && !self.cells[c].sealed).collect();
        while let Some(ci) = todo.pop() {
            let b = self.cells[ci].bounds;
            if let Some((axis, at)) = even_cut(sum, &b, most).filter(|_| sum.count(&b) > 0) {
                todo.extend([ci, self.split_cell(sum, ci, axis, at)]);
            }
        }
    }

    /// Splits open cells at most two voxels thick that hold solid voxels until there are `budget` open cells, those
    /// whose free voxels form the most runs along rows first, each at the plane with the largest difference in solid
    /// fraction between its sides.
    pub fn refine_thin(&mut self, g: &Grid, sum: &SolidSum, budget: usize) {
        use std::collections::BinaryHeap;
        let key = |b: &VBox| -> Option<u64> {
            let thin = (0..3).min_by_key(|&k| b.extent(k)).expect("three axes");
            let s = sum.count(b) as usize;
            if b.extent(thin) > 2 || s == 0 || s == b.volume() {
                return None;
            }
            // free runs along rows of the cell seen along its thin axis: about how many openings it joins
            let (u, w) = ((thin + 1) % 3, (thin + 2) % 3);
            let mut n = 0;
            for j in b.lo[w]..b.hi[w] {
                let mut prev = false;
                for i in b.lo[u]..b.hi[u] {
                    let free = (b.lo[thin]..b.hi[thin]).any(|t| {
                        let mut v = [0; 3];
                        (v[thin], v[u], v[w]) = (t, i, j);
                        !g.get(v)
                    });
                    n += u64::from(free && !prev);
                    prev = free;
                }
            }
            Some(n)
        };
        let mut open = self.open_cells();
        let mut heap: BinaryHeap<(u64, usize)> = (0..self.cells.len())
            .filter(|&c| !self.cells[c].solid)
            .filter_map(|c| Some((key(&self.cells[c].bounds)?, c)))
            .collect();
        while open < budget {
            let Some((_, ci)) = heap.pop() else { break };
            let b = self.cells[ci].bounds;
            let mut best = (-1.0f64, 0, 0);
            for k in (0..3).filter(|&k| b.extent(k) > 1) {
                for at in b.lo[k] + 1..b.hi[k] {
                    let (l, h) = (b.with(k, b.lo[k], at), b.with(k, at, b.hi[k]));
                    let fl = f64::from(sum.count(&l)) / l.volume() as f64;
                    let fh = f64::from(sum.count(&h)) / h.volume() as f64;
                    // the more even split on ties
                    let even = l.volume().min(h.volume()) as f64 / b.volume() as f64;
                    let score = (fl - fh).abs() + 1e-6 * even;
                    if score > best.0 {
                        best = (score, k, at);
                    }
                }
            }
            if best.0 < 0.0 {
                continue;
            }
            let hi = self.split_cell(sum, ci, best.1, best.2);
            open = open + [ci, hi].iter().filter(|&&c| !self.cells[c].solid).count() - 1;
            for c in [ci, hi] {
                if let (false, Some(k)) = (self.cells[c].solid, key(&self.cells[c].bounds)) {
                    heap.push((k, c));
                }
            }
        }
    }
}

/// Cuts box `b` of voxels out of the solid cells under `n` as open ones, `sealed` or not.
fn carve(n: &mut Node, b: &VBox, sealed: bool, cells: &mut Vec<Cell>) {
    let ci = match n {
        Node::Split { axis, at, children } => {
            if b.lo[*axis] < *at {
                carve(&mut children[0], b, sealed, cells);
            }
            if b.hi[*axis] > *at {
                carve(&mut children[1], b, sealed, cells);
            }
            return;
        }
        Node::Leaf { cell } => *cell,
    };
    let c = cells[ci].bounds;
    if !cells[ci].solid || (0..3).any(|k| b.hi[k] <= c.lo[k] || b.lo[k] >= c.hi[k]) {
        return;
    }
    let cut = (0..3).find_map(|k| [b.lo[k], b.hi[k]].into_iter().find(|&at| c.lo[k] < at && at < c.hi[k]).map(|at| (k, at)));
    let Some((axis, at)) = cut else {
        (cells[ci].solid, cells[ci].sealed) = (false, sealed);
        return;
    };
    let hi = cells.len();
    cells[ci].bounds = c.with(axis, c.lo[axis], at);
    cells.push(Cell { bounds: c.with(axis, at, c.hi[axis]), solid: true, sealed: false });
    *n = Node::Split { axis, at, children: [Box::new(Node::Leaf { cell: ci }), Box::new(Node::Leaf { cell: hi })] };
    carve(n, b, sealed, cells);
}

fn interior(b: &VBox) -> VBox {
    VBox { lo: b.lo.map(|v| v + 1), hi: std::array::from_fn(|k| b.hi[k].saturating_sub(1).max(b.lo[k] + 1)) }
}

/// The solid voxels in each layer of `b` across axis `k`.
fn layers(sum: &SolidSum, b: &VBox, k: usize) -> Vec<u32> {
    (b.lo[k]..b.hi[k]).map(|at| sum.count(&b.with(k, at, at + 1))).collect()
}

/// Least change in solid share between the two layers of a plane for it to count as a surface.
const SURFACE: f64 = 0.5;

/// The plane of `b` with the largest change in solid share between its two layers, if that is a surface.
fn surface(sum: &SolidSum, b: &VBox) -> Option<(usize, usize)> {
    let mut best = (0.0f64, None);
    for k in 0..3 {
        let area = (b.volume() / b.extent(k)) as f64;
        let layer = layers(sum, b, k);
        for at in b.lo[k] + 1..b.hi[k] {
            let (l, h) = (layer[at - 1 - b.lo[k]], layer[at - b.lo[k]]);
            let change = f64::from(l.abs_diff(h)) / area;
            if change >= SURFACE && change > best.0 {
                best = (change, Some((k, at)));
            }
        }
    }
    best.1
}

/// The plane of `b` whose two adjacent layers hold the most solid per unit of area, walls first.
fn fullest(sum: &SolidSum, b: &VBox) -> (usize, usize) {
    let mut best = (0.0f64, 0, 0);
    for k in 0..3 {
        let area = (b.volume() / b.extent(k)) as f64;
        let layer = layers(sum, b, k);
        for at in b.lo[k] + 1..b.hi[k] {
            let score = f64::from(layer[at - 1 - b.lo[k]] + layer[at - b.lo[k]]) / area;
            if score > best.0 {
                best = (score, k, at);
            }
        }
    }
    (best.1, best.2)
}

/// Whether the free voxels of `b` are one 6-connected set within it.
fn one_room(sum: &SolidSum, b: &VBox) -> bool {
    let [nx, ny, nz] = std::array::from_fn(|k| b.extent(k));
    if nx > 64 {
        return one_room_runs(sum, b);
    }
    let full = if nx == 64 { !0 } else { (1u64 << nx) - 1 };
    // rows y + ny * z as bitmasks along x
    let free: Vec<u64> = (0..ny * nz).map(|r| !sum.row([b.lo[0], b.lo[1] + r % ny, b.lo[2] + r / ny], nx) & full).collect();
    let Some(start) = free.iter().position(|&m| m != 0) else { return true };
    let mut reached = vec![0u64; free.len()];
    reached[start] = free[start] & free[start].wrapping_neg();
    let mut todo = vec![start];
    while let Some(r) = todo.pop() {
        let mut m = reached[r];
        loop {
            let grown = (m | m << 1 | m >> 1) & free[r];
            if grown == m {
                break;
            }
            m = grown;
        }
        reached[r] = m;
        let (y, z) = (r % ny, r / ny);
        let near = [(y > 0).then(|| r - 1), (y + 1 < ny).then(|| r + 1), (z > 0).then(|| r - ny), (z + 1 < nz).then(|| r + ny)];
        for n in near.into_iter().flatten() {
            let add = m & free[n] & !reached[n];
            if add != 0 {
                reached[n] |= add;
                todo.push(n);
            }
        }
    }
    reached == free
}

/// The largest share, over the three axes, of the lines of voxels along an axis of `b` that have solid ones between
/// free ones. A wall across it interrupts most lines along one axis whatever openings it has; a post few along any.
fn interrupted(sum: &SolidSum, b: &VBox) -> f32 {
    let [nx, ny, nz] = std::array::from_fn(|k| b.extent(k));
    if nx > 64 {
        return interrupted_lines(sum, b);
    }
    let full = if nx == 64 { !0 } else { (1u64 << nx) - 1 };
    // rows y + ny * z as bitmasks along x
    let solid: Vec<u64> = (0..ny * nz).map(|r| sum.row([b.lo[0], b.lo[1] + r % ny, b.lo[2] + r / ny], nx)).collect();
    // along x, a row is cut unless its free voxels are one run
    let x = solid.iter().filter(|&&s| {
        let free = !s & full;
        let run = free >> free.trailing_zeros().min(63);
        run & run.wrapping_add(1) != 0
    });
    let along = |lines: usize, each: usize, line: usize, step: usize| -> usize {
        (0..lines)
            .map(|l| {
                let (mut free, mut shut, mut cut) = (0u64, 0u64, 0u64);
                for i in 0..each {
                    let s = solid[l * line + i * step];
                    shut |= free & s;
                    free |= !s & full;
                    cut |= shut & !s;
                }
                cut.count_ones() as usize
            })
            .sum()
    };
    let share = |cut: usize, of: usize| cut as f32 / of as f32;
    let (x, y, z) = (x.count(), along(nz, ny, ny, 1), along(ny, nz, 1, ny));
    [share(x, ny * nz), share(y, nz * nx), share(z, nx * ny)].into_iter().fold(0.0, f32::max)
}

/// [`interrupted`] for boxes of any width.
fn interrupted_lines(sum: &SolidSum, b: &VBox) -> f32 {
    (0..3)
        .map(|k| {
            let (u, w) = ((k + 1) % 3, (k + 2) % 3);
            let cut = (b.lo[u]..b.hi[u])
                .flat_map(|i| (b.lo[w]..b.hi[w]).map(move |j| (i, j)))
                .filter(|&(i, j)| {
                    // free voxels seen, then solid ones after them
                    let (mut free, mut shut) = (false, false);
                    (b.lo[k]..b.hi[k]).any(|at| {
                        let mut v = [0; 3];
                        (v[k], v[u], v[w]) = (at, i, j);
                        let solid = sum.get(v);
                        shut |= free && solid;
                        free |= !solid;
                        shut && !solid
                    })
                })
                .count();
            cut as f32 / (b.extent(u) * b.extent(w)) as f32
        })
        .fold(0.0, f32::max)
}

/// [`one_room`] for boxes of any width.
fn one_room_runs(sum: &SolidSum, b: &VBox) -> bool {
    let free = crate::voxel::Free::of(std::array::from_fn(|k| b.extent(k)), |v| !sum.get(std::array::from_fn(|k| b.lo[k] + v[k])));
    free.group.iter().enumerate().filter(|&(i, &g)| g as usize == i).count() <= 1
}

/// Of the lines between openings on different faces of `b`, the share that pass through solid inside it, and the
/// plane the most of them meet or leave that solid at, among those that leave no side one voxel thick with both
/// solid and free in it. An opening is a free voxel at a face with a free one, or the edge of the grid, across it;
/// up to 12 a face are tried.
pub fn blocked_cut(sum: &SolidSum, b: &VBox) -> Option<(f32, usize, usize)> {
    const PER_FACE: usize = 12;
    let inside = |v: [usize; 3]| (0..3).all(|k| v[k] < sum.dims[k] - 1);
    let mut ends: Vec<(usize, [f32; 3])> = Vec::new();
    for face in 0..6 {
        let (k, high) = (face / 2, face % 2 == 1);
        let (u, w) = ((k + 1) % 3, (k + 2) % 3);
        let mut open = Vec::new();
        for j in b.lo[w]..b.hi[w] {
            for i in b.lo[u]..b.hi[u] {
                let mut v = [0; 3];
                (v[k], v[u], v[w]) = (if high { b.hi[k] - 1 } else { b.lo[k] }, i, j);
                let mut out = v;
                out[k] = if high { b.hi[k] } else { b.lo[k].wrapping_sub(1) };
                if !sum.get(v) && (!inside(out) || !sum.get(out)) {
                    open.push(v.map(|c| c as f32 + 0.5));
                }
            }
        }
        let step = open.len().div_ceil(PER_FACE).max(1);
        ends.extend(open.into_iter().skip(step / 2).step_by(step).map(|p| (face, p)));
    }
    let (mut lines, mut blocked) = (0usize, 0usize);
    let mut votes: FxHashMap<(usize, usize), usize> = FxHashMap::default();
    for (n, (fa, a)) in ends.iter().enumerate() {
        for (_, c) in ends[n + 1..].iter().filter(|(fb, _)| fb != fa) {
            lines += 1;
            let d: [f32; 3] = std::array::from_fn(|k| c[k] - a[k]);
            let steps = (d.iter().map(|x| x * x).sum::<f32>().sqrt() * 2.0).ceil() as usize;
            let at = |i: usize| -> [usize; 3] { std::array::from_fn(|k| (a[k] + d[k] * i as f32 / steps as f32) as usize) };
            // planes between the voxels of two samples in a row, inside the box
            let between = |p: [usize; 3], q: [usize; 3]| (0..3).filter(move |&k| p[k] != q[k]).map(move |k| (k, p[k].max(q[k]))).filter(|&(k, x)| x > b.lo[k] && x < b.hi[k]);
            let (mut run, mut met, mut hit) = (0usize, Vec::new(), false);
            for i in 1..steps {
                let (p, q) = (at(i - 1), at(i));
                match (sum.get(q), run) {
                    (true, 0) => {
                        met = between(p, q).collect();
                        run = 1;
                    }
                    (true, 1) => {
                        // a second sample in solid: more than a grazed corner
                        hit = true;
                        met.drain(..).for_each(|v| *votes.entry(v).or_default() += 1);
                        run = 2;
                    }
                    (false, 2) => {
                        between(p, q).for_each(|v| *votes.entry(v).or_default() += 1);
                        run = 0;
                    }
                    (false, _) => run = 0,
                    _ => {}
                }
            }
            blocked += usize::from(hit);
        }
    }
    // a camera by a wall is inside its voxels, so those stay in a cell with the free ones beside them
    let plain = |v: VBox| [0, v.volume()].contains(&(sum.count(&v) as usize));
    let fits = |&(k, at): &(usize, usize)| {
        (at - b.lo[k] > 1 || plain(b.with(k, b.lo[k], at))) && (b.hi[k] - at > 1 || plain(b.with(k, at, b.hi[k])))
    };
    let ((axis, at), _) = votes.into_iter().filter(|(plane, _)| fits(plane)).max_by_key(|&(plane, n)| (n, plane))?;
    Some((blocked as f32 / lines as f32, axis, at))
}

/// The plane nearest the middle of the longest axis of `b`, if that is over `most` voxels, across which every pair of
/// facing voxels is alike and some are free: a cut there leaves each solid voxel with the free ones beside it.
fn even_cut(sum: &SolidSum, b: &VBox, most: usize) -> Option<(usize, usize)> {
    let k = (0..3).max_by_key(|&k| b.extent(k)).expect("three axes");
    if b.extent(k) <= most {
        return None;
    }
    let (u, w) = ((k + 1) % 3, (k + 2) % 3);
    let even = |at: usize| {
        let mut free = false;
        let alike = (b.lo[w]..b.hi[w]).all(|j| {
            (b.lo[u]..b.hi[u]).all(|i| {
                let mut v = [0; 3];
                (v[k], v[u], v[w]) = (at - 1, i, j);
                let below = sum.get(v);
                v[k] = at;
                free |= !below;
                below == sum.get(v)
            })
        });
        alike && free
    };
    let mid = b.lo[k] + b.extent(k) / 2;
    (b.lo[k] + 1..b.hi[k]).filter(|&at| even(at)).min_by_key(|&at| at.abs_diff(mid)).map(|at| (k, at))
}

/// Without `cube`, cuts at the fullest plane down to two voxels. With it, a box of at most `cube.0` voxels a side whose
/// free voxels are one room, with at most the share `cube.1` of its lines [`interrupted`], is left open; others are
/// cut at a surface if they have one, else halved while larger than `cube.0`, else cut at the fullest plane.
fn split(sum: &SolidSum, b: VBox, speck: u32, cube: Option<(usize, f32)>, cells: &mut Vec<Cell>) -> Node {
    let solid = sum.count(&b);
    let inner = interior(&b);
    let small = cube.is_some_and(|(c, _)| (0..3).all(|k| b.extent(k) <= c));
    let leaf = solid == 0
        || (0..3).any(|k| b.extent(k) <= 2)
        || sum.count(&inner) <= speck
        || solid as usize == b.volume()
        || (small && one_room(sum, &b) && cube.is_some_and(|(_, standing)| interrupted(sum, &b) <= standing));
    if leaf {
        cells.push(Cell { bounds: b, solid: solid as usize == b.volume() && solid > 0, sealed: false });
        return Node::Leaf { cell: cells.len() - 1 };
    }
    let (axis, at) = match cube.and_then(|_| surface(sum, &b)) {
        Some(cut) => cut,
        None if cube.is_some() && !small => {
            let axis = (0..3).max_by_key(|&k| b.extent(k)).expect("three axes");
            (axis, b.lo[axis] + b.extent(axis) / 2)
        }
        None => fullest(sum, &b),
    };
    let [lo, hi] = [b.with(axis, b.lo[axis], at), b.with(axis, at, b.hi[axis])];
    let children = if b.volume() < 1 << 15 {
        [lo, hi].map(|c| split(sum, c, speck, cube, cells))
    } else {
        // each half numbers its own cells; the low half's come first, as in one pass
        let half = |c| {
            let mut cells = Vec::new();
            (split(sum, c, speck, cube, &mut cells), cells)
        };
        let ((mut l, lc), (mut h, hc)) = rayon::join(|| half(lo), || half(hi));
        renumber(&mut l, cells.len());
        renumber(&mut h, cells.len() + lc.len());
        cells.extend(lc);
        cells.extend(hc);
        [l, h]
    };
    Node::Split { axis, at, children: children.map(Box::new) }
}

fn renumber(n: &mut Node, by: usize) {
    match n {
        Node::Leaf { cell } => *cell += by,
        Node::Split { children, .. } => children.iter_mut().for_each(|c| renumber(c, by)),
    }
}

impl Partition {
    /// Cell index of every voxel, x fastest.
    pub fn labels(&self, dims: [usize; 3]) -> Vec<u32> {
        // every voxel lies in one cell, so the zeroed start never survives; planes fill in parallel
        let plane = dims[0] * dims[1];
        let mut out = vec![0u32; plane * dims[2]];
        out.par_chunks_mut(plane).enumerate().for_each(|(z, p)| {
            for (i, c) in self.cells.iter().enumerate().filter(|(_, c)| (c.bounds.lo[2]..c.bounds.hi[2]).contains(&z)) {
                let b = c.bounds;
                for y in b.lo[1]..b.hi[1] {
                    p[dims[0] * y + b.lo[0]..dims[0] * y + b.hi[0]].fill(i as u32);
                }
            }
        });
        out
    }

    /// Cells whose boxes intersect `q`, appended to `out`.
    pub fn cells_in(&self, q: &VBox, out: &mut Vec<usize>) {
        fn walk(n: &Node, q: &VBox, out: &mut Vec<usize>) {
            match n {
                Node::Leaf { cell } => out.push(*cell),
                Node::Split { axis, at, children } => {
                    if q.lo[*axis] < *at {
                        walk(&children[0], q, out);
                    }
                    if q.hi[*axis] > *at {
                        walk(&children[1], q, out);
                    }
                }
            }
        }
        walk(&self.root, q, out);
    }

    /// Openings between open cells: where the voxel layers on both sides of a shared boundary are free. Each pair
    /// is reported once, from the cell on the low side.
    pub fn portals(&self, g: &Grid) -> Vec<Portal> {
        (0..self.cells.len()).into_par_iter().flat_map_iter(|ci| self.portals_from(g, ci, None)).collect()
    }

    /// The portals [`Partition::portals`] reports from cell `ci`: those on its high faces. With `square`, the openings
    /// to a neighbour grow to their bounding rect inside each square of that many voxels, over closed voxel faces.
    pub fn portals_from(&self, g: &Grid, ci: usize, square: Option<usize>) -> Vec<Portal> {
        self.walk_portals(g, ci, &self.across(g, ci), square)
    }

    /// The open cells across each high face of `ci`, with no faces for a solid one.
    fn across(&self, g: &Grid, ci: usize) -> [Vec<usize>; 3] {
        let c = &self.cells[ci];
        let b = c.bounds;
        std::array::from_fn(|k| {
            let mut out = Vec::new();
            if !c.solid && b.hi[k] < g.dims[k] {
                self.cells_in(&b.with(k, b.hi[k], b.hi[k] + 1), &mut out);
                out.retain(|&nb| !self.cells[nb].solid);
            }
            out
        })
    }

    /// [`Partition::portals_from`] with the cells [`Partition::across`] found.
    fn walk_portals(&self, g: &Grid, ci: usize, across: &[Vec<usize>; 3], square: Option<usize>) -> Vec<Portal> {
        let b = self.cells[ci].bounds;
        let mut out = Vec::new();
        for (k, across) in across.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
            let p = b.hi[k];
            let (u, w) = ((k + 1) % 3, (k + 2) % 3);
            let (nu, nw) = (b.extent(u), b.extent(w));
            // open[(i, j)] holds the neighbour across, or None where closed; past the last cell, one through a gate
            let gated = self.gates.on(k, p, &b);
            let n = self.cells.len();
            let mut open = vec![None; nu * nw];
            for &nb in across {
                let o = self.cells[nb].bounds;
                for j in o.lo[w].max(b.lo[w])..o.hi[w].min(b.hi[w]) {
                    for i in o.lo[u].max(b.lo[u])..o.hi[u].min(b.hi[u]) {
                        let mut inside = [0; 3];
                        inside[k] = p - 1;
                        inside[u] = i;
                        inside[w] = j;
                        let mut outside = inside;
                        outside[k] = p;
                        if (!g.get(inside) && !g.get(outside))
                            || (!self.opened.is_empty() && self.opened.contains(&(k as u8, inside.map(|c| c as u32))))
                        {
                            let gate = gated.then(|| self.gates.over(&(k as u8, inside.map(|c| c as u32)))).flatten();
                            open[i - b.lo[u] + nu * (j - b.lo[w])] = Some(nb + gate.map_or(0, |g| n * (g as usize + 1)));
                        }
                    }
                }
            }
            if let Some(side) = square {
                bound(&mut open, nu, nw, [b.lo[u], b.lo[w]], side);
            }
            rects(&mut open, nu, nw, |to, (i0, j0), (i1, j1)| {
                out.push(Portal {
                    cells: [ci, to % n],
                    axis: k,
                    at: p,
                    lo: [b.lo[u] + i0, b.lo[w] + j0],
                    hi: [b.lo[u] + i1, b.lo[w] + j1],
                    gate: (to / n).checked_sub(1).map(|g| g as u32),
                });
            });
        }
        out
    }
}

/// What [`Partition::portals_from`] found for a cell, with cells by bounds.
#[derive(Clone)]
struct Walked {
    solid: bool,
    across: [Vec<VBox>; 3],
    /// Each with its neighbour's bounds; their cell indices are those of when it was walked.
    portals: Vec<(VBox, Portal)>,
}

/// What triangles listed in each open cell [`Partition::lists`] was last given, by bounds, and each surface's runs of
/// triangles of one target with the voxels they reach, for one grid, targets, shapes and margin.
#[derive(Default)]
pub struct ListMemo(FxHashMap<VBox, Vec<u64>>, Vec<Vec<(usize, usize, VBox)>>);

/// [`Partition::portals_from`] of the cells of the last partition it was given, by bounds, for one grid.
#[derive(Default)]
pub struct PortalMemo(FxHashMap<VBox, Walked>);

impl Partition {
    /// [`Partition::portals_from`] of every cell. A cell whose bounds, solidity and open neighbours across its high
    /// faces are as in `memo`, and none of whose faces were opened since, gets the portals it had; `memo` then holds
    /// these cells.
    pub fn portals_memo(&mut self, g: &Grid, memo: &mut PortalMemo, square: Option<usize>) -> Vec<Vec<Portal>> {
        let fresh = std::mem::take(&mut self.fresh);
        let dirty: FxHashSet<usize> = fresh.iter().map(|(_, v)| self.cell_at(v.map(|c| c as usize))).collect();
        let mut old = std::mem::take(&mut memo.0);
        let same = |a: &[VBox], b: &[VBox]| bytemuck::cast_slice::<VBox, u8>(a) == bytemuck::cast_slice::<VBox, u8>(b);
        // None where the remembered walk still holds
        let fresh: Vec<Option<Walked>> = (0..self.cells.len())
            .into_par_iter()
            .map(|ci| {
                let c = &self.cells[ci];
                let near = self.across(g, ci);
                let across = near.each_ref().map(|a| a.iter().map(|&nb| self.cells[nb].bounds).collect::<Vec<_>>());
                let kept = old.get(&c.bounds).is_some_and(|w| {
                    !dirty.contains(&ci) && w.solid == c.solid && (0..3).all(|k| same(&w.across[k], &across[k]))
                });
                (!kept).then(|| Walked {
                    solid: c.solid,
                    portals: self
                        .walk_portals(g, ci, &near, square)
                        .into_iter()
                        .map(|p| (self.cells[p.cells[1]].bounds, p))
                        .collect(),
                    across,
                })
            })
            .collect();
        let walked: Vec<Walked> = self
            .cells
            .iter()
            .zip(fresh)
            .map(|(c, w)| w.unwrap_or_else(|| old.remove(&c.bounds).expect("kept")))
            .collect();
        let index: FxHashMap<VBox, usize> = self.cells.iter().enumerate().map(|(i, c)| (c.bounds, i)).collect();
        let out = walked
            .iter()
            .enumerate()
            .map(|(ci, w)| w.portals.iter().map(|&(nb, p)| Portal { cells: [ci, index[&nb]], ..p }).collect())
            .collect();
        memo.0 = self.cells.iter().map(|c| c.bounds).zip(walked).collect();
        out
    }
}

/// Within each `side` square of the grid that `m` sits in at `at`, the entries of one value grow to their bounding rect
/// over empty entries, lower values first.
fn bound(m: &mut [Option<usize>], nu: usize, nw: usize, at: [usize; 2], side: usize) {
    let edges = |lo: usize, n: usize| {
        let mut e: Vec<usize> = (lo / side + 1..).map(|k| k * side - lo).take_while(|&x| x < n).collect();
        e.insert(0, 0);
        e.push(n);
        e
    };
    let (eu, ew) = (edges(at[0], nu), edges(at[1], nw));
    let mut boxes = std::collections::BTreeMap::new();
    for j in ew.windows(2) {
        for i in eu.windows(2) {
            boxes.clear();
            for y in j[0]..j[1] {
                for x in i[0]..i[1] {
                    if let Some(v) = m[x + nu * y] {
                        let b = boxes.entry(v).or_insert([x, y, x, y]);
                        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                    }
                }
            }
            for (&v, &[x0, y0, x1, y1]) in &boxes {
                for y in y0..=y1 {
                    for e in &mut m[x0 + nu * y..=x1 + nu * y] {
                        *e = e.or(Some(v));
                    }
                }
            }
        }
    }
}

/// Greedy cover of equal non-empty entries by rectangles: grow along i, then along j while whole rows match.
/// Consumes `m`. Reports (value, lo, hi exclusive).
fn rects(m: &mut [Option<usize>], nu: usize, nw: usize, mut emit: impl FnMut(usize, (usize, usize), (usize, usize))) {
    for j in 0..nw {
        let mut i = 0;
        while i < nu {
            let Some(v) = m[i + nu * j] else {
                i += 1;
                continue;
            };
            let mut i1 = i + 1;
            while i1 < nu && m[i1 + nu * j] == Some(v) {
                i1 += 1;
            }
            let mut j1 = j + 1;
            while j1 < nw && (i..i1).all(|x| m[x + nu * j1] == Some(v)) {
                j1 += 1;
            }
            for jj in j..j1 {
                m[i + nu * jj..i1 + nu * jj].fill(None);
            }
            emit(v, (i, j), (i1, j1));
            i = i1;
        }
    }
}

/// A world-space box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WBox {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl WBox {
    /// Of a target no cell lists.
    pub const NONE: Self = Self { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3] };

    pub fn grown(&self, d: f32) -> Self {
        Self { min: self.min.map(|v| v - d), max: self.max.map(|v| v + d) }
    }

    pub fn overlaps(&self, o: &Self) -> bool {
        (0..3).all(|k| self.min[k] <= o.max[k] && o.min[k] <= self.max[k])
    }

    fn gap(&self, o: &Self) -> f32 {
        (0..3).map(|k| (o.min[k] - self.max[k]).max(self.min[k] - o.max[k]).max(0.0)).fold(0.0, f32::max)
    }
}

impl Partition {
    pub fn world_box(&self, g: &Grid, cell: usize) -> WBox {
        let b = self.cells[cell].bounds;
        WBox {
            min: std::array::from_fn(|k| g.origin[k] + b.lo[k] as f32 * g.size),
            max: std::array::from_fn(|k| g.origin[k] + b.hi[k] as f32 * g.size),
        }
    }

    /// Target indices each cell lists: every open cell a triangle in `shapes` of a fixed target comes within `margin` of
    /// and faces some of, where the cell has a free voxel that near it or was opened by [`Partition::open`]. A target without any there is listed by its box: in the open cells within `margin`, else within 64, else in
    /// the nearest one, so no target but those of [`WBox::NONE`] goes unlisted. Open cells `memo` holds keep what triangles listed there; it then
    /// holds these cells.
    pub fn lists(
        &self,
        g: &Grid,
        sum: &SolidSum,
        targets: &[WBox],
        shapes: Option<&Geometry>,
        margin: f32,
        memo: &mut ListMemo,
    ) -> Vec<Vec<u32>> {
        let words = targets.len().div_ceil(64);
        let bits: Vec<AtomicU64> = (0..words * self.cells.len()).map(|_| AtomicU64::new(0)).collect();
        let mut changed = vec![false; self.cells.len()];
        // voxel bounds of the changed cells
        let (mut lo, mut hi) = ([usize::MAX; 3], [0; 3]);
        for (c, cell) in self.cells.iter().enumerate().filter(|(_, c)| !c.solid) {
            match memo.0.get(&cell.bounds) {
                Some(known) => known.iter().zip(&bits[c * words..]).for_each(|(&k, b)| b.store(k, Ordering::Relaxed)),
                None => {
                    changed[c] = true;
                    lo = std::array::from_fn(|k| lo[k].min(cell.bounds.lo[k]));
                    hi = std::array::from_fn(|k| hi[k].max(cell.bounds.hi[k]));
                }
            }
        }
        let some = VBox { lo, hi };
        // the box the tree covers
        let root = VBox {
            lo: std::array::from_fn(|k| self.cells.iter().map(|c| c.bounds.lo[k]).min().unwrap_or(0)),
            hi: std::array::from_fn(|k| self.cells.iter().map(|c| c.bounds.hi[k]).max().unwrap_or(0)),
        };
        let at = |k: usize, v: f32| (((v - g.origin[k]) / g.size).max(0.0) as usize).min(g.dims[k] - 1);
        let voxels = |t: &[[f32; 3]; 3]| {
            let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]) - margin);
            let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]) + margin);
            VBox { lo: std::array::from_fn(|k| at(k, lo[k])), hi: std::array::from_fn(|k| at(k, hi[k]) + 1) }
        };
        // whether a cell lists target `target` for triangle `t` once [`Partition::cells_in`] finds it
        let reaches = |c: usize, t: &[[f32; 3]; 3], n: [f32; 3]| {
            let b = self.world_box(g, c);
            // the corner furthest to the front
            let front = |k: usize| if n[k] > 0.0 { b.max[k] } else { b.min[k] };
            let faces = (0..3).map(|k| n[k] * (front(k) - t[0][k])).sum::<f32>() > 0.0;
            let b = b.grown(margin);
            let half: [f32; 3] = std::array::from_fn(|k| (b.max[k] - b.min[k]) / 2.0);
            // nobody looks from the solid part of a cell
            let free = || {
                let (cell, q) = (&self.cells[c], voxels(t));
                let near = VBox {
                    lo: std::array::from_fn(|k| q.lo[k].max(cell.bounds.lo[k])),
                    hi: std::array::from_fn(|k| q.hi[k].min(cell.bounds.hi[k])),
                };
                cell.sealed || (0..3).any(|k| near.lo[k] >= near.hi[k]) || (sum.count(&near) as usize) < near.volume()
            };
            faces && crate::voxel::tri_box_overlap(std::array::from_fn(|k| b.min[k] + half[k]), half, t) && free()
        };
        const FEW: usize = 64;
        if memo.1.is_empty() {
            memo.1 = shapes.iter().flat_map(|s| s.surfaces().map(|x| (x, &s.fixed))).map(|(s, fixed)| {
                let mut runs = Vec::new();
                let mut i = 0;
                while i < s.target.len() {
                    let o = s.target[i];
                    let j = i + s.target[i..].iter().take_while(|&&x| x == o).count();
                    if o != NONE && fixed[o as usize] {
                        runs.push((i, j));
                    }
                    i = j;
                }
                runs.into_par_iter()
                    .map(|(i, j)| {
                        let all = s.tris[i..j].iter().map(voxels).reduce(|a, b| VBox {
                            lo: std::array::from_fn(|k| a.lo[k].min(b.lo[k])),
                            hi: std::array::from_fn(|k| a.hi[k].max(b.hi[k])),
                        });
                        (i, j, all.expect("a run holds a triangle"))
                    })
                    .collect()
            }).collect();
        }
        let surfaces = shapes.iter().filter(|_| changed.contains(&true)).flat_map(|s| s.surfaces());
        for (s, runs) in surfaces.zip(&memo.1) {
            // runs with few cells left to reach go one run at a time; the rest triangle by triangle
            let many: Vec<(usize, usize)> = runs
                .par_iter()
                .filter_map(|&(i, j, all)| {
                    let target = s.target[i];
                    let (word, bit) = (target as usize / 64, 1u64 << (target % 64));
                    let unset = |c: usize| changed[c] && bits[c * words + word].load(Ordering::Relaxed) & bit == 0;
                    if (0..3).any(|k| all.hi[k] <= some.lo[k] || all.lo[k] >= some.hi[k]) {
                        return None;
                    }
                    let mut near = Vec::new();
                    self.cells_in(&all, &mut near);
                    near.retain(|&c| unset(c));
                    if near.len() > FEW {
                        return Some((i, j));
                    }
                    // each with the box a triangle's voxels overlap when the tree finds it
                    let mut pending: Vec<(usize, VBox)> = near
                        .into_iter()
                        .map(|c| {
                            let b = &self.cells[c].bounds;
                            (c, VBox {
                                lo: std::array::from_fn(|k| if b.lo[k] == root.lo[k] { 0 } else { b.lo[k] }),
                                hi: std::array::from_fn(|k| if b.hi[k] == root.hi[k] { usize::MAX } else { b.hi[k] }),
                            })
                        })
                        .collect();
                    for t in &s.tris[i..j] {
                        if pending.is_empty() {
                            break;
                        }
                        let q = &voxels(t);
                        if (0..3).any(|k| q.hi[k] <= some.lo[k] || q.lo[k] >= some.hi[k]) {
                            continue;
                        }
                        let n = crate::sight::normal(t);
                        pending.retain(|&(c, b)| {
                            if (0..3).any(|k| q.lo[k] >= b.hi[k] || q.hi[k] <= b.lo[k]) {
                                return true;
                            }
                            if !unset(c) {
                                return false;
                            }
                            if reaches(c, t, n) {
                                bits[c * words + word].fetch_or(bit, Ordering::Relaxed);
                                false
                            } else {
                                true
                            }
                        });
                    }
                    None
                })
                .collect();
            let chunks: Vec<(usize, usize)> =
                many.iter().flat_map(|&(i, j)| (i..j).step_by(1024).map(move |a| (a, (a + 1024).min(j)))).collect();
            chunks.par_iter().for_each(|&(a, b)| {
                let mut near = Vec::new();
                let mut last = None;
                for (t, &target) in s.tris[a..b].iter().zip(&s.target[a..b]) {
                    let q = voxels(t);
                    if last == Some(q) || (0..3).any(|k| q.hi[k] <= some.lo[k] || q.lo[k] >= some.hi[k]) {
                        continue;
                    }
                    near.clear();
                    self.cells_in(&q, &mut near);
                    let mut all = true;
                    let n = crate::sight::normal(t);
                    for &c in near.iter().filter(|&&c| changed[c]) {
                        let (word, bit) = (&bits[c * words + target as usize / 64], 1u64 << (target % 64));
                        if word.load(Ordering::Relaxed) & bit != 0 {
                            continue;
                        }
                        if reaches(c, t, n) {
                            word.fetch_or(bit, Ordering::Relaxed);
                        } else {
                            all = false;
                        }
                    }
                    if all {
                        last = Some(q);
                    }
                }
            });
        }
        memo.0 = (0..self.cells.len())
            .filter(|&c| !self.cells[c].solid)
            .map(|c| (self.cells[c].bounds, bits[c * words..][..words].iter().map(|b| b.load(Ordering::Relaxed)).collect()))
            .collect();
        let open: Vec<(usize, WBox)> =
            (0..self.cells.len()).filter(|&c| !self.cells[c].solid).map(|c| (c, self.world_box(g, c))).collect();
        // targets some cell lists
        let listed: Vec<u64> = (0..words)
            .into_par_iter()
            .map(|w| (0..self.cells.len()).fold(0, |m, c| m | bits[c * words + w].load(Ordering::Relaxed)))
            .collect();
        targets.par_iter().enumerate().for_each(|(i, t)| {
            let (word, bit) = (i / 64, 1u64 << (i % 64));
            let add = |c: usize| bits[c * words + word].fetch_or(bit, Ordering::Relaxed);
            if listed[word] & bit != 0 || t.min[0] > t.max[0] {
                return;
            }
            for tol in [margin, 64.0] {
                let g = t.grown(tol);
                let mut hit = open.iter().filter(|(_, b)| b.overlaps(&g)).peekable();
                if hit.peek().is_some() {
                    hit.for_each(|&(c, _)| _ = add(c));
                    return;
                }
            }
            if let Some(&(c, _)) = open.iter().min_by(|a, b| t.gap(&a.1).total_cmp(&t.gap(&b.1))) {
                add(c);
            }
        });
        (0..self.cells.len())
            .into_par_iter()
            .map(|c| {
                let mut out = Vec::new();
                for (w, word) in bits[c * words..][..words].iter().enumerate() {
                    let mut m = word.load(Ordering::Relaxed);
                    while m != 0 {
                        out.push((w * 64) as u32 + m.trailing_zeros());
                        m &= m - 1;
                    }
                }
                out
            })
            .collect()
    }
}

impl Node {
    /// As an array for the GPU: per node its axis (3 for a leaf), its plane (a leaf's cell) and its first child, the
    /// second following it; the root first.
    pub fn flat(&self) -> Vec<[u32; 3]> {
        let mut out = vec![[0; 3]];
        let mut todo = vec![(self, 0)];
        while let Some((n, i)) = todo.pop() {
            out[i] = match n {
                Node::Leaf { cell } => [3, *cell as u32, 0],
                Node::Split { axis, at, children } => {
                    let first = out.len();
                    out.extend([[0; 3]; 2]);
                    todo.extend([(&*children[0], first), (&*children[1], first + 1)]);
                    [*axis as u32, *at as u32, first as u32]
                }
            };
        }
        out
    }
}

/// The tile of tile tree `tiles` (leaves name tiles) holding voxel `v`.
pub fn tile_of(tiles: &Node, v: [usize; 3]) -> usize {
    let mut n = tiles;
    loop {
        match n {
            Node::Leaf { cell } => return *cell,
            Node::Split { axis, at, children } => n = &children[usize::from(v[*axis] >= *at)],
        }
    }
}

/// Each tile's box, by tile index.
pub fn tile_boxes(tiles: &Node, region: VBox) -> Vec<VBox> {
    fn walk(n: &Node, b: VBox, out: &mut Vec<(usize, VBox)>) {
        match n {
            Node::Leaf { cell } => out.push((*cell, b)),
            Node::Split { axis, at, children } => {
                walk(&children[0], b.with(*axis, b.lo[*axis], *at), out);
                walk(&children[1], b.with(*axis, *at, b.hi[*axis]), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(tiles, region, &mut out);
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

/// Halves the tiles in `over` across their longest axis, at the multiple of `step` voxels nearest the middle or, for
/// a tile less than two steps long, at the middle; then numbers the tiles left to right. A gate leads to a cell of its
/// own tile, so a plane with a door of `gates` on it gives way to the nearest without. False if none could be split.
pub fn split_tiles(tiles: &mut Node, region: VBox, over: &[usize], step: usize, gates: &Gates) -> bool {
    fn walk(n: &mut Node, b: VBox, over: &[usize], step: usize, gates: &Gates) -> bool {
        match n {
            Node::Split { axis, at, children } => {
                let (a, s) = (*axis, *at);
                let l = walk(&mut children[0], b.with(a, b.lo[a], s), over, step, gates);
                let h = walk(&mut children[1], b.with(a, s, b.hi[a]), over, step, gates);
                l | h
            }
            Node::Leaf { cell } if over.contains(cell) => {
                let axis = (0..3).max_by_key(|&k| b.extent(k)).expect("three axes");
                let (lo, hi) = (b.lo[axis], b.hi[axis]);
                if hi - lo < 2 {
                    return false;
                }
                let mid = lo + (hi - lo) / 2;
                let aligned = (mid + step / 2) / step * step;
                let at = if aligned > lo && aligned < hi { aligned } else { mid };
                let Some(at) = (lo + 1..hi).filter(|&at| !gates.on(axis, at, &b)).min_by_key(|x| x.abs_diff(at)) else { return false };
                *n = Node::Split {
                    axis,
                    at,
                    children: [Box::new(Node::Leaf { cell: 0 }), Box::new(Node::Leaf { cell: 0 })],
                };
                true
            }
            Node::Leaf { .. } => false,
        }
    }
    fn number(n: &mut Node, next: &mut usize) {
        match n {
            Node::Leaf { cell } => {
                *cell = *next;
                *next += 1;
            }
            Node::Split { children, .. } => {
                number(&mut children[0], next);
                number(&mut children[1], next);
            }
        }
    }
    let split = walk(tiles, region, over, step.max(1), gates);
    number(tiles, &mut 0);
    split
}

/// How [`split_boxes`] cuts.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boxes {
    /// Planes are multiples of this many units of the world.
    pub step: f32,
    /// Longest side in units.
    pub most: f32,
    /// Share of the lines within a connected piece of a box that solid may block.
    pub blocked: f32,
    /// What a clear line a plane parts counts against a blocked one.
    pub clear: f32,
    /// How much of a joined portal may be closed, as [`crate::unions::fused`] has it.
    pub waste: f32,
}

/// Lines tried in each box.
const LINES: usize = 512;

/// Tiles for [`Previs`](crate::previs::Previs) to make one cell of each connected piece of: `region` cut on planes of
/// `by.step` while longer than `by.most`, then where most blocked lines within one piece and fewest clear ones are parted,
/// until few are blocked. What walls keep apart needs no plane.
pub fn split_boxes(sum: &SolidSum, g: &Grid, region: VBox, by: &Boxes, gates: &Gates) -> Node {
    fn lines(sum: &SolidSum, b: &VBox) -> Vec<([usize; 3], [usize; 3], bool)> {
        let size: [usize; 3] = std::array::from_fn(|k| b.extent(k));
        let at = |v: [usize; 3]| -> [usize; 3] { std::array::from_fn(|k| b.lo[k] + v[k]) };
        let rooms = crate::voxel::Free::of(size, |v| !sum.get(at(v)));
        // free voxels with their piece
        let mut free: Vec<([usize; 3], u32)> = Vec::new();
        for r in 0..size[1] * size[2] {
            for i in rooms.first[r]..rooms.first[r + 1] {
                free.extend((rooms.runs[i].0..rooms.runs[i].1).map(|x| (at([x as usize, r % size[1], r / size[1]]), rooms.group[i])));
            }
        }
        free.sort_by_key(|f| f.1);
        let mut out = Vec::new();
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        for piece in free.chunk_by(|a, b| a.1 == b.1) {
            for _ in 0..(LINES * piece.len()).div_ceil(free.len()) {
                let (p, q) = (piece[next(piece.len())].0, piece[next(piece.len())].0);
                let n = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap_or(0);
                let shut = (1..n).any(|i| sum.get(std::array::from_fn(|k| ((p[k] * (n - i) + q[k] * i) + n / 2) / n)));
                out.push((p, q, shut));
            }
        }
        out
    }
    fn walk(sum: &SolidSum, g: &Grid, b: VBox, by: &Boxes, gates: &Gates) -> Node {
        let leaf = Node::Leaf { cell: 0 };
        let solid = sum.count(&b) as usize;
        if solid == b.volume() {
            return leaf;
        }
        let planes = |k: usize, step: f32| {
            (b.lo[k] + 1..b.hi[k]).filter(move |&at| ((g.origin[k] + at as f32 * g.size) / step).fract() == 0.0 && !gates.on(k, at, &b))
        };
        let most = (by.most / g.size) as usize;
        let long = (0..3).filter(|&k| b.extent(k) > most).max_by_key(|&k| b.extent(k));
        let cut = if let Some(k) = long {
            let mid = b.lo[k] + b.extent(k) / 2;
            planes(k, by.most).min_by_key(|at| at.abs_diff(mid)).or_else(|| planes(k, by.step).min_by_key(|at| at.abs_diff(mid))).map(|at| (k, at))
        } else if solid == 0 {
            None
        } else {
            let lines = lines(sum, &b);
            let shut = lines.iter().filter(|l| l.2).count();
            let parted = |k: usize, at: usize| {
                let (mut shut, mut clear) = (0.0, 0.0);
                for (p, q, s) in &lines {
                    if (p[k] < at) != (q[k] < at) {
                        if *s { shut += 1.0 } else { clear += 1.0 }
                    }
                }
                shut - by.clear * clear
            };
            // of the best, the plane on the largest power of two
            (shut as f32 > by.blocked * lines.len() as f32)
                .then(|| {
                    (0..3)
                        .flat_map(|k| planes(k, by.step).map(move |at| (k, at)))
                        .map(|(k, at)| (parted(k, at), planes(k, 2.0 * by.step).any(|p| p == at), k, at))
                        .max_by(|a, b| a.0.total_cmp(&b.0).then((a.1, b.2, b.3).cmp(&(b.1, a.2, a.3))))
                })
                .flatten()
                .map(|c| (c.2, c.3))
        };
        let Some((axis, at)) = cut else { return leaf };
        let (l, h) = rayon::join(
            || walk(sum, g, b.with(axis, b.lo[axis], at), by, gates),
            || walk(sum, g, b.with(axis, at, b.hi[axis]), by, gates),
        );
        Node::Split { axis, at, children: [Box::new(l), Box::new(h)] }
    }
    let mut n = walk(sum, g, region, by, gates);
    split_tiles(&mut n, region, &[], 1, gates);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_are_cut_beside_what_blocks_them_and_not_by_a_wall_that_seals() {
        let g = Grid::new([0.0; 3], [512.0; 3], 32.0);
        let full = VBox { lo: [0; 3], hi: g.dims };
        let by = Boxes { step: 128.0, most: 512.0, blocked: 0.1, clear: 0.25, waste: 1.0 };
        let cuts = |g: &Grid| tile_boxes(&split_boxes(&SolidSum::new(g), g, full, &by, &Gates::default()), full);
        assert_eq!(cuts(&g).len(), 1, "nothing in the way");
        let wall = |door: usize| (0..16).flat_map(move |y| (0..16).map(move |z| [8, y, z])).filter(move |v| v[1] >= door).collect::<Vec<_>>();
        wall(0).into_iter().for_each(|v| g.set(v));
        assert_eq!(cuts(&g).len(), 1, "two rooms, each clear");
        let g = Grid::new([0.0; 3], [512.0; 3], 32.0);
        wall(2).into_iter().for_each(|v| g.set(v));
        let boxes = cuts(&g);
        assert!(boxes.len() > 1, "one room about a wall with a door");
        assert!(boxes.iter().all(|b| (0..3).all(|k| b.lo[k] % 4 == 0 && b.hi[k] % 4 == 0)), "{boxes:?}");
    }

    #[test]
    fn masks_agree_with_voxels() {
        let mut seed = 3u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for density in [2, 4, 6] {
            let g = Grid::new([0.0; 3], [83.0, 19.0, 17.0], 1.0);
            for z in 0..17 {
                for y in 0..19 {
                    for x in 0..83 {
                        if rnd() % 10 < density {
                            g.set([x, y, z]);
                        }
                    }
                }
            }
            let sum = SolidSum::new(&g);
            let mut kinds = [0; 2];
            for _ in 0..400 {
                let lo = [rnd() % 80, rnd() % 16, rnd() % 14];
                let hi = [lo[0] + 1 + rnd() % (83 - lo[0]).min(64), lo[1] + 1 + rnd() % 4, lo[2] + 1 + rnd() % 4];
                let b = VBox { lo, hi: [hi[0], hi[1].min(19), hi[2].min(17)] };
                let one = one_room_runs(&sum, &b);
                assert_eq!(one_room(&sum, &b), one, "{b:?}");
                assert_eq!(interrupted(&sum, &b), interrupted_lines(&sum, &b), "{b:?}");
                let n = (b.lo[2]..b.hi[2]).flat_map(|z| (b.lo[1]..b.hi[1]).flat_map(move |y| (b.lo[0]..b.hi[0]).map(move |x| [x, y, z])));
                assert_eq!(sum.count(&b) as usize, n.filter(|&v| g.get(v)).count(), "{b:?}");
                kinds[usize::from(one)] += 1;
            }
            assert!(kinds.iter().all(|&n| n > 20), "{kinds:?}");
        }
    }

    #[test]
    fn a_flat_tree_finds_the_same_tiles() {
        let leaf = |cell| Box::new(Node::Leaf { cell });
        let right = Box::new(Node::Split { axis: 2, at: 1, children: [leaf(1), leaf(2)] });
        let tree = Node::Split { axis: 0, at: 2, children: [leaf(0), right] };
        let flat = tree.flat();
        for v in (0..4).flat_map(|x| (0..2).flat_map(move |y| (0..3).map(move |z| [x, y, z]))) {
            let mut i = 0;
            while flat[i][0] != 3 {
                let [axis, at, first] = flat[i];
                i = first as usize + usize::from(v[axis as usize] >= at as usize);
            }
            assert_eq!(flat[i][1] as usize, tile_of(&tree, v));
        }
    }

    fn partition(n: usize, cube: Option<(usize, f32)>, solid: impl Fn([usize; 3]) -> bool) -> Partition {
        let g = Grid::new([0.0; 3], [n as f32; 3], 1.0);
        for z in 0..n {
            for y in 0..n {
                for x in 0..n {
                    if solid([x, y, z]) {
                        g.set([x, y, z]);
                    }
                }
            }
        }
        Partition::build(&SolidSum::new(&g), VBox { lo: [0; 3], hi: [n; 3] }, 0, cube)
    }

    #[test]
    fn a_partition_follows_a_tile_split_made_after_it() {
        let mut p = partition(8, None, |v| v[2] < 2 || (v[0] == 5 && v[1] < 4));
        let full = VBox { lo: [0; 3], hi: [8; 3] };
        let mut tiles = Node::Leaf { cell: 0 };
        let volume = |p: &Partition, solid: bool| p.cells.iter().filter(|c| c.solid == solid).map(|c| c.bounds.volume()).sum::<usize>();
        let before = (p.cells.len(), volume(&p, true), volume(&p, false));
        assert!(split_tiles(&mut tiles, full, &[0], 4, &Gates::default()));
        p.conform(&tiles);
        assert!(p.cells.len() > before.0);
        assert_eq!((volume(&p, true), volume(&p, false)), (before.1, before.2));
        let boxes = tile_boxes(&tiles, full);
        for (i, c) in p.cells.iter().enumerate() {
            let t = &boxes[tile_of(&tiles, c.bounds.lo)];
            assert!((0..3).all(|k| t.lo[k] <= c.bounds.lo[k] && c.bounds.hi[k] <= t.hi[k]), "cell {i} leaves its tile");
            assert_eq!(p.cell_at(c.bounds.lo), i);
        }
        assert_eq!(p.tile_roots(&tiles).len(), 2);
    }

    #[test]
    fn a_strip_is_peeled_to_its_free_voxels() {
        // a strip across a wall: the wall's four layers, the outer one opened from outside, then two free voxels
        let g = Grid::new([0.0; 3], [6.0, 1.0, 3.0], 1.0);
        for v in (0..4).flat_map(|x| (0..3).map(move |z| [x, 0, z])) {
            g.set(v);
        }
        g.set([5, 0, 0]);
        let cells = vec![Cell { bounds: VBox { lo: [0; 3], hi: [6, 1, 3] }, solid: false, sealed: false }];
        let mut p = Partition { root: Node::Leaf { cell: 0 }, cells, opened: Default::default(), fresh: Vec::new(), gates: Default::default() };
        p.peel(&SolidSum::new(&g));
        let open: Vec<VBox> = p.cells.iter().filter(|c| !c.solid).map(|c| c.bounds).collect();
        assert_eq!(open.len(), 1);
        assert_eq!((open[0].lo, open[0].hi), ([4, 0, 0], [6, 1, 3]));
        assert_eq!(p.cells.iter().filter(|c| c.solid).map(|c| c.bounds.volume()).sum::<usize>(), 12);
    }

    #[test]
    fn a_slab_with_a_wall_across_it_is_cut_at_the_wall() {
        // a slab one voxel thick along x with a wall across it at x 5..7, as a diagonal wall leaves in each layer
        let slab = |solid: &dyn Fn([usize; 3]) -> bool| {
            let g = Grid::new([0.0; 3], [12.0, 1.0, 6.0], 1.0);
            let full = VBox { lo: [0; 3], hi: [12, 1, 6] };
            for v in (0..12).flat_map(|x| (0..6).map(move |z| [x, 0, z])).filter(|&v| solid(v)) {
                g.set(v);
            }
            let cells = vec![Cell { bounds: full, solid: false, sealed: false }];
            let mut p = Partition { root: Node::Leaf { cell: 0 }, cells, opened: Default::default(), fresh: Vec::new(), gates: Default::default() };
            p.cut_blocked(&SolidSum::new(&g), 0.05);
            p
        };
        let p = slab(&|v| (5..7).contains(&v[0]));
        let ends: Vec<[usize; 2]> = p.cells.iter().map(|c| [c.bounds.lo[0], c.bounds.hi[0]]).collect();
        assert!(ends.len() > 1 && ends.iter().all(|e| e[0] >= 5 || e[1] <= 7), "free on both sides of the wall: {ends:?}");
        // a floor under the whole slab stands between no two openings
        assert_eq!(slab(&|v| v[2] == 0).cells.len(), 1);
        // a wall whose near layer could hold a camera keeps a free layer with it
        let p = slab(&|v| v[0] == 6 && v[2] < 3);
        assert!(p.cells.iter().all(|c| c.solid || c.bounds.extent(0) > 1), "{:?}", p.cells.iter().map(|c| c.bounds).collect::<Vec<_>>());
    }

    #[test]
    fn a_long_cell_is_halved_across_and_never_at_a_surface() {
        // a corridor along x between walls at y 0 and 3, with a low barrier across it at x 11
        let whole = |solid: &dyn Fn([usize; 3]) -> bool| {
            let g = Grid::new([0.0; 3], [16.0, 4.0, 4.0], 1.0);
            let full = VBox { lo: [0; 3], hi: [16, 4, 4] };
            for v in (0..16).flat_map(|x| (0..4).flat_map(move |y| (0..4).map(move |z| [x, y, z]))).filter(|&v| solid(v)) {
                g.set(v);
            }
            let cells = vec![Cell { bounds: full, solid: false, sealed: false }];
            let mut p = Partition { root: Node::Leaf { cell: 0 }, cells, opened: Default::default(), fresh: Vec::new(), gates: Default::default() };
            p.halve_long(&SolidSum::new(&g), 4);
            p
        };
        let p = whole(&|v| v[1] == 0 || v[1] == 3 || (v[0] == 11 && v[2] < 2));
        let ends: Vec<[usize; 2]> = p.cells.iter().map(|c| [c.bounds.lo[0], c.bounds.hi[0]]).collect();
        assert!(p.cells.iter().all(|c| !c.solid) && p.cells.len() >= 5, "{ends:?}");
        assert!(ends.iter().all(|e| e[1] - e[0] <= 5 && !e.contains(&11) && !e.contains(&12)), "{ends:?}");
        assert_eq!(p.cells.iter().map(|c| c.bounds.volume()).sum::<usize>(), 16 * 4 * 4);
        for (i, c) in p.cells.iter().enumerate() {
            assert_eq!(p.cell_at(c.bounds.lo), i);
        }
        assert_eq!(whole(&|_| false).cells.len(), 1);
    }

    #[test]
    fn a_slope_is_cut_into_cubes_not_layers() {
        let slope = |v: [usize; 3]| v[2] < v[0] / 2 + 2;
        let thin = |p: &Partition| p.cells.iter().filter(|c| !c.solid && (0..3).any(|k| c.bounds.extent(k) <= 2)).count();
        let (layers, cubes) = (partition(16, None, slope), partition(16, Some((4, 0.0)), slope));
        assert!(thin(&layers) > 0);
        assert_eq!(thin(&cubes), 0);
        assert!(cubes.cells.iter().all(|c| c.solid || (0..3).all(|k| c.bounds.extent(k) >= 4)));
    }

    #[test]
    fn a_wall_with_a_doorway_still_parts_its_two_sides() {
        // a wall two thick across x at 7..9 with a doorway
        let wall = |v: [usize; 3]| (7..9).contains(&v[0]) && !((6..9).contains(&v[1]) && v[2] < 6);
        let p = partition(16, Some((4, 0.0)), wall);
        let (a, b) = (p.cell_at([6, 2, 2]), p.cell_at([9, 2, 2]));
        assert!(a != b && !p.cells[a].solid && !p.cells[b].solid);
        // the wall is a cell of its own, open for the doorway
        let w = p.cell_at([7, 2, 2]);
        assert!(w != a && w != b && p.cells[w].bounds.extent(0) == 2);
    }

    #[test]
    fn a_post_is_let_stand_in_a_cell_where_a_wall_is_not() {
        let post = |v: [usize; 3]| v[0] == 3 && v[1] == 3;
        let wall = |v: [usize; 3]| v[0] == 3 && !(v[1] == 3 && v[2] == 3);
        assert!(partition(8, Some((8, 0.0)), post).cells.len() > 1);
        assert_eq!(partition(8, Some((8, 0.25)), post).cells.len(), 1);
        assert!(partition(8, Some((8, 0.25)), wall).cells.len() > 1);
    }

    fn mask(rows: &[&str]) -> Vec<Option<usize>> {
        rows.iter().flat_map(|r| r.chars().map(|c| c.to_digit(10).map(|d| d as usize))).collect()
    }

    #[test]
    fn openings_grow_to_their_box_inside_a_square_only() {
        // two squares of 4 side by side: a staircase in the left one, one entry in the right one
        let mut m = mask(&["1.......", "11......", "111....1", "........"]);
        bound(&mut m, 8, 4, [0, 0], 4);
        assert_eq!(m, mask(&["111.....", "111.....", "111....1", "........"]));
    }

    #[test]
    fn another_neighbour_keeps_its_entries_and_squares_follow_the_grid() {
        // the mask starts at 2, so the first square is two wide
        let mut m = mask(&["1.2..2", "..1...", "1....2"]);
        bound(&mut m, 6, 3, [2, 0], 4);
        assert_eq!(m, mask(&["1.2222", "1.1222", "1.2222"]));
    }
}
