// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lines drawn over a cell: boxes, the parts of its previs, a camera.

use pvb_scene::previs::graph::{Key, graph, path};
use pvb_scene::previs::model::{Block, Cell, Model};
use pvb_scene::previs::query::{Gates, Options, View, query};
use pvb_scene::show::{End, Marks};

const HERE: [u8; 3] = [60, 200, 110];
const AROUND: [u8; 3] = [70, 120, 210];
const WAY: [u8; 3] = [255, 140, 40];
const UNREACHED: [u8; 3] = [229, 72, 77];

fn tint([r, g, b]: [u8; 3], a: u8) -> [u8; 4] {
    [r, g, b, a]
}

pub fn edges(to: &mut Vec<End>, lo: [f32; 3], hi: [f32; 3], colour: [u8; 4]) {
    let corner = |i: usize| End { at: std::array::from_fn(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] }), colour };
    for i in 0..8 {
        for k in (0..3).filter(|k| i >> k & 1 == 0) {
            to.extend([corner(i), corner(i | 1 << k)]);
        }
    }
}

fn extent(b: &Block, c: &Cell) -> ([f32; 3], [f32; 3]) {
    let world = |k: usize, q: u16| b.lo[k] + f32::from(q) * b.s[k];
    (std::array::from_fn(|k| world(k, c.q[k].0)), std::array::from_fn(|k| world(k, c.q[k].1)))
}

/// The corners of a portal in turn: of a door, across the middle of its box.
fn portal(m: &Model, b: &Block, w: [u32; 4]) -> Option<[[f32; 3]; 4]> {
    let (a, lo, hi);
    if w[0] & 1 << 27 != 0 {
        let k = (w[3] >> 12) as usize;
        let (p, q) = (*m.points.get(k)?, *m.points.get(k + 1)?);
        a = (0..3).min_by(|&i, &j| (q[i] - p[i]).total_cmp(&(q[j] - p[j])))?;
        let middle = (p[a] + q[a]) / 2.0;
        (lo, hi) = (std::array::from_fn(|k| if k == a { middle } else { p[k] }), std::array::from_fn(|k| if k == a { middle } else { q[k] }));
    } else {
        a = (w[0] >> 30) as usize;
        let world = |k: usize, q: u32| b.lo[k] + (q & 0xFFFF) as f32 * b.s[k];
        let at = |shift: u32| {
            let mut p = [0.0; 3];
            p[a] = world(a, w[1]);
            p[(a + 1) % 3] = world((a + 1) % 3, w[2] >> shift);
            p[(a + 2) % 3] = world((a + 2) % 3, w[3] >> shift);
            p
        };
        (lo, hi) = (at(16), at(0));
    }
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    Some([(false, false), (true, false), (true, true), (false, true)].map(|(x, y)| {
        let mut p: [f32; 3] = lo;
        p[u] = if x { hi[u] } else { lo[u] };
        p[v] = if y { hi[v] } else { lo[v] };
        p
    }))
}

/// Panes of the portals of a cell, those to `to` alone if given.
fn portals(panes: &mut Vec<End>, lines: &mut Vec<End>, m: &Model, from: Key, to: Option<Key>, colour: [u8; 3]) {
    let Some(b) = m.items[from.0].block.map(|b| &m.blocks[b]) else { return };
    for w in &b.records[b.cells[from.1 as usize].records.clone()] {
        let leads = || w[0] & 1 << 28 == 0 && ((w[0] & 0x3FF_FFFF) as usize, w[1] >> 16) == to.unwrap_or_default();
        if to.is_some() && !leads() {
            continue;
        }
        let Some(c) = portal(m, b, *w) else { continue };
        panes.extend([0, 1, 2, 0, 2, 3].map(|i| End { at: c[i], colour: tint(colour, 30) }));
        lines.extend([0, 1, 1, 2, 2, 3, 3, 0].map(|i| End { at: c[i], colour: tint(colour, 255) }));
    }
}

/// The previs cell of the camera with its portals, those one portal on, and the way to a target of the model, or where it is listed
/// if there is none.
pub fn previs(to: &mut Marks, m: &Model, v: &View, gates: Gates, target: Option<u32>) {
    let logs = query(m, v, &Options { gates, log: true, ..Default::default() }).logs;
    let g = graph(m, v, &logs);
    let way = target.map(|t| path(m, &g, t)).unwrap_or_default();
    for (k, n) in &g {
        match n.hops {
            Some(0) => {
                edges(&mut to.lines, n.lo, n.hi, tint(HERE, 255));
                portals(&mut to.panes, &mut to.lines, m, *k, None, HERE);
            }
            Some(1) if !way.contains(k) => edges(&mut to.lines, n.lo, n.hi, tint(AROUND, 255)),
            _ => {}
        }
    }
    for (from, k) in way.iter().zip(way.iter().skip(1)) {
        edges(&mut to.lines_over, g[k].lo, g[k].hi, tint(WAY, 255));
        portals(&mut to.panes_over, &mut to.lines_over, m, *from, Some(*k), WAY);
    }
    if let Some(t) = target.filter(|_| way.is_empty()) {
        for b in m.blocks.iter().filter(|b| m.items[b.item].axis.is_none()) {
            for c in b.cells.iter().filter(|c| c.targets.contains(&t)) {
                let (lo, hi) = extent(b, c);
                edges(&mut to.lines_over, lo, hi, tint(UNREACHED, 255));
            }
        }
    }
}

/// The view of a camera, `length` units of it.
pub fn camera(to: &mut Vec<End>, v: &View, length: f32, colour: [u8; 4]) {
    let far = |x: f32, y: f32| End {
        at: std::array::from_fn(|k| v.eye[k] + length * (v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k])),
        colour,
    };
    let c = [far(-1.0, -1.0), far(1.0, -1.0), far(1.0, 1.0), far(-1.0, 1.0)];
    for i in 0..4 {
        to.extend([End { at: v.eye, colour }, c[i], c[i], c[(i + 1) % 4]]);
    }
}
