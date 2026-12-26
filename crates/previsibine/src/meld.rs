// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells joined, and portals made one, where the runtime's own walk gets cheaper: views from the sample eyes are flooded
//! through the tome as the game does it, 64 x 64 pixels each, and a join is taken when what it saves them is more than what
//! the pixels it lets through cost, followed to where they end. Coverage and lists only ever grow, so nothing is hidden.

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use uvd::{CellRef, FaceSpec, KdTree, TileSpec, TomeSpec};

use crate::unions::{fused, group};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meld {
    /// Views the costs are summed over.
    pub views: usize,
    /// What a target drawn costs, in ns of query.
    pub draw: f32,
    /// Longest side of a joined cell's box.
    pub side: f32,
    /// Most cells a tile may hold for two to become one.
    pub cap: usize,
    pub rounds: usize,
    /// Whether what is connected within a tile is first tried as one cell.
    pub whole: bool,
    /// Whether coarse blocks join cells by the views from far off too, see [`Far`].
    pub far: bool,
}

/// ns of the runtime's query, fitted on interiors: a cell walked, a portal projected, a target looked up.
const CELL: f32 = 59.0;
const FACE: f32 = 39.0;
const LISTED: f32 = 9.0;
/// Half the width over the height of what the views see, and half their height, at unit distance.
const TAN: [f32; 2] = [1.130_294, 1.130_294 * 9.0 / 16.0];
const N: usize = 64;
const NEAR: f32 = 15.0;

type Mask = [u64; N];

fn quadrants(m: &Mask) -> f32 {
    let half = |r: &[u64]| {
        let all = r.iter().fold(0, |a, b| a | b);
        u32::from(all as u32 != 0) + u32::from(all >> 32 != 0)
    };
    (half(&m[..32]) + half(&m[32..])) as f32
}

fn or(a: &mut Mask, b: &Mask) {
    a.iter_mut().zip(b).for_each(|(a, b)| *a |= b);
}

/// `a` without `b`, None when nothing is left.
fn less(a: &Mask, b: Option<&Mask>) -> Option<Mask> {
    let mut out = *a;
    if let Some(b) = b {
        out.iter_mut().zip(b).for_each(|(a, b)| *a &= !b);
    }
    out.iter().any(|w| *w != 0).then_some(out)
}

struct View {
    eye: [f32; 3],
    /// x, y and w of a point's place on the screen, by row.
    clip: [[f32; 4]; 3],
}

