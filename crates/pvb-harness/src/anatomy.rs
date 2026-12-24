// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the leaf cells of tomes are where eyes can see: measured on one lattice, over the same points for every tome.

use std::collections::{HashMap, HashSet};
use std::io::Write;

use previsibine::scene::Tri;
use rayon::prelude::*;
use uvd::Aabb;

use crate::labels::{lattice, point};
use crate::previs::model::Model;
use crate::trigrid::TriGrid;
use crate::{depth, previs, ray_hits};

const RAYS: usize = 1024;
const FAR: f32 = 16384.0;
/// No cell: solid, or outside.
const NONE: u32 = u32::MAX - 1;
/// Point pairs a cell is tried with.
const PAIRS: usize = 64;
/// The tile size of every vanilla tome.
const CUBE: f32 = 512.0;

struct Lattice {
    lo: [f32; 3],
    n: [usize; 3],
    step: f32,
}

impl Lattice {
    fn index(&self, i: [usize; 3]) -> usize {
        i[0] + self.n[0] * (i[1] + self.n[1] * i[2])
    }

    fn at(&self, i: usize) -> [usize; 3] {
        [i % self.n[0], i / self.n[0] % self.n[1], i / self.n[0] / self.n[1]]
    }

    fn of(&self, p: [f32; 3]) -> Option<usize> {
        let i: [f32; 3] = std::array::from_fn(|k| ((p[k] - self.lo[k]) / self.step).floor());
        (0..3).all(|k| i[k] >= 0.0 && i[k] < self.n[k] as f32).then(|| self.index(i.map(|c| c as usize)))
    }

    fn middle(&self, i: usize) -> [f32; 3] {
        let v = self.at(i);
        std::array::from_fn(|k| self.lo[k] + (v[k] as f32 + 0.5) * self.step)
    }

    /// The point one step up `k`.
    fn up(&self, i: usize, k: usize) -> Option<usize> {
        (self.at(i)[k] + 1 < self.n[k]).then(|| i + [1, self.n[0], self.n[0] * self.n[1]][k])
    }
}

fn noise(i: u64) -> f32 {
    let mut x = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ x >> 31) >> 40) as f32 / (1u64 << 24) as f32
}

/// The first triangle on the ray, and how far off.
fn first(bins: &TriGrid, tris: &[Tri], o: [f32; 3], d: [f32; 3]) -> Option<(f32, u32)> {
    let mut best: Option<(f32, u32)> = None;
    bins.any_on_segment(o, d, FAR, |i| {
        let [a, b, c] = tris[i as usize];
        let (e, f, s) = (minus(b, a), minus(c, a), minus(o, a));
        let p = cross(d, f);
        let det = dot(e, p);
        if det.abs() > 1e-9 {
            let q = cross(s, e);
            let (u, v, t) = (dot(s, p) / det, dot(d, q) / det, dot(f, q) / det);
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0 && best.is_none_or(|b| t < b.0) {
                best = Some((t, i));
            }
        }
        false
    });
    best
}

fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|k| a[k] - b[k])
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| a[k] * b[k]).sum()
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|k| a[(k + 1) % 3] * b[(k + 2) % 3] - a[(k + 2) % 3] * b[(k + 1) % 3])
}

/// The lattice points rays from `eyes` pass before they meet a triangle.
fn seen(l: &Lattice, tris: &[Tri], bins: &TriGrid, eyes: &[[f32; 3]]) -> Vec<u32> {
    let mut all: Vec<u32> = eyes
        .par_iter()
        .enumerate()
        .flat_map_iter(|(e, &o)| {
            let mut own: HashSet<u32> = HashSet::new();
            for r in 0..RAYS {
                let z = 1.0 - 2.0 * (r as f32 + 0.5) / RAYS as f32;
                let a = 2.399_963_2 * r as f32 + e as f32;
                let s = (1.0 - z * z).sqrt();
                let d = [s * a.cos(), s * a.sin(), z];
                let far = first(bins, tris, o, d).map_or(FAR, |h| h.0);
                let mut t = 0.0;
                while t < far {
                    let Some(i) = l.of(std::array::from_fn(|k| o[k] + d[k] * t)) else { break };
                    own.insert(i as u32);
                    t += l.step;
                }
            }
            own
        })
        .collect();
    all.par_sort_unstable();
    all.dedup();
    all
}

