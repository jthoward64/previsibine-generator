// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks portals against what sampled eyes see, and opens the voxel faces that hide something.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::cells::{Partition, Portal};
use crate::gpu::{Follow, Gpu, Opened, Walls};
use crate::sight::{NONE, Sight};
use crate::voxel::Grid;

/// Voxels between a closed face and a surface for which the cell before the face lists it instead of opening the face.
const REACH: f32 = 4.0;

/// The face between a voxel and the next one up along an axis.
pub type Face = (u8, [u32; 3]);

/// A box of voxels, low corner then high, both inside.
pub type Crossed = ([u32; 3], [u32; 3]);

/// What a ray cannot cross: voxel faces with no portal over them, and the solid cells between those.
#[derive(Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Blocked {
    faces: Vec<Face>,
    /// A voxel of the cell before each of `faces`.
    before: Vec<[u32; 3]>,
    /// The voxels it crosses in solid cells, as a box per cell, and how many of `faces` come before each.
    solid: Vec<(usize, Crossed)>,
    /// A voxel of the cell it ends in, when that does not list the target.
    unlisted: Option<[u32; 3]>,
}

impl Blocked {
    fn cost(&self) -> (usize, bool) {
        (self.faces.len(), self.unlisted.is_some())
    }
}

/// As [`crate::gpu::Gpu::walk`]'s shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Door {
    lo: [f32; 2],
    hi: [f32; 2],
    to: u32,
    /// Index of the portal, in order over all cells.
    portal: u32,
}

/// The part of a portal an exit through it needs, in world space along its axes.
pub type Rect = ([f32; 2], [f32; 2]);

/// The portals as rays cross them: world rects per cell, grown as they are written.
struct Graph<'a> {
    grid: &'a Grid,
    cells: &'a Partition,
    /// By cell, axis and whether they lead up.
    doors: Vec<Door>,
    /// Where each cell's six sides start in `doors`.
    sides: Vec<u32>,
    /// World boxes of the cells, low corners first.
    boxes: Vec<[[f32; 3]; 2]>,
    /// Cell by target bits.
    lists: Vec<u64>,
    words: usize,
    targets: usize,
    /// The partition's tree, as [`crate::cells::Node::flat`] has it.
    tree: Vec<[u32; 3]>,
}

fn side(cell: usize, axis: usize, up: bool) -> usize {
    6 * cell + 2 * axis + usize::from(up)
}

/// An eye still to check.
pub struct Check {
    eye: usize,
    /// The targets it lost, sorted; None for all it sees.
    targets: Option<Vec<u32>>,
}

impl Check {
    pub fn all(eyes: usize) -> Vec<Self> {
        (0..eyes).map(|eye| Self { eye, targets: None }).collect()
    }
}

/// Where an eye saw a target its tome hid, and which way.
#[derive(Debug, Clone, Copy)]
pub struct Glimpse {
    pub at: [f32; 3],
    pub dir: [f32; 3],
    pub target: u32,
    /// Whether the tome hid it; the others are only of eyes told where to stand.
    pub lost: bool,
}

/// What a round of checks found.
#[derive(Debug, Default, Clone, Copy)]
pub struct Found {
    /// Eye and target pairs in view.
    pub pairs: usize,
    pub lost: usize,
    pub opened: usize,
    /// Targets added to cells.
    pub listed: usize,
    /// Boxes of solid cells that became open.
    pub cells: usize,
}

impl<'a> Graph<'a> {
    fn new(grid: &'a Grid, cells: &'a Partition, from: &[Vec<Portal>], used: &[[Option<Rect>; 2]], lists: &[Vec<u32>], targets: usize, grow: f32) -> Self {
        let mut doors = Vec::new();
        let mut sides = vec![0u32; 6 * cells.cells.len() + 1];
        for (i, p) in from.iter().flatten().enumerate() {
            let (u, v) = ((p.axis + 1) % 3, (p.axis + 2) % 3);
            let (lo, hi) = p.world(grid, &cells.cells[p.cells[0]].bounds, &cells.cells[p.cells[1]].bounds, [u, v], grow);
            for (a, b, up) in [(p.cells[0], p.cells[1], true), (p.cells[1], p.cells[0], false)] {
                let Some((lo, hi)) = used.get(i).map_or(Some((lo, hi)), |u| u[usize::from(up)]) else { continue };
                sides[side(a, p.axis, up) + 1] += 1;
                doors.push((side(a, p.axis, up), Door { lo, hi, to: b as u32, portal: i as u32 }));
            }
        }
        let mut start = 0;
        for s in &mut sides {
            start += *s;
            *s = start;
        }
        let mut next = sides.clone();
        let mut placed = vec![Door { lo: [0.0; 2], hi: [0.0; 2], to: 0, portal: 0 }; doors.len()];
        for (s, d) in doors {
            placed[next[s] as usize] = d;
            next[s] += 1;
        }
        let doors = placed;
        let world = |c: [usize; 3]| std::array::from_fn(|k| grid.origin[k] + c[k] as f32 * grid.size);
        let boxes = cells.cells.iter().map(|c| [world(c.bounds.lo), world(c.bounds.hi)]).collect();
        let words = targets.div_ceil(64);
        let mut bits = vec![0u64; words * lists.len()];
        for (c, l) in lists.iter().enumerate() {
            for &t in l {
                bits[c * words + t as usize / 64] |= 1 << (t % 64);
            }
        }
        Self { grid, cells, doors, sides, boxes, lists: bits, words, targets, tree: cells.root.flat() }
    }