fn noise(i: u64) -> f32 {
    let mut z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

impl View {
    fn new(eye: [f32; 3], heading: f32, pitch: f32) -> Self {
        let (h, p) = (heading, pitch);
        let right = [h.cos(), -h.sin(), 0.0];
        let up = [-h.sin() * p.sin(), -h.cos() * p.sin(), p.cos()];
        let fwd = [h.sin() * p.cos(), h.cos() * p.cos(), p.sin()];
        let row = |v: [f32; 3], s: f32| [v[0] * s, v[1] * s, v[2] * s, -(v[0] * eye[0] + v[1] * eye[1] + v[2] * eye[2]) * s];
        Self { eye, clip: [row(right, 1.0 / TAN[0]), row(up, 1.0 / TAN[1]), row(fwd, 1.0)] }
    }

    fn at(&self, p: [f32; 3]) -> [f32; 3] {
        self.clip.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
    }

    /// The pixels x0, y0, x1, y1 the corners `c` lie in, as the game bounds them.
    fn rect(c: &[[f32; 3]]) -> Option<[i32; 4]> {
        if c.iter().all(|p| p[2] < 0.0) {
            return None;
        }
        let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in c {
            for k in 0..2 {
                let (lo, hi) = if p[2] > 0.0 && c.iter().all(|p| p[2] > 0.0) {
                    (p[k] / p[2], p[k] / p[2])
                } else {
                    let within = -p[2] < p[k] && p[k] < p[2];
                    let v = p[k] / p[2];
                    (if -p[2] < p[k] { if within { v } else { 1.0 } } else { -1.0 }, if p[k] < p[2] { if within { v } else { -1.0 } } else { 1.0 })
                };
                r[k] = r[k].min(lo);
                r[k + 2] = r[k + 2].max(hi);
            }
        }
        let r = [32.0 * r[0] + 32.0, 32.0 * r[1] + 32.0, 32.0 * r[2] + 33.0, 32.0 * r[3] + 33.0].map(|v| v.clamp(0.0, N as f32) as i32);
        (r[0] < r[2] && r[1] < r[3]).then_some(r)
    }

    fn faces(&self, f: &Face) -> bool {
        let e = self.eye[f.axis] - f.plane;
        if f.high { e <= 1.0 } else { e >= -1.0 }
    }

    /// The pixels of `src` that `f` is seen through.
    fn through(&self, f: &Face, src: &Mask) -> Option<Mask> {
        let (u, v) = ((f.axis + 1) % 3, (f.axis + 2) % 3);
        if (self.eye[f.axis] - f.plane).abs() <= 1.0 {
            // seen edge on, unless the eye is in it
            let off = |k: usize, r: (f32, f32)| self.eye[k] < r.0 - 1.0 || self.eye[k] > r.1 + 1.0;
            if !off(u, f.rect[0]) && !off(v, f.rect[1]) {
                return Some(*src);
            }
        }
        let corner = |a: f32, b: f32| {
            let mut p = [f.plane; 3];
            (p[u], p[v]) = (a, b);
            self.at(p)
        };
        let [(a0, a1), (b0, b1)] = f.rect;
        let c = [corner(a0, b0), corner(a1, b0), corner(a1, b1), corner(a0, b1)];
        let r = Self::rect(&c)?;
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let n = cross(c[0], c[1]);
        let d = n[0] * c[2][0] + n[1] * c[2][1] + n[2] * c[2][2];
        let sign = if d > 0.0 { -1.0 } else { 1.0 };
        let mut lines = [[0.0f32; 3]; 4];
        for (k, l) in lines.iter_mut().enumerate() {
            let [a, b, w] = cross(c[k], c[(k + 1) % 4]).map(|x| x * sign);
            let (a, b) = (a * 0.031_25, b * 0.031_25);
            *l = [a, b, w - 31.5 * a - 31.5 * b - 0.5 * (a.abs() + b.abs()).max(f32::EPSILON)];
        }
        let mut out = [0; N];
        let mut any = false;
        for y in r[1]..r[3] {
            let s = src[y as usize];
            if s == 0 {
                continue;
            }
            // pixels x with a x + w < 0 for every line
            let (mut lo, mut hi) = (r[0] as f32, r[2] as f32 - 1.0);
            for [a, b, w] in lines {
                let w = w + b * y as f32;
                if a == 0.0 {
                    if w >= 0.0 {
                        hi = -1.0;
                    }
                } else if a > 0.0 {
                    hi = hi.min((-w / a).ceil() - 1.0);
                } else {
                    lo = lo.max((-w / a).floor() + 1.0);
                }
            }
            if lo <= hi {
                let (lo, hi) = (lo as u32, hi as u32);
                let row = s & (u64::MAX >> (63 - (hi - lo)) << lo);
                out[y as usize] = row;
                any |= row != 0;
            }
        }
        any.then_some(out)
    }
}

#[derive(Clone, Copy)]
struct Face {
    axis: usize,
    high: bool,
    plane: f32,
    rect: [(f32, f32); 2],
    to: u32,
}

/// The cells of a tome by number, with what the walk reads of them.
struct Net<'a> {
    spec: &'a TomeSpec,
    first: Vec<u32>,
    of: Vec<(u32, u16)>,
    faces: Vec<Vec<Face>>,
    lists: Vec<&'a [u32]>,
}

/// What one view walks.
struct Walk {
    view: View,
    /// Cells walked, rising, and what of the screen each is seen through.
    cells: Vec<u32>,
    masks: Vec<Mask>,
    drawn: Vec<u64>,
    /// Pixels of each target, none when it is out of view.
    rects: Vec<Option<[u8; 4]>>,
}

fn hit(m: &Mask, r: &[u8; 4]) -> bool {
    let row = u64::MAX >> (64 - u32::from(r[2] - r[0])) << r[0];
    m[usize::from(r[1])..usize::from(r[3])].iter().any(|w| w & row != 0)
}

impl Walk {
    fn mask(&self, c: u32) -> Option<&Mask> {
        self.cells.binary_search(&c).ok().map(|i| &self.masks[i])
    }

    fn shows(&self, t: u32) -> bool {
        self.drawn[t as usize / 64] >> (t % 64) & 1 != 0
    }
}

fn leaf<V: Copy>(mut tree: &KdTree<V>, p: [f32; 3]) -> V {
    loop {
        match tree {
            KdTree::Leaf(v) => return *v,
            KdTree::Split { axis, pos, lo, hi } => tree = if p[usize::from(*axis)] < *pos { lo } else { hi },
        }
    }
}

impl<'a> Net<'a> {
    fn new(spec: &'a TomeSpec) -> Self {
        let (mut first, mut of) = (Vec::new(), Vec::new());
        for (t, tile) in spec.tiles.iter().enumerate() {
            first.push(of.len() as u32);
            of.extend((0..tile.cells.len()).map(|c| (t as u32, c as u16)));
        }
        let cells = || spec.tiles.iter().flat_map(|t| &t.cells);
        let faces = cells().map(|c| c.faces.iter().filter_map(|f| Self::face(&first, f)).collect()).collect();
        let lists = cells().map(|c| c.targets.as_slice()).collect();
        Self { spec, of, faces, lists, first }
    }

