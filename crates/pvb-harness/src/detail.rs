// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which occluders a tome's cells are cut along and which stand inside one cell.

use previsibine::scene;
use rayon::prelude::*;
use uvd::Location;

/// How far past a surface a cell is looked for, and by what step.
const REACH: f32 = 64.0;
const STEP: f32 = 8.0;
/// Area a sample point stands for, and the most a triangle gets.
const AREA: f32 = 2048.0;
const MOST: usize = 16;

/// A line per occluding reference of `refs_tsv`: form id, base type, model, whether it is in a combined mesh, its base's
/// flags, its box's extents by x, y, z, its area, then the area whose two sides lie in one cell of `tome_path`, in two
/// cells of one tile, in cells of two tiles, with no cell behind, and with none in front; whether it occludes, its middle, and the area whose cell in front and the cell as far aside as the one behind is back are one, two of a tile, of two tiles. The cell in front is the first
/// within [`REACH`] of the surface; the one behind, the first that far past where the line back leaves the reference's box.
pub fn run(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(crate::read_refs(f)?);
    }
    refs.retain(crate::Ref::occludes);
    let src = crate::Archives::open(archives)?;
    let s = crate::env_settings();
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, s.max_cut);
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let l = uvd::Locator::new(&tome).map_err(|e| e.to_string())?;
    let cell = |p: [f32; 3], d: [f32; 3], from: f32| {
        (1..=(REACH / STEP) as usize).find_map(|i| {
            let t = from + i as f32 * STEP;
            match l.locate(std::array::from_fn(|k| p[k] + d[k] * t)) {
                Ok(Location::Cell { tile, cell }) => Some((tile, cell)),
                _ => None,
            }
        })
    };
    let rows: Vec<String> = refs
        .par_iter()
        .filter_map(|r| {
            let mesh = meshes.get(&r.model)?.as_ref().ok()?;
            let p = r.placement();
            let tris = scene::world_tris(&[(p, mesh)], |q| s.solid(q));
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for v in tris.iter().flatten() {
                (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(v[k]), hi[k].max(v[k])));
            }
            if tris.is_empty() {
                return None;
            }
            // one cell, two of a tile, two tiles, none behind, none in front
            let mut sums = [0f64; 5];
            let mut area = 0f64;
            let mut aside = [0f64; 3];
            for t in &tris {
                let n = previsibine::sight::normal(t);
                let len = n.iter().map(|c| c * c).sum::<f32>().sqrt();
                if len < 1e-3 {
                    continue;
                }
                let (a, n) = (len / 2.0, n.map(|c| c / len));
                area += f64::from(a);
                let count = ((a / AREA).ceil() as usize).clamp(1, MOST);
                for i in 0..count {
                    // points spread over the triangle
                    let (u, v) = (((i as f32 + 0.5) / count as f32).sqrt(), (i as f32 * 0.618_034 + 0.5).fract());
                    let w = [1.0 - u, u * (1.0 - v), u * v];
                    let at: [f32; 3] = std::array::from_fn(|k| w[0] * t[0][k] + w[1] * t[1][k] + w[2] * t[2][k]);
                    let out = (0..3).map(|k| if n[k] > 1e-4 { (at[k] - lo[k]) / n[k] } else if n[k] < -1e-4 { (at[k] - hi[k]) / n[k] } else { f32::INFINITY }).fold(f32::INFINITY, f32::min);
                    let front = cell(at, n, 0.0);
                    let back = cell(at, n.map(|c| -c), out.max(0.0));
                    // the same step aside, over nothing of this reference's
                    if let Some(f) = front {
                        let side: [f32; 3] = std::array::from_fn(|k| (t[1][k] - t[0][k]));
                        let sl = side.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
                        let far = out.max(0.0) + 2.0 * REACH / 2.0;
                        let q: [f32; 3] = std::array::from_fn(|k| at[k] + n[k] * REACH / 2.0 + side[k] / sl * far);
                        if let Ok(Location::Cell { tile, cell }) = l.locate(q) {
                            aside[usize::from((tile, cell) != f) + usize::from(tile != f.0)] += f64::from(a) / count as f64;
                        }
                    }
                    let k = match (front, back) {
                        (None, _) => 4,
                        (_, None) => 3,
                        (Some(f), Some(b)) if f == b => 0,
                        (Some(f), Some(b)) if f.0 == b.0 => 1,
                        _ => 2,
                    };
                    sums[k] += f64::from(a) / count as f64;
                }
            }
            let e: [f32; 3] = std::array::from_fn(|k| hi[k] - lo[k]);
            Some(format!(
                "{:08X}\t{}\t{}\t{}\t{:08X}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{}\t{:.0},{:.0},{:.0}\t{:.0}\t{:.0}\t{:.0}",
                r.form_id, r.base_type, r.model.path, u8::from(r.precombined.is_some()), r.facts.base_flags, e[0], e[1], e[2], area, sums[0], sums[1], sums[2], sums[3], sums[4],
                u8::from(s.occludes(&p, mesh)), (lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0, aside[0], aside[1], aside[2]
            ))
        })
        .collect();
    rows.iter().for_each(|r| println!("{r}"));
    Ok(())
}
