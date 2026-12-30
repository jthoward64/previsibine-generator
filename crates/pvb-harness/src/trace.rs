// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where a tome's cells and portals fail a target that is on screen, read from the tome alone.

use std::collections::{BTreeMap, HashMap, HashSet};

use previsibine::causes::{Cause, NO_CELL};
use previsibine::generate::{Cell, Reference};
use previsibine::scene::{self, Tri};

use crate::previs::graph::Key;
use crate::previs::model::{Block, Model};
use crate::previs::query::{Outcome, View, query};
use crate::trigrid::TriGrid;
use crate::{Archives, env_settings, lib_cell, pixels, previs, ray_hits, read_cells};

/// Pixel rays followed per lost target.
const RAYS: usize = 32;
const BIN: f32 = 128.0;
/// Units between the points of a ray the cells are asked at.
const STEP: f32 = 1.0;

/// The leaf cells along a ray: cell (None in solid), where it starts, whether tested there.
pub type Path = Vec<(Option<Key>, f32, bool)>;

/// How a ray to a target ends.
pub enum End {
    /// A tested cell lists it.
    Seen,
    /// Places in the path of the first cell not tested and of the one before, if any.
    Stops { to: usize, from: Option<usize> },
    /// The place of the last cell.
    Unlisted { last: Option<usize> },
}

pub struct Tome<'a> {
    pub leaves: Vec<&'a Block>,
    upper: Vec<&'a Block>,
    pub by_item: HashMap<usize, &'a Block>,
}

pub fn name(k: Key) -> String {
    format!("{}:{}", k.0, k.1)
}

impl<'a> Tome<'a> {
    pub fn new(m: &'a Model) -> Self {
        let (leaves, upper) = m.blocks.iter().partition(|b| m.items[b.item].axis.is_none());
        Self { leaves, upper, by_item: m.blocks.iter().map(|b| (b.item, b)).collect() }
    }

    pub fn at(blocks: &[&Block], p: [f32; 3]) -> Vec<Key> {
        let inside = |b: &&&Block| (0..3).all(|k| b.lo[k] <= p[k] && p[k] < b.hi[k]);
        blocks.iter().filter(inside).flat_map(|b| b.cells_at(p).into_iter().map(|c| (b.item, c))).collect()
    }

    pub fn lists(&self, k: Key, target: u32) -> bool {
        self.by_item[&k.0].cells[k.1 as usize].targets.contains(&target)
    }

    pub fn bounds(&self, k: Key) -> String {
        let b = self.by_item[&k.0];
        let q = b.cells[k.1 as usize].q;
        let w = |k: usize, q: u16| format!("{:.0}", b.lo[k] + f32::from(q) * b.s[k]);
        format!("{}..{}", [0, 1, 2].map(|k| w(k, q[k].0)).join(","), [0, 1, 2].map(|k| w(k, q[k].1)).join(","))
    }

    /// Of the records of `a` to `b` the ray crosses the plane of: how far outside the nearest one's rectangle, 0 inside.
    /// None with no record between them.
    pub fn gap(&self, a: Key, b: Key, eye: [f32; 3], d: [f32; 3]) -> Option<f32> {
        let bl = self.by_item[&a.0];
        let world = |k: usize, q: u32| bl.lo[k] + q as f32 * bl.s[k];
        self.records(a)
            .filter(|&(to, _)| to == b)
            .filter_map(|(_, w)| {
                let k = (w[0] >> 30) as usize;
                let t = (world(k, w[1] & 0xFFFF) - eye[k]) / d[k];
                let out = |i: usize, x: u32| {
                    let (u, p) = ((k + 1 + i) % 3, eye[(k + 1 + i) % 3] + d[(k + 1 + i) % 3] * t);
                    (world(u, x >> 16) - p).max(p - world(u, x & 0xFFFF)).max(0.0)
                };
                t.is_finite().then(|| out(0, w[2]).max(out(1, w[3])))
            })
            .min_by(f32::total_cmp)
    }