    fn face(first: &[u32], f: &FaceSpec) -> Option<Face> {
        let to = f.neighbour?;
        Some(Face { axis: usize::from(f.axis), high: f.side == 1, plane: f.plane, rect: f.rect, to: first[to.tile as usize] + u32::from(to.cell) })
    }

    fn walk(&self, view: View) -> Option<Walk> {
        let e = view.eye;
        if (0..3).any(|k| e[k] < self.spec.aabb.min[k] || e[k] >= self.spec.aabb.max[k]) {
            return None;
        }
        let t = leaf(&self.spec.tree, e);
        let start = self.first[t as usize] + leaf(&self.spec.tiles[t as usize].locator, e)?;
        let mut at: FxHashMap<u32, usize> = FxHashMap::default();
        let mut found: Vec<(u32, Mask, Option<Mask>)> = vec![(start, [u64::MAX; N], Some([u64::MAX; N]))];
        at.insert(start, 0);
        let mut queue = std::collections::VecDeque::from([0usize]);
        while let Some(i) = queue.pop_front() {
            let Some(new) = found[i].2.take() else { continue };
            for f in self.faces[found[i].0 as usize].iter().filter(|f| view.faces(f)) {
                let Some(m) = view.through(f, &new) else { continue };
                let j = *at.entry(f.to).or_insert_with(|| {
                    found.push((f.to, [0; N], None));
                    found.len() - 1
                });
                let Some(add) = less(&m, Some(&found[j].1)) else { continue };
                or(&mut found[j].1, &add);
                match &mut found[j].2 {
                    Some(p) => or(p, &add),
                    p => {
                        *p = Some(add);
                        queue.push_back(j);
                    }
                }
            }
        }
        found.sort_unstable_by_key(|f| f.0);
        let rects: Vec<Option<[u8; 4]>> = self
            .spec
            .targets
            .iter()
            .map(|t| {
                let (lo, hi) = (t.aabb.min, t.aabb.max);
                let far: f32 = (0..3).map(|k| (e[k].clamp(lo[k], hi[k]) - e[k]).powi(2)).sum();
                if t.cull_distance.is_some_and(|d| far >= d * d) {
                    return None;
                }
                let c: [[f32; 3]; 8] = std::array::from_fn(|i| view.at(std::array::from_fn(|k| if i >> k & 1 != 0 { hi[k] } else { lo[k] })));
                if c.iter().all(|p| p[2] < NEAR) {
                    return None;
                }
                View::rect(&c).map(|r| r.map(|v| v as u8))
            })
            .collect();
        let mut drawn = vec![0u64; rects.len().div_ceil(64)];
        for (c, m, _) in &found {
            for &t in self.lists[*c as usize] {
                if drawn[t as usize / 64] >> (t % 64) & 1 == 0 && rects[t as usize].is_some_and(|r| hit(m, &r)) {
                    drawn[t as usize / 64] |= 1 << (t % 64);
                }
            }
        }
        let (cells, masks) = found.into_iter().map(|f| (f.0, f.1)).unzip();
        Some(Walk { view, cells, masks, drawn, rects })
    }

    /// The walks of `views` of `eyes`, and by cell those through it.
    fn walks(&self, eyes: &[[f32; 3]], views: usize) -> (Vec<Walk>, Vec<Vec<u32>>) {
        let walks: Vec<Walk> = eyes
            .par_iter()
            .take(views)
            .enumerate()
            .filter_map(|(i, &e)| {
                let i = i as u64;
                self.walk(View::new(e, noise(3 * i + 1) * std::f32::consts::TAU, (noise(3 * i + 2) - 0.5) * 0.7))
            })
            .collect();
        let mut through: Vec<Vec<u32>> = vec![Vec::new(); self.of.len()];
        for (i, w) in walks.iter().enumerate() {
            w.cells.iter().for_each(|&c| through[c as usize].push(i as u32));
        }
        (walks, through)
    }

    /// ns `w` takes to walk a cell seen through `m` with `faces` and `listed` targets.
    fn cost(w: &Walk, m: &Mask, faces: &[Face], listed: usize) -> f32 {
        quadrants(m) * (CELL + FACE * faces.iter().filter(|f| w.view.faces(f)).count() as f32 + LISTED * listed as f32)
    }

