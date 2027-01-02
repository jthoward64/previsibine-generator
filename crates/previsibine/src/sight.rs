// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is seen from sampled eyes: rays against the scene's own triangles, to check a visibility structure with.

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

/// A spot on a surface, and the way the surface faces there: nothing for one seen from both sides.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Spotted {
    pub at: [f32; 3],
    pub pad: f32,
    pub facing: [f32; 3],
    pub pad2: f32,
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
#[derive(Default, Clone)]
pub struct Surfaces {
    pub tris: Vec<Tri>,
    pub target: Vec<u32>,
}

/// Surfaces as drawn: from the front only, so two sided ones are in twice, once each way round.
#[derive(Default, Clone)]
pub struct Geometry {
    pub opaque: Surfaces,
    /// Opaque and two sided.
    pub sheets: Surfaces,
    /// Drawn but not blocking sight.
    pub soft: Surfaces,
    /// Whether each target stays where its triangles are.
    pub fixed: Vec<bool>,
    /// Whether each target that is not is listed by its triangles all the same; none where empty.
    pub still: Vec<bool>,
    /// The solid shapes of references that no target draws.
    pub loose: Vec<Loose>,
}

/// A shape of no target: the game hides it where the depth of the cells is nearer.
#[derive(Clone, Debug)]
pub struct Loose {
    pub aabb: WBox,
    /// The ball around it.
    pub centre: [f32; 3],
    pub radius: f32,
    pub area: f32,
    pub two_sided: bool,
    /// Points spread over it, each with the way the surface faces there.
    pub at: Vec<([f32; 3], [f32; 3])>,
}

impl Loose {
    /// Points on a shape.
    pub const POINTS: usize = 64;

