// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tome from fine voxels and geometry alone, with no sample eyes: a voxel any occluder touches is solid, cells are the
//! connected free voxels of each cube of a lattice, joined while nothing they hide from each other is lost, and a portal is
//! where free voxels of two cells touch. The runtime grows portals by the voxel ([`uvd::TileSpec::block_scale`]), which
//! gives back what touched voxels take off an opening.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use uvd::{CellRef, CellSpec, FaceSpec, KdTree, LocatorTree, TileSpec};

use crate::cells::{VBox, WBox};
use crate::scene::Tri;
use crate::sight::{Geometry, NONE};
use crate::voxel::{Free, Grid, tri_box_overlap};

#[derive(Debug, Clone, Copy)]
pub struct Fine {
    /// Voxel edge, the smallest hole.
    pub voxel: f32,
    /// Share of a voxel face that must be covered for it to be solid, 0 for any touch, see [`Grid::rasterise`].
    pub cover: f32,
    /// Two cells of a tile are joined while what that shows is under this many units squared: the lesser of the areas of
    /// their ways out, by the share of lines between those that solid voxels block.
    pub hides: f32,
    /// The same for cells of two tiles made one.
    pub hides_far: f32,
    /// How much of a joined portal may be closed, see [`crate::unions::fused`].
    pub waste: f32,
    /// Cells a tile may hold.
    pub cap: usize,
    /// Longest side of a tile.
    pub tile: f32,
    /// Free pieces of fewer voxels than this are made solid.
    pub crumb: u32,
    /// Voxels past its own a target in solid ones is looked for free ones in.
    pub reach: usize,
    /// Cells of a tile for the solid voxels between two of its cells no opening joins there; 0 for none.
    pub skins: usize,
    /// What a target listed in a joined cell for the first time counts, in units squared.
    pub list: f32,
}

/// Voxels along a cube, and cubes along the least tile.
const CUBE: usize = 8;
const STEP: usize = 4;
const RAYS: usize = 48;
const SOLID: u32 = u32::MAX;
/// Past the tome's sides.
const OUTSIDE: u32 = u32::MAX - 1;
/// Portals a cell may have before joining stops: the game draws nothing from some views of cells with hundreds.
const MOST_FACES: usize = 120;

/// Where free voxels of two pieces, or of one and the tome's side, touch on the high side of `cube` along `axis`; on its low
/// side for `low`, which only the tome's side is on.
#[derive(Clone, Copy)]
struct Contact {
    a: u32,
    b: u32,
    axis: u8,
    low: bool,
    cube: [u16; 3],
    /// By the next axis, then by the one after it times [`CUBE`].
    mask: u64,
}

impl Contact {
    fn area(&self) -> u32 {
        self.mask.count_ones()
    }

    fn plane(&self) -> usize {
        (usize::from(self.cube[usize::from(self.axis)]) + usize::from(!self.low)) * CUBE
    }

    /// Voxel bounds on the two axes after its own.
    fn rect(&self) -> [[usize; 2]; 2] {
        let k = usize::from(self.axis);
        let row = self.mask.to_le_bytes().iter().fold(0u8, |r, b| r | b);
        let rows = self.mask.trailing_zeros() as usize / CUBE..8 - self.mask.leading_zeros() as usize / CUBE;
        let o = [(k + 1) % 3, (k + 2) % 3].map(|k| usize::from(self.cube[k]) * CUBE);
        [[o[0] + row.trailing_zeros() as usize, o[0] + 8 - row.leading_zeros() as usize], [o[1] + rows.start, o[1] + rows.end]]
    }

    /// The voxel at its `n`th open face, on `a`'s side.
    fn voxel(&self, n: u32) -> [usize; 3] {
        let mut m = self.mask;
        for _ in 0..n {
            m &= m - 1;
        }
        let (bit, k) = (m.trailing_zeros() as usize, usize::from(self.axis));
        let mut v = self.cube.map(|c| usize::from(c) * CUBE);
        v[(k + 1) % 3] += bit % CUBE;
        v[(k + 2) % 3] += bit / CUBE;
        v[k] += if self.low { 0 } else { CUBE - 1 };
        v
    }
}

enum Cube {
    One(u32),
    Many(Box<[u32; CUBE * CUBE * CUBE]>),
}

/// The pieces of free space in each cube.
struct Pieces {
    /// In cubes.
    dims: [usize; 3],
    cubes: Vec<Cube>,
    count: usize,
}