    /// What `w` pays for `seeds`, pixels cells newly get, followed on; `own` stands for the cells of `both`, joined, with
    /// their screen, faces and list. Stops past `most`.
    fn spread(&self, w: &Walk, own: Option<(&[u32], Mask, &[Face], &[u32])>, seeds: Vec<(u32, Mask)>, draw: f32, most: f32) -> f32 {
        const OWN: u32 = u32::MAX;
        let name = |c: u32| if own.is_some_and(|o| o.0.binary_search(&c).is_ok()) { OWN } else { c };
        let mut had: FxHashMap<u32, (Mask, Mask)> = FxHashMap::default();
        let mut queue: std::collections::VecDeque<u32> = Default::default();
        let mut shown: Vec<u32> = Vec::new();
        let mut cost = 0.0;
        let mut give = |had: &mut FxHashMap<u32, (Mask, Mask)>, queue: &mut std::collections::VecDeque<u32>, c: u32, m: Mask, cost: &mut f32| {
            let e = had.entry(c).or_insert_with(|| {
                let was = if c == OWN { own.expect("named by it").1 } else { w.mask(c).copied().unwrap_or([0; N]) };
                (was, [0; N])
            });
            let Some(add) = less(&m, Some(&e.0)) else { return };
            let (faces, list) = if c == OWN { own.map(|o| (o.2, o.3)).expect("named by it") } else { (&self.faces[c as usize][..], self.lists[c as usize]) };
            let mut now = e.0;
            or(&mut now, &add);
            let more = quadrants(&now) - quadrants(&e.0);
            if more > 0.0 {
                *cost += Self::cost(w, &now, faces, list.len()) - Self::cost(w, &e.0, faces, list.len());
            }
            e.0 = now;
            if e.1.iter().all(|w| *w == 0) {
                queue.push_back(c);
            }
            or(&mut e.1, &add);
            for &t in list {
                if !w.shows(t) && !shown.contains(&t) && w.rects[t as usize].is_some_and(|r| hit(&add, &r)) {
                    shown.push(t);
                    *cost += draw;
                }
            }
        };
        for (c, m) in seeds {
            give(&mut had, &mut queue, name(c), m, &mut cost);
        }
        while let Some(c) = queue.pop_front() {
            if cost > most {
                break;
            }
            let new = std::mem::replace(&mut had.get_mut(&c).expect("queued").1, [0; N]);
            let faces = if c == OWN { own.expect("named by it").2 } else { &self.faces[c as usize][..] };
            for f in faces.iter().filter(|f| w.view.faces(f)) {
                if let Some(m) = w.view.through(f, &new) {
                    give(&mut had, &mut queue, name(f.to), m, &mut cost);
                }
            }
        }
        cost
    }

    /// ns `by`, the walks through any of `set`, rising, save when those are one cell whose faces join as [`fused`] has it
    /// for `waste`, None when it is no more than `least`.
    fn gain(&self, set: &[u32], by: &[u32], walks: &[Walk], draw: f32, waste: f32, least: f32) -> Option<f32> {
        let mut specs: Vec<FaceSpec> = set
            .iter()
            .flat_map(|&c| {
                let (t, i) = self.of[c as usize];
                self.spec.tiles[t as usize].cells[usize::from(i)].faces.iter()
            })
            .filter(|f| f.neighbour.is_some_and(|r| set.binary_search(&(self.first[r.tile as usize] + u32::from(r.cell))).is_err()))
            .copied()
            .collect();
        fused(&mut specs, waste);
        let faces: Vec<Face> = specs.iter().filter_map(|f| Self::face(&self.first, f)).collect();
        let mut list: Vec<u32> = set.iter().flat_map(|&c| self.lists[c as usize]).copied().collect();
        list.sort_unstable();
        list.dedup();
        let mut gain = 0.0;
        let seen: Vec<(&Walk, Mask)> = by
            .iter()
            .map(|&w| {
                let w = &walks[w as usize];
                let mut m = [0; N];
                for &c in set {
                    if let Some(x) = w.mask(c) {
                        or(&mut m, x);
                        gain += Self::cost(w, x, &self.faces[c as usize], self.lists[c as usize].len());
                    }
                }
                gain -= Self::cost(w, &m, &faces, list.len());
                (w, m)
            })
            .collect();
        for (w, m) in seen {
            if gain <= least {
                return None;
            }
            for &t in &list {
                if !w.shows(t) && w.rects[t as usize].is_some_and(|r| hit(&m, &r)) {
                    gain -= draw;
                }
            }
            let seeds: Vec<(u32, Mask)> = faces
                .iter()
                .filter(|f| w.view.faces(f))
                .filter_map(|f| Some((f.to, less(&w.view.through(f, &m)?, w.mask(f.to))?)))
                .collect();
            if !seeds.is_empty() {
                gain -= self.spread(w, Some((set, m, &faces, &list)), seeds, draw, gain - least);
            }
        }
        (gain > least).then_some(gain)
    }

