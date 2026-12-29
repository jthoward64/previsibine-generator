// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lines drawn over a cell: boxes, the parts of its previs, a camera.

use pvb_scene::previs::model::Model;
use pvb_scene::previs::query::View;
use pvb_scene::show::End;

/// Previs cells and portals farther from the camera are left out.
pub const NEAR: f32 = 2000.0;

const PORTAL: [u8; 4] = [90, 220, 130, 255];
const GATE: [u8; 4] = [255, 150, 60, 255];
const BORDER: [u8; 4] = [220, 110, 230, 255];
const CELL: [u8; 4] = [70, 120, 200, 160];

pub fn edges(to: &mut Vec<End>, lo: [f32; 3], hi: [f32; 3], colour: [u8; 4]) {
    let corner = |i: usize| End { at: std::array::from_fn(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] }), colour };
    for i in 0..8 {
        for k in (0..3).filter(|k| i >> k & 1 == 0) {
            to.extend([corner(i), corner(i | 1 << k)]);
        }
    }
}

fn near(eye: [f32; 3], lo: [f32; 3], hi: [f32; 3]) -> bool {
    pvb_scene::previs::query::dist(eye, lo, hi) < NEAR
}

/// The finest previs cells near `eye`, and the portals between them.
pub fn previs(to: &mut Vec<End>, m: &Model, eye: [f32; 3], cells: bool, portals: bool) {
    for b in m.blocks.iter().filter(|b| m.items[b.item].axis.is_none() && near(eye, b.lo, b.hi)) {
        let world = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
        for c in &b.cells {
            let (lo, hi) = (std::array::from_fn(|k| world(k, c.q[k].0.into())), std::array::from_fn(|k| world(k, c.q[k].1.into())));
            if !near(eye, lo, hi) {
                continue;
            }
            if cells {
                edges(to, lo, hi, CELL);
            }
            for w in b.records[c.records.clone()].iter().filter(|_| portals) {
                let a = (w[0] >> 30) as usize;
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                let gate = w[0] & 1 << 27 != 0;
                // a gate's second word is not a place in the plane
                let colour = if gate { GATE } else if w[0] & 1 << 28 != 0 { BORDER } else { PORTAL };
                let corner = |x: bool, y: bool| {
                    let mut at = [0.0; 3];
                    at[a] = world(a, w[1] & 0xFFFF);
                    at[u] = world(u, if x { w[2] >> 16 } else { w[2] & 0xFFFF });
                    at[v] = world(v, if y { w[3] >> 16 } else { w[3] & 0xFFFF });
                    End { at, colour }
                };
                if !gate {
                    let c = [corner(false, false), corner(true, false), corner(true, true), corner(false, true)];
                    (0..4).for_each(|i| to.extend([c[i], c[(i + 1) % 4]]));
                }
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