    /// The records out of `a` to other cells, gates and the tome's sides left out.
    pub fn records(&self, a: Key) -> impl Iterator<Item = (Key, &'a [u32; 4])> {
        let bl = self.by_item[&a.0];
        bl.records[bl.cells[a.1 as usize].records.clone()].iter().filter(|w| w[0] & 3 << 27 == 0).map(|w| (((w[0] & 0x3FF_FFFF) as usize, w[1] >> 16), w))
    }

    pub fn path(&self, tested: &HashSet<Key>, eye: [f32; 3], d: [f32; 3], far: f32) -> Path {
        let mut path = Path::new();
        for n in 0..=(far / STEP) as usize {
            let at = n as f32 * STEP;
            let p = std::array::from_fn(|k| eye[k] + d[k] * at);
            let c = Self::at(&self.leaves, p).first().copied();
            if path.last().is_none_or(|l| l.0 != c) {
                let seen = c.is_some_and(|c| tested.contains(&c)) || Self::at(&self.upper, p).iter().any(|k| tested.contains(k));
                path.push((c, at, seen));
            }
        }
        path
    }

    pub fn end(&self, path: &Path, target: u32) -> End {
        let lists = |c: &(Option<Key>, f32, bool)| c.0.is_some_and(|k| self.lists(k, target));
        if path.iter().any(|c| c.2 && lists(c)) {
            End::Seen
        } else if path.iter().any(lists) {
            let to = path.iter().position(|c| c.0.is_some() && !c.2).expect("the cell that lists it");
            End::Stops { to, from: path[..to].iter().rposition(|c| c.0.is_some()) }
        } else {
            End::Unlisted { last: path.iter().rposition(|c| c.0.is_some()) }
        }
    }

    pub fn tell(&self, path: &Path, end: &End, eye: [f32; 3], d: [f32; 3]) -> String {
        let cell = |n: usize| path[n].0.expect("a cell");
        let whole = |k: Key| format!("{} {}", name(k), self.bounds(k));
        match *end {
            End::Seen => "seen".into(),
            End::Stops { to, from: Some(b) } => {
                let solid = path[to].1 - path.get(b + 1).map_or(path[to].1, |c| c.1);
                let rec = self.gap(cell(b), cell(to), eye, d).map_or("no record".into(), |g| if g > 0.0 { format!("record missed by {:.0}", (g / 8.0).ceil() * 8.0) } else { "record crossed".into() });
                format!("stops\tat {:.0}\t{} -> {}\tsolid {solid:.0}\t{rec}", (path[to].1 / 32.0).round() * 32.0, whole(cell(b)), whole(cell(to)))
            }
            End::Stops { to, from: None } => format!("stops\tat the eye\t{}", whole(cell(to))),
            End::Unlisted { last } => {
                let in_solid = path.last().is_some_and(|c| c.0.is_none());
                format!("unlisted\t{}\t{}", last.map_or("no cell".into(), |n| format!("last {} {}", whole(cell(n)), if path[n].2 { "tested" } else { "not tested" })), if in_solid { "ends in solid" } else { "ends in it" })
            }
        }
    }
}

/// The references that occlude, with their triangles one after another.
pub struct Occluders<'a> {
    pub refs: Vec<&'a Reference>,
    pub meshes: scene::Meshes,
    pub tris: Vec<Tri>,
    /// By triangle, its place in `refs` and its part of the mesh.
    pub owner: Vec<u32>,
    part: Vec<u16>,
    pub bins: TriGrid,
}