    /// `None` for one without area.
    pub fn new(tris: impl Iterator<Item = Tri>, two_sided: bool) -> Option<Self> {
        let (mut aabb, mut sum, mut all) = (WBox::NONE, 0.0f32, Vec::new());
        for t in tris {
            t.iter().for_each(|v| (0..3).for_each(|k| (aabb.min[k], aabb.max[k]) = (aabb.min[k].min(v[k]), aabb.max[k].max(v[k]))));
            sum += normal(&t).iter().map(|c| c * c).sum::<f32>().sqrt();
            all.push((sum, t));
        }
        let unit = |i: usize| (crate::fine::noise(i as u64) >> 40) as f32 / (1u64 << 24) as f32;
        let centre = std::array::from_fn(|k| (aabb.min[k] + aabb.max[k]) / 2.0);
        let off = |v: &[f32; 3]| (0..3).map(|k| (v[k] - centre[k]).powi(2)).sum::<f32>().sqrt();
        (sum > 0.0).then(|| Self {
            aabb,
            centre,
            radius: all.iter().flat_map(|(_, t)| t).map(off).fold(0.0, f32::max),
            area: sum / 2.0,
            two_sided,
            at: (0..Self::POINTS)
                .map(|i| {
                    let area = (i as f32 + 0.5) / Self::POINTS as f32 * sum;
                    let t = &all[all.partition_point(|a| a.0 < area).min(all.len() - 1)].1;
                    let (a, b) = (unit(2 * i).sqrt(), unit(2 * i + 1));
                    let by = [1.0 - a, a * (1.0 - b), a * b];
                    let n = normal(t);
                    let len = n.iter().map(|c| c * c).sum::<f32>().sqrt();
                    (std::array::from_fn(|k| (0..3).map(|j| by[j] * t[j][k]).sum()), n.map(|c| c / len))
                })
                .collect(),
        })
    }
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
    /// Share of the eyes that are up to how high over the floor, as a camera behind someone is, in place of at eye height.
    pub high: (f32, f32),
    /// Share of rays passing the back of a one sided surface above which an eye is inside something.
    pub back: f32,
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
    /// Per eye looked from, kept or not, and direction, then rays of its own.
    pub seen: Looked,
    /// `eyes`, `rows` and `dirs` as they were made, and the eyes' own rays.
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
    /// The rays of the kept eyes among the first `eyes` looked from.
    pub fn glances(&self, gpu: &Gpu, eyes: usize) -> Vec<Glance> {
        let per = self.seen.per();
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
/// Floors one over another that are looked for.
pub(crate) const LAYERS: usize = 16;
/// How far under a surface the next is looked for, and what there must be more of below it.
pub(crate) const UNDER: f32 = 4.0;
pub(crate) const LEAST_BELOW: f32 = 8.0;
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

/// How far off a surface what is laid on it is taken to be.
pub const LAID: f32 = 0.25;

/// `t` moved `by` towards its front.
pub fn before(t: &Tri, by: f32) -> Tri {
    let n = normal(t);
    let len = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-9);
    t.map(|v| std::array::from_fn(|k| v[k] + n[k] / len * by))
}

/// Where someone could stand: the eye, and how far over the floor it is.
#[derive(Debug, Clone, Copy)]
pub struct Spot {
    pub at: [f32; 3],
    pub above: f32,
}

/// Spots over the floors of `region` where someone could stand, at most `s.eyes`, spread evenly by area.
pub fn stand(scene: &Scene, g: &Geometry, region: &WBox, s: &Sampling) -> Vec<Spot> {
    stand_apart(scene, g, region, s, 32.0)
}

/// As [`stand`], at least `close` apart.
fn stand_apart(scene: &Scene, g: &Geometry, region: &WBox, s: &Sampling, close: f32) -> Vec<Spot> {
    let (n, seed) = (s.eyes, s.seed);
    let noise = |i: u64| noise(i.wrapping_add(seed << 40));
    let e: [f32; 3] = std::array::from_fn(|k| region.max[k] - region.min[k]);
    let step = (e[0] * e[1] / (2 * n) as f32).sqrt().max(close);
    let (nx, ny) = ((e[0] / step).ceil() as usize, (e[1] / step).ceil() as usize);
    let down: Vec<Ray> = (0..nx * ny)
        .into_par_iter()
        .map(|i| {
            let at = |k: usize, c: usize| (region.min[k] + (c as f32 + noise((2 * i + k) as u64)) * step).min(region.max[k] - 0.1);
            // past the bottom, where a floor may lie
            Ray::new([at(0, i % nx), at(1, i / nx), region.max[2]], [0.0, 0.0, -1.0], e[2] + 1.0)
        })
        .collect();
    let found: Vec<Option<[f32; 3]>> = scene
        .fall(&down)
        .par_chunks(LAYERS)
        .zip(&down)
        .flat_map_iter(|(hits, r)| {
            let mut from = r.origin[2];
            hits.iter().map(move |h| {
                let i = (h.tri != NONE).then_some(h.tri as usize)?;
                let m = normal(g.opaque.tris.get(i).unwrap_or_else(|| &g.sheets.tris[i - g.opaque.tris.len()]));
                let len = m.iter().map(|c| c * c).sum::<f32>().sqrt();
                let z = from - h.t;
                from = z - UNDER;
                (m[2] > 0.6 * len).then_some([r.origin[0], r.origin[1], z])
            })
        })
        .collect();
    let floors: Vec<[f32; 3]> = (0..LAYERS).flat_map(|l| found.iter().skip(l).step_by(LAYERS).flatten()).copied().collect();
    let up: Vec<Ray> = floors.par_iter().map(|f| Ray::new([f[0], f[1], f[2] + 4.0], [0.0, 0.0, 1.0], s.high.1.max(256.0))).collect();
    let mut out: Vec<(f32, Spot)> = scene
        .cast(&up)
        .par_iter()
        .zip(&floors)
        .enumerate()
        .filter(|(_, (h, _))| h.t + 4.0 >= HEADROOM)
        .map(|(i, (h, f))| {
            let high = noise(11 * i as u64 + 6) < s.high.0;
            let (lo, hi) = if high { (EYE + 40.0, s.high.1.max(EYE + 40.0)) } else { (EYE - 40.0, EYE + 40.0) };
            let z = (lo + (hi - lo) * noise(3 * i as u64 + 1)).min(h.t + 4.0 - 16.0);
            let at = [f[0], f[1], (f[2] + z).min(region.max[2] - 1.0)];
            (noise(5 * i as u64 + 2), Spot { at, above: at[2] - f[2] })
        })
        .collect();
    out.par_sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(n);
    out.into_iter().map(|x| x.1).collect()
}

/// At most `n` eyes where someone could stand in an interior, as [`stand`] spreads them, that are in a room: at most a
/// quarter of 256 lines from each pass the back of a surface first or meet nothing.
pub fn indoors(scene: &Scene, g: &Geometry, region: &WBox, n: usize) -> Vec<[f32; 3]> {
    standing(scene, g, region, n, 1, true)
}

/// At most `n` eyes where someone could stand, as [`stand`] spreads them: at most a quarter of 256 lines from each pass the
/// back of a surface first or, where `enclosed`, meet nothing.
pub fn standing(scene: &Scene, g: &Geometry, region: &WBox, n: usize, seed: u64, enclosed: bool) -> Vec<[f32; 3]> {
    roomy(scene, stand(scene, g, region, &someone(n, seed)).iter().map(|p| p.at).collect(), enclosed)
}

fn someone(eyes: usize, seed: u64) -> Sampling {
    Sampling { eyes, rays: 256, seed, enclosed: false, high: (0.25, 250.0), back: 0.25, aims: 0, near: (0, 0.0), size: 0.0, rounds: 0 }
}

/// How far apart [`floors`] has them.
pub const CLOSE: f32 = 16.0;

/// Every spot [`stand`] could take, [`CLOSE`] apart.
pub fn floors(scene: &Scene, g: &Geometry, region: &WBox, seed: u64) -> Vec<[f32; 3]> {
    stand_apart(scene, g, region, &someone(1 << 24, seed), CLOSE).iter().map(|p| p.at).collect()
}

/// Those of `at` in a room, see [`standing`].
pub fn roomy(scene: &Scene, at: Vec<[f32; 3]>, enclosed: bool) -> Vec<[f32; 3]> {
    const RAYS: usize = 256;
    if at.is_empty() {
        return at;
    }
    let eyes: Vec<Eye> = at.par_iter().enumerate().map(|(i, &at)| Eye { at, pad: 0.0, turn: turn(i as u64) }).collect();
    let (_, counts) = scene.look(&eyes, &sphere(RAYS), 0);
    eyes.iter().zip(counts).filter(|(_, c)| (c[0] + if enclosed { c[1] } else { 0 }) as usize * 4 <= RAYS).map(|(e, _)| e.at).collect()
}

/// How far from its box each target is seen looking about from `eyes` spots where someone could stand indoors, `rays`
/// lines each, with the eyes a line of which met it; 0 and none for a target no line meets. See-through triangles stop no line
/// and are seen where one is the first of them before an opaque surface, or, with them stopping lines a quarter unit
/// off their plane either way, the first surface of all.
pub fn seen_far(scene: &Scene, g: &Geometry, boxes: &[WBox], region: &WBox, eyes: usize, rays: usize) -> Vec<(f32, u32)> {
    let both = |t: &Tri| {
        let back = before(t, -LAID);
        [before(t, LAID), [back[0], back[2], back[1]]]
    };
    let veils = Surfaces { tris: g.soft.tris.par_iter().flat_map_iter(both).collect(), target: g.soft.target.iter().flat_map(|&t| [t; 2]).collect() };
    let veils = scene.gpu().scene(&Geometry { opaque: veils, ..Default::default() });
    let s = Sampling { eyes, rays, seed: 1, enclosed: true, high: (0.25, 250.0), back: 0.25, aims: 0, near: (0, 0.0), size: 0.0, rounds: 0 };
    let spots = stand(scene, g, region, &s);
    let mut dirs = sphere(rays);
    dirs.iter_mut().enumerate().for_each(|(i, d)| d[3] = (i % 4) as f32);
    in_turn(&mut dirs);
    // each eye turns the directions its own way about the vertical
    let mut eyes: Vec<Eye> = spots
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            Eye { at: p.at, pad: 0.0, turn: [[cos, -sin, 0.0, 0.0], [sin, cos, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] }
        })
        .collect();
    // those near each other in turn, whose rays go through the same parts of the scene
    eyes.par_sort_by_cached_key(|e| e.at.map(|v| (v / 512.0).floor() as i32));
    scene.farthest(&veils, &eyes, &dirs, boxes)
}