    /// The cell holding voxel `v`.
    fn cell_at(&self, v: [usize; 3]) -> usize {
        let mut i = 0;
        loop {
            let [axis, at, first] = self.tree[i];
            if axis == 3 {
                return at as usize;
            }
            i = first as usize + usize::from(v[axis as usize] >= at as usize);
        }
    }

    fn walls(&self) -> Walls<'_> {
        Walls { boxes: &self.boxes, sides: &self.sides, doors: &self.doors }
    }

    fn lists(&self, cell: usize, target: u32) -> bool {
        self.lists[cell * self.words + target as usize / 64] >> (target % 64) & 1 != 0
    }

    /// Where a ray in `cell` leaves it: the distance, the axis and the point on the face's other two.
    fn exit(&self, cell: usize, eye: [f32; 3], d: [f32; 3]) -> (f32, usize, [f32; 2]) {
        let b = &self.boxes[cell];
        let (mut t, mut k) = (f32::INFINITY, 0);
        for a in 0..3 {
            if d[a] != 0.0 {
                let s = (b[usize::from(d[a] > 0.0)][a] - eye[a]) / d[a];
                if s < t {
                    (t, k) = (s, a);
                }
            }
        }
        (t, k, [(k + 1) % 3, (k + 2) % 3].map(|a| eye[a] + d[a] * t))
    }

    fn door(&self, cell: usize, k: usize, up: bool, x: [f32; 2]) -> Option<&Door> {
        let i = side(cell, k, up);
        let doors = &self.doors[self.sides[i] as usize..self.sides[i + 1] as usize];
        doors.iter().find(|q| (0..2).all(|i| q.lo[i] <= x[i] && x[i] <= q.hi[i]))
    }

    /// The open cell an eye is in.
    fn start(&self, eye: [f32; 3]) -> Option<usize> {
        let p: [f32; 3] = std::array::from_fn(|k| (eye[k] - self.grid.origin[k]) / self.grid.size);
        if (0..3).any(|k| p[k] < 0.0 || p[k] >= self.grid.dims[k] as f32) {
            return None;
        }
        let c = self.cell_at(p.map(|c| c as usize));
        (!self.cells.cells[c].solid).then_some(c)
    }

    /// Follows a ray from cell `cell` until it is in a cell listing `target` or `end` away; what blocks it.
    fn follow(&self, mut cell: usize, eye: [f32; 3], d: [f32; 3], end: f32, target: u32, out: &mut Blocked) {
        out.faces.clear();
        out.before.clear();
        out.solid.clear();
        out.unlisted = None;
        let g = self.grid;
        // how far along the ray the cell was entered
        let mut entered = 0.0f32;
        loop {
            if self.lists(cell, target) {
                return;
            }
            let b = &self.cells.cells[cell].bounds;
            let (t, k, x) = self.exit(cell, eye, d);
            let voxel = |t: f32| -> [u32; 3] {
                std::array::from_fn(|a| (((eye[a] + d[a] * t - g.origin[a]) / g.size).max(0.0) as usize).clamp(b.lo[a], b.hi[a] - 1) as u32)
            };
            if self.cells.cells[cell].solid {
                let (p, q) = (voxel(entered), voxel(t.min(end)));
                out.solid.push((out.faces.len(), (std::array::from_fn(|a| p[a].min(q[a])), std::array::from_fn(|a| p[a].max(q[a])))));
            }
            if t >= end {
                out.unlisted = Some(voxel(end));
                return;
            }
            let up = d[k] > 0.0;
            if up && b.hi[k] >= g.dims[k] || !up && b.lo[k] == 0 {
                return;
            }
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            if let Some(q) = self.door(cell, k, up, x) {
                cell = q.to as usize;
                entered = t;
                continue;
            }
            // a surface just past a closed face is seen from this side of it
            if out.faces.is_empty() && end - t <= REACH * g.size {
                out.unlisted = Some(voxel(t));
                return;
            }
            let mut w = [0usize; 3];
            for (i, a) in [u, v].into_iter().enumerate() {
                let c = ((x[i] - g.origin[a]) / g.size).max(0.0) as usize;
                w[a] = c.clamp(b.lo[a], b.hi[a] - 1);
            }
            w[k] = if up { b.hi[k] } else { b.lo[k] - 1 };
            out.before.push(voxel(t));
            cell = self.cell_at(w);
            entered = t;
            if !up {
                out.faces.push((k as u8, w.map(|c| c as u32)));
            } else {
                w[k] -= 1;
                out.faces.push((k as u8, w.map(|c| c as u32)));
            }
        }
    }
}

/// When a closed face opens: once `pairs` eye and target pairs need it, or one whose eye is within `near` of it.
#[derive(Debug, Clone, Copy)]
pub struct Need {
    pub pairs: usize,
    pub near: f32,
    /// How many voxels of the tome's sides count as one target for the rays that leave by them; 0 for none.
    pub outward: usize,
    /// An eye's pairs count as this many over the eyes in its cell, when that is more than one.
    pub few: usize,
    /// How many pairs one counts as whose eye is in a solid voxel, at least; 0 for one.
    pub rock: usize,
    /// How near its eye a face is for a pair to count as more than one.
    pub reach: f32,
}

