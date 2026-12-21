// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What stands in front of the targets previs draws and nobody sees.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rayon::prelude::*;

use super::{Gpu, NONE, camera, resolution, scene};
use crate::previs::model::Model;
use crate::previs::query::{Options, View, holds, query};

/// Units past a surface a ray may get in a tome that stops it there: cells reach into the solid they border.
const SLACK: f32 = 64.0;

/// Where a tome ends a ray, against the surface it hits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum End {
    Before,
    There,
    Past,
}

/// The surface in a pixel: how far it is in units, where each set of tomes ends the ray, and how many times the ray's
/// direction that is.
#[derive(Clone, Copy)]
struct At {
    far: f32,
    end: [End; 2],
    got: [f32; 2],
}

impl End {
    fn name(self) -> &'static str {
        match self {
            Self::Before => "before",
            Self::There => "stops",
            Self::Past => "past",
        }
    }
}

/// How many times `d` a ray from `eye` gets through the portals of the walked leaves, all gates open.
fn reach(m: &Model, eye: [f32; 3], d: [f32; 3]) -> f32 {
    // units a ray may miss a portal by, or a portal lie before the cell
    const EDGE: f32 = 1.0;
    let len = d.iter().map(|x| x * x).sum::<f32>().sqrt();
    let mut stack: Vec<(usize, u32, f32)> = Vec::new();
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_none() && holds(&it.region, eye)) {
        stack.extend(it.block.iter().flat_map(|&b| m.blocks[b].cells_at(eye)).map(|c| (i, c, 0.0)));
    }
    let mut met: BTreeSet<(usize, u32)> = stack.iter().map(|&(i, c, _)| (i, c)).collect();
    let mut best = 0.0f32;
    while let Some((item, cell, from)) = stack.pop() {
        let b = &m.blocks[m.items[item].block.expect("a walked leaf has a block")];
        let c = &b.cells[cell as usize];
        let at = |q: u32, k: usize| q as f32 * b.s[k] + b.lo[k];
        let out = (0..3)
            .filter(|&k| d[k] != 0.0)
            .map(|k| (at(u32::from(if d[k] > 0.0 { c.q[k].1 } else { c.q[k].0 }), k) - eye[k]) / d[k])
            .fold(f32::INFINITY, f32::min);
        best = best.max(out);
        for w in &b.records[c.records.clone()] {
            let to = (w[0] & 0x3FF_FFFF) as usize;
            if w[0] >> 28 & 1 != 0 || m.items.get(to).is_none_or(|it| it.axis.is_some() || it.block.is_none()) {
                continue;
            }
            let (lo, hi) = if w[0] >> 27 & 1 != 0 {
                let k = (w[3] >> 12) as usize;
                let (Some(lo), Some(hi)) = (m.points.get(k), m.points.get(k + 1)) else { continue };
                (*lo, *hi)
            } else {
                let a = (w[0] >> 30) as usize;
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                if (d[a] > 0.0) != (w[0] >> 29 & 1 != 0) {
                    continue;
                }
                let (mut lo, mut hi) = ([0.0; 3], [0.0; 3]);
                (lo[a], hi[a]) = (at(w[1] & 0xFFFF, a), at(w[1] & 0xFFFF, a));
                (lo[u], hi[u]) = (at(w[2] >> 16, u), at(w[2] & 0xFFFF, u));
                (lo[v], hi[v]) = (at(w[3] >> 16, v), at(w[3] & 0xFFFF, v));
                (lo, hi)
            };
            let g = b.grow + EDGE;
            let (mut near, mut far) = (0.0f32, f32::INFINITY);
            for k in 0..3 {
                let (l, h) = (lo[k] - g - eye[k], hi[k] + g - eye[k]);
                if d[k] == 0.0 {
                    if l > 0.0 || h < 0.0 {
                        far = -1.0;
                    }
                    continue;
                }
                let (a, b) = (l / d[k], h / d[k]);
                near = near.max(a.min(b));
                far = far.min(a.max(b));
            }
            if near <= far && far >= from - EDGE / len && met.insert((to, w[1] >> 16)) {
                stack.push((to, w[1] >> 16, near.max(from)));
            }
        }
    }
    best
}