/// From how far each target should still be drawn in an interior: `times` the farthest it is seen from by either of
/// [`seen_far`] and [`ranges`], and `plus`, at least [`LEAST`]. None, so from anywhere, for a target that moves, has
/// no triangles or no box, or that no line of [`seen_far`] meets. `scene` is that of `g`; `why` prints what it took.
pub fn limits(scene: &Scene, g: &Geometry, boxes: &[WBox], region: &WBox, times: f32, plus: f32, why: bool) -> Vec<Option<f32>> {
    let t = std::time::Instant::now();
    let about = seen_far(scene, g, boxes, region, 320_000, 4096);
    let t1 = t.elapsed();
    let eyes = indoors(scene, g, region, 6000);
    let t2 = t.elapsed();
    // a target no line met has no limit, and an eye nearer than one that did says nothing
    let aimed = ranges(scene.gpu(), g, boxes, &eyes, 2048.0, 256, |t| (about[t].1 > 0).then(|| about[t].0.max(LEAST)));
    if why {
        eprintln!("limits: seen_far {t1:?}, indoors {:?}, ranges {:?}, {} eyes", t2 - t1, t.elapsed() - t2, eyes.len());
    }
    about.iter().zip(aimed).map(|(a, r)| r.filter(|_| a.1 > 0).map(|r| (a.0.max(r.0) * times + plus).max(LEAST))).collect()
}

