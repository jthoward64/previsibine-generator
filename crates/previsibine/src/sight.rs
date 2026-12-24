// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is seen from sampled eyes: rays against the scene's own triangles, to check a visibility structure with.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::cells::WBox;
use crate::gpu::{Gpu, Kept, Looked, Scene};
use crate::scene::Tri;

/// No triangle or no target.
pub const NONE: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Ray {
    pub origin: [f32; 3],
    pub max: f32,
    /// Unit length.
    pub dir: [f32; 3],
    pub pad: f32,
}

impl Ray {
    pub fn new(origin: [f32; 3], dir: [f32; 3], max: f32) -> Self {
        Self { origin, max, dir, pad: 0.0 }
    }
}

/// The nearest triangle of [`Geometry::opaque`] then [`Geometry::sheets`] a ray meets from the front; [`NONE`] and the
/// ray's end without one.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Hit {
    pub t: f32,
    pub tri: u32,
}

/// Triangles in world space and the target each belongs to, or [`NONE`].
#[derive(Default)]
pub struct Surfaces {
    pub tris: Vec<Tri>,
    pub target: Vec<u32>,
}

/// Surfaces as drawn: from the front only, so two sided ones are in twice, once each way round.
#[derive(Default)]
pub struct Geometry {
    pub opaque: Surfaces,
    /// Opaque and two sided.
    pub sheets: Surfaces,
    /// Drawn but not blocking sight.
    pub soft: Surfaces,
    /// Whether each target stays where its triangles are.
    pub fixed: Vec<bool>,
}

impl Geometry {
    /// The longest side of each target's box.
    pub fn sizes(&self) -> Vec<f32> {
        let mut boxes = vec![[f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY]; self.fixed.len()];
        for s in self.surfaces() {
            for (t, &target) in s.tris.iter().zip(&s.target).filter(|(_, t)| **t != NONE) {
                let b = &mut boxes[target as usize];
                for v in t {
                    for k in 0..3 {
                        b[k] = b[k].min(v[k]);
                        b[k + 3] = b[k + 3].max(v[k]);
                    }
                }
            }
        }
        boxes.iter().map(|b| (0..3).map(|k| b[k + 3] - b[k]).fold(0.0, f32::max)).collect()
    }

    pub fn surfaces(&self) -> [&Surfaces; 3] {
        [&self.opaque, &self.sheets, &self.soft]
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Sampling {
    pub eyes: usize,
    pub rays: usize,
    /// Other seeds look from other spots.
    pub seed: u64,
    /// Whether eyes that mostly see nothing are outside the space of interest.
    pub enclosed: bool,
    /// Rays each eye casts besides, at what the eyes near it see and it does not.
    pub aims: usize,
    /// How many eyes near it, and how far those may be.
    pub near: (usize, f32),
    /// Least size of a target, over how far off it is, for a ray at it.
    pub size: f32,
    pub rounds: usize,
}

/// An eye and the turn its share of the directions gets.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Eye {
    pub at: [f32; 3],
    pub pad: f32,
    /// Rows of a rotation.
    pub turn: [[f32; 4]; 3],
}

impl Eye {
    pub fn dir(&self, d: [f32; 4]) -> [f32; 3] {
        self.turn.map(|r| r[0] * d[0] + r[1] * d[1] + r[2] * d[2])
    }
}

/// What a ray from an eye sees.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Seen {
    /// Distance to the nearest opaque triangle seen from the front, negative when a one sided one faces away before it.
    pub t: f32,
    /// Target of that triangle, [`NONE`] without one.
    pub target: u32,
    /// One of the see-through triangles before it.
    pub soft_t: f32,
    pub soft: u32,
}

/// What each eye sees along each of `dirs` as it turns them.
pub struct Sight {
    pub eyes: Vec<Eye>,
    pub dirs: Vec<[f32; 4]>,
    /// Each eye's row in `seen`.
    pub rows: Vec<u32>,
    /// Per kept eye the directions of its own rays, see [`pack_dir`]; [`NONE`] for no ray.
    pub aims: Vec<u32>,
    /// Per eye looked from, kept or not, and direction, those of its own last.
    pub seen: Looked,
    /// `eyes`, `rows`, `dirs` and `aims` as they were made.
    pub kept: Kept,
}