/// How many times `d` it is from the eye to the nearest triangle of `tris` the ray hits, and that one's unit normal,
/// away from the eye.
fn hit(eye: [f32; 3], d: [f32; 3], tris: &[[[f32; 3]; 3]]) -> Option<(f32, [f32; 3])> {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    // the raster's edge rule is not the ray's, so a little outside counts
    const EDGE: f32 = 1e-2;
    tris.iter()
        .filter_map(|t| {
            let (u, v, o) = (sub(t[1], t[0]), sub(t[2], t[0]), sub(eye, t[0]));
            let h = cross(d, v);
            let det = dot(u, h);
            let (a, q) = (dot(o, h) / det, cross(o, u));
            let (b, k) = (dot(d, q) / det, dot(v, q) / det);
            let n = cross(u, v);
            let l = dot(n, n).sqrt().copysign(dot(n, d));
            (a >= -EDGE && b >= -EDGE && a + b <= 1.0 + EDGE && k > 0.0 && l != 0.0).then(|| (k, n.map(|x| x / l)))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Per hidden target and pose a line `hidden <pose> <id> <pixels it would cover> <of these, unresolved>
/// <that rays reach in tomes> <in other>`, then per blocker of it
/// `by <pose> <id> <pixels> <instance> <model#part> <may occlude> <tomes> <other> <mean distance>`, where each set of tomes
/// `stops` the rays at the blocker, ends them `before` it or lets them `past`.
/// Then `all <pose> <model#part> <may occlude> <tomes> <other> <pixels>` over the whole picture.
pub fn run(refs: &str, tomes: &str, other: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let first = tomes.split(',').next().expect("a tome");
    let (mut sc, front) = scene(refs, first, archives, true)?;
    let ((ours, own), (theirs, _)) = (crate::previs::load(tomes)?, crate::previs::load(other)?);
    let (w, h) = resolution()?;
    sc.targets = sc.labels.len();
    let gpu = Gpu::new(&sc, w, h, front)?;
    // clusters are triangle soup, in order
    let mut start = vec![u32::MAX; sc.labels.len() + 1];
    start[sc.labels.len()] = sc.indices.len() as u32;
    for (i, &v) in sc.indices.iter().enumerate().rev() {
        start[sc.vertices[v as usize].id as usize] = i as u32;
    }
    for c in (0..sc.labels.len()).rev() {
        start[c] = start[c].min(start[c + 1]);
    }
    let mut parts: HashMap<usize, Vec<std::ops::Range<u32>>> = HashMap::new();
    for (c, l) in sc.labels.iter().enumerate() {
        let Ok(t) = l.split('\t').next().expect("a target").parse() else { continue };
        let ranges = parts.entry(t).or_default();
        match ranges.last_mut() {
            Some(r) if r.end == start[c] => r.end = start[c + 1],
            _ => ranges.push(start[c]..start[c + 1]),
        }
    }
    let opt = Options { gates: crate::previs::gates()?, ..Options::default() };
    for pose in poses {
        let v = crate::previs::view(pose)?;
        let o = query(&ours, &v, &opt);
        if let Some((j, f)) = o.fail {
            eprintln!("{pose}: job {j} {f:?}");
            continue;
        }
        let cam = camera(pose, w, h)?;
        let (all, ..) = gpu.render(&cam)?;
        let seen: BTreeSet<usize> =
            all.iter().filter(|&&c| c != NONE).filter_map(|&c| sc.labels[c as usize].split('\t').next()?.parse().ok()).collect();
        let at: Vec<Option<At>> = all
            .par_iter()
            .enumerate()
            .map(|(i, &c)| {
                let c = (c != NONE).then_some(c as usize)?;
                let d = ray(&v, i as u32 % w, i as u32 / w, w, h);
                let (far, n) = hit(v.eye, d, &triangles(&sc, &start, c))?;
                // along the surface's normal, so that a grazing ray may run on over the ground it hits
                let into: f32 = (0..3).map(|k| d[k] * n[k]).sum();
                let got = [reach(&ours, v.eye, d), reach(&theirs, v.eye, d)];
                let end = got.map(|r| match (r - far) * into {
                    past if past > SLACK => End::Past,
                    past if past < -SLACK => End::Before,
                    _ => End::There,
                });
                Some(At { far: far * d.iter().map(|x| x * x).sum::<f32>().sqrt(), end, got })
            })
            .collect();
        let mut whole: BTreeMap<(&str, &str, End, End), u32> = BTreeMap::new();
        for (c, at) in all.iter().zip(&at) {
            let Some(At { end: [a, b], .. }) = *at else { continue };
            let model = sc.labels[*c as usize].split('\t').nth(2).unwrap_or("?");
            *whole.entry((model, sc.occludes[*c as usize], a, b)).or_default() += 1;
        }
        for ((model, why, a, b), n) in whole {
            println!("all\t{pose}\t{model}\t{why}\t{}\t{}\t{n}", a.name(), b.name());
        }
        for t in (0..own).filter(|t| o.visible[*t] && !seen.contains(t)) {
            let id = ours.targets[t].id;
            let ids = match parts.get(&t) {
                Some(r) => gpu.render_some(&cam, r)?.0,
                None => Vec::new(),
            };
            let mut by: BTreeMap<(&str, &str, &str, End, End), (u32, f32)> = BTreeMap::new();
            let (mut covers, mut lost, mut open) = (0, 0, [0, 0]);
            for (i, &own) in ids.iter().enumerate().filter(|(_, c)| **c != NONE) {
                covers += 1;
                let Some(At { far, end: [a, b], got }) = at[i] else {
                    lost += 1;
                    continue;
                };
                let d = ray(&v, i as u32 % w, i as u32 / w, w, h);
                if let Some((there, n)) = hit(v.eye, d, &triangles(&sc, &start, own as usize)) {
                    let into: f32 = (0..3).map(|k| d[k] * n[k]).sum();
                    for k in 0..2 {
                        open[k] += u32::from((got[k] - there) * into >= -SLACK);
                    }
                }
                let mut l = sc.labels[all[i] as usize].split('\t').skip(1);
                let (inst, model) = (l.next().unwrap_or("?"), l.next().unwrap_or("?"));
                let e = by.entry((inst, model, sc.occludes[all[i] as usize], a, b)).or_default();
                *e = (e.0 + 1, e.1 + far);
            }
            println!("hidden\t{pose}\t{id:08x}\t{covers}\t{lost}\t{}\t{}", open[0], open[1]);
            for ((inst, model, why, a, b), (n, far)) in by {
                println!("by\t{pose}\t{id:08x}\t{n}\t{inst}\t{model}\t{why}\t{}\t{}\t{:.0}", a.name(), b.name(), far / n as f32);
            }
        }
    }
    Ok(())
}

fn triangles(sc: &super::Scene, start: &[u32], cluster: usize) -> Vec<[[f32; 3]; 3]> {
    let r = start[cluster] as usize..start[cluster + 1] as usize;
    sc.indices[r].as_chunks::<3>().0.iter().map(|t| t.map(|i| sc.vertices[i as usize].pos)).collect()
}

/// Through the middle of a pixel, one unit deep.
fn ray(v: &View, x: u32, y: u32, w: u32, h: u32) -> [f32; 3] {
    let ty = v.tx * h as f32 / w as f32;
    let (nx, ny) = (2.0 * (x as f32 + 0.5) / w as f32 - 1.0, 1.0 - 2.0 * (y as f32 + 0.5) / h as f32);
    std::array::from_fn(|k| v.fwd[k] + nx * v.tx * v.right[k] + ny * ty * v.up[k])
}
