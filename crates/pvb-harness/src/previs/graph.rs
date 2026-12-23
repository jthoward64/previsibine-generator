// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cells a query walks, how they lead to each other and what each one draws.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write;

use super::model::Model;
use super::query::{Options, View, dist, query};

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

/// Prints the graph of each pose, nearest cells first; `PVB_WALK_SVG=<dir>` also draws each as a map,
/// `PVB_WALK_MASK=<units>` the screen rows each cell from that far on is seen through, per job.
pub fn run(tome: &str, poses: &[String]) -> Result<(), String> {
    let (m, _) = super::load(tome)?;
    let opt = Options { gates: super::gates()?, log: true };
    println!("pose\tcell\thops\tdistance\tbox\tpixels\tlisted\tdraws\tonly\tfrom\tids");
    for pose in poses {
        let v = super::view(pose)?;
        let o = query(&m, &v, &opt);
        if let Some((j, f)) = o.fail {
            eprintln!("{pose}: job {j} {f:?}");
            continue;
        }
        let g = graph(&m, &v, &o.logs);
        let mut order: Vec<_> = g.iter().collect();
        order.sort_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
        for ((i, c), n) in order {
            let mut from: Vec<_> = n.from.iter().collect();
            from.sort_by_key(|(_, px)| std::cmp::Reverse(**px));
            println!(
                "{pose}\t{i}:{c}\t{}\t{:.0}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                n.hops.map_or("-".into(), |h| h.to_string()),
                n.distance,
                [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                n.pixels,
                n.listed,
                n.draws.len(),
                n.only,
                from.iter().map(|((i, c), px)| format!("{i}:{c}={px}")).collect::<Vec<_>>().join(" "),
                n.draws.iter().map(|d| format!("{d:08x}")).collect::<Vec<_>>().join(" ")
            );
        }
        if let Some(far) = std::env::var("PVB_WALK_MASK").ok().and_then(|v| v.parse::<f32>().ok()) {
            for (j, l) in o.logs.iter().enumerate() {
                for ((key, ..), mask) in l.flushed.iter().zip(&l.masks).filter(|((key, ..), _)| g[key].distance >= far) {
                    let n = &g[key];
                    let at = [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join("..");
                    for (y, row) in mask.iter().enumerate().filter(|(_, r)| **r != 0) {
                        println!("mask\t{pose}\t{j}\t{at}\t{y}\t{row:016x}");
                    }
                }
            }
        }
        if let Ok(d) = std::env::var("PVB_WALK_SVG") {
            let path = format!("{d}/{}.svg", pose.replace(',', "_"));
            std::fs::write(&path, svg(&g, &v)).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    Ok(())
}

/// The graph from above, north up: cells redder the more only they draw, each joined to the cell that shows most of it.
fn svg(g: &Graph, v: &View) -> String {
    let (mut lo, mut hi) = ([v.eye[0], v.eye[1]], [v.eye[0], v.eye[1]]);
    for n in g.values() {
        for k in 0..2 {
            lo[k] = lo[k].min(n.lo[k]);
            hi[k] = hi[k].max(n.hi[k]);
        }
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0);
    let scale = 1600.0 / span;
    let at = |x: f32, y: f32| ((x - lo[0]) * scale, (hi[1] - y) * scale);
    let mid = |n: &Node| at((n.lo[0] + n.hi[0]) / 2.0, (n.lo[1] + n.hi[1]) / 2.0);
    let most = g.values().map(|n| n.only).max().unwrap_or(0).max(1) as f32;
    let (w, h) = ((hi[0] - lo[0]) * scale, (hi[1] - lo[1]) * scale);
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='-10 -10 {} {}' font-family='sans-serif'>\
         <rect x='-10' y='-10' width='100%' height='100%' fill='white'/>\n",
        w + 20.0,
        h + 20.0
    );
    for ((i, c), n) in g {
        let (x, y) = at(n.lo[0], n.hi[1]);
        let shade = 235.0 * (1.0 - (n.only as f32 / most).sqrt());
        let _ = writeln!(
            s,
            "<rect x='{x:.1}' y='{y:.1}' width='{:.1}' height='{:.1}' fill='rgb(255,{shade:.0},{shade:.0})' fill-opacity='.45' stroke='#555' \
             stroke-width='.6'><title>{i}:{c}, {} hops, {:.0} away, {} pixels, draws {}, only here {}</title></rect>",
            (n.hi[0] - n.lo[0]) * scale,
            (n.hi[1] - n.lo[1]) * scale,
            n.hops.map_or("?".into(), |h| h.to_string()),
            n.distance,
            n.pixels,
            n.draws.len(),
            n.only
        );
    }
    for n in g.values() {
        let Some(p) = n.from.iter().max_by_key(|(_, px)| **px).and_then(|(k, _)| g.get(k)) else { continue };
        let ((x0, y0), (x1, y1)) = (mid(p), mid(n));
        let _ = writeln!(s, "<path d='M{x0:.1} {y0:.1}L{x1:.1} {y1:.1}' stroke='#36c' stroke-width='.8' stroke-opacity='.6'/>");
    }
    let (x, y) = at(v.eye[0], v.eye[1]);
    for side in [-1.0, 1.0] {
        let d: [f32; 2] = std::array::from_fn(|k| (v.fwd[k] + side * v.tx * v.right[k]) * span);
        let (x1, y1) = at(v.eye[0] + d[0], v.eye[1] + d[1]);
        let _ = writeln!(s, "<path d='M{x:.1} {y:.1}L{x1:.1} {y1:.1}' stroke='#080' stroke-width='1.5' stroke-dasharray='6 4'/>");
    }
    let _ = writeln!(s, "<circle cx='{x:.1}' cy='{y:.1}' r='5' fill='#080'/></svg>");
    s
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
    }
}