/// A ray of a sight, kept after it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glance {
    /// Its eye and the eighth of the sphere it points into, the same for rays one frame could hold.
    pub view: u32,
    pub at: [f32; 3],
    pub dir: [f32; 3],
    /// How far it got.
    pub t: f32,
}

impl Sight {
    /// Rays each eye has.
    pub fn per(&self) -> usize {
        self.dirs.len() + self.own()
    }

    fn own(&self) -> usize {
        self.aims.len() / self.eyes.len().max(1)
    }

    /// The direction of a ray of a kept eye.
    pub fn dir(&self, eye: usize, ray: usize) -> [f32; 3] {
        match self.dirs.get(ray) {
            Some(&d) => self.eyes[eye].dir(d),
            None => unpack_dir(self.aims[eye * self.own() + ray - self.dirs.len()]),
        }
    }

    /// The rays of the kept eyes among the first `eyes` looked from.
    pub fn glances(&self, gpu: &Gpu, eyes: usize) -> Vec<Glance> {
        let per = self.per();
        let seen = &gpu.read_seen_rows(&self.seen, eyes);
        let first = self.eyes.iter().zip(&self.rows).take_while(|(_, row)| (**row as usize) * per < seen.len());
        first
            .enumerate()
            .flat_map(|(n, (e, &row))| {
                self.dirs.iter().enumerate().map(move |(j, d)| {
                    let dir = e.dir(*d);
                    let eighth: u32 = (0..3).map(|k| u32::from(dir[k] > 0.0) << k).sum();
                    Glance { view: n as u32 * 8 + eighth, at: e.at, dir, t: seen[row as usize * per + j].t.abs() }
                })
            })
            .collect()
    }
}

/// Eye height over a floor.
const EYE: f32 = 120.0;
/// Least room over a floor for someone to stand.
const HEADROOM: f32 = 90.0;
const LAYERS: usize = 16;
/// Share of rays passing the back of a one sided surface above which an eye is inside something.
const MAX_BACK: f32 = 0.15;
const MAX_VOID: f32 = 0.6;
/// Length of a ray that meets nothing.
pub const FAR: f32 = 200_000.0;