fn quantiles(mut v: Vec<f32>) -> String {
    v.sort_by(f32::total_cmp);
    let at = |q: f32| v.get(((v.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(0.0);
    format!("{:.4}/{:.4}/{:.4}", at(0.25), at(0.5), at(0.75))
}

/// How boxes that planes no cell crosses cut a tile into hold its cells.
#[derive(Default)]
struct Guillotine {
    /// Boxes no further plane cuts, those of one cell, and those whose cells are its connected pieces one for one.
    boxes: usize,
    single: usize,
    pieces: usize,
    /// Cells in all and in boxes of the third kind.
    cells: usize,
    matched: usize,
    /// Boxes with solid in them, and the solid share of each.
    walls: Vec<f32>,
    /// Longest side of each box.
    sides: Vec<f32>,
    /// Planes, by the largest of 512, 256, .. they lie on.
    planes: HashMap<u32, usize>,
    /// Planes that halve their box to a voxel of 16.
    halves: usize,
    cuts: usize,
    /// The boxes no plane cuts that hold more than a cell.
    left: Vec<Bounds>,
}

type Bounds = ([usize; 3], [usize; 3]);

fn guillotine(l: &Lattice, labels: &[u32], b: Bounds, cells: &[(u32, Bounds)], out: &mut Guillotine) {
    let mut best: Option<(usize, usize, usize)> = None;
    for k in 0..3 {
        for p in b.0[k] + 1..b.1[k] {
            // a plane some cell ends at that none crosses, the most even
            if cells.iter().any(|(_, c)| c.0[k] < p && c.1[k] > p) || !cells.iter().any(|(_, c)| c.1[k] <= p) || !cells.iter().any(|(_, c)| c.0[k] >= p) {
                continue;
            }
            let low = cells.iter().filter(|(_, c)| c.1[k] <= p).count();
            let even = low.min(cells.len() - low);
            if best.is_none_or(|b| even > b.0) {
                best = Some((even, k, p));
            }
        }
    }
    if let Some((_, k, p)) = best {
        let at = l.lo[k] + p as f32 * l.step;
        let on = [512.0, 256.0, 128.0, 64.0, 32.0].into_iter().find(|by| (at / by).fract() == 0.0).unwrap_or(16.0);
        *out.planes.entry(on as u32).or_default() += 1;
        out.cuts += 1;
        out.halves += usize::from((2 * p).abs_diff(b.0[k] + b.1[k]) <= 2);
        let (mut low, mut high) = (b, b);
        (low.1[k], high.0[k]) = (p, p);
        let (x, y): (Vec<_>, Vec<_>) = cells.iter().partition(|(_, c)| c.1[k] <= p);
        guillotine(l, labels, low, &x, out);
        guillotine(l, labels, high, &y, out);
        return;
    }
    let size: [usize; 3] = std::array::from_fn(|k| b.1[k] - b.0[k]);
    let of = |i: [usize; 3]| i[0] + size[0] * (i[1] + size[1] * i[2]);
    let mut done = vec![false; size.iter().product()];
    let (mut pieces, mut solid, mut same) = (0, 0, true);
    for z in 0..size[2] {
        for y in 0..size[1] {
            for x in 0..size[0] {
                let label = |i: [usize; 3]| labels[l.index(std::array::from_fn(|k| b.0[k] + i[k]))];
                let c = label([x, y, z]);
                solid += usize::from(c >= NONE);
                if c >= NONE || std::mem::replace(&mut done[of([x, y, z])], true) {
                    continue;
                }
                pieces += 1;
                let mut todo = vec![[x, y, z]];
                while let Some(i) = todo.pop() {
                    same &= label(i) == c;
                    for k in 0..3 {
                        for j in [i[k].wrapping_sub(1), i[k] + 1] {
                            let mut n = i;
                            n[k] = j;
                            if j < size[k] && label(n) < NONE && !std::mem::replace(&mut done[of(n)], true) {
                                todo.push(n);
                            }
                        }
                    }
                }
            }
        }
    }
    if cells.len() > 1 {
        out.left.push(b);
    }
    out.boxes += 1;
    out.cells += cells.len();
    out.single += usize::from(cells.len() == 1);
    if same && pieces == cells.len() {
        out.pieces += 1;
        out.matched += cells.len();
    }
    if solid > 0 {
        out.walls.push(solid as f32 / done.len() as f32);
    }
    out.sides.push(size.iter().copied().max().unwrap_or(0) as f32 * l.step);
}

struct Box3 {
    lo: [usize; 3],
    hi: [usize; 3],
    points: Vec<u32>,
}

/// Prints how `tome` cuts the seen points, one `name value` line each.
fn measure(l: &Lattice, labels: &[u32], seen: &[u32], m: &Model, tris: &[Tri], bins: &TriGrid) {
    let looked: HashSet<u32> = seen.iter().map(|&i| labels[i as usize]).filter(|&c| c < NONE).collect();
    let lost = seen.iter().filter(|&&i| labels[i as usize] >= NONE).count();
    println!("seen points {} in solid {:.3}", seen.len(), lost as f32 / seen.len() as f32);
    let mut cells: HashMap<u32, Box3> = HashMap::new();
    for (i, c) in labels.iter().enumerate().filter(|(_, c)| looked.contains(c)) {
        let v = l.at(i);
        let b = cells.entry(*c).or_insert(Box3 { lo: v, hi: v, points: Vec::new() });
        for k in 0..3 {
            b.lo[k] = b.lo[k].min(v[k]);
            b.hi[k] = b.hi[k].max(v[k]);
        }
        b.points.push(i as u32);
    }
    let share = |b: &Box3| b.points.len() as f32 / (0..3).map(|k| b.hi[k] - b.lo[k] + 1).product::<usize>() as f32;
    let span = |b: &Box3| (0..3).map(|k| (b.hi[k] - b.lo[k] + 1) as f32 * l.step).fold(0.0, f32::max);
    let side = |b: &Box3| (b.points.len() as f32).cbrt() * l.step;
    println!("cells seen {}", cells.len());
    println!("cube root of volume, by cell {} by point {}", quantiles(cells.values().map(side).collect()), quantiles(seen.iter().filter_map(|&i| cells.get(&labels[i as usize])).map(side).collect()));
    println!("longest side, by cell {} by point {}", quantiles(cells.values().map(span).collect()), quantiles(seen.iter().filter_map(|&i| cells.get(&labels[i as usize])).map(span).collect()));
    println!("share of its box, by cell {} by point {}", quantiles(cells.values().map(share).collect()), quantiles(seen.iter().filter_map(|&i| cells.get(&labels[i as usize])).map(share).collect()));

    let tall = |b: &Box3| (b.hi[2] - b.lo[2] + 1) as f32 * l.step;
    println!("height, by cell {} by point {}", quantiles(cells.values().map(tall).collect()), quantiles(seen.iter().filter_map(|&i| cells.get(&labels[i as usize])).map(tall).collect()));
    // locators give a floor's own voxels to a cell too, so triangles say where floors are: per cell, columns of its points
    // a level triangle splits with 64 units of the cell left on both sides
    let floored: HashMap<u32, f32> = cells
        .par_iter()
        .map(|(&c, b)| {
            let mut columns: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
            for &i in &b.points {
                let v = l.at(i as usize);
                let e = columns.entry((v[0], v[1])).or_insert((v[2], v[2]));
                *e = (e.0.min(v[2]), e.1.max(v[2]));
            }
            let split = columns
                .iter()
                .filter(|&(&(x, y), &(lo, hi))| {
                    let (p, len) = (l.middle(l.index([x, y, lo])), (hi - lo) as f32 * l.step);
                    len > 128.0
                        && bins.any_on_segment([p[0], p[1], p[2] + 64.0], [0.0, 0.0, 1.0], len - 128.0, |i| {
                            let [a, b, c] = tris[i as usize];
                            let n = cross(minus(b, a), minus(c, a));
                            n[2].abs() > 0.7 * dot(n, n).sqrt() && ray_hits([p[0], p[1], p[2] + 64.0], [0.0, 0.0, 1.0], &tris[i as usize], len - 128.0)
                        })
                })
                .count();
            (c, split as f32 / columns.len() as f32)
        })
        .collect();
    for least in [0.1, 0.5] {
        let on: HashSet<u32> = floored.iter().filter(|f| *f.1 >= least).map(|f| *f.0).collect();
        println!(
            "cells a level surface parts over {least} of their plan: {:.3}, of points {:.3}",
            on.len() as f32 / cells.len() as f32,
            seen.iter().filter(|&&i| on.contains(&labels[i as usize])).count() as f32 / seen.len() as f32
        );
    }
    // pairs of points of a cell: whether the line between stays in the cell, and whether geometry is on it
    let (inside, clear, tried) = cells
        .par_iter()
        .filter(|(_, b)| b.points.len() > 1)
        .map(|(&c, b)| {
            let (mut inside, mut clear) = (0, 0);
            for j in 0..PAIRS {
                let pick = |s: u64| l.middle(b.points[(noise(u64::from(c) << 20 | (j as u64) << 1 | s) * b.points.len() as f32) as usize] as usize);
                let (p, q) = (pick(0), pick(1));
                let d: [f32; 3] = std::array::from_fn(|k| q[k] - p[k]);
                let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                let steps = (len / l.step).ceil().max(1.0) as usize;
                inside += usize::from((0..=steps).all(|s| l.of(std::array::from_fn(|k| p[k] + d[k] * s as f32 / steps as f32)).is_some_and(|i| labels[i] == c)));
                let u = d.map(|c| c / len.max(1e-3));
                clear += usize::from(len < 1.0 || !bins.any_on_segment(p, u, len, |i| ray_hits(p, u, &tris[i as usize], len)));
            }
            (inside, clear, PAIRS)
        })
        .reduce(|| (0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));
    println!("point pairs of a cell joined inside it {:.3}, with nothing between {:.3}", inside as f32 / tried as f32, clear as f32 / tried as f32);

    // by 512 cube of the world: connected pieces of free space in it, and the cells they hold
    let cube = |i: usize| l.middle(i).map(|c| (c / CUBE).floor() as i32);
    let mut piece: HashMap<u32, u32> = HashMap::new();
    let (mut pieces, mut one, mut held) = (0u32, 0usize, 0usize);
    let mut of: HashMap<u32, HashSet<u32>> = HashMap::new();
    for &s in seen.iter().filter(|&&i| labels[i as usize] < NONE) {
        if piece.contains_key(&s) {
            continue;
        }
        let (mut todo, mut own) = (vec![s], HashSet::new());
        piece.insert(s, pieces);
        while let Some(i) = todo.pop() {
            own.insert(labels[i as usize]);
            let v = l.at(i as usize);
            for k in 0..3 {
                for up in [false, true] {
                    if if up { v[k] + 1 >= l.n[k] } else { v[k] == 0 } {
                        continue;
                    }
                    let stride = [1, l.n[0], l.n[0] * l.n[1]][k];
                    let j = if up { i as usize + stride } else { i as usize - stride };
                    if labels[j] < NONE && cube(j) == cube(i as usize) && !piece.contains_key(&(j as u32)) {
                        piece.insert(j as u32, pieces);
                        todo.push(j as u32);
                    }
                }
            }
        }
        one += usize::from(own.len() == 1);
        held += own.len();
        own.iter().for_each(|&c| _ = of.entry(c).or_default().insert(pieces));
        pieces += 1;
    }
    println!("connected pieces of 512 cubes {pieces}, of one cell {:.3}, cells a piece {:.2}, pieces a cell {:.2}", one as f32 / pieces as f32, held as f32 / pieces as f32, of.values().map(HashSet::len).sum::<usize>() as f32 / of.len() as f32);

    let mut within: HashMap<u32, Vec<(u32, Bounds)>> = HashMap::new();
    let tiles: HashSet<u32> = looked.iter().map(|c| c >> 12).collect();
    let mut every: HashMap<u32, Bounds> = HashMap::new();
    for (i, &c) in labels.iter().enumerate().filter(|(_, c)| **c < NONE && tiles.contains(&(**c >> 12))) {
        let v = l.at(i);
        let b = every.entry(c).or_insert((v, v));
        for k in 0..3 {
            b.0[k] = b.0[k].min(v[k]);
            b.1[k] = b.1[k].max(v[k] + 1);
        }
    }
    every.into_iter().for_each(|(c, b)| within.entry(c >> 12).or_default().push((c, b)));
    let mut g = Guillotine::default();
    for (t, mut own) in within {
        own.sort_unstable();
        let r = &m.items[t as usize].region;
        let to = |p: [f32; 3]| std::array::from_fn(|k| (((p[k] - l.lo[k]) / l.step).round().max(0.0) as usize).min(l.n[k]));
        guillotine(l, labels, (to(r.min), to(r.max)), &own, &mut g);
    }
    // where two cells touch: whether geometry is within a step and a half of there, on the line across
    let walled = |i: usize, k: usize| {
        let mut p = l.middle(i);
        p[k] -= l.step;
        let d: [f32; 3] = std::array::from_fn(|a| f32::from(u8::from(a == k)));
        bins.any_on_segment(p, d, 3.0 * l.step, |t| ray_hits(p, d, &tris[t as usize], 3.0 * l.step))
    };
    let (shut, met) = g
        .left
        .par_iter()
        .map(|b| {
            let (mut shut, mut met) = (0usize, 0usize);
            for z in b.0[2]..b.1[2] {
                for y in b.0[1]..b.1[1] {
                    for x in b.0[0]..b.1[0] {
                        let v = [x, y, z];
                        let i = l.index(v);
                        for k in (0..3).filter(|&k| v[k] + 1 < b.1[k]) {
                            let j = i + [1, l.n[0], l.n[0] * l.n[1]][k];
                            if labels[i] < NONE && labels[j] < NONE && labels[i] != labels[j] && looked.contains(&labels[i]) && looked.contains(&labels[j]) {
                                met += 1;
                                shut += usize::from(walled(i, k));
                            }
                        }
                    }
                }
            }
            (shut, met)
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    println!("contact of seen cells in boxes no plane cuts {met}, at geometry {:.3}", shut as f32 / met.max(1) as f32);
    let sum = g.boxes.max(1) as f32;
    println!(
        "tiles {}: planes no cell crosses leave {} boxes, of one cell {:.3}, whose cells are their connected pieces {:.3} with {:.3} of the cells",
        tiles.len(),
        g.boxes,
        g.single as f32 / sum,
        g.pieces as f32 / sum,
        g.matched as f32 / g.cells.max(1) as f32
    );
    println!("boxes with solid in them {:.3}, its share {}, longest side of a box {}", g.walls.len() as f32 / sum, quantiles(g.walls), quantiles(g.sides));
    let mut planes: Vec<_> = g.planes.into_iter().collect();
    planes.sort_unstable_by(|a, b| b.cmp(a));
    println!("cuts {}, in the middle {:.3}, on multiples of {:?}", g.cuts, g.halves as f32 / g.cuts.max(1) as f32, planes);

    // faces between cells: (a, b, axis, plane) -> points
    let mut faces: HashMap<(u32, u32, usize, usize), Vec<u32>> = HashMap::new();
    let mut slab: HashMap<(u32, usize, usize), usize> = HashMap::new();
    for (&c, b) in &cells {
        for &i in &b.points {
            let v = l.at(i as usize);
            for k in 0..3 {
                *slab.entry((c, k, v[k])).or_default() += 1;
                if let Some(j) = l.up(i as usize, k)
                    && labels[j] < NONE
                    && labels[j] != c
                {
                    faces.entry((c, labels[j], k, v[k] + 1)).or_default().push(i);
                }
            }
        }
    }
    let total: usize = faces.values().map(Vec::len).sum();
    let on = |by: f32| {
        let n: usize = faces.iter().filter(|((_, _, k, p), _)| ((l.lo[*k] + *p as f32 * l.step) / by).fract().abs() < 1e-3).map(|(_, v)| v.len()).sum();
        n as f32 / total as f32
    };
    // of all contact, that at geometry, and of the rest that on the planes
    let mut by = [[0usize; 2]; 2];
    for (&(_, _, k, p), v) in &faces {
        let tiled = ((l.lo[k] + p as f32 * l.step) / 128.0).fract().abs() < 1e-3;
        let shut = v.par_iter().filter(|&&i| walled(i as usize, k)).count();
        by[usize::from(tiled)][1] += shut;
        by[usize::from(tiled)][0] += v.len() - shut;
    }
    println!(
        "contact at geometry {:.3}; of that in the open, on planes of 128 {:.3}",
        (by[0][1] + by[1][1]) as f32 / total as f32,
        by[1][0] as f32 / (by[0][0] + by[1][0]).max(1) as f32
    );
    println!("area between cells on planes of 512 {:.3} 256 {:.3} 128 {:.3} 64 {:.3}", on(512.0), on(256.0), on(128.0), on(64.0));
    let level: usize = faces.iter().filter(|(f, _)| f.2 == 2).map(|(_, v)| v.len()).sum();
    let tiled: usize = faces.iter().filter(|(f, _)| f.2 == 2 && ((l.lo[2] + f.3 as f32 * l.step) / CUBE).fract().abs() < 1e-3).map(|(_, v)| v.len()).sum();
    println!("of it level {:.3}, of that on planes of 512 {:.3}", level as f32 / total as f32, tiled as f32 / level as f32);
    let mut pairs: HashMap<(u32, u32), (usize, HashSet<(usize, usize)>)> = HashMap::new();
    for (&(a, b, k, p), v) in &faces {
        let e = pairs.entry((a.min(b), a.max(b))).or_default();
        e.0 += v.len();
        e.1.insert((k, p));
    }
    let planes: Vec<f32> = pairs.values().map(|p| p.1.len() as f32).collect();
    let one = planes.iter().filter(|&&p| p == 1.0).count() as f32 / planes.len().max(1) as f32;
    println!("neighbours a cell {:.2}, planes a pair {:.2}, pairs on one plane {:.3}", 2.0 * pairs.len() as f32 / cells.len() as f32, planes.iter().sum::<f32>() / planes.len().max(1) as f32, one);
    // how much of the smaller cell's cross-section beside it an opening is, and of its widest
    let (mut beside, mut widest) = (Vec::new(), Vec::new());
    for (&(a, b, k, p), v) in &faces {
        let (Some(x), Some(y)) = (cells.get(&a), cells.get(&b)) else { continue };
        let most = |c: u32, b: &Box3| (b.lo[k]..=b.hi[k]).filter_map(|q| slab.get(&(c, k, q))).max().copied().unwrap_or(1);
        let next = |c: u32, q: usize| slab.get(&(c, k, q)).copied().unwrap_or(1);
        for _ in 0..v.len().div_ceil(16) {
            beside.push(v.len() as f32 / next(a, p - 1).min(next(b, p)) as f32);
            widest.push(v.len() as f32 / most(a, x).min(most(b, y)) as f32);
        }
    }
    println!("opening over the smaller cross-section beside it {}, over its widest {}", quantiles(beside), quantiles(widest));

    // portal records out of the seen cells
    let (mut records, mut inner, mut area, mut open, mut sides) = (0usize, 0usize, 0.0f64, 0.0f64, Vec::new());
    let coarse: HashSet<usize> = m.items.iter().enumerate().filter(|(_, i)| i.axis.is_some()).map(|(i, _)| i).collect();
    let mut lists = 0;
    for b in m.blocks.iter().filter(|b| !coarse.contains(&b.item)) {
        for (ci, c) in b.cells.iter().enumerate().filter(|(ci, _)| looked.contains(&((b.item as u32) << 12 | *ci as u32))) {
            let own = (b.item as u32) << 12 | ci as u32;
            lists += c.targets.len();
            records += c.records.len();
            for w in b.records[c.records.clone()].iter().filter(|w| w[0] & 3 << 27 == 0) {
                let to = (w[0] & 0x3FF_FFFF) << 12 | w[1] >> 16;
                if !cells.contains_key(&to) {
                    continue;
                }
                inner += 1;
                let k = (w[0] >> 30) as usize;
                let len = |x: u32, k: usize| f64::from((x & 0xFFFF) as f32 - (x >> 16) as f32) * f64::from(b.s[k]);
                let a = (len(w[2], (k + 1) % 3) * len(w[3], (k + 2) % 3)).abs();
                area += a;
                sides.push(a.sqrt() as f32);
                _ = own;
            }
        }
    }
    for ((a, b, ..), v) in &faces {
        if cells.contains_key(a) && cells.contains_key(b) {
            open += 2.0 * v.len() as f64 * f64::from(l.step * l.step);
        }
    }
    // per cell its box's least side, and the least over the axes of its volume over its shadow along one
    let mut held: HashMap<u32, usize> = HashMap::new();
    for b in m.blocks.iter().filter(|b| !coarse.contains(&b.item)) {
        for (ci, c) in b.cells.iter().enumerate() {
            held.insert((b.item as u32) << 12 | ci as u32, c.records.len());
        }
    }
    let thick: HashMap<u32, [f32; 3]> = cells
        .par_iter()
        .map(|(&c, b)| {
            let e: [f32; 3] = std::array::from_fn(|k| (b.hi[k] - b.lo[k] + 1) as f32 * l.step);
            let least = |v: [f32; 3]| v.into_iter().fold(f32::INFINITY, f32::min);
            let deep = std::array::from_fn(|k| {
                let shadow: HashSet<(usize, usize)> = b.points.iter().map(|&i| l.at(i as usize)).map(|v| (v[(k + 1) % 3], v[(k + 2) % 3])).collect();
                b.points.len() as f32 / shadow.len() as f32 * l.step
            });
            (c, [least(e), least(deep), least(e) / e.into_iter().fold(0.0, f32::max)])
        })
        .collect();
    let all: usize = thick.keys().filter_map(|c| held.get(c)).sum();
    for (which, name) in [(0, "least side"), (1, "mean depth")] {
        println!("{name} of a cell {}, by point {}", quantiles(thick.values().map(|t| t[which]).collect()), quantiles(seen.iter().filter_map(|&i| thick.get(&labels[i as usize])).map(|t| t[which]).collect()));
        for most in [32.0, 64.0] {
            let on: HashSet<u32> = thick.iter().filter(|t| t.1[which] < most).map(|t| *t.0).collect();
            println!(
                "{name} under {most}: cells {:.3}, points {:.4}, records {:.3}",
                on.len() as f32 / cells.len() as f32,
                seen.iter().filter(|&&i| on.contains(&labels[i as usize])).count() as f32 / seen.len() as f32,
                on.iter().filter_map(|c| held.get(c)).sum::<usize>() as f32 / all.max(1) as f32
            );
        }
    }
    println!("least side over longest {}", quantiles(thick.values().map(|t| t[2]).collect()));
    println!("records a cell {:.2}, between seen leaf cells {:.2}, side {}, area over the openings' {:.3}", records as f32 / cells.len() as f32, inner as f32 / cells.len() as f32, quantiles(sides), area / open);
    println!("targets a cell {:.1}", lists as f32 / cells.len() as f32);
}

/// How a tome holds the free piece each 128 cube has where eyes see: whether it is one cell with what it opens widest to
/// beside it, by how thin it is and by the lattice that plane is on.
fn clipped(l: &Lattice, labels: &[u32], seen: &[u32], tris: &[Tri]) {
    let hi = std::array::from_fn(|k| l.lo[k] + l.n[k] as f32 * l.step);
    let g = previsibine::voxel::Grid::new(l.lo, hi, 16.0);
    g.rasterise(tris, 0.0, None);
    let looked: HashSet<u32> = seen.iter().copied().collect();
    let point = |v: [usize; 3]| l.of(std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + 0.5) * g.size));
    let label = |v: [usize; 3]| point(v).map_or(NONE, |i| labels[i]);
    let mut by: HashMap<(usize, usize), [usize; 3]> = HashMap::new();
    let mut held: HashMap<u32, usize> = HashMap::new();
    for p in previsibine::fine::pieces(&g).iter().filter(|p| p.voxels.iter().any(|&v| point(v).is_some_and(|i| looked.contains(&(i as u32))))) {
        let same = p.across.iter().filter(|a| label(a[0]) == label(a[1])).count() * 2 > p.across.len();
        let at = g.origin[p.axis] + p.plane as f32 * g.size;
        let on = [512.0f32, 256.0, 128.0].into_iter().position(|s| (at / s).fract() == 0.0).unwrap_or(2);
        let own: HashSet<u32> = p.voxels.iter().map(|&v| label(v)).collect();
        let e = by.entry((p.thin.div_ceil(2).min(4), on)).or_default();
        e[0] += 1;
        e[1] += usize::from(same);
        e[2] += usize::from(own.len() == 1);
        for c in own {
            *held.entry(c).or_default() += 1;
        }
    }
    let mut by: Vec<_> = by.into_iter().collect();
    by.sort();
    for ((thin, on), e) in by {
        println!("pieces up to {} thin, widest way on a plane of {}: {}, one cell with what is across {:.3}, all of it one cell {:.3}", thin * 32, [512, 256, 128][on], e[0], e[1] as f32 / e[0] as f32, e[2] as f32 / e[0] as f32);
    }
    println!("cells of one piece {:.3}", held.values().filter(|&&n| n == 1).count() as f32 / held.len() as f32);
}

/// Portals between leaf cells: axis, plane, spans of the next two axes.
fn portals(m: &Model) -> Vec<(usize, f32, [[f32; 2]; 2])> {
    let leaf = |i: usize| m.items[i].axis.is_none();
    let mut out = Vec::new();
    for b in m.blocks.iter().filter(|b| leaf(b.item)) {
        for w in b.records.iter().filter(|w| w[0] & 3 << 27 == 0 && leaf((w[0] & 0x3FF_FFFF) as usize)) {
            let k = (w[0] >> 30) as usize;
            let world = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
            let span = |x: u32, k: usize| [world(k, x >> 16), world(k, x & 0xFFFF)];
            out.push((k, world(k, w[1] & 0xFFFF), [span(w[2], (k + 1) % 3), span(w[3], (k + 2) % 3)]));
        }
    }
    out
}

fn tone(c: u32) -> [f32; 3] {
    let q = c.wrapping_mul(2_654_435_761);
    std::array::from_fn(|k| 100.0 + (q >> (8 * k + 4) & 0xFF) as f32 * 0.6)
}

/// The cut across `axis` at `z` as a PNG: a colour a cell, paler where nothing is seen, solid dark, cell borders black, 512
/// cubes shaded, portals green, the triangles cut red.
#[allow(clippy::too_many_arguments)] // all a picture shows
fn cut(path: &str, l: &Lattice, labels: &[u32], sees: &HashSet<u32>, tris: &[Tri], portals: &[(usize, f32, [[f32; 2]; 2])], axis: usize, z: f32, clip: [[f32; 2]; 2]) -> Result<(), String> {
    let (u, v) = [(1, 2), (0, 2), (0, 1)][axis];
    let layer = ((z - l.lo[axis]) / l.step) as usize;
    if layer >= l.n[axis] {
        return Err(format!("no layer at {z}"));
    }
    const ZOOM: usize = 4;
    let ax = [u, v];
    let from: [usize; 2] = std::array::from_fn(|k| ((clip[0][k] - l.lo[ax[k]]) / l.step).max(0.0) as usize);
    let to: [usize; 2] = std::array::from_fn(|k| (((clip[1][k] - l.lo[ax[k]]) / l.step).max(0.0) as usize).min(l.n[ax[k]]));
    let (w, h) = ((to[0] - from[0]) * ZOOM, (to[1] - from[1]) * ZOOM);
    let mut px = vec![[0u8; 3]; w * h];
    let index = |x: usize, y: usize| {
        let mut i = [layer; 3];
        (i[u], i[v]) = (x, y);
        l.index(i)
    };
    for y in 0..h {
        for x in 0..w {
            let (cx, cy) = (from[0] + x / ZOOM, from[1] + y / ZOOM);
            let c = labels[index(cx, cy)];
            let near = |dx: usize, dy: usize| cx + dx < l.n[u] && cy + dy < l.n[v] && labels[index(cx + dx, cy + dy)] != c;
            let edge = x % ZOOM == ZOOM - 1 && near(1, 0) || y % ZOOM == ZOOM - 1 && near(0, 1);
            let rgb = if c >= NONE {
                [38.0; 3]
            } else if sees.contains(&(index(cx, cy) as u32)) {
                tone(c)
            } else {
                tone(c).map(|t| 50.0 + t * 0.2)
            };
            let cube = |x: usize, k: usize| ((l.lo[ax[k]] + (from[k] as f32 + x as f32 / ZOOM as f32) * l.step) / CUBE).fract().abs() * CUBE < l.step / ZOOM as f32;
            let c = if edge { [10.0; 3] } else if cube(x, 0) || cube(y, 1) { rgb.map(|c| c * 0.75) } else { rgb };
            px[(h - 1 - y) * w + x] = c.map(|c| c as u8);
        }
    }
    let scale = ZOOM as f32 / l.step;
    let mut line = |a: [f32; 2], b: [f32; 2], wide: usize, rgb: [u8; 3]| {
        let n = ((b[0] - a[0]).hypot(b[1] - a[1]) * scale).ceil().max(1.0) as usize;
        for s in 0..=n {
            let p: [f32; 2] = std::array::from_fn(|k| (a[k] + (b[k] - a[k]) * s as f32 / n as f32 - l.lo[ax[k]] - from[k] as f32 * l.step) * scale);
            for d in 0..wide * wide {
                let (x, y) = (p[0] + (d % wide) as f32, p[1] + (d / wide) as f32);
                if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
                    px[(h - 1 - y as usize) * w + x as usize] = rgb;
                }
            }
        }
    };
    let z = l.lo[axis] + (layer as f32 + 0.5) * l.step;
    for t in tris.iter().filter(|t| t.iter().any(|p| p[axis] < z) && t.iter().any(|p| p[axis] >= z)) {
        let ends: Vec<[f32; 2]> = (0..3)
            .filter_map(|i| {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                ((a[axis] < z) != (b[axis] < z)).then(|| {
                    let s = (z - a[axis]) / (b[axis] - a[axis]);
                    ax.map(|k| a[k] + (b[k] - a[k]) * s)
                })
            })
            .collect();
        if let [a, b] = ends[..] {
            line(a, b, 1, [255, 60, 40]);
        }
    }
    for &(k, at, spans) in portals.iter().filter(|p| p.0 != axis) {
        // the span along the cut's axis holds it, the other is the line
        let (across, along) = if (k + 1) % 3 == axis { (spans[0], spans[1]) } else { (spans[1], spans[0]) };
        if across[0] <= z && z <= across[1] {
            let end = |q: f32| ax.map(|a| if a == k { at } else { q });
            line(end(along[0] + 0.5 * l.step), end(along[1] - 0.5 * l.step), 2, [40, 255, 90]);
        }
    }
    png(path, w, h, &px)
}

/// What the eye of `v` sees, lit by how surfaces face it, each in the colour of the cell in front of it.
fn look(path: &str, locator: &uvd::Locator, v: &crate::previs::query::View, tris: &[Tri], bins: &TriGrid) -> Result<(), String> {
    let w = 1280;
    let h = (w as f32 * v.ty / v.tx) as usize;
    let seen: Vec<(u32, f32, f32)> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let x = ((i % w) as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let y = 1.0 - ((i / w) as f32 + 0.5) / h as f32 * 2.0;
            let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k]);
            let len = dot(d, d).sqrt();
            let d = d.map(|c| c / len);
            let Some((t, i)) = first(bins, tris, v.eye, d) else { return (NONE, 1.0, 0.0) };
            let [a, b, c] = tris[i as usize];
            let n = cross(minus(b, a), minus(c, a));
            let facing = (dot(n, d) / dot(n, n).sqrt().max(1e-9)).abs();
            // voxels a wall touches are solid, so back off until in a cell
            let cell = (1..=8)
                .find_map(|s| match locator.locate(std::array::from_fn(|k| v.eye[k] + d[k] * (t - 6.0 * s as f32).max(0.0))) {
                    Ok(uvd::Location::Cell { tile, cell }) => Some((tile as u32) << 12 | cell),
                    _ => None,
                })
                .unwrap_or(NONE);
            (cell, 0.35 + 0.65 * facing, t)
        })
        .collect();
    let px: Vec<[u8; 3]> = (0..w * h)
        .map(|i| {
            let (c, lit, t) = seen[i];
            let near = |j: usize| seen.get(j).is_some_and(|o| o.0 != c && (o.2 - t).abs() < 0.1 * t);
            if near(i + w) || i % w + 1 < w && near(i + 1) {
                return [10; 3];
            }
            (if c == NONE { [70.0; 3] } else { tone(c) }).map(|x| (x * lit) as u8)
        })
        .collect();
    png(path, w, h, &px)
}

