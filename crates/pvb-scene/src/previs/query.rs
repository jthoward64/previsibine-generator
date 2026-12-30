// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The runtime's default previs query on one tome: four quadrant jobs, each a portal walk over the tile tree with its
//! own entry pool, coverage pool and eviction budgets.

use super::coverage::{Cov, GRID, Pool, Rect};
use super::graph::{Key, Log};
use super::model::Model;
use std::collections::VecDeque;

/// Usable cell entries of a job; the boundary accumulator takes one of them.
const ENTRIES: usize = 1023;

type Plane = ([f32; 3], f32);

#[derive(Clone, Copy, Debug)]
pub struct View {
    pub eye: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub fwd: [f32; 3],
    /// World to clip space, by row.
    pub clip: [[f32; 4]; 4],
    pub tx: f32,
    pub ty: f32,
    pub near: f32,
    pub far: f32,
    /// Camera growth on every axis (18 in power armor).
    pub growth: f32,
    /// `fAccurateOcclusionThreshold` as the player's region sets it: world units per unit of section 0x9C.
    pub threshold: f32,
}

impl View {
    /// Heading clockwise from +Y and pitch down, in degrees, as the game's angles; `hfov` is the horizontal field of
    /// view of a 16:9 view.
    pub fn new(eye: [f32; 3], heading: f32, pitch: f32, hfov: f32, far: f32) -> Self {
        Self::shaped(eye, heading, pitch, hfov, 9.0 / 16.0, far)
    }

    /// As [`Self::new`], for a picture whose height is `shape` times its width.
    pub fn shaped(eye: [f32; 3], heading: f32, pitch: f32, hfov: f32, shape: f32, far: f32) -> Self {
        let (h, p) = (heading.to_radians(), -pitch.to_radians());
        let tx = (hfov.to_radians() / 2.0).tan();
        let ty = tx * shape;
        let right = [h.cos(), -h.sin(), 0.0];
        let up = [-h.sin() * p.sin(), -h.cos() * p.sin(), p.cos()];
        let fwd = [h.sin() * p.cos(), h.cos() * p.cos(), p.sin()];
        let near = 15.0;
        let a = far / (far - near);
        let row = |v: [f32; 3], s: f32, o: f32| [v[0] * s, v[1] * s, v[2] * s, -dot(v, eye) * s - o];
        let clip = [row(right, 1.0 / tx, 0.0), row(up, 1.0 / ty, 0.0), row(fwd, a, near * a), row(fwd, 1.0, 0.0)];
        Self { eye, right, up, fwd, clip, tx, ty, near, far, growth: 0.0, threshold: 768.0 }
    }

    /// The view of a world to clip matrix, by row, as the game's query keeps it (OcclusionBuffer +0x00). Its eye is where
    /// x, y and w are 0; `far` is given, as the matrix holds it too coarsely.
    pub fn from_clip(clip: [[f32; 4]; 4], far: f32) -> Self {
        let r = clip.map(|r| r.map(f64::from));
        let len = |i: usize| (r[i][0] * r[i][0] + r[i][1] * r[i][1] + r[i][2] * r[i][2]).sqrt();
        let axis = |i: usize| -> [f64; 3] { std::array::from_fn(|k| r[i][k] / len(i)) };
        let (right, up, fwd) = (axis(0), axis(1), axis(3));
        let d = [r[0][3] / len(0), r[1][3] / len(1), r[3][3] / len(3)];
        let eye = std::array::from_fn(|k| -(right[k] * d[0] + up[k] * d[1] + fwd[k] * d[2]) as f32);
        Self {
            eye,
            right: right.map(|v| v as f32),
            up: up.map(|v| v as f32),
            fwd: fwd.map(|v| v as f32),
            clip,
            tx: (1.0 / len(0)) as f32,
            ty: (1.0 / len(1)) as f32,
            near: 15.0,
            far,
            growth: 0.0,
            threshold: 768.0,
        }
    }

    /// (x, y, z, w) with x / w and y / w in [-1, 1] on screen and z / w the depth, 0 at near and 1 at far.
    pub fn clip(&self, p: [f32; 3]) -> [f32; 4] {
        self.clip.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3])
    }

    /// A box's corners in clip space, bit k of the index picking hi on axis k. As the game does: the lo corner is
    /// projected and the edges are added to it, in the order of `axes`.
    fn corners(&self, lo: [f32; 3], hi: [f32; 3], axes: [usize; 3]) -> [[f32; 4]; 8] {
        let base = self.clip.map(|r| r[2] * lo[2] + r[3] + r[1] * lo[1] + r[0] * lo[0]);
        std::array::from_fn(|i| {
            axes.iter().filter(|&&k| i >> k & 1 != 0).fold(base, |p, &k| {
                std::array::from_fn(|r| p[r] + (hi[k] - lo[k]) * self.clip[r][k])
            })
        })
    }

    /// 14228eb50: the bounding box of the corners of the same part of the view as `planes`, its far side out by 1e-4 of
    /// its size. `side` of the part's own, 1 for a job's and 2 for the whole view.
    fn bounds(&self, x0: f32, y0: f32, side: f32) -> ([f32; 3], [f32; 3]) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in 0..8 {
            let x = (x0 + (i & 1) as f32 * side) * self.tx;
            let y = (y0 + (i >> 1 & 1) as f32 * side) * self.ty;
            let w = if i & 4 != 0 { self.far } else { self.near };
            for k in 0..3 {
                let v = self.eye[k] + w * (self.fwd[k] + x * self.right[k] + y * self.up[k]);
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        }
        for k in 0..3 {
            let e = (hi[k] - lo[k]) * 1e-4;
            if self.fwd[k] < 0.0 { lo[k] -= e } else { hi[k] += e }
        }
        (lo, hi)
    }
}

/// Gate state as `isGateOpen` (142294b70) reads it: a gate is open when every door it names is.
#[derive(Clone, Debug, Default)]
pub enum Gates {
    #[default]
    Open,
    Closed,
    /// Open doors by the low 24 bits of their form ID, as section 0x6C stores them.
    Doors(std::collections::HashSet<u32>),
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub gates: Gates,
    /// Fills [`Outcome::logs`].
    pub log: bool,
    pub watch: Watch,
}