/// For an eye at `at`: per target whether a line of [`seen_far`]'s from it would meet it and whether [`ranges`] finds it
/// seen from it; and what the limits' own eyes are to it, in words.
pub fn probe(gpu: &Gpu, g: &Geometry, boxes: &[WBox], region: &WBox, at: [f32; 3]) -> (Vec<(bool, bool)>, String) {
    let scene = gpu.scene(g);
    let s = Sampling { eyes: 320_000, rays: 4096, seed: 1, enclosed: true, high: (0.25, 250.0), back: 0.25, aims: 0, near: (0, 0.0), size: 0.0, rounds: 0 };
    let spots = stand(&scene, g, region, &s);
    let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    let dist = |e: &[f32; 3]| (0..3).map(|k| (e[k] - at[k]).powi(2)).sum::<f32>().sqrt();
    let flat = |e: &[f32; 3]| (0..2).map(|k| (e[k] - at[k]).powi(2)).sum::<f32>().sqrt();
    let near = spots.iter().filter(|p| (p.at[2] - at[2]).abs() < 100.0).min_by(|a, b| flat(&a.at).total_cmp(&flat(&b.at)));
    let mut eyes = vec![Eye { at, pad: 0.0, turn: id }];
    eyes.extend(near.map(|p| Eye { at: p.at, pad: 0.0, turn: id }));
    let (looked, counts) = scene.look(&eyes, &sphere(4096), 0);
    let met = gpu.read_met(&looked, boxes.len());
    let has = |row: &[u32], t: usize| row[t / 32] >> (t % 32) & 1 == 1;
    let words = Gpu::words(boxes.len());
    let inside = indoors(&scene, g, region, 6000);
    let near_in = inside.iter().map(dist).fold(f32::INFINITY, f32::min);
    let within = |r: f32| (spots.iter().filter(|p| dist(&p.at) < r).count(), inside.iter().filter(|e| dist(e) < r).count());
    let aimed = ranges(gpu, g, boxes, &[at], 2048.0, 256, |_| Some(0.0));
    let text = format!(
        "probe {at:?}: back, void of 4096 {:?}; {} spots, nearest on its floor {:?} flat {:.0} with {:?}; within 64, 128, 256: {:?} {:?} {:?} (spots, indoors); {} indoors, nearest {near_in:.0}",
        counts[0],
        spots.len(),
        near.map(|p| p.at),
        near.map_or(-1.0, |p| flat(&p.at)),
        counts.get(1),
        within(64.0),
        within(128.0),
        within(256.0),
        inside.len()
    );
    ((0..boxes.len()).map(|t| (has(&met[..words], t), aimed[t].is_some_and(|r| r.0 > 0.0))).collect(), text)
}