fn png(path: &str, w: usize, h: usize, px: &[[u8; 3]]) -> Result<(), String> {
    let mut raw = Vec::with_capacity(h * (3 * w + 1));
    for r in px.chunks(w) {
        raw.push(0);
        raw.extend(r.iter().flatten());
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw).map_err(|e| e.to_string())?;
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8; 4], data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(name);
        crc.update(data);
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(name);
        out.extend(data);
        out.extend(crc.sum().to_be_bytes());
    };
    let head = [&(w as u32).to_be_bytes()[..], &(h as u32).to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &z.finish().map_err(|e| e.to_string())?);
    chunk(b"IEND", &[]);
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

/// Measures the comma separated `tomes` where the eyes of the `x,y,z;...` list see, on a lattice of `step`. With `out` other
/// than "-", pictures `<out>-<tome number>-<cut>.png` of the cuts PVB_ANATOMY_CUTS (z200 y-512), clipped to PVB_ANATOMY_CLIP
/// (two corners in the cut), and of what the poses PVB_ANATOMY_EYES see.
pub fn run(refs: &str, tomes: &str, eyes: &str, step: &str, out: &str, archives: &[String]) -> Result<(), String> {
    let step: f32 = step.parse().map_err(|e| format!("{step}: {e}"))?;
    let tris = depth::occluders(refs, archives)?.opaque.tris;
    let bins = TriGrid::new(&tris, 128.0);
    let eyes: Vec<[f32; 3]> = eyes.split(';').map(point).collect::<Result<_, _>>()?;
    let mut lat: Option<(Lattice, Vec<u32>)> = None;
    for (i, path) in tomes.split(',').enumerate() {
        let data = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let t = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
        let (l, looked) = lat.get_or_insert_with(|| {
            // the first tome's box, on planes of 512
            let Aabb { min, max } = t.aabb();
            let lo = min.map(|c| (c / CUBE).floor() * CUBE);
            let l = Lattice { lo, n: std::array::from_fn(|k| (((max[k] - lo[k]) / CUBE).ceil() * CUBE / step) as usize), step };
            let looked = seen(&l, &tris, &bins, &eyes);
            (l, looked)
        });
        let locator = uvd::Locator::new(&t).map_err(|e| e.to_string())?;
        let labels = lattice(&locator, l.lo, l.n, step);
        println!("== {path}");
        if std::env::var("PVB_ANATOMY_ONLY").is_err() {
            measure(l, &labels, looked, &previs::load(path)?.0, &tris, &bins);
            clipped(l, &labels, looked, &tris);
        }
        if out != "-" {
            let clip = std::env::var("PVB_ANATOMY_CLIP").unwrap_or_else(|_| "-1e9,-1e9;1e9,1e9".into());
            let clip: Vec<Vec<f32>> = clip.split(';').map(|p| p.split(',').filter_map(|c| c.parse().ok()).collect()).collect();
            let sees: HashSet<u32> = looked.iter().copied().collect();
            let ways = portals(&previs::load(path)?.0);
            for c in std::env::var("PVB_ANATOMY_CUTS").unwrap_or_default().split_whitespace() {
                let (axis, at) = c.split_at(1);
                let axis = "xyz".find(axis).ok_or(format!("{c}: not an axis"))?;
                let at = at.parse().map_err(|e| format!("{c}: {e}"))?;
                cut(&format!("{out}-{i}-{c}.png"), l, &labels, &sees, &tris, &ways, axis, at, [[clip[0][0], clip[0][1]], [clip[1][0], clip[1][1]]])?;
            }
            for (n, p) in std::env::var("PVB_ANATOMY_EYES").unwrap_or_default().split_whitespace().enumerate() {
                look(&format!("{out}-{i}-eye{n}.png"), &locator, &previs::view(p)?, &tris, &bins)?;
            }
        }
    }
    Ok(())
}
