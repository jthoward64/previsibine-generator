// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cells of a tome that is already there, as the free space each one is, and which of them a triangle reaches.

use std::collections::{HashMap, HashSet};
use std::io;

use rayon::prelude::*;
use uvd::{Aabb, Block, BlockTree, LeafValue, Tome};

use crate::generate::Drawn;
use crate::scene::Tri;
use crate::voxel::tri_box_overlap;

/// The blocks of a tome, with the locator of each leaf tile's.
pub struct Space<'a> {
    pub blocks: Vec<Block<'a>>,
    trees: Vec<Option<(BlockTree<'a>, Vec<u32>)>>,
    /// The first cell of each block, counted over the tome.
    pub first: Vec<usize>,
}

/// What reaches a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
    pub cell: usize,
    /// Its front is turned to some of the cell.
    pub facing: bool,
}

fn grown(b: &Aabb, m: f32) -> Aabb {
    Aabb { min: b.min.map(|v| v - m), max: b.max.map(|v| v + m) }
}

fn bounds(t: &Tri) -> Aabb {
    Aabb {
        min: std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k])),
        max: std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k])),
    }
}

fn touch(a: &Aabb, b: &Aabb) -> bool {
    (0..3).all(|k| a.min[k] <= b.max[k] && a.max[k] >= b.min[k])
}

/// Whether `t` crosses `b`.
fn tri_in(b: &Aabb, t: &Tri) -> bool {
    let half: [f32; 3] = std::array::from_fn(|k| (b.max[k] - b.min[k]) / 2.0);
    tri_box_overlap(std::array::from_fn(|k| b.min[k] + half[k]), half, t)
}

/// Whether some of `b` lies before the front of `t`.
fn faces(b: &Aabb, t: &Tri) -> bool {
    let n = crate::sight::normal(t);
    (0..3).map(|k| n[k] * (if n[k] > 0.0 { b.max[k] } else { b.min[k] } - t[0][k])).sum::<f32>() > 0.0
}