/// What a query prints of its walk to the standard error stream.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// The tests of this target.
    pub target: Option<usize>,
    /// The first cells walked by a job: the job and how many.
    pub faces: Option<(usize, u32)>,
    pub items: Vec<usize>,
    /// The cells the eye is in.
    pub starts: bool,
    /// The writes to a pixel of the depth buffer.
    pub pixel: Option<(i32, i32)>,
    /// Fills [`Stats::raster_misses`].
    pub raster: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// Error 5: no start cell, or the eye lies outside the tome.
    NoStart,
    /// Error 2: a tile's eviction budget ran out.
    Budget { item: usize },
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub cells_walked: u32,
    pub evictions: u32,
    pub cov_floods: u32,
    /// Faces dropped because no entry was free and no finished cell could be evicted.
    pub drops: u32,
    /// Entries left pending in tiles the walk had already passed.
    pub orphans: u32,
    pub max_live: u32,
    /// With [`Watch::raster`]: open source pixels a ray through the portal box reaches that the raster left clear.
    pub raster_misses: u32,
    /// Portal records `walk_cell` reads, skipped ones included
    pub records_walked: u64,
    /// Portal records `pick_head` reads
    pub records_picked: u64,
    /// What the walk does, see [`Work`]
    pub work: Work,
}

/// Counts of the steps a query's time goes to.
#[derive(Clone, Copy, Debug, Default)]
pub struct Work {
    pub tiles: u64,
    /// Cells walked in leaf tiles, and those a cell was walked before
    pub leaf_cells: u64,
    pub again: u64,
    /// Records skipped: facing away; of a tile not walked as such
    pub away: u64,
    pub inactive: u64,
    /// Faces projected, those off the cell's rect, those rasterised that set no pixel, 4 x 4 tiles rasterised
    pub faces: u64,
    pub off: u64,
    pub vain: u64,
    pub squares: u64,
    /// Targets a flushed cell lists: already decided, too far or out of the view, tested in vain, seen
    pub decided: u64,
    pub out: u64,
    pub hidden: u64,
    pub seen: u64,
}

pub struct Outcome {
    pub fail: Option<(usize, Fail)>,
    /// Per target, drawn by previs; all false when the query failed.
    pub visible: Vec<bool>,
    /// 64 x 64 depth, row 0 at the bottom, max over the jobs.
    pub depth: Vec<f32>,
    pub stats: [Stats; 4],
    /// Per job and target, the last [`Reason`] the flush gave it.
    pub why: [Vec<Reason>; 4],
    pub logs: [Log; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reason {
    /// No walked cell lists it.
    #[default]
    Unflushed,
    Distance,
    Frustum,
    /// Its pixel rect is empty after truncation and clamping to the cell's rect.
    Rect,
    /// No coverage bit in its rect.
    Covered,
    Visible,
}

pub fn query(m: &Model, v: &View, opt: &Options) -> Outcome {
    let mut visible = vec![false; m.targets.len()];
    let mut depth = vec![0.0f32; (GRID * GRID) as usize];
    let mut fail = None;
    let mut stats: [Stats; 4] = Default::default();
    let mut why: [Vec<Reason>; 4] = Default::default();
    let mut logs: [Log; 4] = Default::default();
    for (j, st) in stats.iter_mut().enumerate() {
        let mut job = Job::new(m, v, opt, j);
        let r = job.run();
        *st = job.stats.clone();
        why[j] = std::mem::take(&mut job.why);
        logs[j] = std::mem::take(&mut job.log);
        if let Err(e) = r {
            fail.get_or_insert((j, e));
            continue;
        }
        for (o, s) in visible.iter_mut().zip(&job.visible) {
            *o |= *s;
        }
        for (o, s) in depth.iter_mut().zip(&job.depth) {
            *o = o.max(*s);
        }
    }
    if fail.is_some() {
        visible.fill(false);
    }
    Outcome { fail, visible, depth, stats, why, logs }
}

struct Entry {
    block: usize,
    cell: u32,
    cov: Cov,
}

const QUEUED: u32 = 0x8000_0000;
const FINISHED: u32 = 0x4000_0000;

struct Job<'a> {
    m: &'a Model,
    v: &'a View,
    opt: &'a Options,
    rect: Rect,
    bounds: ([f32; 3], [f32; 3]),
    pool: Pool,
    entries: Vec<Option<Entry>>,
    free: Vec<usize>,
    parent: Vec<usize>,
    active: Vec<bool>,
    expanded: Vec<bool>,
    /// Entries waiting in each item, in arrival order.
    pending: Vec<Vec<usize>>,
    /// Some item below ever had pending work.
    touched: Vec<bool>,
    decided: Vec<bool>,
    visible: Vec<bool>,
    why: Vec<Reason>,
    log: Log,
    depth: Vec<f32>,
    acc: usize,
    stats: Stats,
    trace: Option<usize>,
    trace_faces: u32,
}

/// A tile being walked.
struct Tile {
    item: usize,
    block: usize,
    /// Per cell: 0, `QUEUED | entry` or `FINISHED | entry`.
    state: Vec<u32>,
    queue: VecDeque<usize>,
    /// Most recently finished last.
    finished: Vec<usize>,
    budget: i32,
    /// Eye in quanta and tolerance per axis.
    e: [i32; 3],
    tol: [i32; 3],
    g: f32,
}

impl<'a> Job<'a> {
    fn new(m: &'a Model, v: &'a View, opt: &'a Options, j: usize) -> Self {
        let (qx, qy) = ((j / 2) as i32, (j % 2) as i32);
        let n = m.items.len();
        let mut parent = vec![usize::MAX; n];
        for (i, it) in m.items.iter().enumerate() {
            if it.axis.is_some() {
                for c in it.children {
                    parent[c] = i;
                }
            }
        }
        let mut job = Self {
            m,
            v,
            opt,
            rect: Rect { x0: 32 * qx, y0: 32 * qy, x1: 32 * qx + 32, y1: 32 * qy + 32 },
            bounds: v.bounds(qx as f32 - 1.0, qy as f32 - 1.0, 1.0),
            pool: Pool::default(),
            entries: (0..ENTRIES).map(|_| None).collect(),
            free: (0..ENTRIES).rev().collect(),
            parent,
            active: vec![false; n],
            expanded: vec![false; n],
            pending: vec![Vec::new(); n],
            touched: vec![false; n],
            decided: vec![false; m.targets.len()],
            visible: vec![false; m.targets.len()],
            why: vec![Reason::Unflushed; m.targets.len()],
            log: Log::default(),
            depth: vec![0.0; (GRID * GRID) as usize],
            acc: 0,
            stats: Stats::default(),
            trace: opt.watch.target,
            trace_faces: opt.watch.faces.filter(|&(jj, _)| jj == j).map_or(0, |(_, n)| n),
        };
        job.acc = job.free.pop().expect("entry pool is empty");
        job.entries[job.acc] = Some(Entry { block: usize::MAX, cell: 0, cov: Cov::default() });
        job
    }

