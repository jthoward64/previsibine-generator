// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Triangles binned into a uniform grid by bounding box, for segment queries that visit only the cells crossed.

use previsibine::scene::Tri;

pub struct TriGrid {
    lo: [f32; 3],
    cell: f32,
    dims: [usize; 3],
    /// Cell `i` holds `items[start[i]..start[i + 1]]`.
    start: Vec<u32>,
    items: Vec<u32>,
}

impl TriGrid {
    pub fn new(tris: &[Tri], cell: f32) -> Self {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in tris.iter().flatten() {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        if tris.is_empty() {
            (lo, hi) = ([0.0; 3], [0.0; 3]);
        }
        let dims = std::array::from_fn(|k| (((hi[k] - lo[k]) / cell).floor() as usize + 1).max(1));
        let mut g = Self { lo, cell, dims, start: Vec::new(), items: Vec::new() };
        let n = dims[0] * dims[1] * dims[2];
        let mut count = vec![0u32; n + 1];
        for t in tris {
            g.each_cell(t, |i| count[i + 1] += 1);
        }
        for i in 0..n {
            count[i + 1] += count[i];
        }
        let mut fill = count.clone();
        let mut items = vec![0u32; count[n] as usize];
        for (ti, t) in tris.iter().enumerate() {
            g.each_cell(t, |i| {
                items[fill[i] as usize] = ti as u32;
                fill[i] += 1;
            });
        }
        g.start = count;
        g.items = items;
        g
    }

    fn coord(&self, v: f32, k: usize) -> usize {
        (((v - self.lo[k]) / self.cell).floor().max(0.0) as usize).min(self.dims[k] - 1)
    }

    fn each_cell(&self, t: &Tri, mut f: impl FnMut(usize)) {
        let r: [(usize, usize); 3] = std::array::from_fn(|k| {
            let (a, b) = (t[0][k].min(t[1][k]).min(t[2][k]), t[0][k].max(t[1][k]).max(t[2][k]));
            (self.coord(a, k), self.coord(b, k))
        });
        for z in r[2].0..=r[2].1 {
            for y in r[1].0..=r[1].1 {
                for x in r[0].0..=r[0].1 {
                    f(x + self.dims[0] * (y + self.dims[1] * z));
                }
            }
        }
    }

    /// The triangles that may reach into `lo..hi`, some more than once.
    pub fn about(&self, lo: [f32; 3], hi: [f32; 3]) -> Vec<u32> {
        let mut out = Vec::new();
        self.each_cell(&[lo, hi, hi], |i| out.extend(&self.items[self.start[i] as usize..self.start[i + 1] as usize]));
        out
    }

    /// Whether `hit` holds for a triangle in some cell the segment `o + t d`, `0 <= t <= tmax`, passes through.
    pub fn any_on_segment(&self, o: [f32; 3], d: [f32; 3], tmax: f32, mut hit: impl FnMut(u32) -> bool) -> bool {
        let hi: [f32; 3] = std::array::from_fn(|k| self.lo[k] + self.dims[k] as f32 * self.cell);
        let (mut t0, mut t1) = (0.0f32, tmax);
        for k in 0..3 {
            if d[k] == 0.0 {
                if o[k] < self.lo[k] || o[k] > hi[k] {
                    return false;
                }
                continue;
            }
            let (a, b) = ((self.lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
        if t0 > t1 {
            return false;
        }
        let p: [f32; 3] = std::array::from_fn(|k| o[k] + d[k] * t0);
        let mut c: [usize; 3] = std::array::from_fn(|k| self.coord(p[k], k));
        let step: [isize; 3] = std::array::from_fn(|k| if d[k] > 0.0 { 1 } else { -1 });
        let delta: [f32; 3] = std::array::from_fn(|k| if d[k] == 0.0 { f32::INFINITY } else { self.cell / d[k].abs() });
        let mut next: [f32; 3] = std::array::from_fn(|k| {
            if d[k] == 0.0 {
                return f32::INFINITY;
            }
            let edge = self.lo[k] + (c[k] + usize::from(d[k] > 0.0)) as f32 * self.cell;
            (edge - o[k]) / d[k]
        });
        loop {
            let i = c[0] + self.dims[0] * (c[1] + self.dims[1] * c[2]);
            let cell = &self.items[self.start[i] as usize..self.start[i + 1] as usize];
            if cell.iter().any(|&ti| hit(ti)) {
                return true;
            }
            let k = (0..3).min_by(|&a, &b| next[a].total_cmp(&next[b])).unwrap();
            if next[k] > t1 {
                return false;
            }
            let n = c[k] as isize + step[k];
            if n < 0 || n >= self.dims[k] as isize {
                return false;
            }
            c[k] = n as usize;
            next[k] += delta[k];
        }
    }
}
