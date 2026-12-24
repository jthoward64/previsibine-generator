// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! How often a cell's way in and way out are one the walk joins and sight does not.

use std::collections::HashMap;

use previsibine::sight::{NONE, Ray};

use crate::previs::{self, graph::Key};

/// Lines tried from a way in to a way out.
const LINES: usize = 24;

struct Way {
    axis: usize,
    side: usize,
    lo: [f32; 3],
    hi: [f32; 3],
    to: Key,
}

/// For the leaf cells of `tomes` with their middle within `radius` of `at` on the ground and 1024 of its height: the
/// pairs of a way in and a way out, those no line passes the scene's occluders between, and the flow (form factor)
/// between them that is blocked, by the longest side of the cell. `PVB_TRANSIT_CELLS=1` prints each cell.
pub fn run(refs: &str, tomes: &str, at: &str, radius: &str, archives: &[String]) -> Result<(), String> {
    let at: Vec<f32> = at.split(',').take(3).map(|c| c.parse().map_err(|e| format!("{at}: {e}"))).collect::<Result<_, _>>()?;
    let radius: f32 = radius.parse().map_err(|e| format!("{radius}: {e}"))?;
    let g = crate::depth::occluders(refs, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    let (m, _) = previs::load(tomes)?;
    let leaf = |i: usize| m.items[i].axis.is_none();
    let (mut out, mut into): (HashMap<Key, Vec<Way>>, HashMap<Key, Vec<Way>>) = Default::default();
    let mut boxes: HashMap<Key, ([f32; 3], [f32; 3], usize)> = HashMap::new();
    for b in m.blocks.iter().filter(|b| leaf(b.item)) {
        for (ci, c) in b.cells.iter().enumerate() {
            let w = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
            let (lo, hi) = (std::array::from_fn(|k| w(k, c.q[k].0.into())), std::array::from_fn(|k| w(k, c.q[k].1.into())));
            boxes.insert((b.item, ci as u32), (lo, hi, c.targets.len()));
            for r in &b.records[c.records.clone()] {
                let (gate, boundary, item) = (r[0] >> 27 & 1 == 1, r[0] >> 28 & 1 == 1, (r[0] & 0x3FF_FFFF) as usize);
                if gate || boundary || !leaf(item) {
                    continue;
                }
                let (axis, side) = ((r[0] >> 30) as usize, (r[0] >> 29 & 1) as usize);
                let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                let (mut lo, mut hi) = ([w(axis, r[1] & 0xFFFF); 3], [w(axis, r[1] & 0xFFFF); 3]);
                (lo[u], hi[u]) = (w(u, r[2] >> 16), w(u, r[2] & 0xFFFF));
                (lo[v], hi[v]) = (w(v, r[3] >> 16), w(v, r[3] & 0xFFFF));
                let to = (item, r[1] >> 16);
                let from = (b.item, ci as u32);
                out.entry(from).or_default().push(Way { axis, side, lo, hi, to });
                into.entry(to).or_default().push(Way { axis, side, lo, hi, to: from });
            }
        }
    }
    let near = |(lo, hi, _): &([f32; 3], [f32; 3], usize)| {
        let mid: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        (mid[0] - at[0]).hypot(mid[1] - at[1]) <= radius && (mid[2] - at[2]).abs() <= 1024.0
    };
    let mut keys: Vec<Key> = boxes.iter().filter(|(_, b)| near(b)).map(|(k, _)| *k).collect();
    keys.sort_unstable();
    let mut seed = 1u32;
    let mut noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let (mut rays, mut flow, mut pair) = (Vec::new(), Vec::new(), Vec::new());
    let mut pairs = Vec::new();
    for (n, k) in keys.iter().enumerate() {
        for a in into.get(k).into_iter().flatten() {
            for b in out.get(k).into_iter().flatten().filter(|b| b.to != a.to || b.axis != a.axis) {
                pairs.push((n, 0usize, 0.0f32, 0.0f32));
                for _ in 0..LINES {
                    let p: [f32; 3] = std::array::from_fn(|k| a.lo[k] + (a.hi[k] - a.lo[k]) * noise());
                    let q: [f32; 3] = std::array::from_fn(|k| b.lo[k] + (b.hi[k] - b.lo[k]) * noise());
                    let d: [f32; 3] = std::array::from_fn(|k| q[k] - p[k]);
                    let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                    let along = |w: &Way| d[w.axis] / len * if w.side == 1 { 1.0 } else { -1.0 };
                    if len < 1.0 || along(a) <= 0.0 || along(b) <= 0.0 {
                        continue;
                    }
                    let area = |w: &Way| (w.hi[(w.axis + 1) % 3] - w.lo[(w.axis + 1) % 3]) * (w.hi[(w.axis + 2) % 3] - w.lo[(w.axis + 2) % 3]);
                    rays.push(Ray::new(p, d.map(|c| c / len), len));
                    flow.push(area(a) * area(b) * along(a) * along(b) / (len * len).max(256.0) / LINES as f32);
                    pair.push(pairs.len() - 1);
                }
            }
        }
    }
    for ((h, f), &p) in scene.cast(&rays).iter().zip(&flow).zip(&pair) {
        let e = &mut pairs[p];
        e.3 += f;
        if h.tri == NONE {
            e.1 += 1;
            e.2 += f;
        }
    }
    let side = |k: &Key| (0..3).map(|i| boxes[k].1[i] - boxes[k].0[i]).fold(0.0, f32::max);
    println!("longest side\tcells\tways out a cell\ttargets a cell\tpairs\tshut pairs\tflow (1e6)\tblocked flow");
    for (lo, hi) in [(0.0, 128.0), (128.0, 256.0), (256.0, 512.0), (512.0, 1024.0), (1024.0, 1e9), (0.0, 1e9)] {
        let on: Vec<bool> = keys.iter().map(|k| (lo..=hi).contains(&side(k)) && side(k) != lo).collect();
        let cells = on.iter().filter(|o| **o).count().max(1);
        let ways: usize = keys.iter().zip(&on).filter(|(_, o)| **o).map(|(k, _)| out.get(k).map_or(0, Vec::len)).sum();
        let listed: usize = keys.iter().zip(&on).filter(|(_, o)| **o).map(|(k, _)| boxes[k].2).sum();
        let of: Vec<_> = pairs.iter().filter(|p| on[p.0] && p.3 > 0.0).collect();
        let (free, all) = of.iter().fold((0.0, 0.0), |a, p| (a.0 + p.2, a.1 + p.3));
        println!(
            "{lo:.0}..{hi:.0}\t{cells}\t{:.1}\t{:.1}\t{}\t{:.0}%\t{:.1}\t{:.1}%",
            ways as f32 / cells as f32,
            listed as f32 / cells as f32,
            of.len(),
            100.0 * of.iter().filter(|p| p.1 == 0).count() as f32 / of.len().max(1) as f32,
            all / 1e6,
            100.0 * (1.0 - free / all.max(1e-9))
        );
    }
    if std::env::var_os("PVB_TRANSIT_CELLS").is_some() {
        for (n, k) in keys.iter().enumerate() {
            let of: Vec<_> = pairs.iter().filter(|p| p.0 == n && p.3 > 0.0).collect();
            let (free, all) = of.iter().fold((0.0, 0.0), |a, p| (a.0 + p.2, a.1 + p.3));
            let b = &boxes[k];
            println!("cell\t{}:{}\t{:?}..{:?}\t{}\t{}\t{}\t{:.0}\t{:.0}", k.0, k.1, b.0, b.1, b.2, of.len(), of.iter().filter(|p| p.1 == 0).count(), all, free);
        }
    }
    Ok(())
}