    fn run(&mut self) -> Result<(), Fail> {
        let eye = self.v.eye;
        if !holds(&self.m.aabb, eye) {
            return Err(Fail::NoStart);
        }
        self.activate(0);
        for &i in &self.opt.watch.items {
            let it = &self.m.items[i];
            eprintln!(
                "job {:?} item {i} region {:?}..{:?} axis {:?} block {:?} lod {} active {} expanded {} parent {}",
                self.rect, it.region.min, it.region.max, it.axis, it.block, it.lod, self.active[i], self.expanded[i], self.parent[i] as isize
            );
        }
        let mut starts = 0;
        for i in 0..self.m.items.len() {
            let it = &self.m.items[i];
            if it.axis.is_some() || !holds(&it.region, eye) {
                continue;
            }
            let Some(bi) = it.block else { continue };
            for cell in self.m.blocks[bi].cells_at(eye) {
                if self.opt.watch.starts {
                    let b = &self.m.blocks[bi];
                    let q = b.cells[cell as usize].q;
                    let lo: [i32; 3] = std::array::from_fn(|k| (q[k].0 as f32 * b.s[k] + b.lo[k]) as i32);
                    let hi: [i32; 3] = std::array::from_fn(|k| (q[k].1 as f32 * b.s[k] + b.lo[k]) as i32);
                    eprintln!("start job {:?} item {i} cell {cell} box {lo:?}..{hi:?}", self.rect);
                }
                let Some(e) = self.free.pop() else { break };
                let mut cov = Cov::default();
                self.pool.ensure(&mut cov, &self.rect, false);
                cov.fill(&self.rect);
                self.entries[e] = Some(Entry { block: bi, cell, cov });
                self.log.starts.push((i, cell));
                self.add_pending(i, e);
                starts += 1;
            }
        }
        if starts == 0 {
            return Err(Fail::NoStart);
        }
        let mut stack = vec![0usize];
        while let Some(item) = self.next_tile(&mut stack) {
            self.walk_tile(item)?;
        }
        self.stats.orphans = self.pending.iter().map(|p| p.len() as u32).sum();
        let acc = self.entries[self.acc].take().expect("accumulator");
        self.write_depth(&acc.cov, 1.0, (usize::MAX, 0));
        Ok(())
    }

    /// 14229e6f0: marks the items the walk may enter, either leaves or internal items taken as a unit.
    fn activate(&mut self, i: usize) {
        let it = &self.m.items[i];
        let g = it.block.map_or(0.0, |b| self.m.blocks[b].grow) + self.v.growth;
        let holds = holds(&it.region, self.v.eye);
        if it.axis.is_none() {
            if holds || self.in_frustum(it.region.min, it.region.max, g) {
                self.active[i] = true;
            }
            return;
        }
        if it.block.is_some() && !holds && !self.in_frustum(it.region.min, it.region.max, g) {
            return;
        }
        if it.block.is_some() && !holds && it.lod > 0.0 && dist(self.v.eye, it.region.min, it.region.max) > it.lod * self.v.threshold {
            self.active[i] = true;
            return;
        }
        self.expanded[i] = true;
        for c in it.children {
            self.activate(c);
        }
    }

    /// 14229e6f0: a tile's box grown by `g` against the job's planes, the near one through the eye.
    fn in_frustum(&self, lo: [f32; 3], hi: [f32; 3], g: f32) -> bool {
        let near = (self.v.fwd, -dot(self.v.fwd, self.v.eye));
        self.query_planes()[1..].iter().chain([&near]).all(|(n, d)| {
            let pv: [f32; 3] = std::array::from_fn(|k| if n[k] >= 0.0 { hi[k] + g } else { lo[k] - g });
            dot(*n, pv) + d >= 0.0
        })
    }

    /// The job's planes as the query numbers and scales them: near, far, right, left, top, bottom.
    fn query_planes(&self) -> [Plane; 6] {
        let [x, y, z, w] = self.v.clip;
        let (x0, y0) = (self.rect.x0 as f32 / 32.0 - 1.0, self.rect.y0 as f32 / 32.0 - 1.0);
        let row = |f: &dyn Fn(usize) -> f32| -> Plane { (std::array::from_fn(f), f(3)) };
        [
            row(&|i| z[i]),
            row(&|i| w[i] - z[i]),
            row(&|i| 2.0 * (w[i] * (x0 + 1.0) - x[i])),
            row(&|i| 2.0 * (x[i] - w[i] * x0)),
            row(&|i| 2.0 * (w[i] * (y0 + 1.0) - y[i])),
            row(&|i| 2.0 * (y[i] - w[i] * y0)),
        ]
    }

    /// 14228da60 / 14228db70: a cell's box crossing the job's planes, cut to the view's bounding box and to the box
    /// around its corners inside the side planes and the first crossings of the edges of those outside. The game hands
    /// on the crossed planes' places in the list of those the tile crosses as if they were plane numbers.
    fn clip_box(&self, tile: ([f32; 3], [f32; 3]), lo: [f32; 3], hi: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        let planes = self.query_planes();
        let list = crossed(&planes, tile);
        let places: Vec<usize> = (0..list.len()).filter(|&i| crosses(&list[i], (lo, hi))).collect();
        if places.is_empty() {
            return (lo, hi);
        }
        let side: Vec<&Plane> = places.iter().skip_while(|&&i| i < 2).map(|&i| &planes[i]).collect();
        cut(&side, self.bounds, lo, hi)
    }

    fn add_pending(&mut self, item: usize, e: usize) {
        self.pending[item].push(e);
        let mut i = item;
        while i != usize::MAX && !self.touched[i] {
            self.touched[i] = true;
            i = self.parent[i];
        }
    }

    fn empty(&self, i: usize) -> bool {
        if self.expanded[i] { !self.touched[i] } else { self.pending[i].is_empty() }
    }

    /// 1422a3600: the next tile with pending work, front to back. It stays on the stack.
    fn next_tile(&mut self, stack: &mut Vec<usize>) -> Option<usize> {
        while let Some(&i) = stack.last() {
            if !self.expanded[i] {
                if !self.pending[i].is_empty() {
                    return Some(i);
                }
                self.active[i] = false;
                stack.pop();
                continue;
            }
            stack.pop();
            let it = &self.m.items[i];
            let [lo, hi] = it.children;
            if !self.touched[i] {
                self.active[lo] = false;
                self.active[hi] = false;
                continue;
            }
            let low_first = if self.empty(hi) {
                true
            } else if self.empty(lo) {
                false
            } else {
                self.v.eye[it.axis.expect("internal")] < it.split
            };
            if low_first {
                stack.extend([hi, lo]);
            } else {
                stack.extend([lo, hi]);
            }
        }
        None
    }