/// [`Gpu::check`] of `rows` on `graph`, with faces opened as `need` says.
fn ask(graph: &Graph, sight: &Sight, rows: &[[u32; 4]], filters: &[u32], need: Need, gpu: &Gpu) -> (Vec<u32>, Vec<[u32; 4]>, Opened) {
    let grid = graph.grid;
    let boxes: Vec<[u32; 6]> = graph
        .cells
        .cells
        .iter()
        .map(|c| {
            let [lo, hi] = [c.bounds.lo, c.bounds.hi].map(|v| v.map(|v| v as u32));
            [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
        })
        .collect();
    let solid = graph.cells.cells.chunks(32).map(|c| c.iter().enumerate().fold(0u32, |w, (i, c)| w | u32::from(c.solid) << i)).collect::<Vec<_>>();
    let first = if need.outward > 0 { graph.targets as u32 } else { NONE };
    let follow = Follow {
        lists: &graph.lists,
        words: graph.words,
        cells: &boxes,
        tree: &graph.tree,
        dims: grid.dims.map(|d| d as u32),
        grid: [grid.origin[0], grid.origin[1], grid.origin[2], grid.size, REACH, need.near, f32::from_bits(first), f32::from_bits(need.outward as u32), need.reach],
        solid: &solid,
        need: need.pairs as u32,
    };
    gpu.check(&graph.walls(), &follow, sight, rows, filters)
}

/// Opens in `cells` what hides a target from an eye that sees it, by the ray that needs the least opened, and
/// lists the target where that ray ends. A face `need` leaves closed stays so, and
/// their targets are listed in the cell before it. Leaves in `checks` what is worth another look: what was lost, and
/// eyes in solid cells, which may have been opened. The portals `from` are stale afterwards when anything was opened.
/// Also returns what was lost, by the ray that needed the least opened.
#[allow(clippy::too_many_arguments)] // all of the build's state
pub fn repair(
    grid: &Grid,
    cells: &mut Partition,
    from: &[Vec<Portal>],
    lists: &mut Vec<Vec<u32>>,
    sight: &Sight,
    checks: &mut Vec<Check>,
    targets: usize,
    grow: f32,
    need: Need,
    gpu: &Gpu,
) -> (Found, Vec<Glimpse>) {
    let graph = Graph::new(grid, cells, from, &[], lists, targets, grow);
    let starts: Vec<Option<usize>> = checks.par_iter().map(|c| graph.start(sight.eyes[c.eye].at)).collect();
    // what each check's pairs count as, over its start cell
    let mut crowd = vec![0usize; if need.few > 0 { cells.cells.len() } else { 0 }];
    if need.few > 0 {
        let all: Vec<Option<usize>> = sight.eyes.par_iter().map(|e| graph.start(e.at)).collect();
        all.into_iter().flatten().for_each(|c| crowd[c] += 1);
    }
    let weigh = |eye: usize, start: usize| -> u32 {
        let few = crowd.get(start).map_or(1, |n| need.few.div_ceil((*n).max(1)));
        let rock = if need.rock > 0 && grid.at(sight.eyes[eye].at).is_some_and(|v| grid.get(v)) { need.rock } else { 1 };
        few.max(rock).clamp(1, need.pairs.clamp(1, 255)) as u32
    };
    assert!(cells.cells.len() < 1 << 24, "a check's start cell has 24 bits");
    let mut filters = Vec::new();
    let (asked, rows): (Vec<usize>, Vec<[u32; 4]>) = checks
        .iter()
        .zip(&starts)
        .enumerate()
        .filter_map(|(i, (c, s))| {
            let [lo, hi] = match &c.targets {
                None => [NONE, 0],
                Some(l) => {
                    let lo = filters.len() as u32;
                    filters.extend(l);
                    [lo, filters.len() as u32]
                }
            };
            Some((i, [c.eye as u32, (*s)? as u32 | weigh(c.eye, (*s)?) << 24, lo, hi]))
        })
        .unzip();
    let (ns, lost, opened) = ask(&graph, sight, &rows, &filters, need, gpu);
    // past the tome's own are its sides
    let own = |t: u32| (t as usize) < targets;
    let glimpses = lost
        .par_iter()
        .filter(|l| own(l[1]))
        .map(|&[c, target, _, dir]| {
            Glimpse { at: sight.eyes[checks[asked[c as usize]].eye].at, dir: crate::sight::unpack_dir(dir), target, lost: true }
        })
        .collect();
    let mut found = Found { lost: lost.len(), pairs: ns.iter().map(|&n| n as usize).sum(), ..Found::default() };
    // both by check
    let mut lost = lost.chunk_by(|a, b| a[0] == b[0]).peekable();
    let mut asked = asked.iter().enumerate().peekable();
    let mut i = 0;
    checks.retain_mut(|c| {
        i += 1;
        let Some((row, _)) = asked.next_if(|&(_, &c)| c == i - 1) else { return true };
        let Some(mine) = lost.next_if(|l| l[0][0] as usize == row) else { return false };
        c.targets = Some(mine.iter().map(|l| l[1]).collect());
        true
    });
    let [dx, dy, dz] = grid.dims.map(|d| d as u32);
    let voxel = |i: u32| [i % dx, i / dx % dy, i / dx / dy];
    let mut faces: Vec<Face> = opened.faces.par_iter().map(|&f| ((f / (dx * dy * dz)) as u8, voxel(f % (dx * dy * dz)))).collect();
    faces.par_sort_unstable();
    let mut solid: Vec<Crossed> = opened.crossed.par_iter().map(|b| ([b[0], b[1], b[2]], [b[3], b[4], b[5]])).collect();
    solid.par_sort_unstable();
    solid.dedup();
    found.opened = faces.len();
    found.cells = solid.len();
    cells.open(faces, solid);
    lists.resize(cells.cells.len(), Vec::new());
    let mut added: Vec<(usize, u32)> = opened.listings.par_iter().filter(|l| own(l[1])).map(|&[v, t]| (cells.cell_at(voxel(v).map(|c| c as usize)), t)).collect();
    added.par_sort_unstable();
    added.dedup();
    found.listed = added.len();
    for (c, t) in added {
        lists[c].push(t);
    }
    (found, glimpses)
}

/// Per cell, how many rays of the first `eyes` eyes looked from end at a surface in a solid voxel of it and yet leave it
/// by a door over a voxel farther on: the walk takes such a cell for empty.
pub fn crossed(grid: &Grid, cells: &Partition, from: &[Vec<Portal>], sight: &Sight, eyes: usize, gpu: &Gpu) -> Vec<u32> {
    use std::sync::atomic::{AtomicU32, Ordering};
    let graph = Graph::new(grid, cells, from, &[], &[], 0, 0.0);
    let per = sight.dirs.len();
    let seen = gpu.read_seen_rows(&sight.seen, eyes);
    let n: Vec<AtomicU32> = (0..cells.cells.len()).map(|_| AtomicU32::new(0)).collect();
    sight.eyes.par_iter().zip(&sight.rows).filter(|(_, row)| (**row as usize + 1) * sight.seen.per() <= seen.len()).for_each(|(e, &row)| {
        let Some(start) = graph.start(e.at) else { return };
        for (s, &d) in seen[row as usize * sight.seen.per()..][..per].iter().zip(&sight.dirs) {
            let (t, d) = (s.t.abs(), e.dir(d));
            // just past the surface
            let Some(v) = grid.at(std::array::from_fn(|k| e.at[k] + d[k] * (t + 1.0))).filter(|&v| t < crate::sight::FAR && grid.get(v)) else { continue };
            let end = graph.cell_at(v);
            let mut cell = start;
            loop {
                let (x, k, p) = graph.exit(cell, e.at, d);
                if x > t + 1.0 && cell != end {
                    break;
                }
                let Some(q) = graph.door(cell, k, d[k] > 0.0, p) else { break };
                if cell == end {
                    if x > t + grid.size {
                        n[cell].fetch_add(1, Ordering::Relaxed);
                    }
                    break;
                }
                cell = q.to as usize;
            }
        }
    });
    n.into_iter().map(AtomicU32::into_inner).collect()
}

/// What eyes that had no part in a build see and its tome hides.
#[derive(Debug, Default, Clone, Copy)]
pub struct Hidden {
    /// Eye and target pairs in view.
    pub pairs: usize,
    pub lost: usize,
    /// Rays that end on a target, and those on lost ones.
    pub rays: usize,
    pub lost_rays: usize,
}

/// Also what was lost, by the first ray on it, and with `all` what was not.
pub fn hidden(pv: &crate::previs::Previs, sight: &Sight, targets: usize, all: bool, gpu: &Gpu) -> (Hidden, Vec<Glimpse>) {
    let from = std::slice::from_ref(&pv.portals);
    let graph = Graph::new(&pv.grid, &pv.partition, from, &pv.used, &pv.lists, targets, pv.portal_grow);
    let seen = gpu.read_seen(&sight.seen);
    let per = sight.dirs.len();
    assert_eq!(per, sight.seen.per(), "eyes with rays of their own are for the build");
    let per_eye: Vec<(Hidden, Vec<Glimpse>)> = sight
        .eyes
        .par_iter()
        .zip(&sight.rows)
        .filter_map(|(from, &row)| {
            let seen = &seen[row as usize * per..][..per];
            let start = graph.start(from.at)?;
            let mut now = Blocked::default();
            // rays on each target, whether one gets there, and the first
            let mut by: HashMap<u32, (usize, bool, usize)> = HashMap::new();
            for (ray, (s, &d)) in seen.iter().zip(&sight.dirs).enumerate() {
                for (t, target) in [(s.t.abs(), s.target), (s.soft_t, s.soft)].into_iter().filter(|x| x.1 != NONE) {
                    let e = by.entry(target).or_insert((0, false, ray));
                    e.0 += 1;
                    if !e.1 {
                        graph.follow(start, from.at, from.dir(d), t, target, &mut now);
                        e.1 = now.cost() == (0, false);
                    }
                }
            }
            let lost = || by.values().filter(|e| !e.1).map(|e| e.0);
            let h = Hidden { pairs: by.len(), lost: lost().count(), rays: by.values().map(|e| e.0).sum(), lost_rays: lost().sum() };
            let missed = by.iter().filter(|(_, e)| all || !e.1).map(|(&target, e)| Glimpse { at: from.at, dir: from.dir(sight.dirs[e.2]), target, lost: !e.1 });
            Some((h, missed.collect()))
        })
        .collect();
    let mut out = (Hidden::default(), Vec::new());
    for (h, missed) in per_eye {
        out.0.pairs += h.pairs;
        out.0.lost += h.lost;
        out.0.rays += h.rays;
        out.0.lost_rays += h.lost_rays;
        out.1.extend(missed);
    }
    out
}

/// Rounds of [`reopen`].
const REOPENS: usize = 3;

/// Gives back the exits `used` closed that pairs of `sight` are lost behind: both ways as in `open`, for each portal
/// over a face that at least `need` eye and target pairs cross to their target on the ray that has the fewest closed
/// exits before it. Only pairs that are reached with every exit of `open` there count. With `list`, the targets of
/// the pairs still lost are then listed in the cell before the first exit that stays closed. Returns how many
/// portals got their exits back and how many listings were added.
#[allow(clippy::too_many_arguments)] // all of the build's state
pub fn reopen(
    grid: &Grid,
    cells: &Partition,
    from: &[Vec<Portal>],
    lists: &mut [Vec<u32>],
    sight: &Sight,
    used: &mut [[Option<Rect>; 2]],
    open: &[[Option<Rect>; 2]],
    targets: usize,
    grow: f32,
    faces: Need,
    need: usize,
    list: bool,
    gpu: &Gpu,
) -> (usize, usize) {
    // nothing is lost behind closed exits when none are
    if used == open {
        return (0, 0);
    }
    let portals: Vec<&Portal> = from.iter().flatten().collect();
    let [dx, dy, dz] = grid.dims.map(|d| d as u32);
    let voxel = |i: u32| [i % dx, i / dx % dy, i / dx / dy];
    let all = Graph::new(grid, cells, from, open, lists, targets, grow);
    let asked: Vec<[u32; 4]> =
        sight.eyes.par_iter().enumerate().filter_map(|(i, e)| Some([i as u32, all.start(e.at)? as u32, NONE, 0])).collect();
    // pairs lost with every exit there, by row and target
    let before: HashSet<[u32; 2]> = ask(&all, sight, &asked, &[], faces, gpu).1.iter().map(|l| [l[0], l[1]]).collect();
    drop(all);
    // what the pairs the closed exits of a graph lose need, with faces opened for `pairs` of them
    let behind = |graph: &Graph, pairs: usize| {
        // sorted by row
        let lost = ask(graph, sight, &asked, &[], faces, gpu).1;
        let lost: Vec<[u32; 2]> = lost.iter().map(|l| [l[0], l[1]]).filter(|l| !before.contains(l)).collect();
        let (mut only, mut filters) = (Vec::<[u32; 4]>::new(), Vec::new());
        for &[row, target] in &lost {
            let [eye, start, ..] = asked[row as usize];
            if only.last().is_none_or(|o| o[0] != eye) {
                only.push([eye, start, filters.len() as u32, filters.len() as u32]);
            }
            filters.push(target);
            only.last_mut().expect("pushed")[3] += 1;
        }
        (!only.is_empty()).then(|| ask(graph, sight, &only, &filters, Need { pairs, near: 0.0, ..faces }, gpu).2)
    };
    let mut back = 0;
    // what the last round opened, while no exit was given back since
    let mut last = None;
    for _ in 0..REOPENS {
        // by plane, the portals with an exit to give back
        let mut cut: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        for (i, p) in portals.iter().enumerate() {
            if used[i] != open[i] {
                cut.entry((p.axis, p.at)).or_default().push(i);
            }
        }
        let graph = Graph::new(grid, cells, from, used, lists, targets, grow);
        let Some(opened) = behind(&graph, need) else { return (back, 0) };
        let mut wanted: Vec<usize> = opened
            .faces
            .iter()
            .flat_map(|&f| {
                let (k, v) = ((f / (dx * dy * dz)) as usize, voxel(f % (dx * dy * dz)).map(|c| c as usize));
                let at = [v[(k + 1) % 3], v[(k + 2) % 3]];
                let portals = &portals;
                let over = move |i: &usize| (0..2).all(|a| (portals[*i].lo[a]..portals[*i].hi[a]).contains(&at[a]));
                cut.get(&(k, v[k] + 1)).into_iter().flatten().copied().filter(over)
            })
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.is_empty() {
            last = Some(opened);
            break;
        }
        for &i in &wanted {
            used[i] = open[i];
        }
        back += wanted.len();
    }
    if !list {
        return (back, 0);
    }
    // the faces `need` pairs cross are open by now or are no exit
    let Some(opened) = last.or_else(|| behind(&Graph::new(grid, cells, from, used, lists, targets, grow), need)) else { return (back, 0) };
    let mut added: Vec<(usize, u32)> = opened.listings.par_iter().map(|&[v, t]| (cells.cell_at(voxel(v).map(|c| c as usize)), t)).collect();
    added.par_sort_unstable();
    added.dedup();
    added.retain(|&(c, t)| (t as usize) < targets && !lists[c].contains(&t));
    for &(c, t) in &added {
        lists[c].push(t);
    }
    (back, added.len())
}

#[derive(Clone, Copy)]
struct Use {
    /// Rays aimed at it.
    aimed: u32,
    /// Rays through it, and their bounds.
    n: u32,
    lo: [f32; 2],
    hi: [f32; 2],
}

/// Units an exit is kept past its rays at least: an eye right at the face crosses a little outside them.
const EXIT_FLOOR: f32 = 2.0;

/// What each portal's exits need, in order over all of `from`, down the axis then up: the bounds of the rays of `sight`
/// that take it, grown for the gaps between them by at most `margin`; None when rays aim for it and none does, or fewer
/// than `keep` asks. A ray that ends within `listed` of a portal, the
/// distance cells list targets from, does not take it. An exit at most `few` rays aim for is kept whole: they say too
/// little. Beside them, the rays aimed at each exit and through it, and
/// the exits with every one a ray takes kept.
#[allow(clippy::type_complexity)] // three lists over the portals
#[allow(clippy::too_many_arguments)] // all of the build's state
pub fn used(grid: &Grid, cells: &Partition, from: &[Vec<Portal>], sight: &Sight, grow: f32, margin: f32, keep: Keep, few: u32, listed: f32, gpu: &Gpu) -> (Vec<[Option<Rect>; 2]>, Vec<[[u32; 2]; 2]>, Vec<[Option<Rect>; 2]>) {
    let graph = Graph::new(grid, cells, from, &[], &[], 0, grow);
    let portals = from.iter().map(Vec::len).sum::<usize>();
    let starts: Vec<Option<u32>> = sight.eyes.par_iter().map(|e| graph.start(e.at).map(|c| c as u32)).collect();
    let uses: Vec<Use> = gpu
        .walk(&graph.walls(), sight, &starts, 2 * portals, listed)
        .into_iter()
        .map(|(aimed, n, lo, hi)| Use { aimed, n, lo, hi })
        .collect();
    let rays = uses.chunks_exact(2).map(|u| [[u[0].aimed, u[0].n], [u[1].aimed, u[1].n]]).collect();
    (exits(grid, cells, from, grow, margin, keep, few, &uses), rays, exits(grid, cells, from, grow, margin, Keep { rays: 0, share: 0.0, sure: 0.0 }, few, &uses))
}

/// Which exits rays aim for stay: those `rays` of them pass, or `share` of those aimed, or that may well have as much with
/// more rays: `sure` is how many standard errors under it closes one.
#[derive(Clone, Copy)]
pub struct Keep {
    pub rays: u32,
    pub share: f32,
    pub sure: f32,
}

fn kept(u: &Use, keep: Keep) -> bool {
    // the top of Wilson's interval
    let (n, z) = (u.aimed as f32, keep.sure);
    let p = u.n as f32 / n.max(1.0);
    let most = (p + z * z / (2.0 * n) + z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt()) / (1.0 + z * z / n);
    u.n > 0 && (u.n >= keep.rays || u.n as f32 >= keep.share * n || z > 0.0 && most >= keep.share)
}

/// Per door slot, the rays of its whole opening: of the portals on its plane that touch one another.
fn pooled(cells: &Partition, from: &[Vec<Portal>], uses: &[Use]) -> Vec<Use> {
    let mode = std::env::var("PVB_X_GROUP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let portals: Vec<&Portal> = from.iter().flatten().collect();
    let mut planes: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    for (i, p) in portals.iter().enumerate() {
        planes.entry((p.axis, p.at)).or_default().push(i);
    }
    let sealed = |i: usize| portals[i].cells.iter().any(|&c| cells.cells[c].sealed);
    let mut name: Vec<usize> = (0..uses.len()).collect();
    fn find(name: &mut [usize], mut c: usize) -> usize {
        while name[c] != c {
            name[c] = name[name[c]];
            c = name[c];
        }
        c
    }
    for mut on in planes.into_values().filter(|_| mode > 0) {
        on.sort_unstable_by_key(|&i| (portals[i].lo[0], i));
        for (n, &i) in on.iter().enumerate() {
            let a = portals[i];
            for &j in on[n + 1..].iter().take_while(|&&j| portals[j].lo[0] <= a.hi[0]) {
                let b = portals[j];
                let over: [isize; 2] = std::array::from_fn(|k| a.hi[k].min(b.hi[k]) as isize - a.lo[k].max(b.lo[k]) as isize);
                if over[0] < 0 || over[1] < 0 || over[0] + over[1] == 0 || mode == 3 && !(sealed(i) && sealed(j)) {
                    continue;
                }
                for slot in 0..2 {
                    // an exit down leaves the cell on the high side
                    if mode == 1 && a.cells[1 - slot] != b.cells[1 - slot] {
                        continue;
                    }
                    let (x, y) = (find(&mut name, 2 * i + slot), find(&mut name, 2 * j + slot));
                    name[x.max(y)] = x.min(y);
                }
            }
        }
    }
    let mut sum = vec![[0u32; 2]; uses.len()];
    for (s, u) in uses.iter().enumerate() {
        let at = &mut sum[find(&mut name, s)];
        *at = [at[0] + u.aimed, at[1] + u.n];
    }
    (0..uses.len()).map(|s| sum[find(&mut name, s)]).map(|[aimed, n]| Use { aimed, n, lo: [0.0; 2], hi: [0.0; 2] }).collect()
}

/// [`used`] from what the rays did at each door slot.
fn exits(grid: &Grid, cells: &Partition, from: &[Vec<Portal>], grow: f32, margin: f32, keep: Keep, few: u32, uses: &[Use]) -> Vec<[Option<Rect>; 2]> {
    let pooled = pooled(cells, from, uses);
    from.iter()
        .flatten()
        .enumerate()
        .map(|(i, p)| {
            let (u, v) = ((p.axis + 1) % 3, (p.axis + 2) % 3);
            let (lo, hi) = p.world(grid, &cells.cells[p.cells[0]].bounds, &cells.cells[p.cells[1]].bounds, [u, v], grow);
            [1, 0].map(|side| {
                // an exit down leaves the cell on the high side
                let u = &uses[2 * i + 1 - side];
                if u.aimed <= few {
                    return Some((lo, hi));
                }
                // n rays across a width leave gaps of about width / n at its ends
                let gap = |i: usize| (4.0 * (hi[i] - lo[i]) / u.n as f32).clamp(EXIT_FLOOR.min(margin), margin);
                (u.n > 0 && kept(&pooled[2 * i + 1 - side], keep)).then(|| {
                    (std::array::from_fn(|i| lo[i].max(u.lo[i] - gap(i))), std::array::from_fn(|i| hi[i].min(u.hi[i] + gap(i))))
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_stays_for_many_rays_or_most_of_those_aimed() {
        let u = |aimed, n| Use { aimed, n, lo: [0.0; 2], hi: [0.0; 2] };
        let keep = Keep { rays: 30, share: 0.5, sure: 0.0 };
        assert!(!kept(&u(100, 0), keep));
        assert!(!kept(&u(100, 5), keep), "a crack few of many get through");
        assert!(kept(&u(8, 5), keep), "an opening few look at");
        assert!(kept(&u(1000, 30), keep));
        assert!(kept(&u(100, 1), Keep { rays: 1, share: 2.0, sure: 0.0 }), "every exit a ray takes");
        let sure = Keep { rays: 800, share: 0.95, sure: 2.0 };
        assert!(kept(&u(49, 46), sure), "46 of 49 may be 95 of 100");
        assert!(!kept(&u(490, 440), sure));
    }

    #[test]
    fn a_way_out_of_the_tome_opens_only_when_asked_after() {
        use crate::cells::{PortalMemo, SolidSum, VBox};
        use crate::sight::{Eye, Geometry};
        let gpu = Gpu::new().unwrap();
        // solid voxels across the way that no triangle is behind
        let grid = Grid::new([0.0; 3], [1024.0, 128.0, 128.0], 32.0);
        (0..16).for_each(|i| grid.set([20, i % 4, i / 4]));
        let mut built = Partition::build(&SolidSum::new(&grid), VBox { lo: [0; 3], hi: grid.dims }, 0, None);
        let first = built.cell_at([0; 3]);
        assert!(built.halve(first));
        let from = built.portals_memo(&grid, &mut PortalMemo::default(), None);
        let scene = gpu.scene(&Geometry::default());
        let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let eyes: Vec<Eye> = (0..4).map(|i| Eye { at: [16.0 + i as f32, 48.0, 48.0], pad: 0.0, turn: id }).collect();
        let (dirs, rows) = (vec![[1.0, 0.0, 0.0, 0.0]], (0..4).collect::<Vec<u32>>());
        let (seen, kept) = (scene.look(&eyes, &dirs, 0).0, scene.keep(&eyes, &rows, &dirs, 0));
        let sight = Sight { eyes, dirs, rows, seen, kept };
        for (outward, pairs, lost, opened) in [(0, 1, 0, false), (8, 4, 4, true), (8, 5, 4, false)] {
            let (mut cells, mut lists) = (built.clone(), vec![Vec::new(); built.cells.len()]);
            let need = Need { pairs, near: 0.0, outward, few: 0, rock: 0, reach: 0.0 };
            let found = repair(&grid, &mut cells, &from, &mut lists, &sight, &mut Check::all(4), 0, 0.0, need, &gpu).0;
            assert_eq!((found.lost, found.opened > 0, found.listed), (lost, opened, 0), "{outward} {pairs}");
            let from = cells.portals_memo(&grid, &mut PortalMemo::default(), None);
            let again = repair(&grid, &mut cells, &from, &mut lists, &sight, &mut Check::all(4), 0, 0.0, need, &gpu).0;
            assert_eq!(again.lost, if opened { 0 } else { lost });
            assert!(lists.iter().all(Vec::is_empty));
        }
    }

    #[test]
    fn pairs_of_few_eyes_or_eyes_in_rock_open_a_face_near_them() {
        use crate::cells::{PortalMemo, SolidSum, VBox};
        use crate::sight::{Eye, Geometry};
        let gpu = Gpu::new().unwrap();
        // two eyes, in solid voxels or not, before solid ones across the way that no triangle is behind
        let build = |rock: bool| {
            let grid = Grid::new([0.0; 3], [1024.0, 128.0, 128.0], 32.0);
            (0..16).for_each(|i| grid.set([20, i % 4, i / 4]));
            if rock {
                grid.set([0, 1, 1]);
            }
            let mut cells = Partition::build(&SolidSum::new(&grid), VBox { lo: [0; 3], hi: grid.dims }, 1, None);
            let first = cells.cell_at([0; 3]);
            assert!(cells.halve(first));
            let from = cells.portals_memo(&grid, &mut PortalMemo::default(), None);
            (grid, cells, from)
        };
        let scene = gpu.scene(&Geometry::default());
        let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let eyes: Vec<Eye> = (0..2).map(|i| Eye { at: [16.0 + i as f32, 48.0, 48.0], pad: 0.0, turn: id }).collect();
        let (dirs, rows) = (vec![[1.0, 0.0, 0.0, 0.0]], (0..2).collect::<Vec<u32>>());
        let (seen, kept) = (scene.look(&eyes, &dirs, 0).0, scene.keep(&eyes, &rows, &dirs, 0));
        let sight = Sight { eyes, dirs, rows, seen, kept };
        let far = f32::INFINITY;
        for (in_rock, few, rock, reach, opened) in
            [(false, 0, 0, far, false), (false, 7, 0, far, false), (false, 8, 0, far, true), (false, 8, 0, 64.0, false), (false, 0, 4, far, false), (true, 0, 4, far, true)]
        {
            let (grid, mut cells, from) = build(in_rock);
            let mut lists = vec![Vec::new(); cells.cells.len()];
            let need = Need { pairs: if few == 7 { 9 } else { 8 }, near: 0.0, outward: 8, few, rock, reach };
            let found = repair(&grid, &mut cells, &from, &mut lists, &sight, &mut Check::all(2), 0, 0.0, need, &gpu).0;
            assert_eq!(found.opened > 0, opened, "{in_rock} {few} {rock} {reach}");
        }
    }

    #[test]
    fn a_closed_exit_comes_back_when_enough_pairs_need_it() {
        let mut gpu = Gpu::new().unwrap();
        // all rays in one buffer, then as few as may be
        for window in [gpu.window, 16 * size_of::<crate::sight::Seen>()] {
            gpu.window = window;
            closed_exit(&gpu);
        }
    }

    fn closed_exit(gpu: &Gpu) {
        use crate::cells::{PortalMemo, SolidSum, VBox};
        use crate::sight::{Eye, Geometry, Surfaces};
        // four cells along x, and a wall that only the last lists, farther in than a cell before would list it from
        let grid = Grid::new([0.0; 3], [1024.0, 128.0, 128.0], 32.0);
        let mut cells = Partition::build(&SolidSum::new(&grid), VBox { lo: [0; 3], hi: grid.dims }, 0, None);
        assert!(cells.halve(0) && cells.halve(0) && cells.halve(1));
        let from = cells.portals_memo(&grid, &mut PortalMemo::default(), None);
        let portals: Vec<&Portal> = from.iter().flatten().collect();
        assert_eq!(portals.len(), 3);
        let last = cells.cell_at([31, 0, 0]);
        let wall = [[1000.0, -1e3, -1e3], [1000.0, 0.0, 1e3], [1000.0, 1e3, -1e3]];
        let g = Geometry { opaque: Surfaces { tris: vec![wall], target: vec![0] }, fixed: vec![true], ..Geometry::default() };
        let scene = gpu.scene(&g);
        let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        let eyes: Vec<Eye> = (0..30).map(|i| Eye { at: [16.0 + i as f32, 64.0, 64.0], pad: 0.0, turn: id }).collect();
        let (dirs, rows) = (vec![[1.0, 0.0, 0.0, 0.0]], (0..30).collect::<Vec<u32>>());
        let (seen, kept) = (scene.look(&eyes, &dirs, 0).0, scene.keep(&eyes, &rows, &dirs, 0));
        let sight = Sight { eyes, dirs, rows, seen, kept };
        let lists: Vec<Vec<u32>> = (0..cells.cells.len()).map(|c| if c == last { vec![0] } else { vec![] }).collect();
        let rect = |p: &Portal| Some(p.world(&grid, &cells.cells[p.cells[0]].bounds, &cells.cells[p.cells[1]].bounds, [1, 2], 0.0));
        let open: Vec<[Option<Rect>; 2]> = portals.iter().map(|p| [rect(p); 2]).collect();
        // the way into the last cell is closed
        let closed: Vec<[Option<Rect>; 2]> = portals.iter().zip(&open).map(|(p, o)| if p.cells.contains(&last) { [None; 2] } else { *o }).collect();
        let mut used = closed.clone();
        let one = Need { pairs: 1, near: 0.0, outward: 0, few: 0, rock: 0, reach: 0.0 };
        let mut kept = lists.clone();
        assert_eq!(reopen(&grid, &cells, &from, &mut kept, &sight, &mut used, &open, 1, 0.0, one, 31, false, gpu), (0, 0));
        assert_eq!(used, closed, "30 pairs are under 31");
        assert_eq!(kept, lists);
        let mut listed = lists.clone();
        assert_eq!(reopen(&grid, &cells, &from, &mut listed, &sight, &mut used, &open, 1, 0.0, one, 31, true, gpu), (0, 1));
        assert_eq!(used, closed);
        let before = portals.iter().find(|p| p.cells.contains(&last)).map(|p| p.cells[usize::from(p.cells[0] == last)]).expect("a way in");
        assert_eq!(listed[before], [0], "listed before the closed exit");
        let mut lists = lists;
        assert_eq!(reopen(&grid, &cells, &from, &mut lists, &sight, &mut used, &open, 1, 0.0, one, 30, true, gpu), (1, 0));
        assert_eq!(used, open);
    }
}