impl Pieces {
    fn new(g: &Grid) -> Self {
        let dims = g.dims.map(|d| d / CUBE);
        let made: Vec<(Cube, u32)> = (0..dims.iter().product::<usize>())
            .into_par_iter()
            .map(|c| {
                let o = [c % dims[0], c / dims[0] % dims[1], c / dims[0] / dims[1]].map(|c| c * CUBE);
                let at = |i: usize| [i % CUBE, i / CUBE % CUBE, i / CUBE / CUBE];
                let mut l = Box::new([SOLID; CUBE * CUBE * CUBE]);
                let free: Vec<bool> = (0..l.len()).map(|i| { let v = at(i); !g.get(std::array::from_fn(|k| o[k] + v[k])) }).collect();
                let (mut n, mut todo) = (0, Vec::new());
                for s in 0..l.len() {
                    if !free[s] || l[s] != SOLID {
                        continue;
                    }
                    l[s] = n;
                    todo.push(s);
                    while let Some(i) = todo.pop() {
                        let v = at(i);
                        for (k, step) in [1, CUBE, CUBE * CUBE].into_iter().enumerate() {
                            for j in [(v[k] > 0).then(|| i - step), (v[k] + 1 < CUBE).then(|| i + step)].into_iter().flatten() {
                                if free[j] && l[j] == SOLID {
                                    l[j] = n;
                                    todo.push(j);
                                }
                            }
                        }
                    }
                    n += 1;
                }
                if n == 0 || free.iter().all(|&f| f) { (Cube::One(l[0]), n) } else { (Cube::Many(l), n) }
            })
            .collect();
        let mut count = 0;
        let cubes = made
            .into_iter()
            .map(|(mut c, n)| {
                match &mut c {
                    Cube::One(l) if *l != SOLID => *l += count,
                    Cube::One(_) => {}
                    Cube::Many(l) => l.iter_mut().filter(|l| **l != SOLID).for_each(|l| *l += count),
                }
                count += n;
                c
            })
            .collect();
        Self { dims, cubes, count: count as usize }
    }

    fn cube(&self, c: [usize; 3]) -> &Cube {
        &self.cubes[c[0] + self.dims[0] * (c[1] + self.dims[1] * c[2])]
    }

    fn at(&self, v: [usize; 3]) -> u32 {
        match self.cube(v.map(|v| v / CUBE)) {
            Cube::One(l) => *l,
            Cube::Many(l) => l[v[0] % CUBE + CUBE * (v[1] % CUBE + CUBE * (v[2] % CUBE))],
        }
    }

    fn contacts(&self) -> Vec<Contact> {
        (0..self.cubes.len())
            .into_par_iter()
            .flat_map_iter(|i| {
                let c = [i % self.dims[0], i / self.dims[0] % self.dims[1], i / self.dims[0] / self.dims[1]];
                let mut out: Vec<Contact> = Vec::new();
                for (k, low) in [(0, false), (1, false), (2, false), (0, true), (1, true), (2, true)] {
                    let edge = if low { c[k] == 0 } else { c[k] + 1 == self.dims[k] };
                    if low && !edge {
                        continue;
                    }
                    let from = out.len();
                    let mut other = c;
                    other[k] += usize::from(!low);
                    let there = (!edge).then(|| self.cube(other));
                    let label = |c: &Cube, v: [usize; 3]| match c {
                        Cube::One(l) => *l,
                        Cube::Many(l) => l[v[0] + CUBE * (v[1] + CUBE * v[2])],
                    };
                    let here = self.cube(c);
                    if matches!(here, Cube::One(SOLID)) || matches!(there, Some(Cube::One(SOLID))) {
                        continue;
                    }
                    for bit in 0..CUBE * CUBE {
                        let mut v = [0; 3];
                        v[k] = if low { 0 } else { CUBE - 1 };
                        v[(k + 1) % 3] = bit % CUBE;
                        v[(k + 2) % 3] = bit / CUBE;
                        let a = label(here, v);
                        v[k] = 0;
                        let b = there.map_or(OUTSIDE, |t| label(t, v));
                        if a == SOLID || b == SOLID {
                            continue;
                        }
                        match out[from..].iter_mut().find(|c| (c.a, c.b) == (a, b)) {
                            Some(c) => c.mask |= 1 << bit,
                            None => out.push(Contact { a, b, axis: k as u8, low, cube: c.map(|c| c as u16), mask: 1 << bit }),
                        }
                    }
                }
                out
            })
            .collect()
    }
}

fn noise(i: u64) -> u64 {
    let mut z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ z >> 31
}

fn blocked(g: &Grid, p: [usize; 3], q: [usize; 3]) -> bool {
    let n = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap_or(0);
    (1..n).any(|i| g.get(std::array::from_fn(|k| (p[k] * (n - i) + q[k] * i + n / 2) / n)))
}

/// Some pieces as one cell.
#[derive(Clone, Default)]
struct Group {
    pieces: Vec<u32>,
    /// Those with anything but itself.
    contacts: Vec<u32>,
    bounds: Option<VBox>,
    volume: usize,
    targets: Vec<u32>,
}

fn around(a: &VBox, b: &VBox) -> VBox {
    VBox { lo: std::array::from_fn(|k| a.lo[k].min(b.lo[k])), hi: std::array::from_fn(|k| a.hi[k].max(b.hi[k])) }
}