    fn walk_tile(&mut self, item: usize) -> Result<(), Fail> {
        let bi = self.m.items[item].block.expect("pending work in a tile without a block");
        let b = &self.m.blocks[bi];
        self.stats.work.tiles += 1;
        let mut again = vec![false; b.cells.len()];
        let g = b.grow + self.v.growth;
        let mut t = Tile {
            item,
            block: bi,
            state: vec![0; b.cells.len()],
            queue: VecDeque::new(),
            finished: Vec::new(),
            budget: 2 * b.cells.len() as i32,
            e: std::array::from_fn(|k| ((self.v.eye[k] - b.lo[k]) * inverse(b.s[k])) as i32),
            tol: std::array::from_fn(|k| (inverse(b.s[k]) * g + 1.0) as i32),
            g,
        };
        for e in std::mem::take(&mut self.pending[item]) {
            let cell = self.entry(e).cell as usize;
            t.state[cell] = QUEUED | e as u32;
            t.queue.push_back(e);
        }
        while !t.queue.is_empty() {
            if t.budget < 0 {
                return Err(Fail::Budget { item });
            }
            self.stats.records_picked += self.pick_head(&mut t);
            let e = t.queue.pop_front().expect("queue");
            let cell = self.entry(e).cell as usize;
            t.state[cell] = 0;
            self.stats.cells_walked += 1;
            self.stats.work.leaf_cells += u64::from(self.m.items[item].axis.is_none());
            self.stats.work.again += u64::from(std::mem::replace(&mut again[cell], true));
            self.walk_cell(&mut t, e)?;
            t.state[cell] = FINISHED | e as u32;
            t.finished.push(e);
        }
        for e in std::mem::take(&mut t.finished) {
            self.flush(e);
        }
        self.pool.end_tile();
        Ok(())
    }

    fn key(&self, e: &Entry) -> Key {
        (self.m.blocks[e.block].item, e.cell)
    }

    fn entry(&self, e: usize) -> &Entry {
        self.entries[e].as_ref().expect("live entry")
    }

    fn facing(t: &Tile, w: [u32; 4]) -> bool {
        let f = w[0] >> 29;
        let (a, m) = ((f >> 1) as usize, (f & 1) as i32 - 1);
        ((t.e[a] - (w[1] & 0xFFFF) as i32) ^ m) - m <= t.tol[a]
    }

    /// RUNTIME-3 3.3: moves a queued predecessor of the head to the front; returns the records read.
    fn pick_head(&self, t: &mut Tile) -> u64 {
        let b = &self.m.blocks[t.block];
        let mut marked: Vec<usize> = Vec::new();
        let limit = t.queue.len().saturating_sub(1);
        let mut read = 0;
        while marked.len() < limit {
            let head = t.queue[0];
            let cell = &b.cells[self.entry(head).cell as usize];
            let mut next = None;
            for r in cell.records.clone() {
                let w = b.records[r];
                read += 1;
                if w[0] & 1 << 28 != 0 || (w[0] & 0x3FF_FFFF) as usize != t.item {
                    break;
                }
                let gate = w[0] & 1 << 27 != 0;
                if !gate && Self::facing(t, w) {
                    continue;
                }
                let s = t.state[(w[1] >> 16) as usize];
                if s & QUEUED != 0 {
                    let n = (s & 0xFFFF) as usize;
                    if n != head && !marked.contains(&n) {
                        next = Some(n);
                        break;
                    }
                }
            }
            let Some(n) = next else { break };
            marked.push(head);
            let pos = t.queue.iter().position(|&x| x == n).expect("queued");
            t.queue.remove(pos);
            t.queue.push_front(n);
        }
        read
    }


    fn walk_cell(&mut self, t: &mut Tile, src: usize) -> Result<(), Fail> {
        let m = self.m;
        let b = &m.blocks[t.block];
        let cell = &b.cells[self.entry(src).cell as usize];
        let tracing = self.trace_faces > 0;
        if tracing {
            self.trace_faces -= 1;
            let c = &self.entry(src).cov;
            eprintln!(
                "cell job {:?} item {} cell {} cov {:?} px {} grow {} s {:?} e {:?} tol {:?}",
                self.rect, t.item, self.entry(src).cell, c.rect, c.pixels().count(), b.grow, b.s, t.e, t.tol
            );
        }
        self.stats.records_walked += cell.records.len() as u64;
        for r in cell.records.clone() {
            let w = b.records[r];
            let gate = w[0] & 1 << 27 != 0;
            let f = w[0] >> 29;
            let item = (w[0] & 0x3FF_FFFF) as usize;
            let boundary = w[0] & 1 << 28 != 0;
            let intra = !boundary && item == t.item;
            let skip = if gate {
                (!self.gate_open(w)).then_some("closed gate")
            } else if !Self::facing(t, w) {
                Some("facing")
            } else if boundary {
                (b.mask >> f & 1 == 0).then_some("masked")
            } else if !intra && !self.active.get(item).copied().unwrap_or(false) {
                Some("inactive")
            } else {
                None
            };
            if let Some(why) = skip {
                self.stats.work.away += u64::from(why == "facing");
                self.stats.work.inactive += u64::from(why == "inactive");
                if tracing {
                    let (lo, hi, _) = if gate { self.gate_box(t, w) } else { Self::face_box(b, t, w) };
                    eprintln!(
                        "  skip {why}: face {f} item {item} cell {} boundary {boundary} plane {} box {:?}..{:?}",
                        w[1] >> 16,
                        w[1] & 0xFFFF,
                        lo.map(|v| v as i32),
                        hi.map(|v| v as i32)
                    );
                }
                continue;
            }
            let (lo, hi, side) = if gate { self.gate_box(t, w) } else { Self::face_box(b, t, w) };
            let src_rect = self.entry(src).cov.rect;
            let boxed = (lo, hi);
            self.stats.work.faces += 1;
            let (px, lines) = if side < 0 {
                (src_rect, None)
            } else {
                let Some(px) = self.face_rect(lo, hi, side as u32, &src_rect) else {
                    self.stats.work.off += 1;
                    if tracing {
                        let ndc = self.face_ndc(lo, hi, side as u32);
                        let (l, h) = (lo.map(|v| v as i32), hi.map(|v| v as i32));
                        eprintln!("  norect: face {f} item {item} cell {} side {side} ndc {ndc:?} box {l:?}..{h:?}", w[1] >> 16);
                    }
                    continue;
                };
                (px, Some(self.lines(lo, hi, side as u32)))
            };
            if boundary {
                let mut acc = self.entries[self.acc].take().expect("accumulator");
                self.rasterise(&mut acc.cov, src, &px, lines.as_ref(), false, boxed);
                self.entries[self.acc] = Some(acc);
                continue;
            }
            let dst_cell = w[1] >> 16;
            if tracing {
                eprintln!(
                    "  face {f} item {item} cell {dst_cell} intra {intra} gate {gate} side {side} px {:?} box {:?}..{:?}",
                    (px.x0, px.y0, px.x1, px.y1),
                    lo.map(|v| v as i32),
                    hi.map(|v| v as i32)
                );
            }
            if intra {
                let s = t.state[dst_cell as usize];
                let held = (s & (QUEUED | FINISHED) != 0).then_some((s & 0xFFFF) as usize);
                if held == Some(src) {
                    continue;
                }
                let Some((e, new)) = self.target_entry(t, held, t.block, dst_cell) else { continue };
                let added = self.raster_into(e, src, &px, lines.as_ref(), true, boxed);
                if new && !added {
                    self.release(e);
                } else if new {
                    t.state[dst_cell as usize] = QUEUED | e as u32;
                    t.queue.push_back(e);
                } else if s & FINISHED != 0 && added {
                    t.finished.retain(|&x| x != e);
                    t.state[dst_cell as usize] = QUEUED | e as u32;
                    t.queue.push_back(e);
                }
            } else {
                let Some(dst_block) = m.items.get(item).and_then(|it| it.block) else { continue };
                let held = self.pending[item].iter().copied().find(|&e| self.entry(e).cell == dst_cell);
                let Some((e, new)) = self.target_entry(t, held, dst_block, dst_cell) else { continue };
                let added = self.raster_into(e, src, &px, lines.as_ref(), false, boxed);
                if new && !added {
                    self.release(e);
                } else if new {
                    self.add_pending(item, e);
                }
            }
        }
        Ok(())
    }

