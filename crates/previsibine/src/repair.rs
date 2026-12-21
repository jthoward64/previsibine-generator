// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Checks portals against what sampled eyes see, and opens the voxel faces that hide something.

use std::collections::{BTreeSet, HashMap};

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
}

struct Door {
    axis: u8,
    /// Leads up along the axis.
    up: bool,
    lo: [f32; 2],
    hi: [f32; 2],
    to: u32,
}

/// The portals as rays cross them: world rects per cell, grown as they are written.
struct Graph<'a> {
    grid: &'a Grid,
    cells: &'a Partition,
    doors: Vec<Vec<Door>>,
    /// Cell by target bits.
    lists: Vec<u64>,
    words: usize,
}

/// What a round of checks found.
#[derive(Debug, Default, Clone, Copy)]
pub struct Found {
    /// Eye and target pairs in view.
    pub pairs: usize,
    pub lost: usize,
    pub opened: usize,
}

impl<'a> Graph<'a> {
    fn new(grid: &'a Grid, cells: &'a Partition, from: &[Vec<Portal>], lists: &[Vec<u32>], targets: usize, grow: f32) -> Self {
        let mut doors: Vec<Vec<Door>> = (0..cells.cells.len()).map(|_| Vec::new()).collect();
        for p in from.iter().flatten() {
            let (u, v) = ((p.axis + 1) % 3, (p.axis + 2) % 3);
            let (lo, hi) = p.world(grid, &cells.cells[p.cells[0]].bounds, &cells.cells[p.cells[1]].bounds, [u, v], grow);
            for (a, b, up) in [(p.cells[0], p.cells[1], true), (p.cells[1], p.cells[0], false)] {
                doors[a].push(Door { axis: p.axis as u8, up, lo, hi, to: b as u32 });
            }
        }
        let words = targets.div_ceil(64);
        let mut bits = vec![0u64; words * lists.len()];
        for (c, l) in lists.iter().enumerate() {
            for &t in l {
                bits[c * words + t as usize / 64] |= 1 << (t % 64);
            }
        }
        Self { grid, cells, doors, lists: bits, words }
    }

    fn lists(&self, cell: usize, target: u32) -> bool {
        self.lists[cell * self.words + target as usize / 64] >> (target % 64) & 1 != 0
    }

    /// Follows a ray from cell `cell` until it is in a cell listing `target` or `end` away; what blocks it.
    fn follow(&self, mut cell: usize, eye: [f32; 3], d: [f32; 3], end: f32, target: u32, out: &mut Blocked) {
        out.faces.clear();
        out.solid.clear();
        let g = self.grid;
        loop {
            if self.lists(cell, target) {
                return;
            }
            let b = &self.cells.cells[cell].bounds;
            let (mut t, mut k) = (f32::INFINITY, 0);
            for a in 0..3 {
                if d[a] != 0.0 {
                    let at = if d[a] > 0.0 { b.hi[a] } else { b.lo[a] };
                    let s = (g.origin[a] + at as f32 * g.size - eye[a]) / d[a];
                    if s < t {
                        (t, k) = (s, a);
                    }
                }
            }
            if t >= end {
                return;
            }
            let up = d[k] > 0.0;
            if up && b.hi[k] >= g.dims[k] || !up && b.lo[k] == 0 {
                return;
            }
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            let x = [eye[u] + d[u] * t, eye[v] + d[v] * t];
            let through = self.doors[cell].iter().find(|q| {
                usize::from(q.axis) == k && q.up == up && (0..2).all(|i| q.lo[i] <= x[i] && x[i] <= q.hi[i])
            });
            if let Some(q) = through {
                cell = q.to as usize;
                continue;
            }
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
            }
        }
    }
}

/// Opens in `cells` what hides a target from an eye that sees it, by the ray that needs the least opened. The portals
/// `from` are stale afterwards when anything was.
pub fn repair(grid: &Grid, cells: &mut Partition, from: &[Vec<Portal>], lists: &[Vec<u32>], sight: &Sight, targets: usize, grow: f32) -> Found {
    let graph = Graph::new(grid, cells, from, lists, targets, grow);
    let per_eye: Vec<(usize, Vec<Blocked>)> = sight
        .eyes
        .par_iter()
        .zip(sight.seen.par_chunks(sight.dirs.len()))
        .map(|(from, seen)| {
            let eye = from.at;
            let p: [f32; 3] = std::array::from_fn(|k| (eye[k] - grid.origin[k]) / grid.size);
            if (0..3).any(|k| p[k] < 0.0 || p[k] >= grid.dims[k] as f32) {
                return (0, Vec::new());
            }
            let start = graph.cells.cell_at(p.map(|c| c as usize));
            if graph.cells.cells[start].solid {
                return (0, Vec::new());
            }
            let mut best: HashMap<u32, Blocked> = HashMap::new();
            let mut now = Blocked::default();
            for (s, &d) in seen.iter().zip(&sight.dirs) {
                let dir = from.dir(d);
                for (t, target) in [(s.t.abs(), s.target), (s.soft_t, s.soft)] {
                    if target == NONE || best.get(&target).is_some_and(|b| b.faces.is_empty()) {
                        continue;
                    }
                    graph.follow(start, eye, dir, t, target, &mut now);
                    match best.get_mut(&target) {
                        None => {
                            best.insert(target, now.clone());
                        }
                        Some(b) if now.faces.len() < b.faces.len() => b.clone_from(&now),
                        Some(_) => {}
                    }
                }
            }
            let n = best.len();
            let mut lost: Vec<(u32, Blocked)> = best.into_iter().filter(|(_, b)| !b.faces.is_empty()).collect();
            lost.sort_unstable();
            (n, lost.into_iter().map(|x| x.1).collect())
        })
        .collect();
    let mut found = Found::default();
    let mut faces = BTreeSet::new();
    let mut solid = BTreeSet::new();
    for (n, lost) in per_eye {
        found.pairs += n;
        found.lost += lost.len();
        for b in lost {
            faces.extend(b.faces);
            solid.extend(b.solid);
        }
    }
    found.opened = faces.len();
    cells.open(faces, solid);
    found
}