impl<'a> Occluders<'a> {
    pub fn load(cells: &[Cell<'a>], src: &Archives) -> Self {
        let refs: Vec<&Reference> = cells.iter().flat_map(|c| c.refs).filter(|r| r.occludes()).collect();
        let s = env_settings();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), src, s.max_cut);
        let (mut tris, mut owner, mut part): (Vec<Tri>, Vec<u32>, Vec<u16>) = (Vec::new(), Vec::new(), Vec::new());
        for (i, r) in refs.iter().enumerate() {
            if let Some(Ok(m)) = meshes.get(&r.model) {
                let t = scene::world_tris(&[(r.placement, m)], |p| s.hides(p));
                owner.extend(std::iter::repeat_n(i as u32, t.len()));
                part.extend(m.parts.iter().enumerate().filter(|(_, q)| s.hides(q)).flat_map(|(k, q)| std::iter::repeat_n(k as u16, q.tris.len())));
                tris.extend(t);
            }
        }
        Self { bins: TriGrid::new(&tris, BIN), refs, meshes, tris, owner, part }
    }

    /// Whether a ray along `d` meets the back of a triangle.
    pub fn back(&self, i: u32, d: [f32; 3]) -> bool {
        let [a, b, c] = self.tris[i as usize];
        let (u, w): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
        let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
        n[0] * d[0] + n[1] * d[1] + n[2] * d[2] > 0.0
    }

    /// The triangles a ray crosses short of `far`.
    pub fn crossed(&self, eye: [f32; 3], d: [f32; 3], far: f32) -> HashSet<u32> {
        let mut crossed = HashSet::new();
        self.bins.any_on_segment(eye, d, far, |i| {
            if ray_hits(eye, d, &self.tris[i as usize], far) {
                crossed.insert(i);
            }
            false
        });
        crossed
    }
}

/// Where a ray that crosses `t` short of `far` does.
pub fn met_at(eye: [f32; 3], d: [f32; 3], t: &Tri, far: f32) -> f32 {
    let (mut lo, mut hi) = (0.0, far);
    for _ in 0..24 {
        let m = 0.5 * (lo + hi);
        if ray_hits(eye, d, t, m) { hi = m } else { lo = m }
    }
    lo
}

/// A pose as the query answers it.
pub struct Posed {
    pub v: View,
    pub o: Outcome,
    pub tested: HashSet<Key>,
    size: (u32, u32),
}

impl Posed {
    pub fn new(m: &Model, pose: &str) -> Result<Self, String> {
        let v = previs::view(pose)?;
        let o = query(m, &v, &previs::options(true)?);
        let tested = o.logs.iter().flat_map(|l| &l.flushed).map(|f| f.0).collect();
        Ok(Self { v, o, tested, size: pixels::resolution()? })
    }

    pub fn starts(&self) -> Vec<Key> {
        let mut starts: Vec<Key> = self.o.logs.iter().flat_map(|l| &l.starts).copied().collect();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    pub fn tell(&self, t: &Tome, pose: &str) -> String {
        let here = Tome::at(&t.leaves, self.v.eye);
        format!(
            "eye\t{pose}\t{}\tin {}\tstarts {}\ttested {}",
            self.o.fail.map_or("ok".into(), |f| format!("{f:?}")),
            if here.is_empty() { "no cell".into() } else { here.iter().map(|&k| format!("{} {}", name(k), t.bounds(k))).collect::<Vec<_>>().join(" ") },
            self.starts().iter().map(|&k| name(k)).collect::<Vec<_>>().join(" "),
            self.tested.len()
        )
    }

    /// The pixels in `ids` of each target the query leaves out, or of each of `only`.
    pub fn lost(&self, m: &Model, ids: &[u32], only: Option<&HashSet<u32>>) -> BTreeMap<u32, Vec<usize>> {
        let mut lost: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (i, &g) in ids.iter().enumerate().filter(|(_, g)| (**g as usize) < m.targets.len()) {
            let id = m.targets[g as usize].id;
            if only.map_or(!(0..m.targets.len()).any(|j| self.o.visible[j] && m.targets[j].id == id), |s| s.contains(&id)) {
                lost.entry(g).or_default().push(i);
            }
        }
        lost
    }

    /// Along which the middle of a pixel is seen.
    pub fn ray(&self, i: usize) -> [f32; 3] {
        let (v, (w, h)) = (&self.v, self.size);
        let x = ((i % w as usize) as f32 + 0.5) / w as f32 * 2.0 - 1.0;
        let y = 1.0 - ((i / w as usize) as f32 + 0.5) / h as f32 * 2.0;
        let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + v.tx * (x * v.right[k] + y * h as f32 / w as f32 * v.up[k]));
        let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
        d.map(|c| c / len)
    }
}