    /// The entry `held`, or a new one for the cell (new entries are made before rasterising).
    fn target_entry(&mut self, t: &mut Tile, held: Option<usize>, block: usize, cell: u32) -> Option<(usize, bool)> {
        if let Some(e) = held {
            return Some((e, false));
        }
        let Some(e) = self.alloc(t) else {
            self.stats.drops += 1;
            return None;
        };
        self.entries[e] = Some(Entry { block, cell, cov: Cov::default() });
        Some((e, true))
    }

    /// 1422a2f20: a free entry, else the most recently finished cell of the tile is flushed and evicted.
    fn alloc(&mut self, t: &mut Tile) -> Option<usize> {
        if self.free.is_empty() {
            let ev = t.finished.pop()?;
            t.budget -= 1;
            self.stats.evictions += 1;
            t.state[self.entry(ev).cell as usize] = 0;
            self.flush(ev);
        }
        let e = self.free.pop()?;
        self.stats.max_live = self.stats.max_live.max((ENTRIES - self.free.len()) as u32);
        Some(e)
    }

    fn release(&mut self, e: usize) {
        let mut en = self.entries[e].take().expect("live entry");
        self.pool.free(&mut en.cov);
        self.free.push(e);
    }

    fn raster_into(
        &mut self,
        dst: usize,
        src: usize,
        px: &Rect,
        lines: Option<&[[f32; 3]; 4]>,
        intra: bool,
        boxed: ([f32; 3], [f32; 3]),
    ) -> bool {
        let mut d = self.entries[dst].take().expect("live entry");
        let had = if self.opt.log { d.cov.pixels().count() } else { 0 };
        let added = self.rasterise(&mut d.cov, src, px, lines, intra, boxed);
        if self.opt.log && added {
            let new = d.cov.pixels().count().saturating_sub(had) as u32;
            self.log.steps.push((self.key(self.entry(src)), self.key(&d), new));
        }
        self.entries[dst] = Some(d);
        added
    }

    /// 1422ab9f0 then 1422abd70 (or 1422ab750 without lines): whether new pixels were set. An entry that cannot get a
    /// buffer floods, which counts as new.
    fn rasterise(
        &mut self,
        dst: &mut Cov,
        src: usize,
        px: &Rect,
        lines: Option<&[[f32; 3]; 4]>,
        intra: bool,
        boxed: ([f32; 3], [f32; 3]),
    ) -> bool {
        self.stats.work.squares += (((px.x1 + 3) / 4 - px.x0 / 4) * ((px.y1 + 3) / 4 - px.y0 / 4)) as u64;
        if !self.pool.ensure(dst, &px.blocks(), intra) {
            self.stats.cov_floods += 1;
            return true;
        }
        let s = &self.entries[src].as_ref().expect("live entry").cov;
        let added = match lines {
            Some(l) => dst.raster(s, px, l),
            None => dst.blit(s),
        };
        self.stats.work.vain += u64::from(!added);
        if lines.is_some() && self.opt.watch.raster {
            let px = px.intersect(&dst.rect);
            for y in px.y0..px.y1 {
                for x in px.x0..px.x1 {
                    if s.get(x, y) && !dst.get(x, y) && self.ray_hits(x, y, boxed.0, boxed.1) {
                        self.stats.raster_misses += 1;
                    }
                }
            }
        }
        added
    }

    /// Whether a ray through any of 3 x 3 points of pixel (x, y) meets the box in front of the eye.
    fn ray_hits(&self, x: i32, y: i32, lo: [f32; 3], hi: [f32; 3]) -> bool {
        let v = self.v;
        (0..9).any(|k| {
            let u = (x as f32 + (k % 3) as f32 * 0.5) / 32.0 - 1.0;
            let w = (y as f32 + (k / 3) as f32 * 0.5) / 32.0 - 1.0;
            let d: [f32; 3] = std::array::from_fn(|i| v.fwd[i] + u * v.tx * v.right[i] + w * v.ty * v.up[i]);
            let (mut t0, mut t1) = (0.0f32, f32::MAX);
            for i in 0..3 {
                if d[i].abs() < 1e-12 {
                    if v.eye[i] < lo[i] || v.eye[i] > hi[i] {
                        return false;
                    }
                    continue;
                }
                let (a, b) = ((lo[i] - v.eye[i]) / d[i], (hi[i] - v.eye[i]) / d[i]);
                t0 = t0.max(a.min(b));
                t1 = t1.min(a.max(b));
            }
            t0 <= t1
        })
    }