struct Joining<'a> {
    g: &'a Grid,
    contacts: &'a [Contact],
    /// Per piece, its group's place among those being joined, then its cell.
    of: &'a [AtomicU32],
    s: &'a Fine,
}

#[derive(PartialEq)]
struct Way {
    cost: f32,
    /// How much of the box of both they leave.
    left: f32,
    pair: [u32; 2],
    made: [u32; 2],
}

impl Eq for Way {}

impl PartialOrd for Way {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Way {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then(o.left.total_cmp(&self.left)).then_with(|| o.pair.cmp(&self.pair))
    }
}

impl Joining<'_> {
    /// The group across contact `c` from group `i`, if among those of the box `b` in voxels.
    fn across(&self, c: &Contact, b: &VBox, i: u32) -> Option<u32> {
        let k = usize::from(c.axis);
        if c.b == OUTSIDE || c.plane() <= b.lo[k] || c.plane() >= b.hi[k] {
            return None;
        }
        let (x, y) = (self.of[c.a as usize].load(Relaxed), self.of[c.b as usize].load(Relaxed));
        Some(if x == i { y } else { x })
    }

    fn cost(&self, x: &Group, y: &Group, i: u32, j: u32, b: &VBox) -> f32 {
        let ways = |g: &Group, own: u32, other: u32| {
            let mut n = 0;
            let v: Vec<(u32, u32)> = g
                .contacts
                .iter()
                .filter(|&&c| self.across(&self.contacts[c as usize], b, own) != Some(other))
                .map(|&c| { n += self.contacts[c as usize].area(); (n, c) })
                .collect();
            (v, n)
        };
        let ((p, n), (q, m)) = (ways(x, i, j), ways(y, j, i));
        let unit = self.g.size * self.g.size;
        let more = if self.s.list > 0.0 {
            let both = x.targets.iter().filter(|t| y.targets.binary_search(t).is_ok()).count();
            (x.targets.len() + y.targets.len() - 2 * both) as f32 * self.s.list
        } else { 0.0 };
        if n == 0 || m == 0 {
            return more;
        }
        let pick = |v: &[(u32, u32)], n: u32, r: u64| {
            let at = (r % u64::from(n)) as u32;
            let w = v.partition_point(|w| w.0 <= at);
            self.contacts[v[w].1 as usize].voxel(at - if w == 0 { 0 } else { v[w - 1].0 })
        };
        let seed = u64::from(x.pieces[0]) << 32 | u64::from(y.pieces[0]);
        let shut = (0..RAYS as u64).filter(|r| blocked(self.g, pick(&p, n, noise(seed ^ r << 20)), pick(&q, m, noise(seed ^ r << 20 ^ 1 << 19)))).count();
        shut as f32 / RAYS as f32 * n.min(m) as f32 * unit + more
    }

    /// Joins groups of the box `b`, the least costly pair first, until each costs more than `hides` and `cap` are left.
    fn join(&self, mut groups: Vec<Group>, b: &VBox, hides: f32, cap: usize) -> Vec<Group> {
        for (i, g) in groups.iter().enumerate() {
            g.pieces.iter().for_each(|&p| self.of[p as usize].store(i as u32, Relaxed));
        }
        let mut made = vec![0u32; groups.len()];
        let mut alive = groups.len();
        let beside = |groups: &[Group], i: u32| {
            let mut n: Vec<u32> = groups[i as usize].contacts.iter().filter_map(|&c| self.across(&self.contacts[c as usize], b, i)).filter(|&j| j != i).collect();
            n.sort_unstable();
            n.dedup();
            n
        };
        let way = |groups: &[Group], made: &[u32], i: u32, j: u32| {
            let (i, j) = (i.min(j), i.max(j));
            let (x, y) = (&groups[i as usize], &groups[j as usize]);
            let whole = around(&x.bounds.expect("a piece"), &y.bounds.expect("a piece")).volume();
            Way { cost: self.cost(x, y, i, j, b), left: 1.0 - (x.volume + y.volume) as f32 / whole as f32, pair: [i, j], made: [made[i as usize], made[j as usize]] }
        };
        let mut ways = BinaryHeap::new();
        for i in 0..groups.len() as u32 {
            ways.extend(beside(&groups, i).into_iter().filter(|&j| j > i).map(|j| way(&groups, &made, i, j)));
        }
        while let Some(w) = ways.pop() {
            let [i, j] = w.pair;
            if w.made != [made[i as usize], made[j as usize]] {
                continue;
            }
            if w.cost > hides && alive <= cap {
                break;
            }
            let y = std::mem::take(&mut groups[j as usize]);
            y.pieces.iter().for_each(|&p| self.of[p as usize].store(i, Relaxed));
            let x = &mut groups[i as usize];
            x.pieces.extend(&y.pieces);
            x.contacts.extend(&y.contacts);
            x.contacts.retain(|&c| {
                let c = &self.contacts[c as usize];
                c.b == OUTSIDE || self.across(c, b, i) != Some(i)
            });
            x.bounds = x.bounds.zip(y.bounds).map(|(a, b)| around(&a, &b));
            x.volume += y.volume;
            if self.s.list > 0.0 {
                x.targets.extend(&y.targets);
                x.targets.sort_unstable();
                x.targets.dedup();
            }
            made[i as usize] += 1;
            made[j as usize] = u32::MAX;
            alive -= 1;
            if alive > cap || self.planes(&groups[i as usize]) <= MOST_FACES {
                ways.extend(beside(&groups, i).into_iter().map(|j| way(&groups, &made, i, j)));
            }
        }
        groups.retain(|g| !g.pieces.is_empty());
        groups
    }

    /// No fewer than the faces it gets.
    fn planes(&self, g: &Group) -> usize {
        let mut v: Vec<(u32, u8, usize)> = g.contacts.iter().map(|&c| {
            let c = &self.contacts[c as usize];
            let (a, b) = (self.of[c.a as usize].load(Relaxed), if c.b == OUTSIDE { OUTSIDE } else { self.of[c.b as usize].load(Relaxed) });
            (a.wrapping_mul(31).wrapping_add(b), c.axis, c.plane())
        }).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    }
}

