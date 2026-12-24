// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cell of a tome at each point of a lattice, raw, to compare partitions with.

use rayon::prelude::*;
use uvd::Location;

pub fn point(s: &str) -> Result<[f32; 3], String> {
    let v: Vec<f32> = s.split(',').map(|c| c.parse().map_err(|e| format!("{s}: {e}"))).collect::<Result<_, _>>()?;
    v.try_into().map_err(|_| format!("{s}: not x,y,z"))
}

/// The cell at the middle of each cube of `step` from `lo`, `n` of them, x fastest, as [`run`] writes it.
pub fn lattice(l: &uvd::Locator, lo: [f32; 3], n: [usize; 3], step: f32) -> Vec<u32> {
    (0..n[1] * n[2])
        .into_par_iter()
        .flat_map_iter(|r| {
            (0..n[0]).map(move |x| {
                let i = [x, r % n[1], r / n[1]];
                let p = std::array::from_fn(|k| lo[k] + (i[k] as f32 + 0.5) * step);
                match l.locate(p) {
                    Ok(Location::Cell { tile, cell }) => (tile as u32) << 12 | cell,
                    Ok(Location::Solid { .. }) => u32::MAX,
                    _ => u32::MAX - 1,
                }
            })
        })
        .collect()
}

/// Writes a u32 for the middle of each cube of `step` in `lo..hi`, x fastest: tile << 12 | cell, u32::MAX for solid,
/// the one before it outside the tome.
pub fn run(tome: &str, lo: &str, hi: &str, step: &str, out: &str) -> Result<(), String> {
    let data = std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))?;
    let t = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let l = uvd::Locator::new(&t).map_err(|e| e.to_string())?;
    let (lo, hi) = (point(lo)?, point(hi)?);
    let step: f32 = step.parse().map_err(|e| format!("{step}: {e}"))?;
    let n: [usize; 3] = std::array::from_fn(|k| ((hi[k] - lo[k]) / step) as usize);
    let rows = lattice(&l, lo, n, step);
    println!("{} {} {}", n[0], n[1], n[2]);
    std::fs::write(out, bytemuck::cast_slice(&rows)).map_err(|e| format!("{out}: {e}"))
}
