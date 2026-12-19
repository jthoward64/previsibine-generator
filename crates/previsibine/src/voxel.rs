// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Solid space: voxels that occluder triangles cover, in a dense bitset.

use std::collections::HashMap;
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

    /// Marks voxels that triangles block: for each axis, the triangles' parts inside the voxel are projected onto its
    /// face and sampled on an 8x8 lattice, and the voxel is solid when some axis has at least `min_cover` of the samples.
    /// With `min_cover` 0 every voxel a triangle touches is solid.
    pub fn rasterise(&self, tris: &[Tri], min_cover: f32) {
        let need = (min_cover.clamp(0.0, 1.0) * 64.0).ceil() as u32;
        let cover = tris
            .par_iter()
            .fold(HashMap::new, |mut m: HashMap<usize, [u64; 3]>, t| {
                self.cover(t, &mut m);
                m
            })
            .reduce(HashMap::new, |mut a, b| {
                let (mut a, b) = if a.len() < b.len() { (b, a) } else { (std::mem::take(&mut a), b) };
                for (k, v) in b {
                    let e = a.entry(k).or_insert([0; 3]);
                    for x in 0..3 {
                        e[x] |= v[x];
                    }
                }
                a
            });
        cover.par_iter().for_each(|(&i, m)| {
            if m.iter().any(|w| w.count_ones() >= need) {
                self.bits[i / 64].fetch_or(1 << (i % 64), Ordering::Relaxed);
            }
        });
    }

    fn cover(&self, t: &Tri, out: &mut HashMap<usize, [u64; 3]>) {
        let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]));
        let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]));
        let cell = |x: f32, k: usize| ((x - self.origin[k]) / self.size).floor();
        if (0..3).any(|k| cell(hi[k], k) < 0.0 || cell(lo[k], k) >= self.dims[k] as f32) {
            return;
        }
        let r: [(usize, usize); 3] = std::array::from_fn(|k| {
            (cell(lo[k], k).max(0.0) as usize, (cell(hi[k], k) as usize).min(self.dims[k] - 1))
        });
        let half = self.size * 0.5;
        for z in r[2].0..=r[2].1 {
            for y in r[1].0..=r[1].1 {
                for x in r[0].0..=r[0].1 {
                    let (vlo, vhi) = self.voxel_box([x, y, z]);
                    if !tri_box_overlap(vlo.map(|v| v + half), half, t) {
                        continue;
                    }
                    let poly = clip_to_box(t, vlo, vhi);
                    let e = out.entry(self.index([x, y, z])).or_insert([0; 3]);
                    for (a, m) in e.iter_mut().enumerate() {
                        *m |= project_mask(&poly, a, vlo, self.size);
                    }
                }
            }
        }
    }
}

/// The part of triangle `t` inside the box `lo..hi`, as a convex polygon.
fn clip_to_box(t: &Tri, lo: [f32; 3], hi: [f32; 3]) -> Vec<[f32; 3]> {
    let mut poly: Vec<[f32; 3]> = t.to_vec();
    for k in 0..3 {
        for (bound, keep_above) in [(lo[k], true), (hi[k], false)] {
            if poly.is_empty() {
                return poly;
            }
            let inside = |p: &[f32; 3]| if keep_above { p[k] >= bound } else { p[k] <= bound };
            let mut next = Vec::with_capacity(poly.len() + 1);
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                if inside(&a) {
                    next.push(a);
                }
                if inside(&a) != inside(&b) {
                    let f = (bound - a[k]) / (b[k] - a[k]);
                    next.push(std::array::from_fn(|j| a[j] + (b[j] - a[j]) * f));
                }
            }
            poly = next;
        }
    }
    poly
}

/// The 8x8 samples of a voxel face, axis `a` dropped, that the projection of `poly` covers; bit `8 * v + u`.
fn project_mask(poly: &[[f32; 3]], a: usize, lo: [f32; 3], size: f32) -> u64 {
    if poly.len() < 3 {
        return 0;
    }
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let p: Vec<[f32; 2]> = poly.iter().map(|q| [(q[u] - lo[u]) / size * 8.0, (q[v] - lo[v]) / size * 8.0]).collect();
    let area2: f32 = (0..p.len()).map(|i| {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        a[0] * b[1] - b[0] * a[1]
    }).sum();
    if area2.abs() < 1e-6 {
        return 0;
    }
    let sign = area2.signum();
    let (mut u0, mut u1, mut v0, mut v1) = (8.0f32, 0.0f32, 8.0f32, 0.0f32);
    for q in &p {
        u0 = u0.min(q[0]);
        u1 = u1.max(q[0]);
        v0 = v0.min(q[1]);
        v1 = v1.max(q[1]);
    }
    let range = |a: f32, b: f32| ((a - 0.5).ceil().max(0.0) as i32)..=((b - 0.5).floor().min(7.0) as i32);
    let mut mask = 0u64;
    for j in range(v0, v1) {
        for i in range(u0, u1) {
            let c = [i as f32 + 0.5, j as f32 + 0.5];
            let inside = (0..p.len()).all(|k| {
                let (a, b) = (p[k], p[(k + 1) % p.len()]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) * sign >= 0.0
            });
            if inside {
                mask |= 1 << (8 * j + i);
            }
        }
    }
    mask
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

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> Vec<Tri> {
        vec![[a, b, c], [a, c, d]]
    }

    #[test]
    fn a_wall_fills_its_voxel_and_a_bar_does_not() {
        let g = Grid::new([0.0; 3], [16.0; 3], 16.0);
        let wall = quad([8.0, -1.0, -1.0], [8.0, 17.0, -1.0], [8.0, 17.0, 17.0], [8.0, -1.0, 17.0]);
        g.rasterise(&wall, 0.5);
        assert!(g.get([0, 0, 0]));

        let g = Grid::new([0.0; 3], [16.0; 3], 16.0);
        let bar = quad([8.0, 7.0, -1.0], [8.0, 8.5, -1.0], [8.0, 8.5, 17.0], [8.0, 7.0, 17.0]);
        g.rasterise(&bar, 0.5);
        assert!(!g.get([0, 0, 0]));
        g.rasterise(&bar, 0.0);
        assert!(g.get([0, 0, 0]));
    }

    #[test]
    fn clipped_projection_matches_the_part_inside() {
        let t: Tri = [[-16.0, 0.0, 0.0], [32.0, 0.0, 0.0], [32.0, 0.0, 16.0]];
        let p = clip_to_box(&t, [0.0; 3], [16.0; 3]);
        // projected along y onto (z, x): the triangle below the diagonal z = (x + 16) / 3, inside the square
        let m = project_mask(&p, 1, [0.0; 3], 16.0);
        assert!(m != 0 && m.count_ones() < 64);
    }
}