/// Those of a target's pixels whose rays are followed.
pub fn followed(px: &[usize]) -> impl Iterator<Item = usize> {
    let step = px.len().div_ceil(RAYS);
    px.iter().skip(step / 2).step_by(step).copied()
}

/// `PVB_TRACE_IDS`.
pub fn asked() -> Option<HashSet<u32>> {
    std::env::var("PVB_TRACE_IDS").ok().map(|v| v.split(',').filter_map(|i| u32::from_str_radix(i, 16).ok()).collect())
}

/// The voxels a build wrote with `PVB_VOXELS` or `PVB_FINE_DUMP`.
pub struct Voxels {
    pub origin: [f32; 3],
    pub size: f32,
    pub dims: [usize; 3],
    pub bits: Vec<u8>,
    /// By voxel, its cell; empty in files without.
    cells: Vec<u16>,
}

impl Voxels {
    pub fn read(f: &str) -> Result<Self, String> {
        let d = std::fs::read(f).map_err(|e| format!("{f}: {e}"))?;
        let n = d.iter().position(|&b| b == b'\n').ok_or("no head")?;
        let h: Vec<f32> = String::from_utf8_lossy(&d[..n]).split(' ').map(|v| v.parse().map_err(|e| format!("{f}: {e}"))).collect::<Result<_, _>>()?;
        let &[x, y, z, size, a, b, c] = &h[..] else { return Err(format!("{f}: not 7 numbers")) };
        let dims = [a as usize, b as usize, c as usize];
        let (bits, cells) = d[n + 1..].split_at_checked(dims.iter().product()).ok_or_else(|| format!("{f}: cut short"))?;
        Ok(Self { origin: [x, y, z], size, dims, bits: bits.to_vec(), cells: cells.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect() })
    }

    /// The voxel a point is in.
    pub fn voxel(&self, p: [f32; 3]) -> Option<[usize; 3]> {
        let v: [f32; 3] = std::array::from_fn(|k| ((p[k] - self.origin[k]) / self.size).floor());
        (0..3).all(|k| v[k] >= 0.0 && v[k] < self.dims[k] as f32).then(|| v.map(|c| c as usize))
    }

    pub fn index(&self, v: [usize; 3]) -> usize {
        v[0] + self.dims[0] * (v[1] + self.dims[1] * v[2])
    }

    pub fn middle(&self, v: [usize; 3]) -> [f32; 3] {
        std::array::from_fn(|k| self.origin[k] + (v[k] as f32 + 0.5) * self.size)
    }

    /// 0 outside it.
    fn at(&self, p: [f32; 3]) -> u8 {
        self.voxel(p).map_or(0, |v| self.bits[self.index(v)])
    }

    pub fn cause(&self, v: [usize; 3]) -> &'static str {
        Cause::of(self.bits[self.index(v)]).map_or("unknown", Cause::name)
    }

    /// The cell of a free voxel in its tile.
    pub fn cell(&self, v: [usize; 3]) -> Option<u32> {
        self.cells.get(self.index(v)).filter(|c| **c != NO_CELL).map(|c| u32::from(*c))
    }

    pub fn has_cells(&self) -> bool {
        !self.cells.is_empty()
    }
}