    /// The faces of `c`, those to one cell across one plane made one where `by`, the walks through `c`, gain by it.
    fn fuse(&self, c: u32, by: &[u32], walks: &[Walk], draw: f32) -> Option<Vec<FaceSpec>> {
        let (t, i) = self.of[c as usize];
        let mut faces = self.spec.tiles[t as usize].cells[usize::from(i)].faces.clone();
        let key = |f: &FaceSpec| (f.neighbour.map(|r| (r.tile, r.cell)), f.axis, f.side, f.plane.to_bits(), f.gate);
        let had = faces.len();
        let mut tried: Vec<[(f32, f32); 2]> = Vec::new();
        loop {
            // the two whose box adds the least
            let area = |r: &[(f32, f32); 2]| (r[0].1 - r[0].0) * (r[1].1 - r[1].0);
            let mut best: Option<(f32, usize, usize, FaceSpec)> = None;
            for i in 0..faces.len() {
                for j in 0..i {
                    let (f, g) = (&faces[i], &faces[j]);
                    if f.gate.is_some() || f.neighbour.is_none() || key(f) != key(g) {
                        continue;
                    }
                    let rect = std::array::from_fn(|k| (f.rect[k].0.min(g.rect[k].0), f.rect[k].1.max(g.rect[k].1)));
                    let waste = area(&rect) - area(&f.rect) - area(&g.rect);
                    if best.as_ref().is_none_or(|b| waste < b.0) && !tried.contains(&rect) {
                        best = Some((waste, i, j, FaceSpec { rect, ..*f }));
                    }
                }
            }
            let Some((_, i, j, one)) = best else { break };
            let f = Self::face(&self.first, &one).expect("leads somewhere");
            let mut gain = 0.0;
            for &w in by {
                let w = &walks[w as usize];
                if w.view.faces(&f) {
                    gain += FACE * w.mask(c).map_or(0.0, quadrants);
                }
            }
            for &w in by {
                if gain < 0.0 {
                    break;
                }
                let w = &walks[w as usize];
                let new = w.mask(c).filter(|_| w.view.faces(&f)).and_then(|m| less(&w.view.through(&f, m)?, w.mask(f.to)));
                if let Some(m) = new {
                    gain -= self.spread(w, None, vec![(f.to, m)], draw, gain);
                }
            }
            if gain >= 0.0 && !(by.is_empty() && best.is_some_and(|b| b.0 > 1.0)) {
                faces.remove(i);
                faces[j] = one;
            } else {
                tried.push(one.rect);
            }
        }
        (faces.len() < had).then_some(faces)
    }
}

/// Makes one tile of every two of one parent that hold at most `cap` cells together. Returns how many it made.
pub(crate) fn tiles(spec: &mut TomeSpec, cap: usize) -> usize {
    fn visit(tree: KdTree<u32>, tiles: &mut Vec<Option<TileSpec>>, to: &mut [CellRef], cap: usize, made: &mut usize) -> KdTree<u32> {
        let KdTree::Split { axis, pos, lo, hi } = tree else { return tree };
        let lo = visit(*lo, tiles, to, cap, made);
        let hi = visit(*hi, tiles, to, cap, made);
        if let (KdTree::Leaf(a), KdTree::Leaf(b)) = (&lo, &hi) {
            let count = |t: u32| tiles[t as usize].as_ref().map_or(0, |t| t.cells.len());
            let (a, b, n) = (*a, *b, count(*a));
            if n + count(b) <= cap {
                let other = tiles[b as usize].take().expect("a leaf");
                let one = tiles[a as usize].as_mut().expect("a leaf");
                for r in to.iter_mut().filter(|r| r.tile == b) {
                    *r = CellRef { tile: a, cell: r.cell + n as u16 };
                }
                one.cells.extend(other.cells);
                let low = std::mem::replace(&mut one.locator, KdTree::Leaf(None));
                one.locator = KdTree::Split { axis, pos, lo: Box::new(low), hi: Box::new(shifted(other.locator, n as u32)) };
                *made += 1;
                return KdTree::Leaf(a);
            }
        }
        KdTree::Split { axis, pos, lo: Box::new(lo), hi: Box::new(hi) }
    }
    fn shifted(t: uvd::LocatorTree, by: u32) -> uvd::LocatorTree {
        match t {
            KdTree::Leaf(c) => KdTree::Leaf(c.map(|c| c + by)),
            KdTree::Split { axis, pos, lo, hi } => KdTree::Split { axis, pos, lo: Box::new(shifted(*lo, by)), hi: Box::new(shifted(*hi, by)) },
        }
    }
    fn named(t: &mut KdTree<u32>, to: &[u32]) {
        match t {
            KdTree::Leaf(t) => *t = to[*t as usize],
            KdTree::Split { lo, hi, .. } => {
                named(lo, to);
                named(hi, to);
            }
        }
    }
    let (mut first, mut to) = (Vec::new(), Vec::new());
    for (t, tile) in spec.tiles.iter().enumerate() {
        first.push(to.len() as u32);
        to.extend((0..tile.cells.len()).map(|c| CellRef { tile: t as u32, cell: c as u16 }));
    }
    let mut all: Vec<Option<TileSpec>> = std::mem::take(&mut spec.tiles).into_iter().map(Some).collect();
    let mut made = 0;
    spec.tree = visit(std::mem::replace(&mut spec.tree, KdTree::Leaf(0)), &mut all, &mut to, cap, &mut made);
    let mut place = vec![0; all.len()];
    let mut kept = 0;
    for (p, t) in place.iter_mut().zip(&all) {
        *p = kept;
        kept += u32::from(t.is_some());
    }
    named(&mut spec.tree, &place);
    spec.tiles = all.into_iter().flatten().collect();
    for r in spec.tiles.iter_mut().flat_map(|t| &mut t.cells).flat_map(|c| &mut c.faces).filter_map(|f| f.neighbour.as_mut()) {
        let n = to[first[r.tile as usize] as usize + usize::from(r.cell)];
        *r = CellRef { tile: place[n.tile as usize], ..n };
    }
    made
}

