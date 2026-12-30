// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Solid space: voxels that occluder triangles cover, in a dense bitset.

use std::sync::atomic::{AtomicU64, Ordering};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::gpu::Gpu;
use crate::gpu::voxels::Steps;
use crate::scene::Tri;

/// Which way surfaces face where they cross the lines between the middles of voxels beside each other.
#[derive(Default)]
pub struct Crossed {
    dims: [usize; 3],
    lines: FxHashMap<u64, u8>,
}

impl Crossed {
    /// A front towards the higher voxel.
    pub const UP: u8 = 1;
    pub const DOWN: u8 = 2;

    fn key(dims: [usize; 3], k: usize, v: [usize; 3]) -> u64 {
        (((k * dims[2] + v[2]) * dims[1] + v[1]) * dims[0] + v[0]) as u64
    }

    /// What crosses the line from the middle of `v` to that of the next voxel up axis `k`.
    pub fn at(&self, k: usize, v: [usize; 3]) -> u8 {
        self.lines.get(&Self::key(self.dims, k, v)).copied().unwrap_or(0)
    }

    /// Whether sight passes from the middle of `v` to that of the voxel `up` or down axis `k` from it: nothing on the way
    /// faces it.
    pub fn passes(&self, k: usize, v: [usize; 3], up: bool) -> bool {
        if up {
            self.at(k, v) & Self::DOWN == 0
        } else {
            let mut u = v;
            u[k] -= 1;
            self.at(k, u) & Self::UP == 0
        }
    }