    /// The portal box of a face and its side code: the face code, or when the eye lies within tolerance of the plane
    /// the box side it lies farthest outside of, -1 if none.
    fn face_box(b: &super::model::Block, t: &Tile, w: [u32; 4]) -> ([f32; 3], [f32; 3], i32) {
        let f = w[0] >> 29;
        let a = (f >> 1) as usize;
        let (bb, cc) = ((a + 1) % 3, (a + 2) % 3);
        let p = (w[1] & 0xFFFF) as i32;
        let mut q = [(0i32, 0i32); 3];
        q[a] = (p, p);
        q[bb] = ((w[2] >> 16) as i32, (w[2] & 0xFFFF) as i32);
        q[cc] = ((w[3] >> 16) as i32, (w[3] & 0xFFFF) as i32);
        let lo = std::array::from_fn(|k| q[k].0 as f32 * b.s[k] + b.lo[k] - t.g);
        let hi = std::array::from_fn(|k| q[k].1 as f32 * b.s[k] + b.lo[k] + t.g);
        let m = (f & 1) as i32 - 1;
        if ((p - t.e[a]) ^ m) - m > t.tol[a] {
            return (lo, hi, f as i32);
        }
        let (e, tol) = (t.e, t.tol);
        let mut code = -1;
        let mut below_b = q[bb].0 - e[bb] - tol[bb];
        if below_b < 1 {
            below_b = 0;
        } else {
            code = (bb * 2 | 1) as i32;
        }
        let above_b = e[bb] - tol[bb] - q[bb].1;
        let mut best = above_b.max(below_b);
        let below_c = q[cc].0 - e[cc] - tol[cc];
        if best < below_c {
            code = (cc * 2 | 1) as i32;
            best = below_c;
        } else if above_b > below_b {
            code = (bb * 2) as i32;
        }
        if best < e[cc] - q[cc].1 - tol[cc] {
            code = (cc * 2) as i32;
        }
        (lo, hi, code)
    }

    /// Word 2 names a range of section 0x78, each entry a door of section 0x6C.
    fn gate_open(&self, w: [u32; 4]) -> bool {
        match &self.opt.gates {
            Gates::Open => true,
            Gates::Closed => false,
            Gates::Doors(open) => {
                let (start, n) = ((w[2] >> 12) as usize, (w[2] & 0xFFF) as usize);
                self.m.gate_list.get(start..start + n).is_none_or(|l| {
                    l.iter().all(|&g| self.m.gates.get(g as usize).is_none_or(|d| open.contains(&(d & 0xFF_FFFF))))
                })
            }
        }
    }

    /// A gate's box (two section 0x70 points grown by G) and the side of it the eye lies farthest outside of.
    fn gate_box(&self, t: &Tile, w: [u32; 4]) -> ([f32; 3], [f32; 3], i32) {
        let k = (w[3] >> 12) as usize;
        let (p0, p1) = (self.m.points.get(k), self.m.points.get(k + 1));
        let (Some(p0), Some(p1)) = (p0, p1) else { return ([0.0; 3], [0.0; 3], -1) };
        let lo = p0.map(|v| v - t.g);
        let hi = p1.map(|v| v + t.g);
        let e = self.v.eye;
        let (mut code, mut best) = (-1, 0.0f32);
        if lo[0] - e[0] > 0.0 {
            (code, best) = (1, lo[0] - e[0]);
        } else if e[0] - hi[0] > 0.0 {
            (code, best) = (0, e[0] - hi[0]);
        }
        for a in 1..3 {
            if lo[a] - e[a] > best {
                (code, best) = (a as i32 * 2 + 1, lo[a] - e[a]);
            } else if best < e[a] - hi[a] {
                (code, best) = (a as i32 * 2, e[a] - hi[a]);
            }
        }
        (lo, hi, code)
    }

    /// The pixel rect of a portal box seen through side `code`, max end rounded up, clamped to `src`.
    fn face_rect(&self, lo: [f32; 3], hi: [f32; 3], code: u32, src: &Rect) -> Option<Rect> {
        let n = self.face_ndc(lo, hi, code)?;
        let r = Rect {
            x0: cvtt(32.0 * n[0] + 32.0),
            y0: cvtt(32.0 * n[1] + 32.0),
            x1: cvtt(32.0 * n[2] + 32.999996),
            y1: cvtt(32.0 * n[3] + 32.999996),
        }
        .intersect(src);
        (!r.is_empty()).then_some(r)
    }

    /// NDC (x0, y0, x1, y1) of a portal box, unclamped. None unless some edge along the axis of side `code` has an end
    /// within the far plane and an end in front of the eye.
    fn face_ndc(&self, lo: [f32; 3], hi: [f32; 3], code: u32) -> Option<[f32; 4]> {
        let c = self.v.corners(lo, hi, face_axes(code));
        let bit = 1 << (code >> 1);
        let open = (0..8).filter(|i| i & bit == 0).any(|i| {
            let (a, b) = (c[i], c[i | bit]);
            (a[2] <= a[3] || b[2] <= b[3]) && 0.0 <= a[3].max(b[3])
        });
        if !open {
            return None;
        }
        Some(ndc_rect(&c))
    }

    /// NDC (x0, y0, x1, y1) of a box, clamped to [-1, 1].
    fn screen_rect(&self, lo: [f32; 3], hi: [f32; 3]) -> [f32; 4] {
        ndc_rect(&self.v.corners(lo, hi, [0, 1, 2])).map(|v| v.clamp(-1.0, 1.0))
    }

    /// The four edge lines of side `code` of a box, negative inside: per edge, the near face's edge or, where it lies
    /// outside that, the far face's.
    fn lines(&self, lo: [f32; 3], hi: [f32; 3], code: u32) -> [[f32; 3]; 4] {
        let a = (code >> 1) as usize;
        let (b, c) = ((a + 1) % 3, (a + 2) % 3);
        let p = self.v.corners(lo, hi, face_axes(code));
        let uv = [0, 1 << b, 1 << b | 1 << c, 1 << c];
        let quad = |at: usize| uv.map(|i| [p[i | at][0], p[i | at][1], p[i | at][3]]);
        let (near, far) = if code & 1 != 0 { (0, 1 << a) } else { (1 << a, 0) };
        let (pn, pf) = (quad(near), quad(far));
        let mut d = det(pn[0], pn[1], pn[2]);
        if d.abs() < 1e-12 {
            d = det(pf[0], pf[1], pf[2]);
        }
        let sign = if d > 0.0 { -1.0 } else { 1.0 };
        let e = sub(pf[0], pn[0]);
        std::array::from_fn(|k| {
            let l = cross(pn[k], pn[(k + 1) % 4]).map(|v| v * sign);
            if dot(l, e) > 0.0 { cross(pf[k], pf[(k + 1) % 4]).map(|v| v * sign) } else { l }
        })
    }

    /// 1422a0f89: a target's box against the planes its tile crosses and the view's bounding box. A tile that crosses no
    /// plane has its targets taken untested, those listed from outside the view too.
    fn target_in_view(&self, lo: [f32; 3], hi: [f32; 3], planes: &[Plane]) -> bool {
        let g = self.v.growth;
        let (blo, bhi) = self.bounds;
        planes.is_empty()
            || (0..3).all(|k| lo[k] - g <= bhi[k] && blo[k] <= hi[k] + g)
                && planes.iter().all(|(n, d)| dot(*n, std::array::from_fn(|k| if n[k] >= 0.0 { hi[k] + g } else { lo[k] - g })) + d >= 0.0)
    }