/// Per tile, the cell each goes with when those connected in it are one where that pays.
fn whole(net: &Net, through: &[Vec<u32>], walks: &[Walk], by: &Meld) -> Vec<Vec<usize>> {
    let mut led = vec![false; net.of.len()];
    net.faces.iter().flatten().for_each(|f| led[f.to as usize] = true);
    (0..net.spec.tiles.len())
        .into_par_iter()
        .map(|t| {
            let cells = &net.spec.tiles[t].cells;
            let first = net.first[t] as usize;
            let mut of: Vec<usize> = (0..cells.len()).collect();
            fn root(of: &[usize], mut i: usize) -> usize {
                while of[i] != i {
                    i = of[i];
                }
                i
            }
            for (i, c) in cells.iter().enumerate().filter(|(i, _)| led[first + i]) {
                // a gate's sides stay apart
                for r in c.faces.iter().filter(|f| f.gate.is_none()).filter_map(|f| f.neighbour).filter(|r| r.tile as usize == t) {
                    let (a, b) = (root(&of, i), root(&of, usize::from(r.cell)));
                    of[a.max(b)] = a.min(b);
                }
            }
            let roots: Vec<usize> = (0..cells.len()).map(|i| root(&of, i)).collect();
            let gated = |r: usize| cells.iter().zip(&roots).filter(|(_, x)| **x == r).any(|(c, _)| c.faces.iter().any(|f| f.gate.is_some()));
            let mut out: Vec<usize> = (0..cells.len()).collect();
            for r in (0..cells.len()).filter(|&i| roots[i] == i && !gated(i)) {
                let set: Vec<u32> = (0..cells.len()).filter(|&i| roots[i] == r).map(|i| (first + i) as u32).collect();
                let mut seen: Vec<u32> = set.iter().flat_map(|&c| &through[c as usize]).copied().collect();
                seen.sort_unstable();
                seen.dedup();
                if set.len() > 1 && (seen.is_empty() || net.gain(&set, &seen, walks, by.draw, 0.0, 0.0).is_some()) {
                    set.iter().for_each(|&c| out[c as usize - first] = r);
                }
            }
            out
        })
        .collect()
}