/// A fixed pseudorandom value in 0..1 for `i`.
fn noise(i: u64) -> f32 {
    let mut x = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Points to the front, twice the area long.
pub fn normal(t: &Tri) -> [f32; 3] {
    let e: [[f32; 3]; 2] = std::array::from_fn(|i| std::array::from_fn(|k| t[i + 1][k] - t[0][k]));
    [e[0][1] * e[1][2] - e[0][2] * e[1][1], e[0][2] * e[1][0] - e[0][0] * e[1][2], e[0][0] * e[1][1] - e[0][1] * e[1][0]]
}

/// Where someone could stand: the eye, and how far over the floor it is.
#[derive(Debug, Clone, Copy)]
pub struct Spot {
    pub at: [f32; 3],
    pub above: f32,
}

/// Spots over the floors of `region` where someone could stand, at most `s.eyes`, spread evenly by area.
pub fn stand(scene: &Scene, g: &Geometry, region: &WBox, s: &Sampling) -> Vec<Spot> {
    let (n, seed) = (s.eyes, s.seed);
    let noise = |i: u64| noise(i.wrapping_add(seed << 40));
    let e: [f32; 3] = std::array::from_fn(|k| region.max[k] - region.min[k]);
    let step = (e[0] * e[1] / (2 * n) as f32).sqrt().max(32.0);
    let (nx, ny) = ((e[0] / step).ceil() as usize, (e[1] / step).ceil() as usize);
    let mut down: Vec<Ray> = (0..nx * ny)
        .map(|i| {
            let at = |k: usize, c: usize| (region.min[k] + (c as f32 + noise((2 * i + k) as u64)) * step).min(region.max[k] - 0.1);
            Ray::new([at(0, i % nx), at(1, i / nx), region.max[2]], [0.0, 0.0, -1.0], e[2])
        })
        .collect();
    let mut floors = Vec::new();
    for _ in 0..LAYERS {
        let hits = scene.cast(&down);
        down = down
            .iter()
            .zip(&hits)
            .filter(|(_, h)| h.tri != NONE)
            .filter_map(|(r, h)| {
                let i = h.tri as usize;
                let m = normal(g.opaque.tris.get(i).unwrap_or_else(|| &g.sheets.tris[i - g.opaque.tris.len()]));
                let len = m.iter().map(|c| c * c).sum::<f32>().sqrt();
                let z = r.origin[2] - h.t;
                if m[2] > 0.6 * len {
                    floors.push([r.origin[0], r.origin[1], z]);
                }
                (r.max - h.t > 8.0).then(|| Ray::new([r.origin[0], r.origin[1], z - 4.0], r.dir, r.max - h.t - 4.0))
            })
            .collect();
        if down.is_empty() {
            break;
        }
    }
    let up: Vec<Ray> = floors.iter().map(|f| Ray::new([f[0], f[1], f[2] + 4.0], [0.0, 0.0, 1.0], 256.0)).collect();
    let mut out: Vec<(f32, Spot)> = scene
        .cast(&up)
        .iter()
        .zip(&floors)
        .enumerate()
        .filter(|(_, (h, _))| h.t + 4.0 >= HEADROOM)
        .map(|(i, (h, f))| {
            let z = (EYE - 40.0 + 80.0 * noise(3 * i as u64 + 1)).min(h.t + 4.0 - 16.0);
            let at = [f[0], f[1], (f[2] + z).min(region.max[2] - 1.0)];
            (noise(5 * i as u64 + 2), Spot { at, above: at[2] - f[2] })
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(n);
    out.into_iter().map(|x| x.1).collect()
}

/// Rows of a rotation fixed by `i`, spread evenly over all of them.
fn turn(i: u64) -> [[f32; 4]; 3] {
    let (a, b, c) = (noise(7 * i + 3), noise(7 * i + 4) * std::f32::consts::TAU, noise(7 * i + 5) * std::f32::consts::TAU);
    let (p, q) = ((1.0 - a).sqrt(), a.sqrt());
    let (x, y, z, w) = (p * b.sin(), p * b.cos(), q * c.sin(), q * c.cos());
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w), 0.0],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w), 0.0],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y), 0.0],
    ]
}

/// A unit vector as the snorm x and y of an octahedron's faces laid flat, x low.
pub fn pack_dir(d: [f32; 3]) -> u32 {
    let l = d.iter().map(|c| c.abs()).sum::<f32>();
    let [mut x, mut y] = [d[0] / l, d[1] / l];
    if d[2] < 0.0 {
        [x, y] = [(1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)];
    }
    let half = |v: f32| u32::from((v * 32767.0).round() as i16 as u16);
    half(x) | half(y) << 16
}

pub fn unpack_dir(p: u32) -> [f32; 3] {
    let half = |v: u32| (f32::from(v as u16 as i16) / 32767.0).max(-1.0);
    let (x, y) = (half(p), half(p >> 16));
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let v = [x - t.copysign(x), y - t.copysign(y), z];
    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    v.map(|c| c / len)
}