    /// Whether a target of the cell of `en`, in `item`, whose tile crosses `planes`, is drawn.
    fn test(&self, ti: usize, item: usize, en: &Entry, planes: &[Plane]) -> Reason {
        let (tg, eye) = (&self.m.targets[ti], self.v.eye);
        let d2: f32 = (0..3).map(|k| (eye[k].clamp(tg.lo[k], tg.hi[k]) - eye[k]).powi(2)).sum();
        if d2 >= tg.dist2.1 || d2 < tg.dist2.0 {
            return Reason::Distance;
        }
        if !self.target_in_view(tg.lo, tg.hi, planes) {
            return Reason::Frustum;
        }
        let n = self.screen_rect(tg.lo, tg.hi);
        let r = Rect {
            x0: (32.0 * n[0] + 32.0) as i32,
            y0: (32.0 * n[1] + 32.0) as i32,
            x1: (32.0 * n[2] + 32.999996) as i32,
            y1: (32.0 * n[3] + 32.999996) as i32,
        };
        if self.trace == Some(ti) {
            eprintln!(
                "trace job {:?} item {} cell {} cov {:?} px {} target {:?}",
                self.rect, item, en.cell, en.cov.rect, en.cov.pixels().count(), r
            );
            let (x0, x1) = (en.cov.rect.x0.min(r.x0).max(0), en.cov.rect.x1.max(r.x1).min(GRID as i32));
            for y in (en.cov.rect.y0.min(r.y0).max(0)..en.cov.rect.y1.max(r.y1).min(GRID as i32)).rev() {
                let row: String = (x0..x1)
                    .map(|x| match (en.cov.get(x, y), x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1) {
                        (true, _) => '#',
                        (false, true) => 'o',
                        _ => '.',
                    })
                    .collect();
                eprintln!("  {y:2} {row}");
            }
        }
        if r.intersect(&en.cov.rect).is_empty() {
            Reason::Rect
        } else if en.cov.any(&r) {
            Reason::Visible
        } else {
            Reason::Covered
        }
    }

    /// RUNTIME-2 3: tests the cell's targets against its coverage, writes its depth, and frees the entry.
    fn flush(&mut self, e: usize) {
        let mut en = self.entries[e].take().expect("live entry");
        let m = self.m;
        let b = &m.blocks[en.block];
        let cell = &b.cells[en.cell as usize];
        let g = b.grow + self.v.growth;
        let tile = (b.lo.map(|v| v - g), b.hi.map(|v| v + g));
        let planes = crossed(&self.query_planes(), tile);
        let mut seen = Vec::new();
        for &ti in &cell.targets {
            let ti = ti as usize;
            self.stats.work.decided += u64::from(self.decided[ti]);
            if self.decided[ti] && !self.opt.log {
                continue;
            }
            let why = self.test(ti, b.item, &en, &planes);
            if why == Reason::Visible {
                seen.push(ti);
            }
            if self.decided[ti] {
                continue;
            }
            match why {
                Reason::Visible => self.stats.work.seen += 1,
                Reason::Distance | Reason::Frustum => self.stats.work.out += 1,
                _ => self.stats.work.hidden += 1,
            }
            self.why[ti] = why;
            self.visible[ti] = why == Reason::Visible;
            self.decided[ti] = matches!(why, Reason::Visible | Reason::Distance | Reason::Frustum);
        }
        if self.opt.log {
            self.log.flushed.push(((b.item, en.cell), en.cov.pixels().count() as u32, seen));
            let mut mask = [0u64; 64];
            en.cov.pixels().for_each(|(x, y)| mask[y as usize] |= 1 << x);
            self.log.masks.push(mask);
        }
        let (lo, hi) = self.clip_box(
            tile,
            std::array::from_fn(|k| cell.q[k].0 as f32 * b.s[k] + b.lo[k] - g),
            std::array::from_fn(|k| cell.q[k].1 as f32 * b.s[k] + b.lo[k] + g),
        );
        let far: [f32; 3] = std::array::from_fn(|k| if self.v.fwd[k] > 0.0 { hi[k] } else { lo[k] });
        let c = self.v.clip(far);
        let d = if c[3] > 0.0 { (c[2] / c[3]).clamp(0.0, 1.0) } else { 0.0 };
        self.write_depth(&en.cov, d, (b.item, en.cell));
        self.pool.free(&mut en.cov);
        self.free.push(e);
    }