/// Joins cells and faces of `spec`, which has no coarse blocks yet, for views from `eyes`, and says what each round left.
pub fn meld(spec: &mut TomeSpec, eyes: &[[f32; 3]], by: &Meld) -> String {
    use std::fmt::Write;
    let mut said = String::new();
    for round in 0..=by.rounds {
        // tiles cut at rooms are tried whole before they grow
        if round > 0 || !by.whole {
            tiles(spec, by.cap);
        }
        let net = Net::new(spec);
        let (walks, through) = net.walks(eyes, by.views);
        let total: f64 = walks
            .par_iter()
            .map(|w| w.cells.iter().zip(&w.masks).map(|(&c, m)| f64::from(Net::cost(w, m, &net.faces[c as usize], net.lists[c as usize].len()))).sum::<f64>())
            .sum();
        let n = walks.len().max(1) as f64;
        let _ = writeln!(
            said,
            "meld {round}: {} tiles, {} cells, {} faces; a view: {:.1} cells, {:.1} drawn, {:.1} us",
            spec.tiles.len(),
            net.of.len(),
            net.faces.iter().map(Vec::len).sum::<usize>(),
            walks.iter().map(|w| w.cells.len()).sum::<usize>() as f64 / n,
            walks.iter().map(|w| w.drawn.iter().map(|d| d.count_ones()).sum::<u32>()).sum::<u32>() as f64 / n,
            total / n / 1e3,
        );
        if round == by.rounds {
            break;
        }
        if round == 0 && by.whole {
            let of = whole(&net, &through, &walks, by);
            group(spec, &of, Some(0.0));
            continue;
        }
        // faces on even rounds: their numbers weigh on what a join is worth
        if round % 2 == 0 {
            let fresh: Vec<Option<Vec<FaceSpec>>> = (0..net.of.len()).into_par_iter().map(|c| net.fuse(c as u32, &through[c], &walks, by.draw)).collect();
            for (c, f) in spec.tiles.iter_mut().flat_map(|t| &mut t.cells).zip(fresh) {
                if let Some(f) = f {
                    c.faces = f;
                }
            }
            continue;
        }
        let mut led = vec![false; net.of.len()];
        net.faces.iter().flatten().for_each(|f| led[f.to as usize] = true);
        let cell = |c: usize| &spec.tiles[net.of[c].0 as usize].cells[usize::from(net.of[c].1)];
        let shut = |a: usize, b: usize| {
            let (t, i) = net.of[b];
            cell(a).faces.iter().any(|f| f.gate.is_some() && f.neighbour == Some(CellRef { tile: t, cell: i }))
        };
        let mut pairs: Vec<(usize, usize)> = (0..net.of.len())
            .flat_map(|a| net.faces[a].iter().map(move |f| (a, f.to as usize)))
            .filter(|&(a, b)| a != b && net.of[a].0 == net.of[b].0)
            .map(|(a, b)| (a.min(b), a.max(b)))
            .collect();
        pairs.sort_unstable();
        pairs.dedup();
        let mut found: Vec<(f32, usize, usize)> = pairs
            .into_par_iter()
            .filter_map(|(a, b)| {
                let (x, y) = (cell(a), cell(b));
                let size: [f32; 3] = std::array::from_fn(|k| x.max[k].max(y.max[k]) - x.min[k].min(y.min[k]));
                if size.iter().any(|s| *s > by.side) || shut(a, b) || shut(b, a) {
                    return None;
                }
                let mut seen = [&through[a][..], &through[b][..]].concat();
                seen.sort_unstable();
                seen.dedup();
                if through[a].is_empty() || through[b].is_empty() {
                    // no view says what this costs: only what is one box and lists what the other does, or a skin beside one cell
                    let volume = |c: &uvd::CellSpec| (0..3).map(|k| c.max[k] - c.min[k]).product::<f32>();
                    let (s, l) = if through[a].is_empty() { (x, y) } else { (y, x) };
                    let (si, li) = if through[a].is_empty() { (a, b) } else { (b, a) };
                    let alike = s.targets.iter().all(|t| l.targets.binary_search(t).is_ok());
                    let skin = !led[si] && net.faces[si].iter().all(|f| f.to as usize == li);
                    let boxed = size.iter().product::<f32>() <= (volume(x) + volume(y)) * 1.001;
                    return (alike && (skin || boxed)).then_some((1e-3, a, b));
                }
                Some((net.gain(&[a as u32, b as u32], &seen, &walks, by.draw, 0.0, 0.0)?, a, b))
            })
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        let mut taken = vec![false; net.of.len()];
        let mut joins: Vec<(u32, u16, u16)> = Vec::new();
        for (_, a, b) in found {
            if !taken[a] && !taken[b] {
                (taken[a], taken[b]) = (true, true);
                joins.push((net.of[a].0, net.of[a].1, net.of[b].1));
            }
        }
        if joins.is_empty() {
            break;
        }
        let mut of: Vec<Vec<usize>> = spec.tiles.iter().map(|t| (0..t.cells.len()).collect()).collect();
        for &(t, a, b) in &joins {
            of[t as usize][usize::from(b)] = usize::from(a);
        }
        group(spec, &of, Some(0.0));
    }
    said
}

/// Says which cells a coarse block makes one, by the walks from far enough off to take the block.
pub struct Far<'a> {
    net: Net<'a>,
    walks: Vec<Walk>,
    through: Vec<Vec<u32>>,
    by: Meld,
    /// How far off a block of `region` is walked from.
    pub from: &'a (dyn Fn(&uvd::Aabb) -> f32 + Sync),
}

impl<'a> Far<'a> {
    pub fn new(spec: &'a TomeSpec, eyes: &[[f32; 3]], by: Meld, from: &'a (dyn Fn(&uvd::Aabb) -> f32 + Sync)) -> Self {
        let net = Net::new(spec);
        let (walks, through) = net.walks(eyes, by.views);
        Self { net, walks, through, by, from }
    }

