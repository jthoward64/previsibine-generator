// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells: a kd partition of the voxel grid whose split planes follow walls, so a wall is a shared cell boundary with
//! no portal across it, and portals: the open parts of each shared boundary.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::sight::{Geometry, NONE};
use crate::voxel::Grid;

/// Voxel index box, `lo` inclusive, `hi` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

    fn with(&self, k: usize, lo: usize, hi: usize) -> Self {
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
}

impl SolidSum {
    pub fn new(g: &Grid) -> Self {
        let d = g.dims.map(|n| n + 1);
        let (row, plane) = (d[0], d[0] * d[1]);
        let mut sum = vec![0u32; plane * d[2]];
        // separable: running sums along x per row, then y per plane, then z
        sum.par_chunks_mut(row).enumerate().for_each(|(r, out)| {
            let (y, z) = (r % d[1], r / d[1]);
            if y == 0 || z == 0 {
                return;
            }
            let mut acc = 0;
            for (x, o) in out[1..].iter_mut().enumerate() {
                acc += u32::from(g.get([x, y - 1, z - 1]));
                *o = acc;
            }
        });
        sum.par_chunks_mut(plane).for_each(|p| {
            for y in 1..d[1] {
                let (prev, cur) = p.split_at_mut(y * row);
                for (c, a) in cur[..row].iter_mut().zip(&prev[(y - 1) * row..]) {
                    *c += a;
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
        Self { dims: d, sum }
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
}

impl Partition {
    /// Splits `region` until at most `speck` solid voxels are left inside a cell, away from its outer voxel layer.
    /// Specks left inside are treated as open, which only adds visibility.
    pub fn build(sum: &SolidSum, region: VBox, speck: u32) -> Self {
        let mut cells = Vec::new();
        let root = split(sum, region, speck, &mut cells);
        Self { root, cells, opened: Default::default(), fresh: Vec::new() }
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
        Self { root: walk(tiles, &mut roots), cells, opened: Default::default(), fresh: Vec::new() }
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

    /// Opens voxel faces, and solid cells for sight lines only.
    pub fn open(&mut self, faces: impl IntoIterator<Item = crate::repair::Face>, solid: impl IntoIterator<Item = u32>) {
        for f in faces {
            if self.opened.insert(f) {
                self.fresh.push(f);
            }
        }
        for c in solid {
            let c = &mut self.cells[c as usize];
            (c.solid, c.sealed) = (false, true);
        }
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

fn interior(b: &VBox) -> VBox {
    VBox { lo: b.lo.map(|v| v + 1), hi: std::array::from_fn(|k| b.hi[k].saturating_sub(1).max(b.lo[k] + 1)) }
}

fn split(sum: &SolidSum, b: VBox, speck: u32, cells: &mut Vec<Cell>) -> Node {
    let solid = sum.count(&b);
    let inner = interior(&b);
    let leaf = solid == 0
        || (0..3).any(|k| b.extent(k) <= 2)
        || sum.count(&inner) <= speck
        || solid as usize == b.volume();
    if leaf {
        cells.push(Cell { bounds: b, solid: solid as usize == b.volume() && solid > 0, sealed: false });
        return Node::Leaf { cell: cells.len() - 1 };
    }
    // the plane whose two adjacent layers hold the most solid per unit of area, walls first
    let mut best = (0.0f64, 0, 0);
    for k in 0..3 {
        let area = (b.volume() / b.extent(k)) as f64;
        for at in b.lo[k] + 1..b.hi[k] {
            let layers = b.with(k, at - 1, at + 1);
            let score = f64::from(sum.count(&layers)) / area;
            if score > best.0 {
                best = (score, k, at);
            }
        }
    }
    let (_, axis, at) = best;
    let children =
        [split(sum, b.with(axis, b.lo[axis], at), speck, cells), split(sum, b.with(axis, at, b.hi[axis]), speck, cells)];
    Node::Split { axis, at, children: children.map(Box::new) }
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
        (0..self.cells.len()).into_par_iter().flat_map_iter(|ci| self.portals_from(g, ci)).collect()
    }

    /// The portals [`Partition::portals`] reports from cell `ci`: those on its high faces.
    pub fn portals_from(&self, g: &Grid, ci: usize) -> Vec<Portal> {
        self.walk_portals(g, ci, &self.across(g, ci))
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
    fn walk_portals(&self, g: &Grid, ci: usize, across: &[Vec<usize>; 3]) -> Vec<Portal> {
        let b = self.cells[ci].bounds;
        let mut out = Vec::new();
        for (k, across) in across.iter().enumerate().filter(|(_, a)| !a.is_empty()) {
            let p = b.hi[k];
            let (u, w) = ((k + 1) % 3, (k + 2) % 3);
            let (nu, nw) = (b.extent(u), b.extent(w));
            // open[(i, j)] holds the neighbour across, or None where closed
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
                            open[i - b.lo[u] + nu * (j - b.lo[w])] = Some(nb);
                        }
                    }
                }
            }
            rects(&mut open, nu, nw, |nb, (i0, j0), (i1, j1)| {
                out.push(Portal {
                    cells: [ci, nb],
                    axis: k,
                    at: p,
                    lo: [b.lo[u] + i0, b.lo[w] + j0],
                    hi: [b.lo[u] + i1, b.lo[w] + j1],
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

/// What triangles listed in each open cell [`Partition::lists`] was last given, by bounds, for one grid, targets and
/// margin.
#[derive(Default)]
pub struct ListMemo(HashMap<VBox, Vec<u64>>);

/// [`Partition::portals_from`] of the cells of the last partition it was given, by bounds, for one grid.
#[derive(Default)]
pub struct PortalMemo(HashMap<VBox, Walked>);

impl Partition {
    /// [`Partition::portals_from`] of every cell. A cell whose bounds, solidity and open neighbours across its high
    /// faces are as in `memo`, and none of whose faces were opened since, gets the portals it had; `memo` then holds
    /// these cells.
    pub fn portals_memo(&mut self, g: &Grid, memo: &mut PortalMemo) -> Vec<Vec<Portal>> {
        let fresh = std::mem::take(&mut self.fresh);
        let dirty: std::collections::HashSet<usize> =
            fresh.iter().map(|(_, v)| self.cell_at(v.map(|c| c as usize))).collect();
        let walked: Vec<Walked> = (0..self.cells.len())
            .into_par_iter()
            .map(|ci| {
                let c = &self.cells[ci];
                let near = self.across(g, ci);
                let across = near.each_ref().map(|a| a.iter().map(|&nb| self.cells[nb].bounds).collect::<Vec<_>>());
                let kept = memo.0.get(&c.bounds).filter(|w| !dirty.contains(&ci) && w.solid == c.solid && w.across == across);
                kept.cloned().unwrap_or_else(|| Walked {
                    solid: c.solid,
                    portals: self
                        .walk_portals(g, ci, &near)
                        .into_iter()
                        .map(|p| (self.cells[p.cells[1]].bounds, p))
                        .collect(),
                    across,
                })
            })
            .collect();
        let index: HashMap<VBox, usize> = self.cells.iter().enumerate().map(|(i, c)| (c.bounds, i)).collect();
        let out = walked
            .iter()
            .enumerate()
            .map(|(ci, w)| w.portals.iter().map(|&(nb, p)| Portal { cells: [ci, index[&nb]], ..p }).collect())
            .collect();
        memo.0 = self.cells.iter().map(|c| c.bounds).zip(walked).collect();
        out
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
    /// and faces some of. A target without any there is listed by its box: in the open cells within `margin`, else within 64, else in
    /// the nearest one, so no target goes unlisted. Open cells `memo` holds keep what triangles listed there; it then
    /// holds these cells.
    pub fn lists(
        &self,
        g: &Grid,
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
        for (s, fixed) in shapes.iter().filter(|_| changed.contains(&true)).flat_map(|s| s.surfaces().map(|x| (x, &s.fixed))) {
            s.tris.par_chunks(1024).zip(s.target.par_chunks(1024)).for_each(|(tris, owners)| {
                let mut near = Vec::new();
                let mut last = None;
                for (t, &target) in tris.iter().zip(owners).filter(|(_, o)| **o != NONE && fixed[**o as usize]) {
                    let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]) - margin);
                    let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]) + margin);
                    let at = |k: usize, v: f32| ((v - g.origin[k]) / g.size).floor().clamp(0.0, (g.dims[k] - 1) as f32) as usize;
                    let q = VBox { lo: std::array::from_fn(|k| at(k, lo[k])), hi: std::array::from_fn(|k| at(k, hi[k]) + 1) };
                    if last == Some((q, target)) || (0..3).any(|k| q.hi[k] <= some.lo[k] || q.lo[k] >= some.hi[k]) {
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
                        let b = self.world_box(g, c);
                        // the corner furthest to the front
                        let front = |k: usize| if n[k] > 0.0 { b.max[k] } else { b.min[k] };
                        let faces = (0..3).map(|k| n[k] * (front(k) - t[0][k])).sum::<f32>() > 0.0;
                        let b = b.grown(margin);
                        let half: [f32; 3] = std::array::from_fn(|k| (b.max[k] - b.min[k]) / 2.0);
                        if faces && crate::voxel::tri_box_overlap(std::array::from_fn(|k| b.min[k] + half[k]), half, t) {
                            word.fetch_or(bit, Ordering::Relaxed);
                        } else {
                            all = false;
                        }
                    }
                    if all {
                        last = Some((q, target));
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
        targets.par_iter().enumerate().for_each(|(i, t)| {
            let (word, bit) = (i / 64, 1u64 << (i % 64));
            let add = |c: usize| bits[c * words + word].fetch_or(bit, Ordering::Relaxed);
            if (0..self.cells.len()).any(|c| bits[c * words + word].load(Ordering::Relaxed) & bit != 0) {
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
                let set = |t: &u32| bits[c * words + *t as usize / 64].load(Ordering::Relaxed) >> (t % 64) & 1 != 0;
                (0..targets.len() as u32).filter(set).collect()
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
/// a tile less than two steps long, at the middle; then numbers the tiles left to right. False if none could be split.
pub fn split_tiles(tiles: &mut Node, region: VBox, over: &[usize], step: usize) -> bool {
    fn walk(n: &mut Node, b: VBox, over: &[usize], step: usize) -> bool {
        match n {
            Node::Split { axis, at, children } => {
                let (a, s) = (*axis, *at);
                let l = walk(&mut children[0], b.with(a, b.lo[a], s), over, step);
                let h = walk(&mut children[1], b.with(a, s, b.hi[a]), over, step);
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
    let split = walk(tiles, region, over, step.max(1));
    number(tiles, &mut 0);
    split
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