/// Rays for each of `eyes` at the targets that eyes near it see in `seen`, `per` rays an eye by `rows`, and it does not.
fn aims(eyes: &[Eye], rows: &[u32], dirs: &[[f32; 4]], old: &[u32], seen: &[Seen], sizes: &[f32], per: usize, s: &Sampling, round: usize) -> Vec<u32> {
    let own = s.aims;
    let dir = |e: usize, r: usize| if r < dirs.len() { eyes[e].dir(dirs[r]) } else { unpack_dir(old[e * own + r - dirs.len()]) };
    // per eye, each target it sees with the middle one of its rays on it, by target
    let views: Vec<Vec<(u32, u32)>> = rows
        .par_iter()
        .map(|&row| {
            let mut v: Vec<(u32, u32)> = seen[row as usize * per..][..per]
                .iter()
                .enumerate()
                .flat_map(|(i, s)| [(s.target, 2 * i as u32), (s.soft, 2 * i as u32 + 1)])
                .filter(|x| x.0 != NONE)
                .collect();
            v.sort_unstable();
            v.chunk_by(|a, b| a.0 == b.0).map(|c| c[c.len() / 2]).collect()
        })
        .collect();
    let side = s.near.1;
    let cell = |p: [f32; 3]| [(p[0] / side).floor() as i32, (p[1] / side).floor() as i32];
    let mut at: HashMap<[i32; 2], Vec<u32>> = HashMap::new();
    for (i, e) in eyes.iter().enumerate() {
        at.entry(cell(e.at)).or_default().push(i as u32);
    }
    let made: Vec<Vec<u32>> = (0..eyes.len())
        .into_par_iter()
        .map(|i| {
            let p = eyes[i].at;
            let mut out = old.get(i * own..(i + 1) * own).map_or(vec![NONE; own], <[u32]>::to_vec);
            let free = out.iter().position(|&a| a == NONE).unwrap_or(own);
            let c = cell(p);
            let far = |j: u32| (0..3).map(|k| (eyes[j as usize].at[k] - p[k]).powi(2)).sum::<f32>();
            let mut near: Vec<(f32, u32)> = (0..9)
                .filter_map(|n| at.get(&[c[0] + n % 3 - 1, c[1] + n / 3 - 1]))
                .flatten()
                .filter(|&&j| j as usize != i)
                .map(|&j| (far(j), j))
                .filter(|x| x.0 <= side * side)
                .map(|(_, j)| (noise(((i as u64) << 20 | u64::from(j)) + ((round as u64) << 50)), j))
                .collect();
            near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            near.truncate(s.near.0);
            let hit = |n: u32, r: u32| {
                let j = near[n as usize].1 as usize;
                let hit = seen[rows[j] as usize * per + r as usize / 2];
                let (d, t) = (dir(j, r as usize / 2), if r % 2 == 0 { hit.t.abs() } else { hit.soft_t });
                std::array::from_fn(|k| eyes[j].at[k] + d[k] * t - p[k])
            };
            let big = |w: &(u32, u32, u32)| {
                let to: [f32; 3] = hit(w.1, w.2);
                sizes[w.0 as usize] >= s.size * to.iter().map(|c| c * c).sum::<f32>().sqrt()
            };
            let mut wanted: Vec<(u32, u32, u32)> =
                near.iter().enumerate().flat_map(|(n, &(_, j))| views[j as usize].iter().map(move |&(t, r)| (t, n as u32, r))).collect();
            wanted.sort_unstable();
            wanted.dedup_by_key(|w| w.0);
            wanted.retain(|w| views[i].binary_search_by_key(&w.0, |v| v.0).is_err() && big(w));
            let room = if round + 1 == s.rounds { own - free } else { (own - free) / 2 };
            if wanted.len() > room {
                wanted.sort_unstable_by_key(|w| (noise(u64::from(w.0) * 31 + i as u64) * 1e6) as u32);
                wanted.truncate(room);
            }
            for (o, (_, n, r)) in out[free..].iter_mut().zip(wanted) {
                *o = pack_dir(hit(n, r));
            }
            out
        })
        .collect();
    made.concat()
}

