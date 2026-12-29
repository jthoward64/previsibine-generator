// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cells a query walks, how they lead to each other and what each one draws.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::model::Model;
use super::query::{View, dist};

/// Item and cell.
pub type Key = (usize, u32);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// Portals crossed at least, 0 where the eye is; None if only reached through a cell that was never flushed.
    pub hops: Option<u32>,
    /// From the eye to the nearest point of the cell.
    pub distance: f32,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// Of the 64 x 64 screen, what the cell can be seen through.
    pub pixels: u32,
    pub listed: usize,
    /// Target IDs drawn because of it, whether or not another cell draws them too.
    pub draws: BTreeSet<u32>,
    /// How many of those no other cell draws.
    pub only: usize,
    /// Cells leading here and the screen pixels each added.
    pub from: BTreeMap<Key, u32>,
}

/// What a job of the query did, to build the graph from.
#[derive(Clone, Debug, Default)]
pub struct Log {
    pub starts: Vec<Key>,
    pub steps: Vec<(Key, Key, u32)>,
    /// Cell, pixels of its coverage, visible targets.
    pub flushed: Vec<(Key, u32, Vec<usize>)>,
    /// The coverage of each flushed cell, a row of the screen per word.
    pub masks: Vec<[u64; 64]>,
}

pub type Graph = BTreeMap<Key, Node>;

pub fn graph(m: &Model, v: &View, logs: &[Log]) -> Graph {
    let blocks: HashMap<usize, usize> = m.items.iter().enumerate().filter_map(|(i, it)| Some((i, it.block?))).collect();
    let mut out = Graph::new();
    for (key, px, seen) in logs.iter().flat_map(|l| &l.flushed) {
        let n = out.entry(*key).or_insert_with(|| {
            let b = &m.blocks[blocks[&key.0]];
            let c = &b.cells[key.1 as usize];
            let lo = std::array::from_fn(|k| f32::from(c.q[k].0) * b.s[k] + b.lo[k]);
            let hi = std::array::from_fn(|k| f32::from(c.q[k].1) * b.s[k] + b.lo[k]);
            Node { distance: dist(v.eye, lo, hi), lo, hi, listed: c.targets.len(), ..Node::default() }
        });
        n.pixels += px;
        n.draws.extend(seen.iter().map(|&t| m.targets[t].id));
    }
    for &(a, b, px) in logs.iter().flat_map(|l| &l.steps) {
        if let Some(n) = out.get_mut(&b) {
            *n.from.entry(a).or_default() += px;
        }
    }
    let mut next: HashMap<Key, Vec<Key>> = HashMap::new();
    let mut drawn: HashMap<u32, usize> = HashMap::new();
    for (k, n) in &out {
        n.from.keys().for_each(|a| next.entry(*a).or_default().push(*k));
        n.draws.iter().for_each(|d| *drawn.entry(*d).or_default() += 1);
    }
    let mut queue: VecDeque<(Key, u32)> = logs.iter().flat_map(|l| &l.starts).map(|k| (*k, 0)).collect();
    while let Some((k, hops)) = queue.pop_front() {
        let Some(n) = out.get_mut(&k).filter(|n| n.hops.is_none()) else { continue };
        n.hops = Some(hops);
        queue.extend(next.get(&k).into_iter().flatten().map(|&k| (k, hops + 1)));
    }
    for n in out.values_mut() {
        n.only = n.draws.iter().filter(|d| drawn[d] == 1).count();
    }
    out
}

/// The cells from the eye to the nearest by portals that lists a target of the model; none if no cell reached does.
pub fn path(m: &Model, g: &Graph, target: u32) -> Vec<Key> {
    let lists = |k: &Key| m.items[k.0].block.is_some_and(|b| m.blocks[b].cells[k.1 as usize].targets.contains(&target));
    let near = |keys: &mut dyn Iterator<Item = &Key>| {
        keys.filter_map(|k| Some((g.get(k)?.hops?, std::cmp::Reverse(g[k].pixels), *k))).min().map(|(hops, _, k)| (hops, k))
    };
    let mut at = near(&mut g.keys().filter(|k| lists(k)));
    let mut out = Vec::new();
    while let Some((hops, k)) = at {
        out.push(k);
        at = near(&mut g[&k].from.keys()).filter(|(h, _)| *h < hops);
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::previs::model::{Block, Cell, Item, Target};
    use uvd::Aabb;

    #[test]
    fn a_node_knows_its_hops_and_what_only_it_draws() {
        let region = Aabb { min: [0.0; 3], max: [30.0, 10.0, 10.0] };
        let cell = |x: u16, targets: Vec<u32>| Cell { q: [(x, x + 10), (0, 10), (0, 10)], records: 0..0, targets };
        let target = |id| Target { lo: [0.0; 3], hi: [1.0; 3], dist2: (0.0, f32::MAX), id };
        let mut block = Block::empty(0, region);
        block.s = [1.0; 3];
        block.cells = vec![cell(0, vec![0]), cell(10, vec![0, 1]), cell(20, vec![1, 2])];
        let m = Model {
            aabb: region,
            items: vec![Item { region, axis: None, split: 0.0, children: [0; 2], block: Some(0), lod: 0.0 }],
            blocks: vec![block],
            targets: vec![target(7), target(8), target(9)],
            points: Vec::new(),
            faces: HashMap::new(),
            lifts: HashMap::new(),
            gates: Vec::new(),
            gate_list: Vec::new(),
        };
        let log = Log {
            starts: vec![(0, 0)],
            steps: vec![((0, 0), (0, 1), 5), ((0, 1), (0, 2), 3), ((0, 1), (0, 2), 1)],
            flushed: vec![((0, 0), 9, vec![0]), ((0, 1), 5, vec![0, 1]), ((0, 2), 4, vec![1, 2])],
            masks: Vec::new(),
        };
        let g = graph(&m, &View::new([5.0; 3], 0.0, 0.0, 80.0, 1e5), &[log]);
        let got: Vec<_> = g.values().map(|n| (n.hops, n.distance, n.draws.len(), n.only)).collect();
        assert_eq!(got, [(Some(0), 0.0, 1, 0), (Some(1), 5.0, 2, 0), (Some(2), 15.0, 2, 1)]);
        assert_eq!(g[&(0, 2)].from, BTreeMap::from([((0, 1), 4)]));
        assert_eq!([0, 1, 2, 3].map(|t| path(&m, &g, t)), [vec![(0, 0)], vec![(0, 0), (0, 1)], vec![(0, 0), (0, 1), (0, 2)], vec![]]);
    }
}