    /// Whether a surface on that way shows its back.
    pub fn backs(&self, k: usize, v: [usize; 3], up: bool) -> bool {
        if up {
            self.at(k, v) & Self::UP != 0
        } else {
            let mut u = v;
            u[k] -= 1;
            self.at(k, u) & Self::DOWN != 0
        }
    }
}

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

    /// The voxel holding a point.
    pub fn at(&self, p: [f32; 3]) -> Option<[usize; 3]> {
        let v: [f32; 3] = std::array::from_fn(|k| (p[k] - self.origin[k]) / self.size);
        (0..3).all(|k| v[k] >= 0.0 && v[k] < self.dims[k] as f32).then(|| v.map(|c| c as usize))
    }

    pub fn get(&self, v: [usize; 3]) -> bool {
        self.get_index(self.index(v))
    }

    /// [`Self::get`] by place, x fastest.
    pub(crate) fn get_index(&self, i: usize) -> bool {
        self.bits[i / 64].load(Ordering::Relaxed) >> (i % 64) & 1 != 0
    }

    /// The 64 voxels of row (y, z) from `x` on, low bit first, with none past its end.
    pub(crate) fn word(&self, x: usize, y: usize, z: usize) -> u64 {
        let i = self.index([x, y, z]);
        let at = |w: usize| self.bits.get(w).map_or(0, |b| b.load(Ordering::Relaxed));
        let w = if i % 64 == 0 { at(i / 64) } else { at(i / 64) >> (i % 64) | at(i / 64 + 1) << (64 - i % 64) };
        w & u64::MAX >> (64 - (self.dims[0] - x).min(64))
    }

    /// Calls `f` with each x and whether voxel (x, y, z) is solid, in order.
    pub fn row(&self, y: usize, z: usize, mut f: impl FnMut(usize, bool)) {
        let start = self.index([0, y, z]);
        let end = start + self.dims[0];
        let mut i = start;
        while i < end {
            let w = self.bits[i / 64].load(Ordering::Relaxed);
            let stop = (i / 64 + 1) * 64;
            for j in i..stop.min(end) {
                f(j - start, w >> (j % 64) & 1 != 0);
            }
            i = stop;
        }
    }

    pub fn set(&self, v: [usize; 3]) {
        let i = self.index(v);
        self.bits[i / 64].fetch_or(1 << (i % 64), Ordering::Relaxed);
    }

    pub fn free(&self, v: [usize; 3]) {
        let i = self.index(v);
        self.bits[i / 64].fetch_and(!(1 << (i % 64)), Ordering::Relaxed);
    }

    pub fn voxel_box(&self, v: [usize; 3]) -> ([f32; 3], [f32; 3]) {
        let lo = std::array::from_fn(|k| self.origin[k] + v[k] as f32 * self.size);
        (lo, lo.map(|x| x + self.size))
    }

    /// Marks the `depth` voxels of each column lying wholly below the lowest point of the terrain over it.
    pub fn fill_below(&self, below: &[u32], depth: usize) {
        let [nx, ny, _] = self.dims;
        if depth == 0 || below.is_empty() {
            return;
        }
        (0..ny).into_par_iter().for_each(|y| {
            for x in 0..nx {
                let top = below[x + nx * y] as usize;
                for z in top.saturating_sub(depth)..top {
                    self.set([x, y, z]);
                }
            }
        });
    }

    /// Of each column, x fastest, how many of its lowest voxels are wholly below the terrain; none where there is no terrain.
    pub fn below(&self, ground: &[Heightfield]) -> Vec<u32> {
        let [nx, ny, nz] = self.dims;
        if ground.is_empty() {
            return vec![0; nx * ny];
        }
        let to = |h: f32| ((h - self.origin[2]) / self.size).floor().clamp(0.0, nz as f32) as u32;
        let mut out = vec![0; nx * ny];
        // of each its first column and how many it has along x and y, if every column lies in one half of one of its squares
        let on: Option<Vec<[(i64, i64); 2]>> = ground
            .iter()
            .map(|g| {
                let of = |v: f32| Some((v / self.size) as i64).filter(|_| v % self.size == 0.0 && v.abs() < 1e6);
                let side = of(g.step)? * (g.n as i64 - 1);
                (of(self.origin[0]).is_some() && of(self.origin[1]).is_some()).then_some(())?;
                Some([(of(g.origin[0] - self.origin[0])?, side), (of(g.origin[1] - self.origin[1])?, side)])
            })
            .collect();
        out.par_chunks_mut(nx).enumerate().for_each(|(y, out)| {
            let Some(on) = &on else {
                for (x, n) in out.iter_mut().enumerate() {
                    let (lo, hi) = self.voxel_box([x, y, 0]);
                    *n = ground.iter().find_map(|g| g.min_over([lo[0], lo[1]], [hi[0], hi[1]])).map_or(0, to);
                }
                return;
            };
            // the first of several counts
            for (g, [(x0, w), (y0, d)]) in ground.iter().zip(on).rev() {
                let (from, end) = ((*x0).clamp(0, nx as i64) as usize, (x0 + w).clamp(0, nx as i64) as usize);
                if from == end || !(*y0..y0 + d).contains(&(y as i64)) {
                    continue;
                }
                let least = |x: usize| {
                    let (lo, hi) = self.voxel_box([x, y, 0]);
                    g.at(lo[0], lo[1]).min(g.at(lo[0], hi[1]))
                };
                let mut last = least(from);
                for (x, n) in (from..end).zip(&mut out[from..end]) {
                    let next = least(x + 1);
                    *n = to(last.min(next));
                    last = next;
                }
            }
        });
        out
    }

    /// The runs of free voxels.
    pub(crate) fn free_runs(&self) -> Free {
        let nx = self.dims[0];
        Free::by_rows(self.dims, |y, z| {
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for x in (0..nx).step_by(64) {
                let mut left = !self.word(x, y, z) & u64::MAX >> (64 - (nx - x).min(64));
                while left != 0 {
                    let from = left.trailing_zeros();
                    let to = from + (!(left >> from)).trailing_zeros();
                    left &= u64::MAX.checked_shl(to).unwrap_or(0);
                    let (from, to) = (x as u32 + from, x as u32 + to);
                    match runs.last_mut() {
                        Some(l) if l.1 == from => l.1 = to,
                        _ => runs.push((from, to)),
                    }
                }
            }
            runs
        })
    }

    /// Frees the voxels with their bit set in `at`, by x then y then z, that are free in `other`, a grid alike.
    pub fn free_as(&self, other: &Self, at: &[u64]) {
        for ((w, o), a) in self.bits.iter().zip(&other.bits).zip(at) {
            w.fetch_and(!a | o.load(Ordering::Relaxed), Ordering::Relaxed);
        }
    }

    /// Marks the free voxels in no free cube of `n + 1` voxels a side: gaps too thin to stand in, which a walk would
    /// otherwise thread at a pixel's width however far away they are. Past the grid counts as free. Voxels with their
    /// bit set in `keep`, by x then y then z, are left; empty keeps none.
    pub fn seal_thin(&self, n: usize, keep: &[u64]) {
        if n == 0 {
            return;
        }
        let d = self.dims;
        let p = d.map(|x| x + 2 * n);
        let at = |v: [usize; 3]| v[0] + p[0] * (v[1] + p[1] * v[2]);
        let mut free = vec![1u8; p[0] * p[1] * p[2]];
        free.par_chunks_mut(p[0] * p[1]).enumerate().filter(|(z, _)| (n..d[2] + n).contains(z)).for_each(|(z, s)| {
            for y in 0..d[1] {
                self.row(y, z - n, |x, solid| s[x + n + p[0] * (y + n)] = u8::from(!solid));
            }
        });
        // by low corner, whether the cube is free throughout
        let mut cube = vec![0u8; free.len()];
        cube.par_chunks_mut(p[0] * p[1]).enumerate().filter(|(z, _)| z + n < p[2]).for_each(|(z, s)| {
            for y in 0..p[1] - n {
                for x in 0..p[0] - n {
                    let all = (0..=n).all(|c| (0..=n).all(|b| (0..=n).all(|a| free[at([x + a, y + b, z + c])] != 0)));
                    s[x + p[0] * y] = u8::from(all);
                }
            }
        });
        (0..d[1] * d[2]).into_par_iter().for_each(|r| {
            let (y, z) = (r % d[1], r / d[1]);
            for x in 0..d[0] {
                let held = || (0..=n).any(|c| (0..=n).any(|b| (0..=n).any(|a| cube[at([x + n - a, y + n - b, z + n - c])] != 0)));
                let i = x + d[0] * (y + d[1] * z);
                let kept = keep.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 != 0);
                if free[at([x + n, y + n, z + n])] != 0 && !kept && !held() {
                    self.set([x, y, z]);
                }
            }
        });
    }

    /// Marks the free voxels that no path through free voxels joins to the top layer: the insides of closed things
    /// and the space under the terrain.
    pub fn fill_enclosed(&self) {
        let [_, ny, nz] = self.dims;
        let free = self.free_runs();
        let mut reached = vec![false; free.runs.len()];
        for i in free.first[(nz - 1) * ny]..free.first[nz * ny] {
            reached[free.group[i] as usize] = true;
        }
        (0..ny * nz).into_par_iter().for_each(|r| {
            for i in free.first[r]..free.first[r + 1] {
                if !reached[free.group[i] as usize] {
                    for x in free.runs[i].0..free.runs[i].1 {
                        self.set([x as usize, r % ny, r / ny]);
                    }
                }
            }
        });
    }

    /// Marks the free voxels in groups of fewer than `least`.
    pub(crate) fn fill_crumbs(&self, least: u32) {
        if least == 0 {
            return;
        }
        let free = self.free_runs();
        let mut n = vec![0u32; free.runs.len()];
        free.runs.iter().zip(&free.group).for_each(|(r, &o)| n[o as usize] += r.1 - r.0);
        let ny = self.dims[1];
        (0..ny * self.dims[2]).into_par_iter().for_each(|r| {
            for i in (free.first[r]..free.first[r + 1]).filter(|&i| n[free.group[i] as usize] < least) {
                (free.runs[i].0..free.runs[i].1).for_each(|x| self.set([x as usize, r % ny, r / ny]));
            }
        });
    }

    /// Marks voxels that triangles block: for each axis, the triangles' parts inside the voxel are projected onto its
    /// face and sampled on an 8x8 lattice, and the voxel is solid when some axis has at least `min_cover` of the samples.
    /// With `min_cover` 0 every voxel a triangle touches is solid.
    pub fn rasterise(&self, tris: &[Tri], min_cover: f32, gpu: Option<&Gpu>) {
        let need = samples(min_cover);
        let on = |gpu: &Gpu| gpu.voxelise(self, tris, &Steps { need, ..Default::default() }).is_some();
        if !gpu.is_some_and(on) {
            self.rasterise_here(tris, need);
        }
    }

    /// Marks one layer of voxels along `tris` that no path through the sides of free voxels crosses (6-separating, Huang et
    /// al. 1998, Laine 2013): where a surface, or what comes within `wide` of the line, crosses the line between the
    /// middles of two voxels, the voxel whose middle first meets a back along it, and of two that both meet fronts the one
    /// the nearer surface is in. So a voxel is free when its middle is in front of what is within a voxel of it, a gap a
    /// middle is in stays open, and a surface on a side of a voxel is in the voxel behind: without `sides`, in the lower one where
    /// both middles meet fronts.
    pub fn rasterise_thin(&self, tris: &[Tri], wide: f32, sides: bool) -> Crossed {
        const Q: f32 = 65535.0;
        // a side is at 32767 of these
        let half = if sides { 32767 } else { 32768 };
        let dims = self.dims;
        // line, then how far along it from, how far to, and whether the front is towards the higher voxel
        let mut met: Vec<(u64, u16, u16, bool)> = tris
            .par_iter()
            .flat_map_iter(|t| {
                let n = crate::sight::normal(t);
                let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]));
                let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]));
                let mut out = Vec::new();
                for k in (0..3).filter(|&k| n[k] != 0.0) {
                    let (u, w) = ((k + 1) % 3, (k + 2) % 3);
                    // middles within the bounds
                    let range = |a: usize| {
                        let first = ((lo[a] - wide - self.origin[a]) / self.size - 0.5).ceil().max(0.0) as usize;
                        let last = ((hi[a] + wide - self.origin[a]) / self.size - 0.5).floor();
                        first..if last < 0.0 { 0 } else { (last as usize + 1).min(dims[a]) }
                    };
                    let mid = |a: usize, i: usize| self.origin[a] + (i as f32 + 0.5) * self.size;
                    let spread = wide * (n[u].abs() + n[w].abs()) / n[k].abs();
                    for iw in range(w) {
                        for iu in range(u) {
                            let (cu, cw) = (mid(u, iu), mid(w, iw));
                            let (mut c, mut h) = ([0.0; 3], [wide; 3]);
                            (c[u], c[w], c[k]) = (cu, cw, (lo[k] + hi[k]) / 2.0);
                            h[k] = (hi[k] - lo[k]) / 2.0 + 0.01;
                            if !tri_box_overlap(c, h, t) {
                                continue;
                            }
                            let p = t[0][k] - (n[u] * (cu - t[0][u]) + n[w] * (cw - t[0][w])) / n[k];
                            // in voxels from the first middle
                            let at = |x: f32| (x.clamp(lo[k], hi[k]) - self.origin[k]) / self.size - 0.5;
                            let (a, b) = (at(p - spread), at(p + spread));
                            let (first, last) = (a.floor() as isize, b.floor() as isize);
                            for i in first.max(-1)..=last.min(dims[k] as isize - 1) {
                                let from = if i == first { ((a - a.floor()) * Q) as u16 } else { 0 };
                                let to = if i == last { ((b - b.floor()) * Q) as u16 } else { Q as u16 };
                                let mut v = [0; 3];
                                (v[u], v[w], v[k]) = (iu, iw, (i + 1) as usize);
                                // a line is named by the voxel over it, the first being from outside
                                let key = Crossed::key(dims.map(|d| d + 1), k, v);
                                out.push((key, from, to, n[k] > 0.0));
                                // on a middle: at the end of the line under it too
                                if from == 0 && i == first && i >= 0 {
                                    v[k] -= 1;
                                    out.push((Crossed::key(dims.map(|d| d + 1), k, v), Q as u16, Q as u16, n[k] > 0.0));
                                }
                            }
                        }
                    }
                }
                out
            })
            .collect();
        met.par_sort_unstable();
        let lines: Vec<(u64, u8)> = met
            .par_chunk_by(|a, b| a.0 == b.0)
            .map(|m| {
                let key = m[0].0 as usize;
                let d = dims.map(|d| d + 1);
                let (k, mut v) = (key / (d[0] * d[1] * d[2]), [key % d[0], key / d[0] % d[1], key / (d[0] * d[1]) % d[2]]);
                let (near, far) = (m.iter().map(|m| m.1).min().unwrap_or(0), m.iter().map(|m| m.2).max().unwrap_or(0));
                // a front at the same place as a back is what is seen
                let low_back = m.iter().filter(|m| m.1 == near).all(|m| m.3);
                let high_back = m.iter().filter(|m| m.2 == far).all(|m| !m.3);
                let (has_low, has_high) = (v[k] > 0, v[k] < dims[k]);
                let high = v;
                v[k] = v[k].wrapping_sub(1);
                let (set_low, set_high) = match (low_back, high_back) {
                    (false, false) => (near < half || !has_high, near >= half || !has_low),
                    b => b,
                };
                if set_low && has_low {
                    self.set(v);
                }
                if set_high && has_high {
                    self.set(high);
                }
                let ways = m.iter().fold(0, |w, m| w | if m.3 { Crossed::UP } else { Crossed::DOWN });
                (if has_low { Crossed::key(dims, k, v) } else { u64::MAX }, ways)
            })
            .collect();
        Crossed { dims, lines: lines.into_iter().filter(|l| l.0 != u64::MAX).collect() }
    }

    fn rasterise_here(&self, tris: &[Tri], need: u32) {
        const B: usize = 16;
        let nb = self.dims.map(|d| d.div_ceil(B));
        let (tris, spans) = self.spanning(tris);
        let pairs = self.bricked(&spans, B);
        let groups: Vec<&[u64]> = pairs.chunk_by(|a, b| a >> 32 == b >> 32).collect();
        groups.par_iter().for_each_init(
            || (vec![[0u64; 3]; B * B * B], Vec::new()),
            |(acc, touched), g| {
                let n = (g[0] >> 32) as usize;
                let o = [n % nb[0] * B, n / nb[0] % nb[1] * B, n / (nb[0] * nb[1]) * B];
                let brick: [(usize, usize); 3] = std::array::from_fn(|k| (o[k], (o[k] + B).min(self.dims[k]) - 1));
                for &p in *g {
                    let ti = p as u32 as usize;
                    self.cover(&tris[ti], span(&spans[ti]), brick, need, |v, masks| {
                        let i = (v[0] - o[0]) + B * ((v[1] - o[1]) + B * (v[2] - o[2]));
                        if acc[i] == [0; 3] {
                            touched.push(i);
                        }
                        for (e, m) in acc[i].iter_mut().zip(masks) {
                            *e |= m;
                        }
                    });
                }
                for i in touched.drain(..) {
                    if acc[i].iter().any(|w| w.count_ones() >= need) {
                        self.set([o[0] + i % B, o[1] + i / B % B, o[2] + i / (B * B)]);
                    }
                    acc[i] = [0; 3];
                }
            },
        );
    }

    /// The triangles in the grid, and each one's [`Grid::voxel_range`] as low then high corner.
    fn spanning(&self, tris: &[Tri]) -> (Vec<Tri>, Vec<[u32; 6]>) {
        tris.par_iter()
            .filter_map(|t| {
                let r = self.voxel_range(t)?;
                Some((*t, [r[0].0, r[1].0, r[2].0, r[0].1, r[1].1, r[2].1].map(|v| v as u32)))
            })
            .unzip()
    }

    /// Every pair of a brick of `b` voxels a side and a triangle whose span reaches it, as brick << 32 | triangle, by
    /// brick.
    fn bricked(&self, spans: &[[u32; 6]], b: usize) -> Vec<u64> {
        let nb = self.dims.map(|d| d.div_ceil(b));
        let mut pairs: Vec<u64> = spans
            .par_iter()
            .enumerate()
            .flat_map_iter(|(ti, s)| {
                let r: [(usize, usize); 3] = span(s).map(|(lo, hi)| (lo / b, hi / b));
                (r[2].0..=r[2].1).flat_map(move |z| {
                    (r[1].0..=r[1].1).flat_map(move |y| {
                        (r[0].0..=r[0].1).map(move |x| ((x + nb[0] * (y + nb[1] * z)) as u64) << 32 | ti as u64)
                    })
                })
            })
            .collect();
        pairs.par_sort_unstable();
        pairs
    }

    /// The voxels set here that are free in `other`, a grid alike.
    pub(crate) fn since(&self, other: &Self) -> Self {
        let bits = self.bits.iter().zip(&other.bits).map(|(w, o)| AtomicU64::new(w.load(Ordering::Relaxed) & !o.load(Ordering::Relaxed))).collect();
        Self { bits, ..*self }
    }

    /// As large, with no voxel set.
    pub(crate) fn blank(&self) -> Self {
        Self { bits: self.bits.iter().map(|_| AtomicU64::new(0)).collect(), ..*self }
    }

    /// The voxel at a place, x fastest.
    pub(crate) fn voxel(&self, i: u32) -> [usize; 3] {
        let ([nx, ny, _], i) = (self.dims, i as usize);
        [i % nx, i / nx % ny, i / nx / ny]
    }

    /// The places of the voxels that are set, x fastest, in a grid of under 2^32.
    pub(crate) fn marked(&self) -> Vec<u32> {
        self.bits
            .par_iter()
            .enumerate()
            .flat_map_iter(|(w, b)| {
                let mut m = b.load(Ordering::Relaxed);
                std::iter::from_fn(move || (m != 0).then(|| { let b = m.trailing_zeros() as usize; m &= m - 1; u32::try_from(64 * w + b).expect("under 2^32 voxels") }))
            })
            .collect()
    }

    /// The voxels as they are now.
    pub(crate) fn copy(&self) -> Self {
        Self { bits: self.bits.iter().map(|w| AtomicU64::new(w.load(Ordering::Relaxed))).collect(), ..*self }
    }

    /// Set within a voxel of every one that is set as `solid` says, edges and corners with it, and past the ends of rows of such.
    pub(crate) fn near(&self, solid: bool) -> Self {
        let words = self.bits.len();
        let flip = if solid { 0 } else { u64::MAX };
        let (row, layer) = (self.dims[0], self.dims[0] * self.dims[1]);
        // one axis after another over the bits in a line, with room at both ends for what a row and a layer away reach
        let pad = (row + layer + 1).div_ceil(64) + 1;
        let n = words + 2 * pad;
        let mut own = vec![0u64; n];
        own[pad..pad + words].par_iter_mut().zip(&self.bits).for_each(|(o, b)| *o = b.load(Ordering::Relaxed) ^ flip);
        let spread = |src: &[u64], by: usize| -> Vec<u64> {
            let (far, r) = (by / 64, by % 64);
            const STEP: usize = 1 << 12;
            let mut out = vec![0u64; n];
            out.par_chunks_mut(STEP).enumerate().for_each(|(i, out)| {
                // the words `far` and one more to either side of these, none past the ends
                let at = i * STEP;
                let (from, to) = (at.max(far + 1), (at + out.len()).min(n - far - 1));
                let word = |i: Option<usize>| i.and_then(|i| src.get(i)).map_or(0, |w| *w);
                let one = |w: usize| {
                    let (l, h) = (word(w.checked_sub(far)), word(Some(w + far)));
                    let (ll, hh) = if r == 0 { (0, 0) } else { (word(w.checked_sub(far + 1)) >> (64 - r), word(Some(w + far + 1)) << (64 - r)) };
                    src[w] | l << r | ll | h >> r | hh
                };
                if from >= to {
                    out.iter_mut().zip(at..).for_each(|(o, w)| *o = one(w));
                    return;
                }
                out[..from - at].iter_mut().zip(at..).for_each(|(o, w)| *o = one(w));
                let own = &mut out[from - at..to - at];
                let len = own.len();
                let [mid, l, ll, h, hh] = [from, from - far, from - far - 1, from + far, from + far + 1].map(|i| &src[i..][..len]);
                if r == 0 {
                    (0..len).for_each(|i| own[i] = mid[i] | l[i] | h[i]);
                } else {
                    (0..len).for_each(|i| own[i] = mid[i] | l[i] << r | ll[i] >> (64 - r) | h[i] >> r | hh[i] << (64 - r));
                }
                out[to - at..].iter_mut().zip(to..).for_each(|(o, w)| *o = one(w));
            });
            out
        };
        let all = spread(&spread(&spread(&own, 1), row), layer);
        Self { bits: all[pad..pad + words].iter().map(|&w| AtomicU64::new(w)).collect(), ..*self }
    }

    /// [`Grid::near`] by every voxel about each.
    #[cfg(test)]
    fn near_plainly(&self, solid: bool) -> Self {
        let words = self.bits.len() as isize;
        let flip = if solid { 0 } else { u64::MAX };
        let word = |i: isize| if (0..words).contains(&i) { self.bits[i as usize].load(Ordering::Relaxed) ^ flip } else { 0 };
        let from = |bit: isize| {
            let (i, n) = (bit.div_euclid(64), bit.rem_euclid(64));
            if n == 0 { word(i) } else { word(i) >> n | word(i + 1) << (64 - n) }
        };
        let (row, layer) = (self.dims[0] as isize, (self.dims[0] * self.dims[1]) as isize);
        let bits = (0..words)
            .into_par_iter()
            .map(|w| {
                let beside = (0..27).map(|n| w * 64 + (n % 3 - 1) + (n / 3 % 3 - 1) * row + (n / 9 - 1) * layer);
                AtomicU64::new(beside.fold(0, |b, i| b | from(i)))
            })
            .collect();
        Self { bits, ..*self }
    }

    /// The bits as 32 bit words, low first.
    pub(crate) fn words(&self) -> Vec<u32> {
        self.bits.iter().flat_map(|w| {
            let w = w.load(Ordering::Relaxed);
            [w as u32, (w >> 32) as u32]
        }).collect()
    }

    pub(crate) fn words_len(&self) -> usize {
        self.bits.len() * 2
    }

    /// Sets the bits set in `words`, as [`Grid::words`] has them.
    pub(crate) fn or_words(&self, words: &[u32]) {
        self.bits.par_iter().zip(words.par_chunks(2)).for_each(|(w, p)| {
            w.fetch_or(u64::from(p[0]) | u64::from(p[1]) << 32, Ordering::Relaxed);
        });
    }

    /// Voxels the bounds of `t` span, clamped to the grid; None if it lies outside.
    fn voxel_range(&self, t: &Tri) -> Option<[(usize, usize); 3]> {
        let lo: [f32; 3] = std::array::from_fn(|k| t[0][k].min(t[1][k]).min(t[2][k]));
        let hi: [f32; 3] = std::array::from_fn(|k| t[0][k].max(t[1][k]).max(t[2][k]));
        // flooring is truncating once clamped to at least 0, without a libm call
        let cell = |x: f32, k: usize| (x - self.origin[k]) / self.size;
        // a corner just under a voxel's low side can round up onto it, the side itself is exact
        let first: [usize; 3] = std::array::from_fn(|k| {
            let v = cell(lo[k], k).max(0.0) as usize;
            v - usize::from(v > 0 && self.origin[k] + v as f32 * self.size > lo[k])
        });
        if (0..3).any(|k| cell(hi[k], k) < 0.0 || first[k] >= self.dims[k]) {
            return None;
        }
        Some(std::array::from_fn(|k| (first[k], (cell(hi[k], k).max(0.0) as usize).min(self.dims[k] - 1))))
    }

    /// Over the voxels of `within` that `t`, spanning `r`, overlaps: sets those `t` alone covers enough, and reports
    /// the masks of the others.
    fn cover(&self, t: &Tri, r: [(usize, usize); 3], within: [(usize, usize); 3], need: u32, mut add: impl FnMut([usize; 3], [u64; 3])) {
        let r: [(usize, usize); 3] = std::array::from_fn(|k| (r[k].0.max(within[k].0), r[k].1.min(within[k].1)));
        let half = self.size * 0.5;
        let sat = Sat::new(t);
        let whole = Poly::of(t);
        // the axis it faces most first: one mask that covers enough is all a voxel needs
        let n = crate::sight::normal(t);
        let mut axes = [0, 1, 2];
        axes.sort_by(|&a, &b| n[b].abs().total_cmp(&n[a].abs()));
        // a slab the triangle misses gives empty masks, which set nothing when some cover is needed
        let skip = |p: &Poly<3>| p.n == 0 && need > 0;
        for x in r[0].0..=r[0].1 {
            let (lo, hi) = self.voxel_box([x, 0, 0]);
            let px = clip_axis(whole, 0, lo[0], hi[0]);
            if skip(&px) {
                continue;
            }
            for y in r[1].0..=r[1].1 {
                let (lo, hi) = self.voxel_box([x, y, 0]);
                let py = clip_axis(px, 1, lo[1], hi[1]);
                if skip(&py) {
                    continue;
                }
                for z in r[2].0..=r[2].1 {
                    if self.get([x, y, z]) {
                        continue;
                    }
                    let (vlo, vhi) = self.voxel_box([x, y, z]);
                    let c = vlo.map(|v| v + half);
                    if !sat.overlaps(c, half).unwrap_or_else(|| tri_box_overlap(c, [half; 3], t)) {
                        continue;
                    }
                    let poly = clip_axis(py, 2, vlo[2], vhi[2]);
                    let mut masks = [0; 3];
                    let enough = axes.iter().any(|&a| {
                        masks[a] = project_mask(&poly, a, vlo, self.size);
                        masks[a].count_ones() >= need
                    });
                    if enough {
                        self.set([x, y, z]);
                    } else {
                        add([x, y, z], masks);
                    }
                }
            }
        }
    }
}

