// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells told apart by the way into them. The walk goes on from a cell through every way out whatever way it came in,
//! which joins openings no line of sight joins. A cell whose sample rays leave by other ways when they come in by
//! others becomes copies of one box, each with the ways out its own ways in lead to.

use std::sync::atomic::{AtomicU32, Ordering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use uvd::{KdTree, LocatorTree, TomeSpec};

use crate::sight::Glance;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paths {
    /// Most cells there may be more, as a share of those there are.
    pub more: f32,
    /// A way in that fewer rays take leads to every way out.
    pub few: u32,
    /// Rays from a way in to a way out at least for the one to lead to the other.
    pub least: u32,
    /// Besides the first way out a ray crosses, those up to this much farther are taken too.
    pub beyond: f32,
    /// Most cells a tile may hold after.
    pub cap: usize,
}

/// Rays end this much before what they meet: what is that close is listed on this side.
const SHORT: f32 = 32.0;
/// Units a ray may pass beside a face and still take it.
const BESIDE: f32 = 2.0;
/// Most cells a ray is followed through.
const STEPS: usize = 256;

fn leaf<V: Copy>(mut tree: &KdTree<V>, p: [f32; 3]) -> V {
    loop {
        match tree {
            KdTree::Leaf(v) => return *v,
            KdTree::Split { axis, pos, lo, hi } => tree = if p[usize::from(*axis)] < *pos { lo } else { hi },
        }
    }
}

fn renamed(tree: &LocatorTree, to: &[u32]) -> LocatorTree {
    match tree {
        KdTree::Leaf(c) => KdTree::Leaf(c.map(|c| to[c as usize])),
        KdTree::Split { axis, pos, lo, hi } => {
            KdTree::Split { axis: *axis, pos: *pos, lo: Box::new(renamed(lo, to)), hi: Box::new(renamed(hi, to)) }
        }
    }
}

/// A cell's ways in, as (cell, face) of the cells before it, then its own rays' start, then the tome's edge.
#[derive(Default, Clone)]
struct Ways {
    into: Vec<(u32, u32)>,
    /// First of its ways in times ways out counts, and of its arrivals.
    at: usize,
    arrived: usize,
}

/// Copies cells of `spec` by what the rays of `glances` do in them; returns how many were added. Lists stay whole.
/// Run after cells are joined and before coarse blocks are added.
pub fn part(spec: &mut TomeSpec, glances: &[Glance], s: &Paths) -> usize {
    let mut first = Vec::with_capacity(spec.tiles.len());
    let mut n = 0u32;
    for t in &spec.tiles {
        first.push(n);
        n += t.cells.len() as u32;
    }
    let n = n as usize;
    let id = |r: uvd::CellRef| first[r.tile as usize] as usize + usize::from(r.cell);
    let cells: Vec<&uvd::CellSpec> = spec.tiles.iter().flat_map(|t| &t.cells).collect();
    let mut ways: Vec<Ways> = vec![Ways::default(); n];
    // per cell and face, its place among the ways into the cell it leads to
    let mut slot: Vec<Vec<u32>> = cells.iter().map(|c| vec![u32::MAX; c.faces.len()]).collect();
    for (c, cell) in cells.iter().enumerate() {
        for (f, face) in cell.faces.iter().enumerate() {
            if let Some(to) = face.neighbour {
                let w = &mut ways[id(to)].into;
                slot[c][f] = w.len() as u32;
                w.push((c as u32, f as u32));
            }
        }
    }
    let (mut at, mut arrived) = (0, 0);
    for (w, c) in ways.iter_mut().zip(&cells) {
        (w.at, w.arrived) = (at, arrived);
        at += (w.into.len() + 1) * c.faces.len();
        arrived += w.into.len() + 1;
    }
    let took: Vec<AtomicU32> = (0..at).map(|_| AtomicU32::new(0)).collect();
    let came: Vec<AtomicU32> = (0..arrived).map(|_| AtomicU32::new(0)).collect();
    let inside = |p: [f32; 3]| (0..3).all(|k| p[k] >= spec.aabb.min[k] && p[k] < spec.aabb.max[k]);
    glances.par_iter().filter(|g| inside(g.at)).for_each_init(|| (Vec::new(), Vec::new()), |(todo, crossed), g| {
        let tile = leaf(&spec.tree, g.at) as usize;
        let Some(start) = spec.tiles.get(tile).and_then(|t| leaf(&t.locator, g.at)) else { return };
        let c = (first[tile] + start) as usize;
        let end = g.t - SHORT;
        todo.clear();
        todo.push((c, ways[c].into.len(), 0.0f32));
        let mut k0 = 0;
        // every cell and way in once, as the walk goes on through every way out
        while k0 < todo.len().min(STEPS) {
            let (c, way, t) = todo[k0];
            k0 += 1;
            came[ways[c].arrived + way].fetch_add(1, Ordering::Relaxed);
            crossed.clear();
            let mut near = f32::INFINITY;
            for (f, face) in cells[c].faces.iter().enumerate() {
                let k = usize::from(face.axis);
                if face.gate.is_some() || g.dir[k] == 0.0 || (g.dir[k] > 0.0) != (face.side == 1) {
                    continue;
                }
                let x = (face.plane - g.at[k]) / g.dir[k];
                let on = |i: usize| {
                    let p = g.at[(k + 1 + i) % 3] + x * g.dir[(k + 1 + i) % 3];
                    p >= face.rect[i].0 - BESIDE && p <= face.rect[i].1 + BESIDE
                };
                if x >= t - 0.01 && x <= end && on(0) && on(1) {
                    near = near.min(x);
                    crossed.push((x, f));
                }
            }
            for &(x, f) in crossed.iter().filter(|q| q.0 <= near + s.beyond) {
                took[ways[c].at + way * cells[c].faces.len() + f].fetch_add(1, Ordering::Relaxed);
                if let Some(to) = cells[c].faces[f].neighbour {
                    let to = (id(to), slot[c][f] as usize, x);
                    if !todo.iter().any(|q: &(usize, usize, f32)| (q.0, q.1) == (to.0, to.1)) {
                        todo.push(to);
                    }
                }
            }
        }
    });
    let count = |v: &AtomicU32| v.load(Ordering::Relaxed);

    // per cell, its ways in grouped by the ways out they lead to, and what each merge of two groups lets through
    struct Parted {
        /// Group of each way in, the start after them; the group of the tome's edge is the first.
        of: Vec<usize>,
        exits: Vec<Vec<bool>>,
    }
    let split = |c: usize, most: usize| -> (Parted, Vec<f64>) {
        let (w, faces) = (&ways[c], &cells[c].faces);
        let nf = faces.len();
        let edge = faces.iter().any(|f| f.neighbour.is_none());
        let rays: Vec<f64> = (0..=w.into.len()).map(|i| f64::from(count(&came[w.arrived + i]))).collect();
        let through: Vec<f64> = (0..nf).map(|f| (0..=w.into.len()).map(|i| f64::from(count(&took[w.at + i * nf + f]))).sum()).collect();
        let lead = |i: usize| -> Vec<bool> {
            (0..nf)
                .map(|f| {
                    rays[i] < f64::from(s.few) || faces[f].gate.is_some() || count(&took[w.at + i * nf + f]) >= s.least
                })
                .collect()
        };
        // tomes are joined by the locator's names alone: what goes over the edge, either way, takes the one cell it names
        let leads: Vec<Vec<bool>> = (0..=w.into.len()).map(|i| {
            let l = lead(i);
            let over = (0..nf).any(|f| l[f] && faces[f].neighbour.is_none());
            if over || edge && i == w.into.len() { vec![true; nf] } else { l }
        }).collect();
        let mut groups: Vec<(Vec<usize>, Vec<bool>, bool)> = if edge { vec![(Vec::new(), vec![true; nf], true)] } else { Vec::new() };
        for (i, l) in leads.iter().enumerate() {
            match groups.iter_mut().find(|g| g.1 == *l) {
                Some(g) => g.0.push(i),
                None => groups.push((vec![i], l.clone(), false)),
            }
        }
        // rays a group sends to ways out that are not theirs, by how much passes there
        let leak = |g: &[usize], exits: &[bool]| -> f64 {
            g.iter().map(|&i| rays[i] * (0..nf).filter(|&f| exits[f] && !leads[i][f]).map(|f| through[f]).sum::<f64>()).sum()
        };
        let mut costs = Vec::new();
        while groups.len() > 1 {
            let mut best = (f64::INFINITY, 0, 0);
            for a in 0..groups.len() {
                for b in a + 1..groups.len() {
                    let exits: Vec<bool> = groups[a].1.iter().zip(&groups[b].1).map(|(x, y)| x | y).collect();
                    let cost = leak(&groups[a].0, &exits) + leak(&groups[b].0, &exits) - leak(&groups[a].0, &groups[a].1) - leak(&groups[b].0, &groups[b].1);
                    if cost < best.0 {
                        best = (cost, a, b);
                    }
                }
            }
            if groups.len() <= most && best.0 > 0.0 && most > 1 {
                break;
            }
            let (cost, a, b) = best;
            costs.push(cost);
            let g = groups.remove(b);
            groups[a].0.extend(g.0);
            groups[a].1.iter_mut().zip(g.1).for_each(|(x, y)| *x |= y);
            groups[a].2 |= g.2;
        }
        // the edge's group keeps the cell's place, else the start's
        let head = groups.iter().position(|g| g.2).or_else(|| groups.iter().position(|g| g.0.contains(&w.into.len()))).unwrap_or(0);
        groups.swap(0, head);
        let mut of = vec![0; w.into.len() + 1];
        for (g, x) in groups.iter().enumerate() {
            x.0.iter().for_each(|&i| of[i] = g);
        }
        costs.reverse();
        (Parted { of, exits: groups.into_iter().map(|g| g.1).collect() }, costs)
    };
    // what each copy more of a cell keeps out, the most first
    let mut gains: Vec<(f64, usize)> = (0..n).into_par_iter().flat_map_iter(|c| split(c, 1).1.into_iter().map(move |g| (g, c))).filter(|g| g.0 > 0.0).collect();
    gains.par_sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let tile_of: Vec<usize> = spec.tiles.iter().enumerate().flat_map(|(t, x)| std::iter::repeat_n(t, x.cells.len())).collect();
    let mut held: Vec<usize> = spec.tiles.iter().map(|t| t.cells.len()).collect();
    let mut copies = vec![1usize; n];
    let mut left = (n as f32 * s.more) as usize;
    for (_, c) in gains {
        if left == 0 {
            break;
        }
        if held[tile_of[c]] < s.cap {
            held[tile_of[c]] += 1;
            copies[c] += 1;
            left -= 1;
        }
    }
    let parted: Vec<Parted> = (0..n)
        .into_par_iter()
        .map(|c| if copies[c] > 1 { split(c, copies[c]).0 } else { Parted { of: vec![0; ways[c].into.len() + 1], exits: vec![vec![true; cells[c].faces.len()]] } })
        .collect();

    // the copies' names: the first keeps the cell's, the others follow the tile's cells
    let mut next: Vec<u16> = spec.tiles.iter().map(|t| t.cells.len() as u16).collect();
    let mut names: Vec<Vec<u16>> = Vec::with_capacity(n);
    for (c, p) in parted.iter().enumerate() {
        let t = tile_of[c];
        let mut own = vec![(c - first[t] as usize) as u16];
        for _ in 1..p.exits.len() {
            own.push(next[t]);
            next[t] += 1;
        }
        names.push(own);
    }
    let old: Vec<Vec<uvd::CellSpec>> = spec.tiles.iter().map(|t| t.cells.clone()).collect();
    let mut added = 0;
    for (t, tile) in spec.tiles.iter_mut().enumerate() {
        let mut extra = Vec::new();
        for (i, cell) in old[t].iter().enumerate() {
            let c = first[t] as usize + i;
            for (g, exits) in parted[c].exits.iter().enumerate() {
                let mut copy = cell.clone();
                copy.faces = cell
                    .faces
                    .iter()
                    .enumerate()
                    .filter(|(f, _)| exits[*f])
                    .map(|(f, face)| {
                        let mut face = *face;
                        if let Some(to) = &mut face.neighbour {
                            let d = first[to.tile as usize] as usize + usize::from(to.cell);
                            to.cell = names[d][parted[d].of[slot[c][f] as usize]];
                        }
                        face
                    })
                    .collect();
                if g == 0 {
                    tile.cells[i] = copy;
                } else {
                    extra.push((names[c][g], copy));
                    added += 1;
                }
            }
        }
        extra.sort_by_key(|e| e.0);
        tile.cells.extend(extra.into_iter().map(|e| e.1));
        let to: Vec<u32> = (0..old[t].len()).map(|i| first[t] as usize + i).map(|c| u32::from(names[c][*parted[c].of.last().expect("the start")])).collect();
        tile.locator = renamed(&tile.locator, &to);
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Aabb, CellRef, CellSpec, FaceSpec, TileSpec};

    fn face(axis: u8, side: u8, plane: f32, to: Option<u16>) -> FaceSpec {
        FaceSpec { axis, side, neighbour: to.map(|cell| CellRef { tile: 0, cell }), plane, rect: [(100.0, 200.0); 2], gate: None }
    }

    /// A crossing, cell 0, with an arm on each side of x and y: 1 west, 2 east, 3 south, 4 north; `up` opens its top.
    fn crossing(up: bool) -> TomeSpec {
        let cell = |x: f32, y: f32, faces| CellSpec { min: [x, y, 100.0], max: [x + 100.0, y + 100.0, 200.0], faces, targets: Vec::new() };
        let mut cells = vec![
            cell(100.0, 100.0, vec![face(0, 0, 100.0, Some(1)), face(0, 1, 200.0, Some(2)), face(1, 0, 100.0, Some(3)), face(1, 1, 200.0, Some(4))]),
            cell(0.0, 100.0, vec![face(0, 1, 100.0, Some(0))]),
            cell(200.0, 100.0, vec![face(0, 0, 200.0, Some(0))]),
            cell(100.0, 0.0, vec![face(1, 1, 100.0, Some(0))]),
            cell(100.0, 200.0, vec![face(1, 0, 200.0, Some(0))]),
        ];
        if up {
            cells[0].faces.push(face(2, 1, 200.0, None));
        }
        let leaf = |c| Box::new(KdTree::Leaf(Some(c)));
        let split = |axis, pos, lo, hi| Box::new(KdTree::Split { axis, pos, lo, hi });
        let locator = *split(0, 100.0, leaf(1), split(0, 200.0, split(1, 100.0, leaf(3), split(1, 200.0, leaf(0), leaf(4))), leaf(2)));
        TomeSpec {
            aabb: Aabb { min: [0.0; 3], max: [300.0; 3] },
            tile_size: 300.0,
            settings: String::new(),
            targets: Vec::new(),
            tree: KdTree::Leaf(0),
            tiles: vec![TileSpec { cells, locator, block_scale: 0.0 }],
            coarse: Vec::new(),
            doors: Vec::new(),
            gates: Vec::new(),
            hints: Default::default(),
        }
    }

    const ALL: Paths = Paths { more: 8.0, few: 1, least: 1, beyond: 1.0, cap: 95 };

    fn along(at: [f32; 3], dir: [f32; 3]) -> Glance {
        Glance { view: 0, at, dir, t: 290.0 }
    }

    #[test]
    fn a_crossing_no_ray_turns_in_becomes_a_cell_each_way() {
        let mut spec = crossing(false);
        let rays = [along([10.0, 150.0, 150.0], [1.0, 0.0, 0.0]), along([150.0, 10.0, 150.0], [0.0, 1.0, 0.0])];
        part(&mut spec, &rays, &ALL);
        let cells = &spec.tiles[0].cells;
        let through = |arm: usize| {
            let c = cells[arm].faces[0].neighbour.unwrap().cell;
            (c, cells[usize::from(c)].faces.iter().map(|f| f.neighbour.unwrap().cell).collect::<Vec<_>>())
        };
        let (west, south) = (through(1), through(3));
        assert_ne!(west.0, south.0);
        assert_eq!((west.1, south.1), (vec![2], vec![4]));
    }

    #[test]
    fn ways_over_the_edge_share_the_cell_the_locator_names() {
        let mut spec = crossing(true);
        // from the west it is only seen out of the top, from the south only to the north
        let up = Glance { view: 0, at: [90.0, 150.0, 110.0], dir: [0.6, 0.0, 0.8], t: 190.0 };
        part(&mut spec, &[up, along([150.0, 10.0, 150.0], [0.0, 1.0, 0.0])], &ALL);
        let cells = &spec.tiles[0].cells;
        let to = |arm: usize| cells[arm].faces[0].neighbour.unwrap().cell;
        assert_eq!((to(1), cells[0].faces.len()), (0, 5));
        assert_ne!(to(3), 0);
        assert!(cells[usize::from(to(3))].faces.iter().all(|f| f.neighbour.is_some()));
        assert_eq!(leaf(&spec.tiles[0].locator, [150.0; 3]), Some(0));
    }
}