    /// `who` is the writing cell's (item, cell), item usize::MAX for the accumulator.
    fn write_depth(&mut self, cov: &Cov, d: f32, who: (usize, u32)) {
        if let Some((px, py)) = self.opt.watch.pixel
            && cov.get(px, py)
        {
            eprintln!("pixel {px},{py} job {:?} item {} cell {} depth {d}", self.rect, who.0 as isize, who.1);
        }
        for (x, y) in cov.pixels() {
            let o = &mut self.depth[(y * GRID + x) as usize];
            *o = o.max(d);
        }
    }
}

/// The pixel rect a target's box is tested by, before it is cut to a cell's.
pub fn target_rect(v: &View, lo: [f32; 3], hi: [f32; 3]) -> Rect {
    let n = ndc_rect(&v.corners(lo, hi, [0, 1, 2])).map(|v| v.clamp(-1.0, 1.0));
    Rect { x0: (32.0 * n[0] + 32.0) as i32, y0: (32.0 * n[1] + 32.0) as i32, x1: (32.0 * n[2] + 32.999996) as i32, y1: (32.0 * n[3] + 32.999996) as i32 }
}

/// 142290bb0: how a box that no tome lists stands to the depth a query left: the pixels it is looked for in, the depth of its near
/// corner and the largest depth written there. None where it passes unasked, its near corner before the near plane.
pub fn against_depth(v: &View, depth: &[f32], lo: [f32; 3], hi: [f32; 3]) -> Option<(Rect, f32, f32)> {
    let (lo, hi) = (lo.map(|x| x - v.growth), hi.map(|x| x + v.growth));
    let [x, y, _, w] = v.clip;
    let row = |f: &dyn Fn(usize) -> f32| -> Plane { (std::array::from_fn(f), f(3)) };
    let planes = [row(&|i| w[i] - x[i]), row(&|i| x[i] + w[i]), row(&|i| w[i] - y[i]), row(&|i| y[i] + w[i])];
    let side: Vec<&Plane> = planes.iter().filter(|p| crosses(p, (lo, hi))).collect();
    let (lo, hi) = if side.is_empty() { (lo, hi) } else { cut(&side, v.bounds(-1.0, -1.0, 2.0), lo, hi) };
    let p = v.clip(std::array::from_fn(|k| if v.fwd[k] > 0.0 { lo[k] } else { hi[k] }));
    let near = (p[2] / p[3]).min(1.0);
    if p[2] <= 0.0 || near == 0.0 {
        return None;
    }
    let r = target_rect(v, lo, hi).intersect(&Rect { x0: 0, y0: 0, x1: GRID, y1: GRID });
    let most = (r.y0..r.y1).flat_map(|y| (r.x0..r.x1).map(move |x| (y * GRID + x) as usize)).map(|i| depth[i]).fold(0.0, f32::max);
    Some((r, near, most))
}

/// Whether a box reaches past a plane.
fn crosses(p: &Plane, (lo, hi): ([f32; 3], [f32; 3])) -> bool {
    dot(p.0, std::array::from_fn(|k| if p.0[k] > 0.0 { lo[k] } else { hi[k] })) + p.1 <= 0.0
}

fn crossed(planes: &[Plane], b: ([f32; 3], [f32; 3])) -> Vec<Plane> {
    planes.iter().filter(|p| crosses(p, b)).copied().collect()
}

/// 14228db70: a box cut to `bounds` and to the box around its corners inside the planes of `side` and the first crossings of the
/// edges of those outside.
fn cut(side: &[&Plane], (blo, bhi): ([f32; 3], [f32; 3]), lo: [f32; 3], hi: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let dist = |(n, d): &Plane, p: [f32; 3]| dot(*n, p) + d;
    let (lo, hi): ([f32; 3], [f32; 3]) =
        (std::array::from_fn(|k| lo[k].max(blo[k])), std::array::from_fn(|k| hi[k].min(bhi[k])));
    let corner = |i: usize| -> [f32; 3] { std::array::from_fn(|k| if i >> k & 1 == 1 { hi[k] } else { lo[k] }) };
    let (mut rlo, mut rhi) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut take = |p: [f32; 3]| {
        for k in 0..3 {
            rlo[k] = rlo[k].min(p[k]);
            rhi[k] = rhi[k].max(p[k]);
        }
    };
    for i in 0..8 {
        let p = corner(i);
        if side.iter().all(|pl| dist(pl, p) >= -0.001) {
            take(p);
            continue;
        }
        for k in 0..3 {
            let q = corner(i ^ 1 << k);
            let t = side.iter().fold(1.0f32, |t, pl| {
                let (dp, dq) = (dist(pl, p), dist(pl, q));
                if dp <= 0.0 && dq > 0.0 { t.min(rcp(dq - dp) * dq) } else { t }
            });
            if t < 1.0 {
                take(std::array::from_fn(|k| (p[k] - q[k]) * t + q[k]));
            }
        }
    }
    if (0..3).any(|k| rhi[k] < rlo[k]) { (lo, hi) } else { (rlo, rhi) }
}

/// NDC (x0, y0, x1, y1) of a box's clip-space corners. With a corner behind the eye each corner contributes its outcode
/// border (or x/w where inside) instead of its projection.
fn ndc_rect(c: &[[f32; 4]; 8]) -> [f32; 4] {
    let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    if c.iter().any(|p| p[3] < 0.0) {
        for p in c {
            let w = p[3];
            let q = rcp(w);
            for k in 0..2 {
                let v = p[k];
                let inside = -w < v && v < w;
                let max = if v < w { if inside { v * q } else { -1.0 } } else { 1.0 };
                let min = if -w < v { if inside { v * q } else { 1.0 } } else { -1.0 };
                r[k] = r[k].min(min);
                r[k + 2] = r[k + 2].max(max);
            }
        }
    } else {
        for p in c {
            let q = rcp(if p[3] == 0.0 { 1.0 } else { p[3] });
            for k in 0..2 {
                r[k] = r[k].min(p[k] * q);
                r[k + 2] = r[k + 2].max(p[k] * q);
            }
        }
    }
    r
}

/// The order in which the game adds a portal box's edges for its side `code`: those in the face plane, then its normal.
fn face_axes(code: u32) -> [usize; 3] {
    let a = (code >> 1) as usize;
    let (b, c) = ((a + 1) % 3, (a + 2) % 3);
    if code & 1 == 0 { [c, b, a] } else { [b, c, a] }
}

/// The game's reciprocal: `rcpps` without refinement, about 12 bits, its low bits up to the CPU.
fn rcp(v: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ss, _mm_set_ss};
        // SAFETY: SSE is part of x86-64
        unsafe { _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(v))) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        1.0 / v
    }
}

/// 1422a0618: [`rcp`] and a Newton step, up to a quantum off the quotient over a block.
fn inverse(v: f32) -> f32 {
    let v = if v == 0.0 { 1.0 } else { v };
    let r = rcp(v);
    r + r - v * r * r
}

/// cvttss2si: truncates, out of range or NaN gives i32::MIN.
fn cvtt(v: f32) -> i32 {
    if (-2147483648.0..2147483648.0).contains(&v) { v as i32 } else { i32::MIN }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn det(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    dot(cross(a, b), c)
}

pub fn dist(p: [f32; 3], lo: [f32; 3], hi: [f32; 3]) -> f32 {
    (0..3).map(|k| (p[k].clamp(lo[k], hi[k]) - p[k]).powi(2)).sum::<f32>().sqrt()
}

pub fn holds(r: &uvd::Aabb, p: [f32; 3]) -> bool {
    (0..3).all(|k| r.min[k] <= p[k] && p[k] <= r.max[k])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_no_tome_lists_is_held_against_the_farthest_depth_it_touches() {
        let v = View::shaped([0.0; 3], 0.0, 0.0, 90.0, 1.0, 100_000.0);
        let at = v.clip([0.0, 500.0, 0.0]);
        let mut depth = vec![at[2] / at[3]; (GRID * GRID) as usize];
        let hidden = |depth: &[f32], at: [f32; 3], r: f32| against_depth(&v, depth, at.map(|x| x - r), at.map(|x| x + r)).is_some_and(|(_, near, most)| near > most);
        assert!(!hidden(&depth, [0.0, 505.0, 0.0], 10.0));
        assert!(hidden(&depth, [0.0, 515.0, 0.0], 10.0));
        // one square of those it covers is enough
        depth[(32 * GRID + 32) as usize] = 1.0;
        assert!(!hidden(&depth, [0.0, 5000.0, 0.0], 10.0));
        assert!(hidden(&depth, [2500.0, 5000.0, 0.0], 10.0));
        // around the eye, and out past the side of the view
        assert!(against_depth(&v, &depth, [-10.0; 3], [10.0; 3]).is_none());
        assert!(!hidden(&depth, [505.0, 490.0, 0.0], 40.0));
        assert!(hidden(&depth, [605.0, 590.0, 0.0], 40.0));
    }
}
