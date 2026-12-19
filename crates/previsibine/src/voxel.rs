// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Solid space: occluder triangles rasterised conservatively into a dense voxel bitset.

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;

use crate::scene::Tri;

/// Voxels on a regular grid, x fastest. A set bit is solid.
pub struct Grid {
    pub origin: [f32; 3],
    pub size: f32,
    pub dims: [usize; 3],
    bits: Vec<AtomicU64>,
}

impl Grid {
    /// A grid of `size` voxels covering `lo..hi`, with `lo` snapped down and `hi` up to multiples of `size`.
    pub fn new(lo: [f32; 3], hi: [f32; 3], size: f32) -> Self {
        let origin = lo.map(|v| (v / size).floor() * size);
        let dims = std::array::from_fn(|k| (((hi[k] - origin[k]) / size).ceil() as usize).max(1));
        let n = dims[0] * dims[1] * dims[2];
        Self { origin, size, dims, bits: (0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect() }
    }

    fn index(&self, v: [usize; 3]) -> usize {
        v[0] + self.dims[0] * (v[1] + self.dims[1] * v[2])
    }

    pub fn get(&self, v: [usize; 3]) -> bool {
        let i = self.index(v);
        self.bits[i / 64].load(Ordering::Relaxed) >> (i % 64) & 1 != 0
    }

    pub fn set(&self, v: [usize; 3]) {
        let i = self.index(v);
        self.bits[i / 64].fetch_or(1 << (i % 64), Ordering::Relaxed);
    }

    pub fn voxel_box(&self, v: [usize; 3]) -> ([f32; 3], [f32; 3]) {
        let lo = std::array::from_fn(|k| self.origin[k] + v[k] as f32 * self.size);
        (lo, lo.map(|x| x + self.size))
    }

    /// Marks every voxel whose box, grown by `pad` on each side, overlaps a triangle.
    pub fn rasterise(&self, tris: &[Tri], pad: f32) {
        tris.par_iter().for_each(|t| self.mark(t, pad));
    }

    fn mark(&self, t: &Tri, pad: f32) {
        let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]) - pad);
        let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]) + pad);
        let cell = |x: f32, k: usize| ((x - self.origin[k]) / self.size).floor();
        let r: [(usize, usize); 3] = std::array::from_fn(|k| {
            let a = cell(lo[k], k).max(0.0) as usize;
            let b = (cell(hi[k], k) as isize).min(self.dims[k] as isize - 1);
            (a, b.max(-1) as usize)
        });
        if (0..3).any(|k| cell(hi[k], k) < 0.0 || r[k].0 >= self.dims[k]) {
            return;
        }
        let half = self.size * 0.5 + pad;
        for z in r[2].0..=r[2].1 {
            for y in r[1].0..=r[1].1 {
                for x in r[0].0..=r[0].1 {
                    let (vlo, _) = self.voxel_box([x, y, z]);
                    let c = vlo.map(|v| v + self.size * 0.5);
                    if tri_box_overlap(c, half, t) {
                        self.set([x, y, z]);
                    }
                }
            }
        }
    }
}

/// Separating-axis test of a triangle against an axis-aligned cube (centre `c`, half extent `h`).
pub fn tri_box_overlap(c: [f32; 3], h: f32, t: &Tri) -> bool {
    let v: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| t[i][k] - c[k]));
    let e: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| v[(i + 1) % 3][k] - v[i][k]));
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let sep = |axis: [f32; 3]| {
        let p = v.map(|q| dot(q, axis));
        let r = h * (axis[0].abs() + axis[1].abs() + axis[2].abs());
        p[0].min(p[1]).min(p[2]) > r || p[0].max(p[1]).max(p[2]) < -r
    };
    for k in 0..3 {
        let mut a = [0.0; 3];
        a[k] = 1.0;
        if sep(a) {
            return false;
        }
        for ei in e {
            let ax = cross(a, ei);
            if ax != [0.0; 3] && sep(ax) {
                return false;
            }
        }
    }
    !sep(cross(e[0], e[1]))
}