/// What lines from `at` to 125 points spread through each of `boxes` meet first: per box the lines that get there, then
/// each target in the way, or [`NONE`], with its lines and the nearest of them.
pub fn blockers(gpu: &Gpu, g: &Geometry, boxes: &[WBox], at: [f32; 3]) -> Vec<(usize, Vec<(u32, usize, f32)>)> {
    let scene = gpu.scene(g);
    boxes
        .iter()
        .map(|b| {
            let rays: Vec<Ray> = (0..125)
                .map(|i| {
                    let to: [f32; 3] = std::array::from_fn(|k| b.min[k] + (b.max[k] - b.min[k]) * (0.1 + 0.2 * (i / 5usize.pow(k as u32) % 5) as f32));
                    let v: [f32; 3] = std::array::from_fn(|k| to[k] - at[k]);
                    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
                    Ray::new(at, v.map(|c| c / len), len)
                })
                .collect();
            let mut by: Vec<(u32, usize, f32)> = Vec::new();
            let mut through = 0;
            for h in scene.cast(&rays) {
                if h.tri == NONE {
                    through += 1;
                    continue;
                }
                let i = h.tri as usize;
                let t = g.opaque.target.get(i).copied().unwrap_or_else(|| g.sheets.target[i - g.opaque.target.len()]);
                match by.iter_mut().find(|x| x.0 == t) {
                    Some(x) => *x = (t, x.1 + 1, x.2.min(h.t)),
                    None => by.push((t, 1, h.t)),
                }
            }
            (through, by)
        })
        .collect()
}

/// No nearer than this is any target's limit.
pub const LEAST: f32 = 1024.0;

/// A Fibonacci sphere.
fn sphere(n: usize) -> Vec<[f32; 4]> {
    (0..n)
        .map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / n as f32;
            let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * cos, r * sin, z, 0.0]
        })
        .collect()
}

/// Puts neighbours of `dirs` one after another, so successive rays take mostly the same path.
fn in_turn(dirs: &mut [[f32; 4]]) {
    dirs.sort_by_key(|d| {
        let band = ((d[2] + 1.0) * 4.0) as i32;
        (band, ((d[1].atan2(d[0]) / std::f32::consts::TAU + 0.5) * 16.0) as i32)
    });
}

/// From a point to a box.
pub fn away(b: &WBox, e: &[f32; 3]) -> f32 {
    (0..3).map(|k| (e[k].clamp(b.min[k], b.max[k]) - e[k]).powi(2)).sum::<f32>().sqrt()
}