/// Of the 64 on a voxel's face, those that must be covered for a share of it.
pub(crate) fn samples(cover: f32) -> u32 {
    (cover.clamp(0.0, 1.0) * 64.0).ceil() as u32
}

/// The free voxels of a box, `dims` from the origin, as runs along x joined into 6-connected groups.
pub(crate) struct Free {
    /// Per row `y + ny * z`, the runs `first[row]..first[row + 1]` as x ranges.
    pub runs: Vec<(u32, u32)>,
    pub first: Vec<usize>,
    /// Each run's group, the lowest run index in it.
    pub group: Vec<u32>,
}

impl Free {
    pub fn of(dims: [usize; 3], free: impl Fn([usize; 3]) -> bool + Sync) -> Self {
        Self::by_rows(dims, |y, z| {
            let mut runs = Vec::new();
            let mut x = 0;
            while x < dims[0] {
                if !free([x, y, z]) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < dims[0] && free([x, y, z]) {
                    x += 1;
                }
                runs.push((start as u32, x as u32));
            }
            runs
        })
    }

    /// `row` gives the runs of the row at a y and z.
    fn by_rows([_, ny, nz]: [usize; 3], row: impl Fn(usize, usize) -> Vec<(u32, u32)> + Sync) -> Self {
        let per_row: Vec<Vec<(u32, u32)>> = (0..ny * nz).into_par_iter().map(|r| row(r % ny, r / ny)).collect();
        let mut first = Vec::with_capacity(per_row.len() + 1);
        first.push(0);
        for r in &per_row {
            first.push(first.last().unwrap() + r.len());
        }
        let runs: Vec<(u32, u32)> = per_row.into_iter().flatten().collect();
        // runs that share a face with a run in the next row along y or z
        let touching = |a: usize, b: usize, out: &mut Vec<(u32, u32)>| {
            let (mut i, mut j) = (first[a], first[b]);
            while i < first[a + 1] && j < first[b + 1] {
                let (p, q) = (runs[i], runs[j]);
                if p.0 < q.1 && q.0 < p.1 {
                    out.push((i as u32, j as u32));
                }
                if p.1 <= q.1 {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        };
        let joins: Vec<(u32, u32)> = (0..ny * nz)
            .into_par_iter()
            .flat_map_iter(|r| {
                let mut out = Vec::new();
                if r % ny + 1 < ny {
                    touching(r, r + 1, &mut out);
                }
                if r / ny + 1 < nz {
                    touching(r, r + ny, &mut out);
                }
                out
            })
            .collect();
        let mut group: Vec<u32> = (0..runs.len() as u32).collect();
        let find = |group: &mut [u32], mut i: u32| {
            while group[i as usize] != i {
                group[i as usize] = group[group[i as usize] as usize];
                i = group[i as usize];
            }
            i
        };
        for (a, b) in joins {
            let (a, b) = (find(&mut group, a), find(&mut group, b));
            group[a.max(b) as usize] = a.min(b);
        }
        for i in 0..runs.len() as u32 {
            group[i as usize] = find(&mut group, i);
        }
        Self { runs, first, group }
    }
}

/// A span of [`Grid::spanning`] as voxel ranges.
fn span(s: &[u32; 6]) -> [(usize, usize); 3] {
    std::array::from_fn(|k| (s[k] as usize, s[k + 3] as usize))
}

/// A convex polygon of at most 9 vertices: a triangle clipped by the six planes of a box.
#[derive(Clone, Copy)]
struct Poly<const D: usize> {
    n: usize,
    p: [[f32; D]; 9],
}

impl Poly<3> {
    fn of(t: &Tri) -> Self {
        let mut poly = Self { n: 3, p: [[0.0; 3]; 9] };
        poly.p[..3].copy_from_slice(t);
        poly
    }
}

impl<const D: usize> Poly<D> {
    fn push(&mut self, v: [f32; D]) {
        self.p[self.n] = v;
        self.n += 1;
    }
}

impl<const D: usize> std::ops::Deref for Poly<D> {
    type Target = [[f32; D]];

    fn deref(&self) -> &Self::Target {
        &self.p[..self.n]
    }
}

/// The part of triangle `t` inside the box `lo..hi`, as a convex polygon.
#[cfg(test)]
fn clip_to_box(t: &Tri, lo: [f32; 3], hi: [f32; 3]) -> Poly<3> {
    (0..3).fold(Poly::of(t), |p, k| clip_axis(p, k, lo[k], hi[k]))
}

/// The part of `poly` between `lo` and `hi` on axis `k`.
fn clip_axis(mut poly: Poly<3>, k: usize, lo: f32, hi: f32) -> Poly<3> {
    for (bound, keep_above) in [(lo, true), (hi, false)] {
        if poly.n == 0 {
            return poly;
        }
        let inside = |p: &[f32; 3]| if keep_above { p[k] >= bound } else { p[k] <= bound };
        let mut next = Poly { n: 0, p: [[0.0; 3]; 9] };
        for i in 0..poly.n {
            let (a, b) = (poly.p[i], poly.p[(i + 1) % poly.n]);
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
    poly
}

/// The 8x8 samples of a voxel face, axis `a` dropped, that the projection of `poly` covers; bit `8 * v + u`.
fn project_mask(poly: &[[f32; 3]], a: usize, lo: [f32; 3], size: f32) -> u64 {
    if poly.len() < 3 {
        return 0;
    }
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    let mut p = Poly { n: 0, p: [[0.0; 2]; 9] };
    for q in poly {
        p.push([(q[u] - lo[u]) / size * 8.0, (q[v] - lo[v]) / size * 8.0]);
    }
    let area2: f32 = (0..p.len()).map(|i| {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        a[0] * b[1] - b[0] * a[1]
    }).sum();
    if area2.abs() < 1e-6 {
        return 0;
    }
    let sign = area2.signum();
    let (mut u0, mut u1, mut v0, mut v1) = (8.0f32, 0.0f32, 8.0f32, 0.0f32);
    for q in p.iter() {
        u0 = u0.min(q[0]);
        u1 = u1.max(q[0]);
        v0 = v0.min(q[1]);
        v1 = v1.max(q[1]);
    }
    let range = |a: f32, b: f32| ((a - 0.5).ceil().max(0.0) as i32)..=((b - 0.5).floor().min(7.0) as i32);
    let cols = range(u0, u1);
    let col_bits = cols.clone().fold(0u8, |m, i| m | 1 << i);
    if col_bits == 0 {
        return 0;
    }
    const C0: [f32; 8] = [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5];
    let mut mask = 0u64;
    for j in range(v0, v1) {
        let c1 = j as f32 + 0.5;
        // all eight samples of the row at once, so the edge tests vectorise
        let mut inside = [true; 8];
        for k in 0..p.n {
            let (a, b) = (p.p[k], p.p[(k + 1) % p.n]);
            let t = (b[0] - a[0]) * (c1 - a[1]);
            let dy = b[1] - a[1];
            for (o, c0) in inside.iter_mut().zip(C0) {
                *o &= (t - dy * (c0 - a[0])) * sign >= 0.0;
            }
        }
        let row = inside.iter().enumerate().fold(0u8, |m, (i, &o)| m | u8::from(o) << i) & col_bits;
        mask |= u64::from(row) << (8 * j);
    }
    mask
}

/// A triangle's separating axes for cube tests: the three box normals, its normal and the nine edge cross products,
/// with the triangle's interval on each relative to its first vertex, for a fast test that defers to
/// [`tri_box_overlap`] near the boundary.
pub(crate) struct Sat {
    o: [f32; 3],
    axes: [[f32; 3]; 13],
    lo: [f32; 13],
    hi: [f32; 13],
    l1: [f32; 13],
}

impl Sat {
    pub(crate) fn new(t: &Tri) -> Self {
        let e: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| t[(i + 1) % 3][k] - t[i][k]));
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let mut axes = [[0.0; 3]; 13];
        for k in 0..3 {
            axes[k][k] = 1.0;
            for i in 0..3 {
                let mut unit = [0.0; 3];
                unit[k] = 1.0;
                axes[3 + 3 * k + i] = cross(unit, e[i]);
            }
        }
        axes[12] = cross(e[0], e[1]);
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let o = t[0];
        let mut s = Self { o, axes, lo: [0.0; 13], hi: [0.0; 13], l1: [0.0; 13] };
        for (j, a) in axes.iter().enumerate() {
            let p = t.map(|q| dot(std::array::from_fn(|k| q[k] - o[k]), *a));
            s.lo[j] = p[0].min(p[1]).min(p[2]);
            s.hi[j] = p[0].max(p[1]).max(p[2]);
            s.l1[j] = a[0].abs() + a[1].abs() + a[2].abs();
        }
        s
    }

    /// Whether the triangle meets the cube of centre `c` and half extent `h`; None when that is within rounding.
    pub(crate) fn overlaps(&self, c: [f32; 3], h: f32) -> Option<bool> {
        let c: [f32; 3] = std::array::from_fn(|k| c[k] - self.o[k]);
        let mut sure = true;
        for j in 0..13 {
            let a = self.axes[j];
            let m = a[0] * c[0] + a[1] * c[1] + a[2] * c[2];
            if self.l1[j] == 0.0 {
                continue;
            }
            let r = h * self.l1[j];
            let gap = (self.lo[j] - m - r).max(-r - (self.hi[j] - m));
            let eps = 1e-2 * r;
            if gap > eps {
                return Some(false);
            }
            sure &= gap < -eps;
        }
        sure.then_some(true)
    }
}

/// A square of `n` x `n` terrain heights `step` apart from `origin`, x fastest; each square of four is split along the
/// diagonal from its lowest to its highest corner in x and y.
pub struct Heightfield {
    pub origin: [f32; 2],
    pub step: f32,
    pub n: usize,
    pub heights: Vec<f32>,
}

impl Heightfield {
    fn at(&self, x: f32, y: f32) -> f32 {
        let last = (self.n - 1) as f32;
        let f = [x - self.origin[0], y - self.origin[1]].map(|v| (v / self.step).clamp(0.0, last));
        let [i, j] = f.map(|v| (v.floor() as usize).min(self.n - 2));
        let (u, v) = (f[0] - i as f32, f[1] - j as f32);
        let h = |a: usize, b: usize| self.heights[(j + b) * self.n + i + a];
        if u >= v {
            h(0, 0) + u * (h(1, 0) - h(0, 0)) + v * (h(1, 1) - h(1, 0))
        } else {
            h(0, 0) + v * (h(0, 1) - h(0, 0)) + u * (h(1, 1) - h(0, 1))
        }
    }

    /// The lowest point of the surface over `lo..hi`; None unless the rect lies inside the square.
    pub fn min_over(&self, lo: [f32; 2], hi: [f32; 2]) -> Option<f32> {
        let end = self.step * (self.n - 1) as f32;
        if (0..2).any(|k| lo[k] < self.origin[k] || hi[k] > self.origin[k] + end) {
            return None;
        }
        // values off + k * step within a..=b
        let lines = |a: f32, b: f32, off: f32| {
            let k0 = ((a - off) / self.step).ceil() as i64;
            let k1 = ((b - off) / self.step).floor() as i64;
            (k0..=k1).map(move |k| off + k as f32 * self.step)
        };
        let [ox, oy] = self.origin;
        let mut m = f32::INFINITY;
        let mut see = |x: f32, y: f32| m = m.min(self.at(x, y));
        // the minimum of a piecewise linear surface lies on a corner, an inner vertex, or where an edge crosses a
        // grid line or a diagonal
        for y in [lo[1], hi[1]] {
            for x in [lo[0], hi[0]].into_iter().chain(lines(lo[0], hi[0], ox)).chain(lines(lo[0], hi[0], ox + y - oy)) {
                see(x, y);
            }
        }
        for x in [lo[0], hi[0]] {
            for y in lines(lo[1], hi[1], oy).chain(lines(lo[1], hi[1], oy + x - ox)) {
                see(x, y);
            }
        }
        for y in lines(lo[1], hi[1], oy) {
            for x in lines(lo[0], hi[0], ox) {
                see(x, y);
            }
        }
        Some(m)
    }
}

/// Separating-axis test of a triangle against an axis-aligned box (centre `c`, half extents `h`).
pub fn tri_box_overlap(c: [f32; 3], h: [f32; 3], t: &Tri) -> bool {
    let v: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| t[i][k] - c[k]));
    let e: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| v[(i + 1) % 3][k] - v[i][k]));
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let sep = |axis: [f32; 3]| {
        let p = v.map(|q| dot(q, axis));
        let r = h[0] * axis[0].abs() + h[1] * axis[1].abs() + h[2] * axis[2].abs();
        p[0].min(p[1]).min(p[2]) > r || p[0].max(p[1]).max(p[2]) < -r
    };
    // its plane first, which parts it from most boxes within its bounds
    if sep(cross(e[0], e[1])) {
        return false;
    }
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
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) -> Vec<Tri> {
        vec![[a, b, c], [a, c, d]]
    }

    #[test]
    fn free_runs_by_words_are_those_by_voxels() {
        for (dims, seed, of) in [([200usize, 4, 5], 1u64, 2), ([64, 5, 3], 2, 40), ([3, 2, 1], 3, 2), ([129, 3, 8], 4, 90)] {
            let g = Grid::new([0.0; 3], dims.map(|d| d as f32), 1.0);
            let mut r = seed;
            for i in 0..dims[0] * dims[1] * dims[2] {
                r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                if (r >> 40) % of == 0 {
                    g.set([i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]]);
                }
            }
            let (a, b) = (g.free_runs(), Free::of(dims, |v| !g.get(v)));
            assert!(!a.runs.is_empty());
            assert_eq!((a.runs, a.first, a.group), (b.runs, b.first, b.group), "{dims:?}");
        }
    }

    #[test]
    fn columns_below_terrain_are_those_under_its_lowest_point_over_them() {
        let field = |x: f32, y: f32, step: f32, seed: u32| Heightfield { origin: [x, y], step, n: 9, heights: (0..81u32).map(|i| ((i + seed).wrapping_mul(2654435761) >> 22) as f32 * 0.37).collect() };
        // even, beside each other, over each other and past the grid, then off the lattice
        let mut seen = 0;
        for off in [0.0, 5.0] {
            let ground = [field(-128.0 + off, 0.0, 32.0, 1), field(128.0 + off, 0.0, 32.0, 2), field(64.0 + off, -64.0, 32.0, 3)];
            let g = Grid::new([-64.0, -96.0, 16.0], [496.0, 320.0, 336.0], 16.0);
            let got = g.below(&ground);
            for (i, n) in got.into_iter().enumerate() {
                let (lo, hi) = g.voxel_box([i % g.dims[0], i / g.dims[0], 0]);
                let h = ground.iter().find_map(|g| g.min_over([lo[0], lo[1]], [hi[0], hi[1]]));
                let want = h.map_or(0, |h| ((h - g.origin[2]) / g.size).floor().clamp(0.0, g.dims[2] as f32) as u32);
                assert_eq!(n, want, "column {i} with {off}");
                seen += usize::from(n > 0);
            }
        }
        assert!(seen > 500, "{seen}");
    }

    #[test]
    fn near_by_axes_is_near_by_every_voxel_about() {
        for (dims, seed) in [([70usize, 9, 11], 1u64), ([64, 5, 3], 2), ([3, 2, 1], 3), ([130, 3, 8], 4), ([32, 32, 32], 5)] {
            let g = Grid::new([0.0; 3], dims.map(|d| d as f32), 1.0);
            let mut r = seed;
            for i in 0..dims[0] * dims[1] * dims[2] {
                r = r.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                if r >> 60 == 0 {
                    g.set([i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]]);
                }
            }
            for solid in [true, false] {
                let (a, b) = (g.near(solid), g.near_plainly(solid));
                assert_eq!(a.words(), b.words(), "{dims:?} {solid}");
                let (a, b) = (a.near(true).near(true), b.near_plainly(true).near_plainly(true));
                assert_eq!(a.words(), b.words(), "{dims:?} {solid} twice more");
            }
        }
    }

    #[test]
    fn near_has_every_voxel_beside_a_free_one() {
        let g = Grid::new([0.0; 3], [96.0, 24.0, 20.0], 1.0);
        let all = |g: &Grid| (0..g.dims.iter().product::<usize>()).map(|i| [i % g.dims[0], i / g.dims[0] % g.dims[1], i / g.dims[0] / g.dims[1]]).collect::<Vec<_>>();
        let free = [[0, 0, 0], [40, 11, 9], [63, 12, 3], [95, 23, 19], [64, 5, 14]];
        all(&g).into_iter().filter(|v| !free.contains(v)).for_each(|v| g.set(v));
        let near = g.near(false);
        for v in all(&g) {
            let beside = free.iter().any(|f| (0..3).all(|k| f[k].abs_diff(v[k]) <= 1));
            assert!(near.get(v) || !beside, "{v:?}");
        }
        assert!(all(&g).into_iter().filter(|&v| near.get(v)).count() < 200);
    }

    #[test]
    fn rows_read_what_get_reads() {
        let g = Grid::new([0.0; 3], [131.0, 5.0, 3.0], 1.0);
        let [nx, ny, nz] = g.dims;
        for i in 0..nx * ny * nz {
            if i % 7 == 0 || i % 11 == 3 {
                g.set([i % nx, i / nx % ny, i / (nx * ny)]);
            }
        }
        for z in 0..nz {
            for y in 0..ny {
                let mut seen = Vec::new();
                g.row(y, z, |x, s| seen.push((x, s)));
                assert_eq!(seen, (0..nx).map(|x| (x, g.get([x, y, z]))).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn gaps_thinner_than_asked_are_sealed_and_wider_ones_kept() {
        // solid but for two slots along y, one voxel and two voxels wide, and the top half
        let g = Grid::new([0.0; 3], [12.0, 8.0, 8.0], 1.0);
        let slot = |x: usize| x == 2 || x == 6 || x == 7;
        for z in 0..4 {
            for y in 0..8 {
                for x in (0..12).filter(|&x| !slot(x)) {
                    g.set([x, y, z]);
                }
            }
        }
        g.seal_thin(1, &[]);
        for z in 0..8 {
            for y in 0..8 {
                for x in 0..12 {
                    assert_eq!(g.get([x, y, z]), z < 4 && x != 6 && x != 7, "{x} {y} {z}");
                }
            }
        }
        g.seal_thin(2, &[]);
        assert!(g.get([6, 3, 1]) && g.get([7, 3, 1]) && !g.get([6, 3, 5]));
    }

    #[test]
    fn enclosed_space_is_what_no_free_path_joins_to_the_top() {
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        let mut enclosed = 0;
        for density in [0.3, 0.45, 0.6] {
            let g = Grid::new([0.0; 3], [37.0, 29.0, 23.0], 1.0);
            let [nx, ny, nz] = g.dims;
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        if rnd() < density {
                            g.set([x, y, z]);
                        }
                    }
                }
            }
            // a flood through free voxels from the top layer
            let at = |v: [usize; 3]| v[0] + nx * (v[1] + ny * v[2]);
            let mut reached = vec![false; nx * ny * nz];
            let mut stack: Vec<[usize; 3]> =
                (0..ny).flat_map(|y| (0..nx).map(move |x| [x, y, nz - 1])).filter(|&v| !g.get(v)).collect();
            stack.iter().for_each(|&v| reached[at(v)] = true);
            while let Some(v) = stack.pop() {
                for k in 0..3 {
                    for n in [v[k].wrapping_sub(1), v[k] + 1] {
                        let mut w = v;
                        w[k] = n;
                        if n < g.dims[k] && !reached[at(w)] && !g.get(w) {
                            reached[at(w)] = true;
                            stack.push(w);
                        }
                    }
                }
            }
            let want: Vec<bool> = (0..nx * ny * nz).map(|i| g.get([i % nx, i / nx % ny, i / (nx * ny)]) || !reached[i]).collect();
            enclosed += (0..nx * ny * nz).filter(|&i| !reached[i] && !g.get([i % nx, i / nx % ny, i / (nx * ny)])).count();
            g.fill_enclosed();
            let got: Vec<bool> = (0..nx * ny * nz).map(|i| g.get([i % nx, i / nx % ny, i / (nx * ny)])).collect();
            assert_eq!(got, want, "density {density}");
        }
        assert!(enclosed > 100, "{enclosed}");
    }

    #[test]
    fn gpu_fills_the_voxels_the_cpu_does() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let mut seed = 1u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 40) as f32 / (1u64 << 24) as f32
        };
        let tris: Vec<Tri> = (0..3000)
            .map(|_| {
                let c = [rnd() * 900.0 - 50.0, rnd() * 900.0 - 50.0, rnd() * 900.0 - 50.0];
                let r = [8.0, 40.0, 300.0][(rnd() * 3.0) as usize];
                std::array::from_fn(|_| std::array::from_fn(|k| c[k] + (rnd() - 0.5) * r))
            })
            .collect();
        for cover in [0.0, 0.5, 0.9] {
            let (cpu, on) = (Grid::new([0.0; 3], [800.0; 3], 16.0), Grid::new([0.0; 3], [800.0; 3], 16.0));
            cpu.rasterise(&tris, cover, None);
            on.rasterise(&tris, cover, Some(&gpu));
            let (a, b) = (cpu.words(), on.words());
            let set: u32 = a.iter().map(|w| w.count_ones()).sum();
            let differ: u32 = a.iter().zip(&b).map(|(x, y)| (x ^ y).count_ones()).sum();
            eprintln!("cover {cover}: {set} set, {differ} differ");
            assert!(set > 1000 && differ * 1000 <= set, "{differ} of {set}");
        }
    }

    #[test]
    fn terrain_minimum_and_fill() {
        let hf = Heightfield { origin: [0.0, 0.0], step: 100.0, n: 3, heights: vec![50.0, 80.0, 10.0, 90.0, 0.0, 70.0, 30.0, 60.0, 40.0] };
        let mut s = 1u32;
        let mut r = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 8) as f32 / (1 << 24) as f32 * 200.0
        };
        for _ in 0..200 {
            let (a, b, c, d) = (r(), r(), r(), r());
            let (lo, hi) = ([a.min(b), c.min(d)], [a.max(b), c.max(d)]);
            let mut want = f32::INFINITY;
            for i in 0..=100 {
                for j in 0..=100 {
                    let x = lo[0] + (hi[0] - lo[0]) * i as f32 / 100.0;
                    want = want.min(hf.at(x, lo[1] + (hi[1] - lo[1]) * j as f32 / 100.0));
                }
            }
            let got = hf.min_over(lo, hi).unwrap();
            assert!(got <= want + 1e-3 && got >= want - 1.0, "{lo:?} {hi:?}: {got} vs {want}");
        }
        assert_eq!(hf.min_over([150.0, 0.0], [250.0, 10.0]), None);
        let g = Grid::new([0.0; 3], [200.0, 200.0, 100.0], 16.0);
        g.fill_below(&g.below(&[hf]), 1);
        // the column over 96..112 holds the vertex of height 0; the lowest point over 0..16 is 42, two voxels up
        assert!(!g.get([6, 6, 0]));
        assert!(!g.get([0, 0, 0]) && g.get([0, 0, 1]) && !g.get([0, 0, 2]));
    }

    #[test]
    fn a_thin_layer_parts_the_sides_and_leaves_gaps_open() {
        // on a voxel plane, facing up x: in the voxel behind alone
        let g = Grid::new([0.0; 3], [128.0; 3], 16.0);
        let c = g.rasterise_thin(&quad([64.0, 0.0, 0.0], [64.0, 128.0, 0.0], [64.0, 128.0, 128.0], [64.0, 0.0, 128.0]), 0.5, true);
        for z in 0..8 {
            for y in 0..8 {
                assert!((0..8).all(|x| g.get([x, y, z]) == (x == 3)), "row {y} {z}");
            }
        }
        assert_eq!(c.at(0, [3, 4, 4]), Crossed::UP);
        assert!(c.passes(0, [3, 4, 4], true) && !c.passes(0, [4, 4, 4], false) && c.passes(0, [3, 4, 4], false));
        // a gap of a voxel between a floor and a ceiling stays open wherever it lies, as does a room over a thin slab
        for at in 0..32 {
            let g = Grid::new([0.0; 3], [128.0; 3], 16.0);
            let a = 40.25 + at as f32 * 0.5;
            let mut tris = quad([0.0, 0.0, a], [128.0, 0.0, a], [128.0, 128.0, a], [0.0, 128.0, a]);
            tris.extend(quad([0.0, 0.0, a + 16.5], [0.0, 128.0, a + 16.5], [128.0, 128.0, a + 16.5], [128.0, 0.0, a + 16.5]));
            g.rasterise_thin(&tris, 0.5, true);
            let column: Vec<bool> = (0..8).map(|z| g.get([4, 4, z])).collect();
            let free = (0..8).find(|&z| (a..a + 16.5).contains(&(z as f32 * 16.0 + 8.0))).expect("a middle in the gap");
            assert!(!column[free] && column[free - 1] && (column[free + 1] || column[free + 2]), "gap at {a}: {column:?}");
        }
        // a slanted sheet: no free voxel on one side has a free one across a side on the other, in one layer
        let g = Grid::new([0.0; 3], [128.0; 3], 16.0);
        let (p, n) = ([61.0, 50.0, 47.0], [0.5, 0.7, 0.33]);
        let at = |x: f32, y: f32| [x, y, p[2] - (n[0] * (x - p[0]) + n[1] * (y - p[1])) / n[2]];
        let sheet = quad(at(-400.0, -400.0), at(600.0, -400.0), at(600.0, 600.0), at(-400.0, 600.0));
        g.rasterise_thin(&sheet, 0.5, true);
        let front = |v: [usize; 3]| (0..3).map(|k| n[k] * (v[k] as f32 * 16.0 + 8.0 - p[k])).sum::<f32>();
        let side = |v: [usize; 3]| front(v) > 0.0;
        let mut solid = 0;
        for i in 0..512 {
            let v = [i % 8, i / 8 % 8, i / 64];
            solid += usize::from(g.get(v));
            // but for what the width of the lines takes
            assert!(!g.get(v) || front(v) < 0.7, "{v:?} is in front");
            for k in 0..3 {
                let mut u = v;
                u[k] += 1;
                assert!(u[k] == 8 || g.get(v) || g.get(u) || side(v) == side(u), "{v:?} joins {u:?}");
            }
        }
        let touched = Grid::new([0.0; 3], [128.0; 3], 16.0);
        touched.rasterise(&sheet, 0.0, None);
        let all = (0..512).filter(|i| touched.get([i % 8, i / 8 % 8, i / 64])).count();
        assert!(solid * 3 < all * 2 && solid > 40, "{solid} of {all}");
        // a sheet seen from both sides takes one voxel
        let g = Grid::new([0.0; 3], [128.0; 3], 16.0);
        let mut both = quad([70.0, 0.0, 0.0], [70.0, 128.0, 0.0], [70.0, 128.0, 128.0], [70.0, 0.0, 128.0]);
        both.extend(quad([70.0, 0.0, 0.0], [70.0, 0.0, 128.0], [70.0, 128.0, 128.0], [70.0, 128.0, 0.0]));
        g.rasterise_thin(&both, 0.5, true);
        assert!((0..8).all(|x| g.get([x, 4, 4]) == (x == 4)));
        // a slab with a side on a voxel's takes the voxel it is in
        for (from, to, sides, solid) in [(64.0, 68.0, true, 4), (60.0, 64.0, true, 3), (64.0, 68.0, false, 3), (60.0, 64.0, false, 3)] {
            let g = Grid::new([0.0; 3], [128.0; 3], 16.0);
            let mut slab = quad([to, 0.0, 0.0], [to, 128.0, 0.0], [to, 128.0, 128.0], [to, 0.0, 128.0]);
            slab.extend(quad([from, 0.0, 0.0], [from, 0.0, 128.0], [from, 128.0, 128.0], [from, 128.0, 0.0]));
            g.rasterise_thin(&slab, 0.5, sides);
            assert_eq!((0..8).filter(|&x| g.get([x, 4, 4])).collect::<Vec<_>>(), [solid], "{from} to {to}");
        }
    }

    #[test]
    fn a_wall_fills_its_voxel_and_a_bar_does_not() {
        let g = Grid::new([0.0; 3], [16.0; 3], 16.0);
        let wall = quad([8.0, -1.0, -1.0], [8.0, 17.0, -1.0], [8.0, 17.0, 17.0], [8.0, -1.0, 17.0]);
        g.rasterise(&wall, 0.5, None);
        assert!(g.get([0, 0, 0]));

        let g = Grid::new([0.0; 3], [16.0; 3], 16.0);
        let bar = quad([8.0, 7.0, -1.0], [8.0, 8.5, -1.0], [8.0, 8.5, 17.0], [8.0, 7.0, 17.0]);
        g.rasterise(&bar, 0.5, None);
        assert!(!g.get([0, 0, 0]));
        g.rasterise(&bar, 0.0, None);
        assert!(g.get([0, 0, 0]));
    }

    #[test]
    fn a_wall_a_rounding_error_under_a_side_fills_the_voxel_it_is_in() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // a wall and the voxel layer it is in: Corvega's floors, two nearer the world's middle, the grid's top
        for (at, layer) in [(383.99988f32, 75), (-1e-5, 63), (31.999998, 64), (2047.9999, 127), (384.0, 76), (384.00012, 76), (383.99, 75)] {
            for k in 0..3 {
                let p = |a: f32, b: f32| {
                    let mut p = [0.0; 3];
                    (p[k], p[(k + 1) % 3], p[(k + 2) % 3]) = (at, a, b);
                    p
                };
                let wall = quad(p(0.0, 0.0), p(128.0, 0.0), p(128.0, 128.0), p(0.0, 128.0));
                for gpu in [None, Some(&gpu)] {
                    let g = Grid::new([-2048.0; 3], [2048.0; 3], 32.0);
                    g.rasterise(&wall, 0.5, gpu);
                    let n: u32 = g.words().iter().map(|w| w.count_ones()).sum();
                    let filled = (0..16).filter(|i| {
                        let mut v = [0; 3];
                        (v[k], v[(k + 1) % 3], v[(k + 2) % 3]) = (layer, 64 + i % 4, 64 + i / 4);
                        g.get(v)
                    });
                    assert_eq!((filled.count(), n), (16, 16), "{at} on axis {k}, gpu {}", gpu.is_some());
                }
            }
        }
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