enum Tiles {
    Leaf(VBox, Vec<Group>),
    Split(usize, usize, [Box<Tiles>; 2]),
}

impl Tiles {
    fn build(j: &Joining, first: &mut dyn FnMut(&VBox) -> Vec<Group>, b: VBox) -> Self {
        let step = CUBE * STEP;
        let k = (0..3).max_by_key(|&k| (b.extent(k), k)).expect("three axes");
        if b.extent(k) <= step {
            return Self::Leaf(b, first(&b));
        }
        let at = b.lo[k] + (b.extent(k) / step).div_ceil(2) * step;
        let l = Box::new(Self::build(j, first, b.with(k, b.lo[k], at)));
        Self::Split(k, at, [l, Box::new(Self::build(j, first, b.with(k, at, b.hi[k])))])
    }

    fn joined(self, j: &Joining) -> Self {
        match self {
            Self::Leaf(b, g) => {
                let g = j.join(g, &b, j.s.hides, j.s.cap);
                Self::Leaf(b, g)
            }
            Self::Split(k, at, [l, h]) => {
                let (l, h) = rayon::join(|| l.joined(j), || h.joined(j));
                let (Self::Leaf(a, x), Self::Leaf(b, y)) = (&l, &h) else { return Self::Split(k, at, [Box::new(l), Box::new(h)]) };
                let whole = around(a, b);
                if (0..3).any(|k| whole.extent(k) as f32 * j.g.size > j.s.tile) || x.len() + y.len() > 2 * j.s.cap {
                    return Self::Split(k, at, [Box::new(l), Box::new(h)]);
                }
                let g = j.join(x.iter().chain(y).cloned().collect(), &whole, j.s.hides_far, usize::MAX);
                if g.len() <= j.s.cap { Self::Leaf(whole, g) } else { Self::Split(k, at, [Box::new(l), Box::new(h)]) }
            }
        }
    }

    fn number(self, g: &Grid, out: &mut Vec<(VBox, Vec<Group>)>) -> KdTree<u32> {
        match self {
            Self::Leaf(b, groups) => {
                out.push((b, groups));
                KdTree::Leaf(out.len() as u32 - 1)
            }
            Self::Split(k, at, [l, h]) => {
                let lo = Box::new(l.number(g, out));
                KdTree::Split { axis: k as u8, pos: g.origin[k] + at as f32 * g.size, lo, hi: Box::new(h.number(g, out)) }
            }
        }
    }
}