/// How far from its box each target is seen by any of `eyes`, and by which: lines run from spots spread over its
/// triangles, one to every `area` of them but at least 4 and at most `most`, on the side each triangle faces, to every
/// eye at least as far from the box as `least` has for the target, until one of an eye's meets no surface facing the eye, which is a sight.
/// The farthest such eye's distance, 0 when none sees it. See-through surfaces stop no line. None for a target that moves or has no
/// triangles, no box or no `least`.
pub fn ranges(gpu: &Gpu, g: &Geometry, boxes: &[WBox], eyes: &[[f32; 3]], area: f32, most: usize, least: impl Fn(usize) -> Option<f32> + Sync) -> Vec<Option<(f32, [f32; 3])>> {
    let scene = gpu.scene_to_eyes(g);
    let least: Vec<Option<f32>> = boxes.iter().enumerate().map(|(t, b)| least(t).filter(|_| g.fixed[t] && b.min[0] <= b.max[0])).collect();
    let has = |t: u32| t != NONE && least[t as usize].is_some();
    // a see-through triangle is seen from both sides: its normal is left at nothing
    let mut own: Vec<(u32, &Tri, bool)> = g.surfaces().into_par_iter().enumerate().flat_map(|(i, s)| s.target.par_iter().zip(&s.tris).map(move |(t, tri)| (*t, tri, i == 2))).filter(|x| has(x.0)).collect();
    own.par_sort_by_key(|x| x.0);
    let groups: Vec<&[(u32, &Tri, bool)]> = own.chunk_by(|a, b| a.0 == b.0).collect();
    let mut out = vec![None; boxes.len()];
    // twice the area of a triangle is its normal's length
    let size = |t: &Tri| normal(t).iter().map(|c| c * c).sum::<f32>().sqrt();
    let points = |tris: &[(u32, &Tri, bool)]| ((tris.iter().map(|t| size(t.1)).sum::<f32>() / 2.0 / area).ceil() as usize).clamp(4, most.max(4));
    let spots: Vec<Vec<([f32; 3], [f32; 3])>> = groups
        .par_iter()
        .map(|tris| {
            let mut sum = 0.0;
            let upto: Vec<f32> = tris.iter().map(|x| { sum += size(x.1); sum }).collect();
            (0..points(tris) as u64)
                .filter(|_| sum > 0.0)
                .map(|j| {
                    let i = (tris[0].0 as u64) << 20 | j;
                    let (_, t, soft) = tris[upto.partition_point(|&a| a < noise(4 * i) * sum).min(tris.len() - 1)];
                    let (a, b) = (noise(4 * i + 1).sqrt(), noise(4 * i + 2));
                    let n = normal(t);
                    let len = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-9);
                    (std::array::from_fn(|k| t[0][k] * (1.0 - a) + t[1][k] * a * (1.0 - b) + t[2][k] * a * b + n[k] / len * 0.5), if soft { [0.0; 3] } else { n })
                })
                .collect()
        })
        .collect();
    let words = Gpu::words(eyes.len());
    let mut starts = vec![0u32];
    starts.extend(spots.iter().scan(0, |n, s| {
        *n += s.len() as u32;
        Some(*n)
    }));
    let flat: Vec<Spotted> = spots.iter().flatten().map(|(at, n)| Spotted { at: *at, pad: 0.0, facing: *n, pad2: 0.0 }).collect();
    let (around, from): (Vec<WBox>, Vec<f32>) = groups.iter().map(|tris| tris[0].0 as usize).map(|t| (boxes[t], least[t].unwrap_or(f32::MAX))).unzip();
    let seen = scene.reach(&flat, &starts, &around, &from, eyes);
    let far: Vec<(f32, [f32; 3])> = seen
        .par_chunks(words)
        .zip(&around)
        .zip(&from)
        .map(|((row, b), from)| {
            let set = row.iter().enumerate().filter(|(_, w)| **w != 0).flat_map(|(n, w)| (0..32).filter(move |i| w >> i & 1 == 1).map(move |i| 32 * n + i));
            let by = set.map(|i| (away(b, &eyes[i]), i)).filter(|x| x.0 >= *from);
            by.max_by(|a, b| a.0.total_cmp(&b.0)).map_or((0.0, [0.0; 3]), |(d, e)| (d, eyes[e]))
        })
        .collect();
    groups.iter().zip(far).for_each(|(tris, far)| out[tris[0].0 as usize] = Some(far));
    out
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