/// What eyes at `spots` see of what `scene` holds.
pub fn look(scene: &Scene, g: &Geometry, spots: &[Spot], s: &Sampling) -> Sight {
    let eyes: Vec<Eye> = spots
        .iter()
        .enumerate()
        .map(|(i, p)| Eye { at: p.at, pad: 0.0, turn: turn(i as u64 + (s.seed << 36)) })
        .collect();
    // a Fibonacci sphere
    let mut dirs: Vec<[f32; 4]> = (0..s.rays)
        .map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / s.rays as f32;
            let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * cos, r * sin, z, 0.0]
        })
        .collect();
    // neighbours in turn, so successive rays take mostly the same path
    let patch = |d: &[f32; 4]| {
        let band = ((d[2] + 1.0) * 4.0) as i32;
        (band, ((d[1].atan2(d[0]) / std::f32::consts::TAU + 0.5) * 16.0) as i32)
    };
    dirs.sort_by_key(patch);
    let (seen, counts) = scene.look(&eyes, &dirs, s.aims);
    let n = s.rays as f32;
    let (rows, eyes) = eyes
        .into_iter()
        .zip(counts)
        .enumerate()
        .filter(|(_, (_, [back, void]))| *back as f32 <= MAX_BACK * n && (!s.enclosed || *void as f32 <= MAX_VOID * n))
        .map(|(i, (e, _))| (i as u32, e))
        .unzip();
    let (rows, eyes): (Vec<u32>, Vec<Eye>) = (rows, eyes);
    let mut own = vec![NONE; s.aims * eyes.len()];
    let mut kept = scene.keep(&eyes, &rows, &dirs, &own);
    if s.aims > 0 {
        let sizes = g.sizes();
        // rays not cast yet are none
        scene.aim(&seen, &rows, &kept, s.aims);
        for round in 0..s.rounds {
            own = aims(&eyes, &rows, &dirs, &own, &scene.read_seen(&seen), &sizes, dirs.len() + s.aims, s, round);
            kept = scene.keep(&eyes, &rows, &dirs, &own);
            scene.aim(&seen, &rows, &kept, s.aims);
            if std::env::var_os("PVB_XDBG").is_some() {
                eprintln!("round {round}: {} of {} own rays cast", own.iter().filter(|&&a| a != NONE).count(), own.len());
            }
        }
    }
    Sight { eyes, dirs, rows, aims: own, seen, kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_pack() {
        for i in 0..1000u64 {
            let d = turn(i)[0];
            let q = unpack_dir(pack_dir([d[0], d[1], d[2]]));
            assert!((0..3).all(|k| (q[k] - d[k]).abs() < 1e-4), "{d:?} {q:?}");
        }
    }

    #[test]
    fn rays_meet_the_nearest_triangle_and_know_its_side() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // facing down x, a pane before a wall
        let wall = [[100.0, -1e3, -1e3], [100.0, 0.0, 1e3], [100.0, 1e3, -1e3]];
        let back = wall.map(|v| [-50.0, v[1], v[2]]);
        let pane = wall.map(|v| [50.0, v[1], v[2]]);
        let g = Geometry {
            opaque: Surfaces { tris: vec![wall], target: vec![7] },
            sheets: Surfaces { tris: vec![back, [back[0], back[2], back[1]]], target: vec![8; 2] },
            soft: Surfaces { tris: vec![pane, pane.map(|v| [60.0, v[1], v[2]])], target: vec![9, 10] },
            fixed: vec![true; 11],
        };
        assert!(normal(&wall)[0] < 0.0);
        let scene = gpu.scene(&g);
        let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let eyes = [0.0, 200.0].map(|x| Eye { at: [x, 0.0, 0.0], pad: 0.0, turn: id });
        let (looked, counts) = scene.look(&eyes, &[[1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0]], 0);
        let s = gpu.read_seen(&looked);
        assert_eq!(counts, [[0, 0], [1, 2]]);
        assert_eq!((s[0].t, s[0].target, s[0].soft_t, s[0].soft), (100.0, 7, 50.0, 9));
        assert_eq!((s[2].soft_t, s[2].soft), (60.0, 10));
        assert_eq!((s[1].t, s[1].target, s[1].soft), (50.0, 8, NONE));
        // past the backs of the wall and the pane
        assert_eq!((s[4].t, s[4].target, s[4].soft), (-250.0, 8, NONE));
    }
}