/// Per target, the pieces of free space it can be seen from: those of free voxels it is in, and of the nearest ones in front
/// of it where it is in solid ones.
fn seen_from(g: &Grid, p: &Pieces, targets: &[WBox], shapes: Option<&Geometry>, reach: usize) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![Vec::new(); targets.len()];
    let at = |k: usize, v: f32| (((v - g.origin[k]) / g.size).max(0.0) as usize).min(g.dims[k] - 1);
    let of = |t: &Tri, seen: &mut FxHashSet<u32>, last: &mut FxHashSet<([usize; 3], [i8; 3])>| {
        let n = crate::sight::normal(t);
        let lo: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].min(t[1][k]).min(t[2][k]) - 0.01));
        let hi: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].max(t[1][k]).max(t[2][k]) + 0.01));
        let way = n.map(|n| (n * 4.0).round() as i8);
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let v = [x, y, z];
                    if last.contains(&(v, way)) {
                        continue;
                    }
                    let (a, b) = g.voxel_box(v);
                    let c: [f32; 3] = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
                    if !tri_box_overlap(c, [g.size / 2.0 + 0.01; 3], t) {
                        continue;
                    }
                    last.insert((v, way));
                    let l = p.at(v);
                    if l != SOLID {
                        seen.insert(l);
                        continue;
                    }
                    for r in 1..=reach {
                        let mut found = false;
                        let (lo, hi): ([usize; 3], [usize; 3]) = (v.map(|v| v.saturating_sub(r)), std::array::from_fn(|k| (v[k] + r).min(g.dims[k] - 1)));
                        for z in lo[2]..=hi[2] {
                            for y in lo[1]..=hi[1] {
                                for x in lo[0]..=hi[0] {
                                    let l = p.at([x, y, z]);
                                    if l == SOLID || seen.contains(&l) && found {
                                        continue;
                                    }
                                    let (a, b) = g.voxel_box([x, y, z]);
                                    // its corner furthest to the front
                                    if (0..3).map(|k| n[k] * (if n[k] > 0.0 { b[k] } else { a[k] } - t[0][k])).sum::<f32>() > 0.0 {
                                        seen.insert(l);
                                        found = true;
                                    }
                                }
                            }
                        }
                        if found {
                            break;
                        }
                    }
                }
            }
        }
    };
    if let Some(shapes) = shapes {
        let mut runs: Vec<(u32, &[Tri])> = Vec::new();
        for s in shapes.surfaces() {
            let mut i = 0;
            while i < s.target.len() {
                let o = s.target[i];
                let j = i + s.target[i..].iter().take_while(|&&x| x == o).count();
                if o != NONE && shapes.fixed[o as usize] {
                    runs.extend(s.tris[i..j].chunks(2048).map(|t| (o, t)));
                }
                i = j;
            }
        }
        let found: Vec<(u32, Vec<u32>)> = runs
            .par_iter()
            .map(|&(o, tris)| {
                let (mut seen, mut last) = Default::default();
                tris.iter().for_each(|t| of(t, &mut seen, &mut last));
                (o, seen.into_iter().collect())
            })
            .collect();
        for (o, f) in found {
            out[o as usize].extend(f);
        }
    }
    out.par_iter_mut().zip(targets).filter(|(o, t)| o.is_empty() && t.min[0] <= t.max[0]).for_each(|(o, t)| {
        let mut margin = g.size;
        while o.is_empty() && margin < 1e6 {
            let lo: [usize; 3] = std::array::from_fn(|k| at(k, t.min[k] - margin));
            let hi: [usize; 3] = std::array::from_fn(|k| at(k, t.max[k] + margin));
            let mut seen = FxHashSet::default();
            for z in lo[2] / CUBE..=hi[2] / CUBE {
                for y in lo[1] / CUBE..=hi[1] / CUBE {
                    for x in lo[0] / CUBE..=hi[0] / CUBE {
                        match p.cube([x, y, z]) {
                            Cube::One(l) => _ = seen.insert(*l),
                            Cube::Many(l) => seen.extend(l.iter().enumerate().filter_map(|(i, &l)| {
                                let v = [x * CUBE + i % CUBE, y * CUBE + i / CUBE % CUBE, z * CUBE + i / CUBE / CUBE];
                                (0..3).all(|k| (lo[k]..=hi[k]).contains(&v[k])).then_some(l)
                            })),
                        }
                    }
                }
            }
            seen.remove(&SOLID);
            *o = seen.into_iter().collect();
            margin *= 4.0;
        }
    });
    out.par_iter_mut().for_each(|o| {
        o.sort_unstable();
        o.dedup();
    });
    out
}

/// The cells of a box by voxel, solid voxels near free ones named with them.
struct Named {
    b: VBox,
    at: Vec<u32>,
}

const ANY: u32 = u32::MAX;

impl Named {
    fn tree(&self, g: &Grid, b: VBox) -> LocatorTree {
        fn walk(n: &Named, g: &Grid, b: VBox) -> Result<LocatorTree, u32> {
            let k = (0..3).max_by_key(|&k| (b.extent(k), k)).expect("three axes");
            if b.extent(k) == 1 {
                return Err(n.at[n.index(b.lo)]);
            }
            let at = b.lo[k] + b.extent(k).div_ceil(2);
            let (l, h) = (walk(n, g, b.with(k, b.lo[k], at)), walk(n, g, b.with(k, at, b.hi[k])));
            let (l, h) = match (l, h) {
                (Err(x), Err(y)) if x == y || y == ANY => return Err(x),
                (Err(ANY), Err(y)) => return Err(y),
                (l, h) => (l, h),
            };
            let leaf = |l: Result<LocatorTree, u32>| l.unwrap_or_else(|c| KdTree::Leaf((c != ANY).then_some(c)));
            Ok(KdTree::Split { axis: k as u8, pos: g.origin[k] + at as f32 * g.size, lo: Box::new(leaf(l)), hi: Box::new(leaf(h)) })
        }
        walk(self, g, b).unwrap_or_else(|c| KdTree::Leaf((c != ANY).then_some(c)))
    }

    fn index(&self, v: [usize; 3]) -> usize {
        v[0] - self.b.lo[0] + self.b.extent(0) * (v[1] - self.b.lo[1] + self.b.extent(1) * (v[2] - self.b.lo[2]))
    }
}