/// A unit vector from the snorm x and y of an octahedron's faces laid flat, x low, as the shaders pack it.
pub fn unpack_dir(p: u32) -> [f32; 3] {
    let half = |v: u32| (f32::from(v as u16 as i16) / 32767.0).max(-1.0);
    let (x, y) = (half(p), half(p >> 16));
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let v = [x - t.copysign(x), y - t.copysign(y), z];
    let len = v.iter().map(|c| c * c).sum::<f32>().sqrt();
    v.map(|c| c / len)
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
    in_turn(&mut dirs);
    let (seen, counts) = scene.look(&eyes, &dirs, s.aims);
    let n = s.rays as f32;
    let (rows, eyes) = eyes
        .into_iter()
        .zip(counts)
        .enumerate()
        .filter(|(_, (_, [back, void]))| *back as f32 <= s.back * n && (!s.enclosed || *void as f32 <= MAX_VOID * n))
        .map(|(i, (e, _))| (i as u32, e))
        .unzip();
    let (rows, eyes): (Vec<u32>, Vec<Eye>) = (rows, eyes);
    let kept = scene.keep(&eyes, &rows, &dirs, s.aims);
    if s.aims > 0 {
        scene.guide(&seen, &eyes, &rows, &kept, &g.sizes(), s);
    }
    Sight { eyes, dirs, rows, seen, kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_pack() {
        for (p, d) in [(0x7FFF, [1.0, 0.0, 0.0]), (0x8001_0000, [0.0, -1.0, 0.0]), (0x7FFF_7FFF, [0.0, 0.0, -1.0]), (0, [0.0, 0.0, 1.0])] {
            let q = unpack_dir(p);
            assert!((0..3).all(|k| (q[k] - f32::abs(d[k]).copysign(d[k])).abs() < 1e-4), "{d:?} {q:?}");
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn someone_can_stand_on_a_floor_at_the_bottom_of_the_region() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for z in [0.0, 100.0] {
            let floor = [[0.0, 0.0, z], [2048.0, 0.0, z], [0.0, 2048.0, z]];
            assert!(normal(&floor)[2] > 0.0);
            let g = Geometry { opaque: Surfaces { tris: vec![floor], target: vec![0] }, fixed: vec![true], ..Default::default() };
            let region = WBox { min: [0.0; 3], max: [2048.0, 2048.0, 512.0] };
            let spots = standing(&gpu.scene(&g), &g, &region, 100, 1, false);
            assert!(!spots.is_empty() && spots.iter().all(|s| s[2] >= z + 80.0), "floor at {z}: {spots:?}");
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_ray_falls_as_one_cast_again_from_under_each_surface() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let at = |i: usize, side: f32| (noise(i as u64) - 0.5) * side;
        // some lie closer than the next is looked for
        let tris = (0..4000).map(|i| {
            let o = [at(16 * i, 2000.0), at(16 * i + 1, 2000.0), at(16 * i + 2, 1000.0)];
            std::array::from_fn(|v| std::array::from_fn(|k| o[k] + at(16 * i + 3 + 3 * v + k, if k == 2 { 60.0 } else { 900.0 })))
        });
        let g = Geometry { opaque: Surfaces { tris: tris.collect(), target: vec![0; 4000] }, fixed: vec![true], ..Default::default() };
        let scene = gpu.scene(&g);
        let rays: Vec<Ray> = (0..5000).map(|i| Ray::new([at(100_000 + 2 * i, 2000.0), at(100_001 + 2 * i, 2000.0), 520.0], [0.0, 0.0, -1.0], 1041.0)).collect();
        let fell = scene.fall(&rays);
        let mut left: Vec<(usize, Ray)> = rays.into_iter().enumerate().collect();
        let mut most = 0;
        for layer in 0..LAYERS {
            let hits = scene.cast(&left.iter().map(|l| l.1).collect::<Vec<_>>());
            let mut next = Vec::new();
            for (&(i, r), h) in left.iter().zip(hits) {
                let got = fell[i * LAYERS + layer];
                assert_eq!((got.t.to_bits(), got.tri), (h.t.to_bits(), h.tri), "layer {layer} of ray {i}");
                if h.tri != NONE && r.max - h.t > LEAST_BELOW {
                    most = most.max(layer);
                    next.push((i, Ray::new([r.origin[0], r.origin[1], r.origin[2] - h.t - UNDER], r.dir, r.max - h.t - UNDER)));
                } else {
                    assert!(fell[i * LAYERS..][layer + 1..LAYERS].iter().all(|h| h.tri == NONE));
                }
            }
            left = next;
        }
        assert_eq!(most, LAYERS - 1);
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_target_is_in_range_of_the_farthest_eye_before_it_that_nothing_hides_it_from() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // both face down x: a wall, and a screen that hides it from the eye beyond the screen
        let at = |x: f32| [[x, -1e3, -1e3], [x, 0.0, 1e3], [x, 1e3, -1e3]];
        let (wall, screen, pane) = (at(2000.0), at(-1000.0), at(1000.0));
        assert!(normal(&wall)[0] < 0.0);
        let g = Geometry {
            opaque: Surfaces { tris: vec![wall, screen], target: vec![0, 1] },
            soft: Surfaces { tris: vec![pane], target: vec![2] },
            fixed: vec![true, true, true, false],
            ..Default::default()
        };
        let flat = |x: f32| WBox { min: [x, -1e3, -1e3], max: [x, 1e3, 1e3] };
        let boxes = [flat(2000.0), flat(-1000.0), flat(1000.0), flat(0.0)];
        let (before, beyond, behind) = ([0.0; 3], [-3000.0, 0.0, 0.0], [5000.0, 0.0, 0.0]);
        let far = ranges(&gpu, &g, &boxes, &[before, beyond, behind], 1e5, 64, |_| Some(512.0));
        // the see-through pane is seen from either side, and through the wall's back
        assert_eq!(far, [Some((2000.0, before)), Some((2000.0, beyond)), Some((4000.0, behind)), None]);
        let near = ranges(&gpu, &g, &boxes, &[before, beyond, behind], 1e5, 64, |_| Some(2500.0));
        assert_eq!(near[..3], [Some((0.0, [0.0; 3])), Some((0.0, [0.0; 3])), Some((4000.0, behind))]);
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn the_farthest_eye_that_meets_a_target_is_told_with_how_many_do() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // a closed room about the eyes, its triangles facing in, one end the target; a veil before the other end
        let (lo, hi) = ([-1000.0f32, -100.0, -100.0], [3000.0f32, 100.0, 100.0]);
        let mut room = Surfaces::default();
        for (k, side) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
            let at = |u: bool, w: bool| {
                let mut v = [if side { hi[k] } else { lo[k] }; 3];
                (v[(k + 1) % 3], v[(k + 2) % 3]) = (if u { hi } else { lo }[(k + 1) % 3], if w { hi } else { lo }[(k + 2) % 3]);
                v
            };
            for t in [[at(false, false), at(true, false), at(true, true)], [at(false, false), at(true, true), at(false, true)]] {
                room.tris.push(if side { [t[0], t[2], t[1]] } else { t });
                room.target.push(if k == 0 && side { 40 } else { 0 });
            }
        }
        let veil = |x: f32| [[x, -90.0, -90.0], [x, 90.0, -90.0], [x, 0.0, 90.0]];
        let g = Geometry { opaque: room, fixed: vec![true; 42], ..Default::default() };
        let veils = Geometry { opaque: Surfaces { tris: vec![veil(-900.0)], target: vec![41] }, ..Default::default() };
        let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        // the last is outside and sees only backs and nothing
        let eyes = [0.0, 500.0, 9000.0].map(|x| Eye { at: [x, 0.0, 0.0], pad: 0.0, turn: id });
        let mut boxes = vec![WBox::NONE; 42];
        boxes[40] = WBox { min: [3000.0, -100.0, -100.0], max: hi };
        boxes[41] = WBox { min: [-900.0, -90.0, -90.0], max: [-900.0, 90.0, 90.0] };
        let (scene, veils) = (gpu.scene(&g), gpu.scene(&veils));
        let far = scene.farthest(&veils, &eyes, &[[1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.0, 1.0]], &boxes);
        assert_eq!((far[0], far[40], far[41]), ((0.0, 0), (3000.0, 2), (1400.0, 2)));
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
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
            ..Default::default()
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