thread_local! {
    /// Whether [`Space::reached`] cuts triangles to each free piece and BSP half.
    pub static EXACT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The part of convex `poly` where `n . p + d <= 0`.
fn cut(poly: &[[f32; 3]], n: [f32; 3], d: f32) -> Vec<[f32; 3]> {
    let s = |p: &[f32; 3]| n[0] * p[0] + n[1] * p[1] + n[2] * p[2] + d;
    let mut out = Vec::with_capacity(poly.len() + 1);
    for (i, p) in poly.iter().enumerate() {
        let q = &poly[(i + 1) % poly.len()];
        let (a, b) = (s(p), s(q));
        if a <= 0.0 {
            out.push(*p);
        }
        if (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0) {
            let t = a / (a - b);
            out.push(std::array::from_fn(|k| p[k] + (q[k] - p[k]) * t));
        }
    }
    out
}

impl<'a> Space<'a> {
    pub fn new(tome: &Tome<'a>) -> io::Result<Self> {
        let blocks = tome.blocks()?;
        let trees = blocks.iter().map(|b| Ok(b.tree()?.map(|t| (t.shape.internal_prefix(), t)).map(|(p, t)| (t, p)))).collect::<io::Result<_>>()?;
        let mut first = Vec::with_capacity(blocks.len());
        let mut n = 0;
        for b in &blocks {
            first.push(n);
            n += b.nodes.len();
        }
        Ok(Self { blocks, trees, first })
    }

    pub fn cells(&self) -> usize {
        self.blocks.iter().map(|b| b.nodes.len()).sum()
    }

    /// Whether block `b` is a leaf tile's, with a locator.
    pub fn leaf(&self, b: usize) -> bool {
        self.trees[b].is_some()
    }

    /// Every free piece of the locators within `q`: its region and the leaf's value, with the block.
    fn pieces(&self, q: &Aabb, mut f: impl FnMut(usize, &Aabb, LeafValue)) {
        for (bi, (b, tree)) in self.blocks.iter().zip(&self.trees).enumerate() {
            let Some((tree, prefix)) = tree else { continue };
            if !touch(&b.aabb, q) {
                continue;
            }
            let mut stack = vec![(0usize, b.aabb)];
            while let Some((i, r)) = stack.pop() {
                let axis = tree.shape.code(i) as usize;
                if axis == uvd::LEAF as usize {
                    let v = tree.classify(tree.leaves[i - prefix[i] as usize]);
                    if v != LeafValue::Solid {
                        f(bi, &r, v);
                    }
                    continue;
                }
                let s = tree.palette.get(i).map_or((r.min[axis] + r.max[axis]) / 2.0, |v| v.get());
                let child = 2 * prefix[i] as usize + 1;
                if q.min[axis] <= s {
                    let mut lo = r;
                    lo.max[axis] = s;
                    stack.push((child, lo));
                }
                if q.max[axis] >= s {
                    let mut hi = r;
                    hi.min[axis] = s;
                    stack.push((child + 1, hi));
                }
            }
        }
    }

    /// The cells under BSP node `root` of block `b` that points at signed distances within `m` of `lo..hi` of each
    /// plane may be in.
    fn bsp(&self, b: usize, root: u32, m: f32, span: &impl Fn([f32; 3], f32) -> (f32, f32), f: &mut impl FnMut(u32)) {
        let block = &self.blocks[b];
        let mut stack = vec![root as usize];
        let mut steps = 0;
        while let Some(i) = stack.pop() {
            steps += 1;
            let (Some(node), true) = (block.bsp.get(i), steps <= 4 * block.bsp.len() + 4) else { continue };
            let Some(plane) = block.planes.get(node.plane.get() as usize) else { continue };
            let (lo, hi) = span(plane.normal.map(|v| v.get()), plane.d.get());
            let flags = node.flags.get();
            if lo < m {
                match flags & 0x4000 != 0 {
                    true => f(u32::from(node.left.get())),
                    false => stack.push(node.left.get() as usize),
                }
            }
            if hi >= -m {
                match flags & 0x8000 != 0 {
                    true => f(u32::from(node.right.get())),
                    false => stack.push(node.right.get() as usize),
                }
            }
        }
    }

    /// As [`Self::bsp`] for a polygon, cut by each plane on the way down: a cell is reached only by the part that is on its side
    /// of every plane above it.
    fn bsp_cut(&self, b: usize, root: u32, m: f32, poly: &[[f32; 3]], depth: usize, f: &mut impl FnMut(u32)) {
        let block = &self.blocks[b];
        let (Some(node), true) = (block.bsp.get(root as usize), depth < 64) else { return };
        let Some(plane) = block.planes.get(node.plane.get() as usize) else { return };
        let (n, d) = (plane.normal.map(|v| v.get()), plane.d.get());
        let flags = node.flags.get();
        for (leaf, next, sign) in [(flags & 0x4000 != 0, node.left.get(), 1.0f32), (flags & 0x8000 != 0, node.right.get(), -1.0)] {
            // the half with sign * distance under m
            let part = cut(poly, n.map(|v| v * sign), d * sign - m);
            if part.is_empty() {
                continue;
            }
            match leaf {
                true => f(u32::from(next)),
                false => self.bsp_cut(b, u32::from(next), m, &part, depth + 1, f),
            }
        }
    }

    /// The leaf tiles' cells with free space within `margin` of `t`. With `exact`, by the part of `t` within the margin of
    /// each free piece alone.
    pub fn reached(&self, t: &Tri, margin: f32, mut f: impl FnMut(Reach)) {
        let exact = EXACT.with(|e| e.get());
        let span = |n: [f32; 3], d: f32| {
            let s = t.map(|v| n[0] * v[0] + n[1] * v[1] + n[2] * v[2] + d);
            (s[0].min(s[1]).min(s[2]), s[0].max(s[1]).max(s[2]))
        };
        self.pieces(&grown(&bounds(t), margin), |b, r, v| {
            if !tri_in(&grown(r, margin), t) {
                return;
            }
            let facing = faces(r, t);
            match v {
                LeafValue::Cell(c) => f(Reach { cell: self.first[b] + c as usize, facing }),
                LeafValue::Bsp(root) if exact => {
                    let g = grown(r, margin);
                    let mut poly = t.to_vec();
                    for k in 0..3 {
                        let mut n = [0.0; 3];
                        n[k] = 1.0;
                        poly = cut(&poly, n, -g.max[k]);
                        n[k] = -1.0;
                        poly = cut(&poly, n, g.min[k]);
                    }
                    if !poly.is_empty() {
                        self.bsp_cut(b, root, margin, &poly, 0, &mut |c| f(Reach { cell: self.first[b] + c as usize, facing }));
                    }
                }
                LeafValue::Bsp(root) => self.bsp(b, root, margin, &span, &mut |c| f(Reach { cell: self.first[b] + c as usize, facing })),
                LeafValue::Solid => {}
            }
        });
    }

    /// The leaf tiles' cells with free space within `margin` of `q`.
    pub fn boxed(&self, q: &Aabb, margin: f32, mut f: impl FnMut(usize)) {
        let span = |n: [f32; 3], d: f32| {
            let (mut lo, mut hi) = (d, d);
            for k in 0..3 {
                let (a, b) = (n[k] * q.min[k], n[k] * q.max[k]);
                lo += a.min(b);
                hi += a.max(b);
            }
            (lo, hi)
        };
        let g = grown(q, margin);
        self.pieces(&g, |b, r, v| {
            if !touch(r, &g) {
                return;
            }
            match v {
                LeafValue::Cell(c) => f(self.first[b] + c as usize),
                LeafValue::Bsp(root) => self.bsp(b, root, margin, &span, &mut |c| f(self.first[b] + c as usize)),
                LeafValue::Solid => {}
            }
        });
    }

    /// The leaf tile's cell holding `p`, none in solid space or outside the tome.
    pub fn cell_at(&self, p: [f32; 3]) -> Option<usize> {
        for (bi, (b, tree)) in self.blocks.iter().zip(&self.trees).enumerate() {
            let Some((tree, prefix)) = tree else { continue };
            if !(0..3).all(|k| p[k] >= b.aabb.min[k] && p[k] < b.aabb.max[k]) {
                continue;
            }
            let (_, ord, _) = tree.shape.descend(b.aabb, p, prefix, uvd::palette_split(tree.palette));
            return match tree.classify(tree.leaves[ord]) {
                LeafValue::Cell(c) => Some(self.first[bi] + c as usize),
                LeafValue::Bsp(root) => b.resolve_bsp(root, p).ok().map(|c| self.first[bi] + c as usize),
                LeafValue::Solid => None,
            };
        }
        None
    }

    /// The cells first met going up to `reach` out from the front of `t`, from spots on it at most `STEP` apart.
    pub fn fronted(&self, t: &Tri, reach: f32, mut f: impl FnMut(usize)) {
        const SPOTS: f32 = 32.0;
        const STEP: f32 = 4.0;
        let n = crate::sight::normal(t);
        let len = n.iter().map(|c| c * c).sum::<f32>().sqrt();
        if len <= 0.0 {
            return;
        }
        let n = n.map(|c| c / len);
        let side = |a: usize, b: usize| (0..3).map(|k| (t[a][k] - t[b][k]).powi(2)).sum::<f32>().sqrt();
        let m = ((side(0, 1).max(side(1, 2)).max(side(2, 0)) / SPOTS).ceil() as usize).clamp(1, 64);
        for i in 0..=m {
            for j in 0..=m - i {
                // pulled in from the edges, which lie on other surfaces
                let (u, v) = ((i as f32 + 0.25) / (m as f32 + 0.75), (j as f32 + 0.25) / (m as f32 + 0.75));
                let p: [f32; 3] = std::array::from_fn(|k| t[0][k] + u * (t[1][k] - t[0][k]) + v * (t[2][k] - t[0][k]));
                let mut d = STEP / 4.0;
                while d <= reach {
                    if let Some(c) = self.cell_at(std::array::from_fn(|k| p[k] + d * n[k])) {
                        f(c);
                        break;
                    }
                    d += STEP;
                }
            }
        }
    }

    /// The box of cell `c` of the tome.
    pub fn cell_box(&self, c: usize) -> Aabb {
        let b = self.first.partition_point(|&f| f <= c) - 1;
        self.blocks[b].node_box(c - self.first[b])
    }
}

/// How targets are listed in the cells of a tome that is kept.
#[derive(Debug, Clone, Copy)]
pub struct Rule {
    /// A target that stays put is in a cell when a triangle of it is within this of the cell's free space.
    pub margin: f32,
    /// One that can move, or draws nothing known, when its box is.
    pub loose: f32,
    /// And one that stays put is in the cell first met within this of the front of a triangle, through space no cell has.
    pub reach: f32,
}

/// The lists `rule` gives the cells of `tome` for `targets`, laid out as [`Tome::cell_lists`]. A cell of a block above
/// the leaf tiles lists what the leaf cells under it do; where the tome does not say which those are, a leaf cell is
/// under the cell whose box holds its own and whose list held the most of its list.
pub fn lists(tome: &Tome, targets: &[Drawn], rule: Rule) -> io::Result<Vec<Vec<Vec<u32>>>> {
    let space = Space::new(tome)?;
    let boxes: Vec<Aabb> = (0..space.cells()).map(|c| space.cell_box(c)).collect();
    let leaf: Vec<usize> = (0..space.blocks.len()).filter(|&b| space.leaf(b)).flat_map(|b| space.first[b]..space.first[b] + space.blocks[b].nodes.len()).collect();
    let per: Vec<Vec<usize>> = targets
        .par_iter()
        .map(|d| {
            if d.shadow {
                return Vec::new();
            }
            let mut cells = HashSet::new();
            if d.fixed && !d.tris.is_empty() {
                for t in &d.tris {
                    space.reached(t, rule.margin, |r| {
                        cells.insert(r.cell);
                    });
                    if rule.reach > 0.0 {
                        space.fronted(t, rule.reach, |c| {
                            cells.insert(c);
                        });
                    }
                }
            } else {
                space.boxed(&d.target.aabb, rule.loose, |c| {
                    cells.insert(c);
                });
            }
            if cells.is_empty() {
                let b = &d.target.aabb;
                let gap = |c: &Aabb| (0..3).map(|k| (c.min[k] - b.max[k]).max(b.min[k] - c.max[k]).max(0.0).powi(2)).sum::<f32>();
                cells.extend(leaf.iter().copied().min_by(|&x, &y| gap(&boxes[x]).total_cmp(&gap(&boxes[y]))));
            }
            cells.into_iter().collect()
        })
        .collect();
    let mut flat: Vec<Vec<u32>> = vec![Vec::new(); space.cells()];
    for (t, cells) in per.iter().enumerate() {
        cells.iter().for_each(|&c| flat[c].push(t as u32));
    }
    let old = tome.cell_lists()?;
    for a in tome.above()? {
        let first = space.first[a.block];
        for c in 0..space.blocks[a.block].nodes.len() {
            let own = flat[first + c].clone();
            for (j, &ab) in a.blocks.iter().enumerate() {
                let known = a.cells.get(c).and_then(|r| r.get(j)).map(|&k| k as usize);
                let guess = || {
                    let was: HashSet<u32> = old[a.block][c].iter().copied().collect();
                    let b = &boxes[first + c];
                    (0..space.blocks[ab].nodes.len())
                        .filter_map(|k| {
                            let kb = &boxes[space.first[ab] + k];
                            let inside = (0..3).all(|x| kb.min[x] <= b.min[x] + 1.0 && kb.max[x] >= b.max[x] - 1.0);
                            let share = old[ab][k].iter().filter(|t| was.contains(t)).count();
                            inside.then_some((share, -(0..3).map(|x| kb.max[x] - kb.min[x]).product::<f32>(), k))
                        })
                        .max_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)))
                        .map(|x| x.2)
                };
                if let Some(k) = known.filter(|&k| k < space.blocks[ab].nodes.len()).or_else(guess) {
                    flat[space.first[ab] + k].extend(&own);
                }
            }
        }
    }
    let mut flat = flat.into_iter().map(|mut l| {
        l.sort_unstable();
        l.dedup();
        l
    });
    Ok(space.blocks.iter().map(|b| flat.by_ref().take(b.nodes.len()).collect()).collect())
}

/// `shipped`, a tome of the cell that `targets` are of, with them in place of its own targets and listed by `rule`:
/// tiles, cells, portals and locators stay. A target keeps the distance limit the tome had for its id.
pub fn retarget(shipped: &[u8], mut targets: Vec<Drawn>, rule: Rule) -> io::Result<Vec<u8>> {
    let tome = Tome::parse(shipped)?;
    let ids = tome.target_ids()?;
    let limits = tome.target_cull_distances()?;
    let at: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, id)| (id.get(), i)).collect();
    // in the tome's order, where lists are runs
    targets.sort_by_key(|d| at.get(&d.target.id).copied().unwrap_or(usize::MAX));
    for d in &mut targets {
        d.target.cull_distance = at.get(&d.target.id).and_then(|&i| limits[i]);
    }
    let lists = lists(&tome, &targets, rule)?;
    let table: Vec<uvd::Target> = targets.iter().map(|d| d.target.clone()).collect();
    tome.retarget(&table, &lists)
}