pub struct Scene<'a> {
    pub region: WBox,
    pub ground: &'a [crate::voxel::Heightfield],
    pub ground_depth: usize,
    /// See [`Grid::fill_enclosed`].
    pub enclosed: bool,
    pub targets: &'a [WBox],
    pub shapes: Option<&'a Geometry>,
}

/// Gives `spec` its box, tile tree and tiles.
pub fn build(spec: &mut uvd::TomeSpec, tris: &[Tri], scene: &Scene, s: &Fine, gpu: Option<&crate::gpu::Gpu>) -> Vec<(&'static str, std::time::Duration)> {
    let mut stages = Vec::new();
    let mut t = std::time::Instant::now();
    let mut lap = |name: &'static str| {
        stages.push((name, t.elapsed()));
        t = std::time::Instant::now();
    };
    let tile = s.voxel * (CUBE * STEP) as f32;
    let lo = scene.region.min.map(|v| (v / tile).floor() * tile);
    let hi = scene.region.max.map(|v| (v / tile).ceil() * tile);
    let g = Grid::new(lo, hi, s.voxel);
    g.rasterise(tris, s.cover, gpu);
    g.fill_below(scene.ground, scene.ground_depth);
    if scene.enclosed {
        g.fill_enclosed();
    }
    if s.crumb > 0 {
        let free = Free::of(g.dims, |v| !g.get(v));
        let mut n = vec![0u32; free.runs.len()];
        free.runs.iter().zip(&free.group).for_each(|(r, &o)| n[o as usize] += r.1 - r.0);
        (0..g.dims[1] * g.dims[2]).into_par_iter().for_each(|r| {
            for i in (free.first[r]..free.first[r + 1]).filter(|&i| n[free.group[i] as usize] < s.crumb) {
                (free.runs[i].0..free.runs[i].1).for_each(|x| g.set([x as usize, r % g.dims[1], r / g.dims[1]]));
            }
        });
    }
    lap("voxels");
    let pieces = Pieces::new(&g);
    let contacts = pieces.contacts();
    lap("pieces");
    let listed = seen_from(&g, &pieces, scene.targets, scene.shapes, s.reach);
    lap("lists");

    let mut groups: Vec<Group> = (0..pieces.count as u32).map(|p| Group { pieces: vec![p], ..Default::default() }).collect();
    for (i, c) in contacts.iter().enumerate() {
        groups[c.a as usize].contacts.push(i as u32);
        if c.b != OUTSIDE {
            groups[c.b as usize].contacts.push(i as u32);
        }
    }
    if s.list > 0.0 {
        for (t, l) in listed.iter().enumerate() {
            l.iter().for_each(|&p| groups[p as usize].targets.push(t as u32));
        }
    }
    let of: Vec<AtomicU32> = (0..pieces.count).map(|_| AtomicU32::new(0)).collect();
    let joining = Joining { g: &g, contacts: &contacts, of: &of, s };
    let mut first = |b: &VBox| {
        let mut out: Vec<Group> = Vec::new();
        for z in b.lo[2] / CUBE..b.hi[2] / CUBE {
            for y in b.lo[1] / CUBE..b.hi[1] / CUBE {
                for x in b.lo[0] / CUBE..b.hi[0] / CUBE {
                    let o = [x, y, z].map(|c| c * CUBE);
                    match pieces.cube([x, y, z]) {
                        Cube::One(SOLID) => {}
                        Cube::One(l) => {
                            let g = &mut groups[*l as usize];
                            g.bounds = Some(VBox { lo: o, hi: o.map(|o| o + CUBE) });
                            g.volume = CUBE * CUBE * CUBE;
                            out.push(std::mem::take(g));
                        }
                        Cube::Many(l) => {
                            let least = l.iter().copied().min().expect("voxels");
                            let from = out.len();
                            for (i, &l) in l.iter().enumerate().filter(|(_, l)| **l != SOLID) {
                                let n = from + (l - least) as usize;
                                while out.len() <= n {
                                    out.push(std::mem::take(&mut groups[least as usize + out.len() - from]));
                                }
                                let lo = [o[0] + i % CUBE, o[1] + i / CUBE % CUBE, o[2] + i / CUBE / CUBE];
                                let v = VBox { lo, hi: lo.map(|v| v + 1) };
                                out[n].bounds = Some(out[n].bounds.map_or(v, |b| around(&b, &v)));
                                out[n].volume += 1;
                            }
                        }
                    }
                }
            }
        }
        out
    };
    let tree = Tiles::build(&joining, &mut first, VBox { lo: [0; 3], hi: g.dims });
    let tree = tree.joined(&joining);
    let mut tiles = Vec::new();
    spec.tree = tree.number(&g, &mut tiles);
    lap("join");

    // cells on the tome's sides first: face trees name them in 7 bits
    let mut first = Vec::with_capacity(tiles.len());
    let mut cells = 0u32;
    let mut at: Vec<CellRef> = Vec::new();
    for (t, (_, groups)) in tiles.iter_mut().enumerate() {
        groups.sort_by_key(|g| !g.contacts.iter().any(|&c| contacts[c as usize].b == OUTSIDE));
        first.push(cells);
        for (i, g) in groups.iter().enumerate() {
            g.pieces.iter().for_each(|&p| of[p as usize].store(cells + i as u32, Relaxed));
            at.push(CellRef { tile: t as u32, cell: i as u16 });
        }
        cells += groups.len() as u32;
    }
    let cell = |piece: u32| of[piece as usize].load(Relaxed);
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); cells as usize];
    for (t, l) in listed.iter().enumerate() {
        let mut c: Vec<u32> = l.iter().map(|&p| cell(p)).collect();
        c.sort_unstable();
        c.dedup();
        c.into_iter().for_each(|c| lists[c as usize].push(t as u32));
    }
    let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
    let face = |k: usize, side: bool, plane: usize, r: [[usize; 2]; 2], neighbour| FaceSpec {
        axis: k as u8,
        side: u8::from(side),
        neighbour,
        plane: w(k, plane),
        rect: std::array::from_fn(|i| (w((k + 1 + i) % 3, r[i][0]), w((k + 1 + i) % 3, r[i][1]))),
        gate: None,
    };
    let joined = |mut r: Vec<FaceSpec>| {
        crate::unions::fused(&mut r, s.waste);
        if r.len() > MOST_FACES {
            crate::unions::fused(&mut r, 1.0);
        }
        r
    };
    spec.tiles = tiles
        .par_iter()
        .zip(&first)
        .map(|((b, groups), &first)| {
            let mut out: Vec<CellSpec> = groups
                .iter()
                .enumerate()
                .map(|(i, group)| {
                    let own = first + i as u32;
                    let v = group.bounds.expect("a piece");
                    let faces = group.contacts.iter().map(|&c| {
                        let c = &contacts[c as usize];
                        let low = c.b != OUTSIDE && cell(c.a) != own;
                        let to = (c.b != OUTSIDE).then(|| at[cell(if low { c.a } else { c.b }) as usize]);
                        face(usize::from(c.axis), !low && !c.low, c.plane(), c.rect(), to)
                    });
                    CellSpec { min: std::array::from_fn(|k| w(k, v.lo[k])), max: std::array::from_fn(|k| w(k, v.hi[k])), faces: joined(faces.collect()), targets: lists[own as usize].clone() }
                })
                .collect();
            let mut named = Named { b: *b, at: vec![ANY; b.volume()] };
            let mut near: FxHashMap<Vec<u32>, (VBox, BTreeMap<(u32, usize, bool, usize), [[usize; 2]; 2]>, Vec<usize>)> = FxHashMap::default();
            for z in b.lo[2]..b.hi[2] {
                for y in b.lo[1]..b.hi[1] {
                    for x in b.lo[0]..b.hi[0] {
                        let v = [x, y, z];
                        let i = named.index(v);
                        let l = pieces.at(v);
                        if l != SOLID {
                            named.at[i] = cell(l) - first;
                            continue;
                        }
                        // the cells about it, by how near and how often
                        let (lo, hi): ([usize; 3], [usize; 3]) = (v.map(|v| v.saturating_sub(1)), std::array::from_fn(|k| (v[k] + 1).min(g.dims[k] - 1)));
                        let mut beside: [(u32, u32, bool); 27] = [(ANY, 0, false); 27];
                        let mut n = 0;
                        for z in lo[2]..=hi[2] {
                            for y in lo[1]..=hi[1] {
                                for x in lo[0]..=hi[0] {
                                    let l = pieces.at([x, y, z]);
                                    if l == SOLID {
                                        continue;
                                    }
                                    let off = x.abs_diff(v[0]) + y.abs_diff(v[1]) + z.abs_diff(v[2]);
                                    let c = cell(l);
                                    let e = match beside[..n].iter().position(|e| e.0 == c) {
                                        Some(e) => e,
                                        None => { n += 1; n - 1 }
                                    };
                                    beside[e] = (c, beside[e].1 + [0, 16, 4, 1][off], beside[e].2 || off == 1);
                                }
                            }
                        }
                        let own = |c: u32| c >= first && c < first + groups.len() as u32;
                        if let Some(c) = beside[..n].iter().filter(|e| own(e.0)).max_by_key(|e| (e.1, e.0)) {
                            named.at[i] = c.0 - first;
                        }
                        let mut faced: Vec<u32> = beside[..n].iter().filter(|e| e.2).map(|e| e.0).collect();
                        if s.skins == 0 || faced.len() < 2 || !parted(&pieces, v, lo, hi, &cell) {
                            continue;
                        }
                        faced.sort_unstable();
                        let one = VBox { lo: v, hi: v.map(|v| v + 1) };
                        let e = near.entry(faced).or_insert((one, BTreeMap::new(), Vec::new()));
                        e.0 = around(&e.0, &one);
                        e.2.push(i);
                        for (k, side) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
                            let mut u = v;
                            u[k] = if side { v[k] + 1 } else { v[k].wrapping_sub(1) };
                            if u[k] >= g.dims[k] || pieces.at(u) == SOLID {
                                continue;
                            }
                            let (p, q) = (v[(k + 1) % 3], v[(k + 2) % 3]);
                            let r = e.1.entry((cell(pieces.at(u)), k, side, v[k] + usize::from(side))).or_insert([[p, p + 1], [q, q + 1]]);
                            *r = [[r[0][0].min(p), r[0][1].max(p + 1)], [r[1][0].min(q), r[1][1].max(q + 1)]];
                        }
                    }
                }
            }
            // solid voxels two from free ones, then the rest of the way
            for _ in 0..2 {
                let was = named.at.clone();
                for (i, n) in named.at.iter_mut().enumerate().filter(|(_, n)| **n == ANY) {
                    let e = [b.extent(0), b.extent(1), b.extent(2)];
                    let v = [i % e[0], i / e[0] % e[1], i / e[0] / e[1]];
                    let step = [1, e[0], e[0] * e[1]];
                    *n = (0..3)
                        .flat_map(|k| [(v[k] > 0).then(|| was[i - step[k]]), (v[k] + 1 < e[k]).then(|| was[i + step[k]])])
                        .flatten()
                        .find(|&c| c != ANY)
                        .unwrap_or(ANY);
                }
            }
            let mut near: Vec<_> = near.into_iter().collect();
            near.sort_by(|a, b| b.1.2.len().cmp(&a.1.2.len()).then_with(|| a.0.cmp(&b.0)));
            let slots = s.skins.min(near.len());
            let mut merged: Vec<(VBox, Vec<FaceSpec>, Vec<u32>)> = Vec::new();
            for (n, (to, (v, exits, voxels))) in near.into_iter().enumerate() {
                let faces = exits.into_iter().map(|((c, k, side, plane), r)| face(k, side, plane, r, Some(at[c as usize])));
                let targets = to.iter().flat_map(|&c| lists[c as usize].iter().copied());
                if n < slots {
                    merged.push((v, faces.collect(), targets.collect()));
                } else {
                    let m = &mut merged[n % slots];
                    m.0 = around(&m.0, &v);
                    m.1.extend(faces);
                    m.2.extend(targets);
                }
                voxels.into_iter().for_each(|i| named.at[i] = (out.len() + n % slots) as u32);
            }
            for (v, mut faces, mut targets) in merged {
                crate::unions::fused(&mut faces, 1.0);
                targets.sort_unstable();
                targets.dedup();
                out.push(CellSpec { min: std::array::from_fn(|k| w(k, v.lo[k])), max: std::array::from_fn(|k| w(k, v.hi[k])), faces, targets });
            }
            if out.is_empty() {
                out.push(CellSpec { min: std::array::from_fn(|k| w(k, b.lo[k])), max: std::array::from_fn(|k| w(k, b.hi[k])), faces: Vec::new(), targets: Vec::new() });
            }
            TileSpec { cells: out, locator: named.tree(&g, *b), block_scale: s.voxel }
        })
        .collect();
    spec.aabb = uvd::Aabb { min: g.origin, max: std::array::from_fn(|k| w(k, g.dims[k])) };
    lap("cells");
    stages
}

