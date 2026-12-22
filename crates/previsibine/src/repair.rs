// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks portals against what sampled eyes see, and opens the voxel faces that hide something.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use rayon::prelude::*;

use crate::cells::{Partition, Portal};
use crate::sight::{NONE, Sight};
use crate::voxel::Grid;

/// The face between a voxel and the next one up along an axis.
pub type Face = (u8, [u32; 3]);

/// What a ray cannot cross: voxel faces with no portal over them, and the solid cells between those.
#[derive(Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Blocked {
    faces: Vec<Face>,
    solid: Vec<u32>,
    /// The cell it ends in, when that does not list the target.
    unlisted: Option<u32>,
}

impl Blocked {
    fn cost(&self) -> (usize, bool) {
        (self.faces.len(), self.unlisted.is_some())
    }
}

struct Door {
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
    /// [`crate::previs::Settings::reach`] in world units.
    reach: f32,
    /// [`crate::previs::Settings::near`].
    near: f32,
    /// [`crate::previs::Settings::hops`].
    hops: Option<usize>,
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

/// What a round of checks found.
#[derive(Debug, Default, Clone, Copy)]
pub struct Found {
    /// Eye and target pairs in view.
    pub pairs: usize,
    pub lost: usize,
    pub opened: usize,
    /// Targets added to cells.
    pub listed: usize,
    /// Solid cells that became open.
    pub cells: usize,
}

impl<'a> Graph<'a> {
    fn new(grid: &'a Grid, cells: &'a Partition, from: &[Vec<Portal>], used: &[[Option<Rect>; 2]], lists: &[Vec<u32>], targets: usize, grow: f32, reach: f32, near: f32, hops: Option<usize>) -> Self {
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
        doors.par_sort_by_key(|(s, _)| *s);
        let mut start = 0;
        for s in &mut sides {
            start += *s;
            *s = start;
        }
        let doors = doors.into_iter().map(|(_, d)| d).collect();
        let world = |c: [usize; 3]| std::array::from_fn(|k| grid.origin[k] + c[k] as f32 * grid.size);
        let boxes = cells.cells.iter().map(|c| [world(c.bounds.lo), world(c.bounds.hi)]).collect();
        let words = targets.div_ceil(64);
        let mut bits = vec![0u64; words * lists.len()];
        for (c, l) in lists.iter().enumerate() {
            for &t in l {
                bits[c * words + t as usize / 64] |= 1 << (t % 64);
            }
        }
        Self { grid, cells, doors, sides, boxes, lists: bits, words, reach: reach * grid.size, near, hops }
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

    /// Whether portals lead from cell `a` to cell `b` in at most `hops` steps.
    fn within(&self, a: usize, b: usize, hops: usize, memo: &mut HashMap<(u32, u32), bool>) -> bool {
        if a == b {
            return true;
        }
        *memo.entry((a as u32, b as u32)).or_insert_with(|| {
            let mut met = vec![a as u32];
            let mut from = 0;
            for _ in 0..hops {
                let to = met.len();
                for i in from..to {
                    let c = met[i] as usize;
                    for d in &self.doors[self.sides[6 * c] as usize..self.sides[6 * c + 6] as usize] {
                        if d.to as usize == b {
                            return true;
                        }
                        if !met.contains(&d.to) {
                            met.push(d.to);
                        }
                    }
                }
                from = to;
            }
            false
        })
    }

    /// The open cell an eye is in.
    fn start(&self, eye: [f32; 3]) -> Option<usize> {
        let p: [f32; 3] = std::array::from_fn(|k| (eye[k] - self.grid.origin[k]) / self.grid.size);
        if (0..3).any(|k| p[k] < 0.0 || p[k] >= self.grid.dims[k] as f32) {
            return None;
        }
        let c = self.cells.cell_at(p.map(|c| c as usize));
        (!self.cells.cells[c].solid).then_some(c)
    }

    /// Follows a ray from cell `cell` until it is in a cell listing `target` or `end` away; what blocks it.
    fn follow(
        &self,
        mut cell: usize,
        eye: [f32; 3],
        d: [f32; 3],
        end: f32,
        target: u32,
        out: &mut Blocked,
        memo: &mut HashMap<(u32, u32), bool>,
    ) {
        out.faces.clear();
        out.solid.clear();
        out.unlisted = None;
        let g = self.grid;
        // the cell before the closed faces being crossed, and how much was blocked before them
        let mut before: Option<(usize, usize, usize)> = None;
        loop {
            if self.lists(cell, target) {
                return;
            }
            let b = &self.cells.cells[cell].bounds;
            let (t, k, x) = self.exit(cell, eye, d);
            if t >= end {
                out.unlisted = Some(cell as u32);
                if let (Some(_), Some((a, faces, solid))) = (self.hops, before) {
                    // the surface lies among the closed faces
                    out.faces.truncate(faces);
                    out.solid.truncate(solid);
                    out.unlisted = Some(a as u32);
                }
                return;
            }
            let up = d[k] > 0.0;
            if up && b.hi[k] >= g.dims[k] || !up && b.lo[k] == 0 {
                return;
            }
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            if let Some(q) = self.door(cell, k, up, x) {
                cell = q.to as usize;
                before = None;
                continue;
            }
            // a surface just past a closed face is seen from this side of it, as is one past a face far from the eye
            if out.faces.is_empty() && end - t <= self.reach || t >= self.near {
                out.unlisted = Some(cell as u32);
                return;
            }
            let (a, faces, solid) = *before.get_or_insert((cell, out.faces.len(), out.solid.len()));
            let mut w = [0usize; 3];
            for (i, a) in [u, v].into_iter().enumerate() {
                let c = ((x[i] - g.origin[a]) / g.size).floor().max(0.0) as usize;
                w[a] = c.clamp(b.lo[a], b.hi[a] - 1);
            }
            w[k] = if up { b.hi[k] } else { b.lo[k] - 1 };
            cell = self.cells.cell_at(w);
            if !up {
                out.faces.push((k as u8, w.map(|c| c as u32)));
            } else {
                w[k] -= 1;
                out.faces.push((k as u8, w.map(|c| c as u32)));
            }
            if self.cells.cells[cell].solid {
                out.solid.push(cell as u32);
            } else if let Some(hops) = self.hops {
                // back in the open: a way round that is short is opened, any other is a crack, seen from before it
                if !self.within(a, cell, hops, memo) {
                    out.faces.truncate(faces);
                    out.solid.truncate(solid);
                    out.unlisted = Some(a as u32);
                    return;
                }
                before = None;
            }
        }
    }
}

/// Opens in `cells` what hides a target from an eye that sees it, by the ray that needs the least opened, and
/// lists the target where that ray ends; with `every_ray` for each ray that sees it. Leaves in `checks` what is worth another
/// look: what was lost, and eyes in solid cells, which may have been opened. The portals `from` are stale afterwards
/// when anything was opened.
#[allow(clippy::too_many_arguments)] // all of the build's state
pub fn repair(
    grid: &Grid,
    cells: &mut Partition,
    from: &[Vec<Portal>],
    lists: &mut [Vec<u32>],
    sight: &Sight,
    checks: &mut Vec<Check>,
    targets: usize,
    grow: f32,
    reach: f32,
    near: f32,
    hops: Option<usize>,
    every_ray: bool,
) -> Found {
    let graph = Graph::new(grid, cells, from, &[], lists, targets, grow, reach, near, hops);
    let per = sight.dirs.len();
    let per_eye: Vec<Option<(usize, Vec<(u32, Blocked)>)>> = checks
        .par_iter()
        .map(|c| {
            let (from, seen) = (&sight.eyes[c.eye], &sight.seen[c.eye * per..][..per]);
            let eye = from.at;
            let start = graph.start(eye)?;
            let mut best: HashMap<u32, Blocked> = HashMap::new();
            let mut now = Blocked::default();
            let mut memo = HashMap::new();
            let mut each: Vec<(u32, Blocked)> = Vec::new();
            for (s, &d) in seen.iter().zip(&sight.dirs) {
                let dir = from.dir(d);
                for (t, target) in [(s.t.abs(), s.target), (s.soft_t, s.soft)] {
                    if target == NONE || c.targets.as_ref().is_some_and(|l| l.binary_search(&target).is_err()) {
                        continue;
                    }
                    if every_ray {
                        graph.follow(start, eye, dir, t, target, &mut now, &mut memo);
                        best.entry(target).or_default();
                        if now.cost() != (0, false) {
                            each.push((target, now.clone()));
                        }
                        continue;
                    }
                    if best.get(&target).is_some_and(|b| b.cost() == (0, false)) {
                        continue;
                    }
                    graph.follow(start, eye, dir, t, target, &mut now, &mut memo);
                    match best.get_mut(&target) {
                        None => {
                            best.insert(target, now.clone());
                        }
                        Some(b) if now.cost() < b.cost() => b.clone_from(&now),
                        Some(_) => {}
                    }
                }
            }
            let n = best.len();
            let mut lost: Vec<(u32, Blocked)> = if every_ray {
                each
            } else {
                best.into_iter().filter(|(_, b)| b.cost() != (0, false)).collect()
            };
            lost.sort_unstable();
            lost.dedup();
            Some((n, lost))
        })
        .collect();
    let mut results = per_eye.iter();
    checks.retain_mut(|c| {
        let Some((_, lost)) = results.next().expect("one per check") else { return true };
        let mut ts: Vec<u32> = lost.iter().map(|(t, _)| *t).collect();
        ts.dedup();
        c.targets = Some(ts);
        !lost.is_empty()
    });
    let mut found = Found::default();
    let mut faces = BTreeSet::new();
    let mut solid = BTreeSet::new();
    let mut added = BTreeSet::new();
    for (n, lost) in per_eye.into_iter().flatten() {
        found.pairs += n;
        found.lost += lost.len();
        for (target, b) in lost {
            faces.extend(b.faces);
            solid.extend(b.solid);
            added.extend(b.unlisted.map(|c| (c, target)));
        }
    }
    found.opened = faces.len();
    found.listed = added.len();
    for (c, t) in added {
        lists[c as usize].push(t);
    }
    found.cells = solid.len();
    cells.open(faces, solid);
    found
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

pub fn hidden(pv: &crate::previs::Previs, sight: &Sight, targets: usize, reach: f32, near: f32, hops: Option<usize>) -> Hidden {
    let from = std::slice::from_ref(&pv.portals);
    let graph = Graph::new(&pv.grid, &pv.partition, from, &pv.used, &pv.lists, targets, pv.portal_grow, reach, near, hops);
    sight
        .eyes
        .par_iter()
        .zip(sight.seen.par_chunks(sight.dirs.len()))
        .filter_map(|(from, seen)| {
            let start = graph.start(from.at)?;
            let mut now = Blocked::default();
            let mut memo = HashMap::new();
            // rays on each target, and whether one gets there
            let mut by: HashMap<u32, (usize, bool)> = HashMap::new();
            for (s, &d) in seen.iter().zip(&sight.dirs) {
                for (t, target) in [(s.t.abs(), s.target), (s.soft_t, s.soft)].into_iter().filter(|x| x.1 != NONE) {
                    let e = by.entry(target).or_default();
                    e.0 += 1;
                    if !e.1 {
                        graph.follow(start, from.at, from.dir(d), t, target, &mut now, &mut memo);
                        e.1 = now.cost() == (0, false);
                    }
                }
            }
            let lost = || by.values().filter(|e| !e.1).map(|e| e.0);
            Some(Hidden { pairs: by.len(), lost: lost().count(), rays: by.values().map(|e| e.0).sum(), lost_rays: lost().sum() })
        })
        .reduce(Hidden::default, |a, b| Hidden {
            pairs: a.pairs + b.pairs,
            lost: a.lost + b.lost,
            rays: a.rays + b.rays,
            lost_rays: a.lost_rays + b.lost_rays,
        })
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

/// What each portal's exits need, in order over all of `from`, down the axis then up: the bounds of the rays of `sight`
/// that take it, grown for the gaps between them; None when rays aim for it and none does.
pub fn used(grid: &Grid, cells: &Partition, from: &[Vec<Portal>], sight: &Sight, grow: f32, cap: f32) -> Vec<[Option<Rect>; 2]> {
    let graph = Graph::new(grid, cells, from, &[], &[], 0, grow, 0.0, f32::INFINITY, None);
    let portals = from.iter().map(Vec::len).sum::<usize>();
    let none = Use { aimed: 0, n: 0, lo: [f32::INFINITY; 2], hi: [f32::NEG_INFINITY; 2] };
    let threads: Vec<Mutex<Vec<Use>>> = (0..rayon::current_num_threads()).map(|_| Mutex::default()).collect();
    let per = sight.dirs.len();
    // eyes near each other take the same portals, which keeps each thread's in cache
    let mut eyes: Vec<(usize, usize)> =
        sight.eyes.iter().enumerate().filter_map(|(i, e)| Some((graph.start(e.at)?, i))).collect();
    eyes.sort_unstable();
    eyes.par_chunks(32).for_each(|eyes| {
            let mut uses = threads[rayon::current_thread_index().expect("in the pool")].lock().expect("no panics");
            uses.resize(2 * portals, none);
            for &(start, i) in eyes {
                let (from, seen) = (&sight.eyes[i], &sight.seen[i * per..][..per]);
                for (s, &d) in seen.iter().zip(&sight.dirs) {
                    let (dir, mut cell) = (from.dir(d), start);
                    loop {
                        let (t, k, x) = graph.exit(cell, from.at, dir);
                        let up = dir[k] > 0.0;
                        let Some(q) = graph.door(cell, k, up, x) else { break };
                        let u = &mut uses[2 * q.portal as usize + usize::from(up)];
                        u.aimed += 1;
                        if t >= s.t.abs() {
                            break;
                        }
                        u.n += 1;
                        for i in 0..2 {
                            u.lo[i] = u.lo[i].min(x[i]);
                            u.hi[i] = u.hi[i].max(x[i]);
                        }
                        cell = q.to as usize;
                    }
                }
            }
    });
    let threads: Vec<Vec<Use>> = threads.into_iter().map(|t| t.into_inner().expect("no panics")).collect();
    let uses: Vec<Use> = (0..2 * portals)
        .into_par_iter()
        .map(|i| {
            threads.iter().filter_map(|t| t.get(i)).fold(none, |a, b| Use {
                aimed: a.aimed + b.aimed,
                n: a.n + b.n,
                lo: std::array::from_fn(|k| a.lo[k].min(b.lo[k])),
                hi: std::array::from_fn(|k| a.hi[k].max(b.hi[k])),
            })
        })
        .collect();
    from.iter()
        .flatten()
        .enumerate()
        .map(|(i, p)| {
            let (u, v) = ((p.axis + 1) % 3, (p.axis + 2) % 3);
            let (lo, hi) = p.world(grid, &cells.cells[p.cells[0]].bounds, &cells.cells[p.cells[1]].bounds, [u, v], grow);
            [1, 0].map(|side| {
                // an exit down leaves the cell on the high side
                let u = &uses[2 * i + 1 - side];
                if u.aimed == 0 {
                    return Some((lo, hi));
                }
                // n rays across a width leave gaps of about width / n at its ends
                let gap = |i: usize| (4.0 * (hi[i] - lo[i]) / u.n as f32).min(cap);
                (u.n > 0).then(|| {
                    (std::array::from_fn(|i| lo[i].max(u.lo[i] - gap(i))), std::array::from_fn(|i| hi[i].min(u.hi[i] + gap(i))))
                })
            })
        })
        .collect()
}