/// Where the ray from `eye` along `d` meets an occluder, within `lo..hi`.
pub fn hit(bins: &TriGrid, tris: &[Tri], eye: [f32; 3], d: [f32; 3], lo: [f32; 3], hi: [f32; 3]) -> f32 {
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for k in 0..3 {
        let (a, b) = ((lo[k] - eye[k]) / d[k], (hi[k] - eye[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    let mut hit = t1;
    bins.any_on_segment(eye, d, t1, |i| {
        while ray_hits(eye, d, &tris[i as usize], hit) {
            hit = met_at(eye, d, &tris[i as usize], hit);
        }
        false
    });
    hit.clamp(t0, t1.max(t0))
}

/// Per pose and target on screen that the emulated query leaves out (or each of `PVB_TRACE_IDS`, hex ids, drawn or not):
/// pixel rays to it taken through the leaf cells, summed by how they end. `seen`: a tested cell on the ray lists it, so the
/// coverage carried there is what hides it; `stops`: a cell on the ray lists it and the walk does not get that far, with the
/// first cell not tested, the cell before, the solid run between and the record between them (none, or how far the ray
/// passes outside it); `unlisted`: no cell on the ray lists it, with the last cell and whether the walk tested it.
/// Each has the occluder triangles its rays pass before the target's box, met from the front and from the back; `passes`
/// lines name the references of those triangles by rays, with a place and material each side, and `under` lines what is
/// under the eye. `PVB_TRACE_FIRST=1` adds a `first` line a ray: the nearest occluder and the nearest triangle of the
/// picture, see-through ones too with `PVB_TRACE_THROUGH=1`; they differ where the picture lacks what the tome was built from.
/// Last is how far the target's own nearest surface there lies outside its box. Several tomes, joined by commas, are asked as the game does.
/// `PVB_TRACE_PLACED=1` adds a `placed` line a ray: how far the target's box is, and the nearest surface facing the eye of every reference
/// not disabled, of kinds the picture leaves out too (doors, activators, statics that may go).
/// `PVB_TRACE_RAYS=1` prints every ray's cells and the record of each step between them. `PVB_TRACE_VOXELS=<file>`, what a build of the tome wrote with `PVB_VOXELS`,
/// adds the units of each ray in solid voxels. `PVB_TRACE_CUT=z,x0,x1,y0,y1` prints where the occluders cross that height there.
pub fn run(refs_tsv: &str, tome: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    // of several tomes both number the targets alike
    let ids = pixels::id_buffers(refs_tsv, tome, poses, archives)?;
    let (m, _) = previs::load(tome)?;
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    // occluder triangles reference by reference, to name the one a ray passes
    let src = Archives::open(archives)?;
    let occluders = Occluders::load(&lib, &src);
    let Occluders { refs, meshes, tris, owner, part, bins } = &occluders;
    // every reference that is not disabled, whatever its kind: what a player has before them, doors shut
    let placed = std::env::var_os("PVB_TRACE_PLACED").map(|_| -> Result<_, String> {
        let mut all = Vec::new();
        for f in refs_tsv.split(',') {
            all.extend(crate::read_refs(f)?.into_iter().filter(|r| r.facts.ref_flags & (0x20 | 0x800) == 0));
        }
        let s = env_settings();
        let meshes = scene::load_meshes(all.iter().map(|r| &r.model), &src, s.max_cut);
        let (mut tris, mut owner): (Vec<Tri>, Vec<(u32, bool)>) = (Vec::new(), Vec::new());
        for (i, r) in all.iter().enumerate() {
            if let Some(Ok(m)) = meshes.get(&r.model) {
                tris.extend(scene::world_tris(&[(r.placement(), m)], |p| s.hides(p)));
                owner.extend(m.parts.iter().filter(|q| s.hides(q)).flat_map(|q| std::iter::repeat_n((i as u32, q.two_sided), q.tris.len())));
            }
        }
        Ok((TriGrid::new(&tris, BIN), tris, owner, all))
    }).transpose()?;
    // where the occluders cross a height, a line a triangle
    if let Ok(cut) = std::env::var("PVB_TRACE_CUT") {
        let c: Vec<f32> = cut.split(',').filter_map(|v| v.parse().ok()).collect();
        let &[z, x0, x1, y0, y1] = &c[..] else { return Err(format!("PVB_TRACE_CUT {cut}: not z,x0,x1,y0,y1")) };
        for (t, &o) in tris.iter().zip(owner) {
            let mut p: Vec<[f32; 2]> = Vec::new();
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                if (a[2] > z) != (b[2] > z) {
                    let s = (z - a[2]) / (b[2] - a[2]);
                    p.push([0, 1].map(|k| a[k] + s * (b[k] - a[k])));
                }
            }
            if let &[a, b] = &p[..] && a[0].max(b[0]) > x0 && a[0].min(b[0]) < x1 && a[1].max(b[1]) > y0 && a[1].min(b[1]) < y1 {
                println!("cut\t{z}\t{:08x}\t{:.2} {:.2}\t{:.2} {:.2}", refs[o as usize].form_id, a[0], a[1], b[0], b[1]);
            }
        }
    }
    let only = asked();
    let every = std::env::var_os("PVB_TRACE_RAYS").is_some();
    let voxels = std::env::var("PVB_TRACE_VOXELS").ok().map(|f| Voxels::read(&f)).transpose()?;
    let t = Tome::new(&m);
    for (pose, ids) in poses.iter().zip(&ids) {
        let posed = Posed::new(&m, pose)?;
        let v = &posed.v;
        println!("{}", posed.tell(&t, pose));
        // what is under the eye: a floor is met from the front
        let down = [0.0, 0.0, -1.0];
        let mut under: Vec<(f32, bool, u32)> = Vec::new();
        bins.any_on_segment(v.eye, down, 512.0, |i| {
            if ray_hits(v.eye, down, &tris[i as usize], 512.0) {
                let [a, b, c] = tris[i as usize];
                let n = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                under.push((met_at(v.eye, down, &tris[i as usize], 512.0), n < 0.0, owner[i as usize]));
            }
            false
        });
        under.sort_by(|a, b| a.0.total_cmp(&b.0));
        under.dedup();
        for (at, back, r) in under.iter().take(3) {
            println!("under\t{pose}\t{at:.0}\t{}\t{}", if *back { "back" } else { "front" }, refs[*r as usize].model.path);
        }
        let check = std::env::var_os("PVB_TRACE_FIRST").is_some();
        let through_too = std::env::var_os("PVB_TRACE_THROUGH").is_some();
        // the picture's own triangles, to set against the occluders
        let drawn: Vec<(u32, Tri, u8)> = if check { pixels::seen_and_triangles(refs_tsv, tome, &[], archives)?.1 } else { Vec::new() };
        for (g, px) in posed.lost(&m, ids, only.as_ref()) {
            let tg = &m.targets[g as usize];
            let mut ends: BTreeMap<String, usize> = BTreeMap::new();
            let mut passed: BTreeMap<u32, [usize; 3]> = BTreeMap::new();
            let mut where_: BTreeMap<(u32, bool), ([f32; 3], u16)> = BTreeMap::new();
            for i in followed(&px) {
                let d = posed.ray(i);
                let far = hit(bins, tris, v.eye, d, tg.lo, tg.hi);
                if let Some((bins, tris, owner, all)) = &placed {
                    // the nearest surface that shows its front or is two sided
                    let mut near: Option<(f32, u32)> = None;
                    bins.any_on_segment(v.eye, d, 1e5, |i| {
                        let [a, b, c] = tris[i as usize];
                        let (u, w): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
                        let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
                        let shows = owner[i as usize].1 || n[0] * d[0] + n[1] * d[1] + n[2] * d[2] < 0.0;
                        if shows && ray_hits(v.eye, d, &tris[i as usize], near.map_or(1e5, |n| n.0)) {
                            let (mut lo, mut hi) = (0.0, near.map_or(1e5, |n| n.0));
                            for _ in 0..30 {
                                let m = 0.5 * (lo + hi);
                                if ray_hits(v.eye, d, &tris[i as usize], m) { hi = m } else { lo = m }
                            }
                            near = Some((lo, i));
                        }
                        false
                    });
                    let enter = (0..3).map(|k| ((tg.lo[k] - v.eye[k]) / d[k]).min((tg.hi[k] - v.eye[k]) / d[k])).fold(0.0f32, f32::max);
                    println!("placed\t{pose}\t{:08x}\t{enter:.0}\t{}", tg.id, near.map_or("-1\tnothing".into(), |(at, i)| {
                        let r = &all[owner[i as usize].0 as usize];
                        format!("{at:.0}\t{}\t{:08x}\t{}\t{}\t{}", r.base_type, r.form_id, r.model.path, if r.facts.permanent() { "permanent" } else { "may go" }, if r.precombined.is_some() { "combined" } else { "own" })
                    }));
                }
                if check {
                    // the nearest occluder triangle on the ray, to check a ray against the picture
                    let mut near: Option<(f32, u32)> = None;
                    bins.any_on_segment(v.eye, d, 1e5, |i| {
                        if ray_hits(v.eye, d, &tris[i as usize], near.map_or(1e5, |n| n.0)) {
                            let (mut lo, mut hi) = (0.0, near.map_or(1e5, |n| n.0));
                            for _ in 0..30 {
                                let m = 0.5 * (lo + hi);
                                if ray_hits(v.eye, d, &tris[i as usize], m) { hi = m } else { lo = m }
                            }
                            near = Some((lo, i));
                        }
                        false
                    });
                    let r = near.map(|(at, i)| (at, refs[owner[i as usize] as usize]));
                    let nearest = |of: &dyn Fn(u32, u8) -> bool| {
                        let mut near: Option<(f32, usize)> = None;
                        for (i, (g, t, kind)) in drawn.iter().enumerate() {
                            if of(*g, *kind) && ray_hits(v.eye, d, t, near.map_or(1e5, |n| n.0)) {
                                near = Some((met_at(v.eye, d, t, near.map_or(1e5, |n| n.0)), i));
                            }
                        }
                        near
                    };
                    let pic = nearest(&|_, kind| kind != 2 || through_too).map_or("nothing".into(), |(at, i)| format!("{at:.0} {} kind {}", m.targets.get(drawn[i].0 as usize).map_or("no target".into(), |t| format!("{:08x}", t.id)), drawn[i].2));
                    // what the tome's box leaves out of a target can be seen where the query culls it
                    let out = nearest(&|of, _| of == g).map_or("no surface of its own".into(), |(at, _)| {
                        format!("{:.0} outside its box", (0..3).map(|k| (k, v.eye[k] + d[k] * at)).map(|(k, p)| (tg.lo[k] - p).max(p - tg.hi[k])).fold(0.0f32, f32::max))
                    });
                    println!("first\t{pose}\t{:08x}\t{}\tpicture {pic}\t{out}", tg.id, r.map_or("nothing".into(), |(at, r)| format!("{at:.0}\t{:08x}\t{}", r.form_id, r.model.path)));
                }
                let path = t.path(&posed.tested, v.eye, d, far);
                if every {
                    let cells: Vec<String> = path.iter().map(|(c, at, s)| format!("{}@{at:.0}{}{}", c.map_or("solid".into(), name), if *s { "" } else { "!" }, if c.is_some_and(|c| t.lists(c, g)) { "*" } else { "" })).collect();
                    println!("ray\t{pose}\t{:08x}\t{far:.0}\t{}", tg.id, cells.join(" "));
                    // the record each step from cell to cell has: none, or how far the ray passes outside it
                    let steps: Vec<(Key, f32)> = path.iter().filter_map(|p| Some((p.0?, p.1))).collect();
                    let steps: Vec<String> = steps.windows(2).filter(|w| w[0].0 != w[1].0).map(|w| {
                        let g = t.gap(w[0].0, w[1].0, v.eye, d).map_or("none".into(), |g| format!("{g:.0}"));
                        format!("{}>{}@{:.0}={g}", name(w[0].0), name(w[1].0), w[1].1)
                    }).collect();
                    println!("steps\t{pose}\t{:08x}\t{far:.0}\t{}", tg.id, steps.join(" "));
                }
                // occluder triangles the ray passes before the target's box, by the side it meets
                let enter = (0..3).map(|k| ((tg.lo[k] - v.eye[k]) / d[k]).min((tg.hi[k] - v.eye[k]) / d[k])).fold(0.0f32, f32::max);
                let crossed = occluders.crossed(v.eye, d, enter - 1.0);
                let back = |i: u32| occluders.back(i, d);
                let backs = crossed.iter().filter(|&&i| back(i)).count();
                let through = format!("\tfronts {} backs {backs}", crossed.len() - backs);
                // a reference a ray: 1 met from the front, 2 from the back, 3 both
                let mut by: BTreeMap<u32, u8> = BTreeMap::new();
                crossed.iter().for_each(|&i| *by.entry(owner[i as usize]).or_default() |= if back(i) { 2 } else { 1 });
                for &i in &crossed {
                    where_.entry((owner[i as usize], back(i))).or_insert_with(|| {
                        let lo = met_at(v.eye, d, &tris[i as usize], enter);
                        (std::array::from_fn(|k| v.eye[k] + d[k] * lo), part[i as usize])
                    });
                }
                by.into_iter().for_each(|(r, f)| passed.entry(r).or_default()[usize::from(f) - 1] += 1);
                // solid voxels on the ray short of 8 units before its end: units in ones solid at the end, of those solid as
                // rasterised, and in ones the gap rule opened; where the first solid one is
                let vox = voxels.as_ref().map_or(String::new(), |x| {
                    let (mut solid, mut raster, mut opened, mut first) = (0, 0, 0, None);
                    for n in 0..((far - 8.0).max(0.0) / STEP) as usize {
                        let b = x.at(std::array::from_fn(|k| v.eye[k] + d[k] * n as f32 * STEP));
                        solid += usize::from(b & 4 != 0);
                        raster += usize::from(b & 5 == 5);
                        opened += usize::from(b & 3 == 1);
                        if b & 4 != 0 && first.is_none() {
                            first = Some(n as f32 * STEP);
                        }
                    }
                    let round = |n: usize| n.div_ceil(8) * 8;
                    format!("\tsolid {} raster {} opened {}{}", round(solid), round(raster), round(opened), first.map_or(String::new(), |f| format!(" first at {:.0}", (f / 32.0).round() * 32.0)))
                });
                let end = t.tell(&path, &t.end(&path, g), v.eye, d);
                *ends.entry(end + &through + &vox).or_default() += 1;
            }
            let mut ends: Vec<_> = ends.into_iter().collect();
            ends.sort_by_key(|e| std::cmp::Reverse(e.1));
            for (e, n) in ends {
                println!("lost\t{pose}\t{:08x}\t{}\t{n}\t{e}", tg.id, px.len());
            }
            let mut passed: Vec<_> = passed.into_iter().collect();
            passed.sort_by_key(|p| std::cmp::Reverse(p.1.iter().sum::<usize>()));
            for (i, n) in passed.into_iter().take(4) {
                let r = refs[i as usize];
                let at = |back: bool| {
                    where_.get(&(i, back)).map_or("-".into(), |(p, k)| {
                        let q = meshes.get(&r.model).and_then(|m| m.as_ref().ok()).map(|m| &m.parts[usize::from(*k)]);
                        let q = q.map_or(String::new(), |q| format!(" {}{}", q.material.as_deref().unwrap_or("no material"), if q.two_sided { " two sided" } else { "" }));
                        p.map(|c| format!("{c:.1}")).join(" ") + &q
                    })
                };
                println!("passes\t{pose}\t{:08x}\tfront {} back {} both {}\t{:08x}\t{}\t{}\tfront at {}\tback at {}", tg.id, n[0], n[1], n[2], r.form_id, r.model.path, if r.non_occluder { "non-occluder" } else { "occluder" }, at(false), at(true));
            }
        }
    }
    Ok(())
}