/// Whether the free voxels of `lo..=hi` about the solid voxel `v` that lie on its faces are of cells not joined to each other
/// inside it.
fn parted(p: &Pieces, v: [usize; 3], lo: [usize; 3], hi: [usize; 3], cell: &impl Fn(u32) -> u32) -> bool {
    let mut reached = [false; 27];
    let index = |u: [usize; 3]| u[0] + 1 - v[0] + 3 * (u[1] + 1 - v[1] + 3 * (u[2] + 1 - v[2]));
    let mut groups: Vec<FxHashSet<u32>> = Vec::new();
    for (k, side) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
        let mut s = v;
        s[k] = if side { v[k] + 1 } else { v[k].wrapping_sub(1) };
        if s[k] < lo[k] || s[k] > hi[k] || p.at(s) == SOLID || reached[index(s)] {
            continue;
        }
        let (mut todo, mut own) = (vec![s], FxHashSet::default());
        reached[index(s)] = true;
        while let Some(u) = todo.pop() {
            own.insert(cell(p.at(u)));
            for k in 0..3 {
                for w in [u[k].checked_sub(1), Some(u[k] + 1)].into_iter().flatten().filter(|w| (lo[k]..=hi[k]).contains(w)) {
                    let mut n = u;
                    n[k] = w;
                    if n != v && p.at(n) != SOLID && !reached[index(n)] {
                        reached[index(n)] = true;
                        todo.push(n);
                    }
                }
            }
        }
        groups.push(own);
    }
    (1..groups.len()).any(|i| groups[i] != groups[0])
}