    /// Per one of `groups`, cells of the tome by number, the one it goes with, and what the block saves in ns. `beside`
    /// are the two groups of each opening; those no view crosses go together while `alike`.
    pub fn groups(&self, region: &uvd::Aabb, groups: &[Vec<u32>], beside: &[(u32, u32)], alike: impl Fn(&[u32], &[u32]) -> bool + Sync) -> (Vec<u32>, f32) {
        let far = (self.from)(region);
        let off = |w: &Walk| (0..3).map(|k| (w.view.eye[k].clamp(region.min[k], region.max[k]) - w.view.eye[k]).powi(2)).sum::<f32>() > far * far;
        let far: Vec<bool> = self.walks.iter().map(off).collect();
        let by = |set: &[u32]| {
            let mut v: Vec<u32> = set.iter().flat_map(|&c| &self.through[c as usize]).copied().filter(|&w| far[w as usize]).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let worth = |set: &[u32], least: f32| self.net.gain(set, &by(set), &self.walks, self.by.draw, f32::INFINITY, least);
        let mut sets: Vec<Vec<u32>> = groups.to_vec();
        sets.par_iter_mut().for_each(|s| s.sort_unstable());
        let mut value: Vec<f32> = sets.par_iter().map(|s| if s.is_empty() { 0.0 } else { worth(s, f32::NEG_INFINITY).unwrap_or(0.0) }).collect();
        let mut to: Vec<u32> = (0..groups.len() as u32).collect();
        loop {
            let mut pairs: Vec<(u32, u32)> = beside.iter().map(|&(a, b)| (to[a as usize], to[b as usize])).filter(|(a, b)| a != b).map(|(a, b)| (a.min(b), a.max(b))).collect();
            pairs.sort_unstable();
            pairs.dedup();
            let mut found: Vec<(f32, u32, u32, f32)> = pairs
                .into_par_iter()
                .filter_map(|(a, b)| {
                    let (x, y) = (&sets[a as usize], &sets[b as usize]);
                    let mut all = [&x[..], y].concat();
                    all.sort_unstable();
                    let was = value[a as usize] + value[b as usize];
                    if by(x).is_empty() || by(y).is_empty() {
                        return alike(x, y).then_some((0.0, a, b, was));
                    }
                    let now = worth(&all, was)?;
                    Some((now - was, a, b, now))
                })
                .collect();
            found.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
            let mut taken = vec![false; groups.len()];
            let mut any = false;
            for (_, a, b, now) in found {
                if taken[a as usize] || taken[b as usize] {
                    continue;
                }
                (taken[a as usize], taken[b as usize], any) = (true, true, true);
                let other = std::mem::take(&mut sets[b as usize]);
                sets[a as usize].extend(other);
                sets[a as usize].sort_unstable();
                (value[a as usize], value[b as usize]) = (now, 0.0);
                to.iter_mut().filter(|t| **t == b).for_each(|t| *t = a);
            }
            if !any {
                return (to, value.iter().sum());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Aabb, CellSpec, Target};

    /// Two halves of a room in one tile, each listing `lists` of three targets.
    fn room(lists: [Vec<u32>; 2]) -> TomeSpec {
        let aabb = Aabb { min: [0.0; 3], max: [512.0; 3] };
        let cell = |i: u16, targets: Vec<u32>| CellSpec {
            min: [256.0 * f32::from(i), 0.0, 0.0],
            max: [256.0 * f32::from(i + 1), 512.0, 512.0],
            faces: vec![FaceSpec {
                axis: 0,
                side: 1 - i as u8,
                neighbour: Some(CellRef { tile: 0, cell: 1 - i }),
                plane: 256.0,
                rect: [(0.0, 512.0); 2],
                gate: None,
            }],
            targets,
        };
        let [a, b] = lists;
        let leaf = |c| Box::new(KdTree::Leaf(Some(c)));
        TomeSpec {
            tree: KdTree::Leaf(0),
            tiles: vec![TileSpec {
                cells: vec![cell(0, a), cell(1, b)],
                locator: KdTree::Split { axis: 0, pos: 256.0, lo: leaf(0), hi: leaf(1) },
                block_scale: 16.0,
            }],
            ..TomeSpec::for_targets((0..3).map(|id| Target { aabb, id, cull_distance: None }).collect(), 512.0)
        }
    }

    #[test]
    fn halves_of_a_room_become_one_cell_with_both_lists() {
        let mut spec = room([vec![0, 1], vec![1, 2]]);
        let eyes: Vec<[f32; 3]> = (0..64).map(|i| [20.0 + 7.0 * i as f32, 256.0, 256.0]).collect();
        meld(&mut spec, &eyes, &Meld { views: 64, draw: 0.0, side: 4096.0, cap: 95, rounds: 4, whole: false, far: false });
        let [cell] = &spec.tiles[0].cells[..] else { panic!("{} cells", spec.tiles[0].cells.len()) };
        assert_eq!((cell.min, cell.max, &cell.targets[..]), ([0.0; 3], [512.0; 3], &[0, 1, 2][..]));
        assert!(cell.faces.is_empty());
    }
}
