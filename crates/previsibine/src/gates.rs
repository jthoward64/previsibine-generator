// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Doors the way through which is shut while they are closed: each lies on a voxel plane that cells end at, and the
//! portals on that plane through the door are gates.

use rustc_hash::FxHashMap;

use crate::cells::VBox;
use crate::repair::Face;
use crate::scene::Placement;
use crate::voxel::Grid;

/// How far a door's middle may be from the plane its gate is on. A camera between the two is on the wrong side of the
/// gate, and a body at a closed door keeps it about this far from the middle.
const OFF_PLANE: f32 = 20.0;
/// Openings beside a door are left out of its gate when what rays need of them is at least this wide: vanilla tomes'
/// smallest hole of 16 (`SH` in their settings) and the default [`crate::previs::Settings::exit_margin`] of 8.
const GAP: f32 = 24.0;

/// A door as placed, world bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Door {
    pub form_id: u32,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The world axis nearest its thinnest one.
    axis: usize,
    /// How much further it reaches along `axis` than it is thick.
    lean: f32,
}

impl Door {
    pub fn new(form_id: u32, placement: &Placement, obnd: [f32; 6]) -> Self {
        let m = placement.matrix();
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for i in 0..8 {
            let p = placement.apply(&m, std::array::from_fn(|k| obnd[k + 3 * (i >> k & 1)]));
            min = std::array::from_fn(|k| min[k].min(p[k]));
            max = std::array::from_fn(|k| max[k].max(p[k]));
        }
        let thick = |k: usize| obnd[k + 3] - obnd[k];
        let thin = (0..3).min_by(|&a, &b| thick(a).total_cmp(&thick(b))).expect("three axes");
        let axis = (0..3).max_by(|&a, &b| m[a][thin].abs().total_cmp(&m[b][thin].abs())).expect("three axes");
        Self { form_id, min, max, axis, lean: max[axis] - min[axis] - thick(thin) * placement.scale }
    }
}

/// A door's place on the grid: voxel faces `lo..hi` of plane `at` of `axis`, on the axes after it.
#[derive(Debug, Clone)]
struct Cut {
    axis: usize,
    at: usize,
    lo: [usize; 2],
    hi: [usize; 2],
}

/// A rect in the plane of a gate, world units.
type Rect = [(f32, f32); 2];

#[derive(Default)]
pub struct Gates {
    doors: Vec<Door>,
    /// One per door of `doors`.
    cuts: Vec<Cut>,
    /// The entry of `sets` for each voxel face a door covers any of.
    faces: FxHashMap<Face, u32>,
    /// Indices into `doors`.
    sets: Vec<Vec<u32>>,
    /// Doors with no gate: too far off the grid's planes or at an angle to them.
    pub skipped: usize,
}

impl Gates {
    pub fn new(doors: &[Door], g: &Grid) -> Self {
        let mut out = Self::default();
        for d in doors {
            let k = d.axis;
            let ax = [(k + 1) % 3, (k + 2) % 3];
            let middle = ((d.min[k] + d.max[k]) / 2.0 - g.origin[k]) / g.size;
            let at = middle.round();
            // a voxel face the door covers a sliver of is not its own
            let lo = ax.map(|a| ((d.min[a] - g.origin[a] + 1.0) / g.size).floor().max(0.0) as usize);
            let hi = ax.map(|a| (((d.max[a] - g.origin[a] - 1.0) / g.size).ceil().max(0.0) as usize).min(g.dims[a]));
            let inside = at >= 1.0 && (at as usize) < g.dims[k] && (0..2).all(|i| lo[i] < hi[i]);
            if !inside || d.lean > g.size || (at - middle).abs() * g.size > OFF_PLANE {
                out.skipped += 1;
                continue;
            }
            out.doors.push(*d);
            out.cuts.push(Cut { axis: k, at: at as usize, lo, hi });
        }
        let mut over: FxHashMap<Face, Vec<u32>> = FxHashMap::default();
        for (n, c) in out.cuts.iter().enumerate() {
            for j in c.lo[1]..c.hi[1] {
                for i in c.lo[0]..c.hi[0] {
                    let mut v = [0; 3];
                    (v[c.axis], v[(c.axis + 1) % 3], v[(c.axis + 2) % 3]) = (c.at as u32 - 1, i as u32, j as u32);
                    over.entry((c.axis as u8, v)).or_default().push(n as u32);
                }
            }
        }
        out.sets = over.values().cloned().collect();
        out.sets.sort_unstable();
        out.sets.dedup();
        out.faces = over.into_iter().map(|(f, set)| (f, out.sets.binary_search(&set).expect("one of them") as u32)).collect();
        out
    }

    pub fn is_empty(&self) -> bool {
        self.doors.is_empty()
    }

    /// The doors over a voxel face, for [`Gates::parts`].
    pub fn over(&self, face: &Face) -> Option<u32> {
        self.faces.get(face).copied()
    }

    /// Whether plane `at` of `axis` goes through a door in `b`.
    pub fn on(&self, axis: usize, at: usize, b: &VBox) -> bool {
        let near = |c: &Cut| (0..2).all(|i| c.lo[i] < b.hi[(axis + 1 + i) % 3] && c.hi[i] > b.lo[(axis + 1 + i) % 3]);
        self.cuts.iter().any(|c| c.axis == axis && c.at == at && near(c))
    }

    /// Per door, its axis, its plane and the voxels either side of its part of it.
    pub fn planes(&self) -> impl Iterator<Item = (usize, usize, VBox)> + '_ {
        self.cuts.iter().map(|c| {
            let mut b = VBox { lo: [0; 3], hi: [0; 3] };
            (b.lo[c.axis], b.hi[c.axis]) = (c.at - 1, c.at + 1);
            for i in 0..2 {
                let a = (c.axis + 1 + i) % 3;
                (b.lo[a], b.hi[a]) = (c.lo[i], c.hi[i]);
            }
            (c.axis, c.at, b)
        })
    }

    /// An opening `rect` that the doors of set `set` cover, as the part of each with its form ID, and what is left open
    /// beside them of `seen`, the part anything is seen through.
    pub fn parts(&self, set: u32, rect: Rect, seen: Option<Rect>) -> (Vec<(u32, Rect)>, Vec<Rect>) {
        let mut left: Vec<Rect> = seen.into_iter().collect();
        let mut shut = Vec::new();
        for &d in &self.sets[set as usize] {
            let d = &self.doors[d as usize];
            let own: Rect = [1, 2].map(|i| (d.min[(d.axis + i) % 3], d.max[(d.axis + i) % 3]));
            // the slits around it go with it
            let part: Rect = std::array::from_fn(|i| (rect[i].0.max(own[i].0 - GAP), rect[i].1.min(own[i].1 + GAP)));
            if part.iter().all(|r| r.0 < r.1) {
                shut.push((d.form_id, part));
                left = left.iter().flat_map(|r| beside(*r, own)).collect();
            }
        }
        (shut, left)
    }
}

/// The parts of `r` outside `d` that are no slit.
fn beside(r: Rect, d: Rect) -> Vec<Rect> {
    if (0..2).any(|i| d[i].1 <= r[i].0 || d[i].0 >= r[i].1) {
        return vec![r];
    }
    let mid = (r[0].0.max(d[0].0), r[0].1.min(d[0].1));
    [[(r[0].0, mid.0), r[1]], [(mid.1, r[0].1), r[1]], [mid, (r[1].0, d[1].0)], [mid, (d[1].1, r[1].1)]]
        .into_iter()
        .filter(|p| p.iter().all(|r| r.1 - r.0 >= GAP))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door(form_id: u32, pos: [f32; 3], turn: f32) -> Door {
        Door::new(form_id, &Placement { pos, rot: [0.0, 0.0, turn], scale: 1.0 }, [-48.0, -5.0, 0.0, 48.0, 5.0, 160.0])
    }

    #[test]
    fn a_door_is_on_the_plane_nearest_its_middle() {
        let g = Grid::new([0.0; 3], [512.0; 3], 32.0);
        let quarter = std::f32::consts::FRAC_PI_2;
        let gates = Gates::new(&[door(1, [256.0, 100.0, 0.0], 0.0), door(2, [140.0, 256.0, 0.0], quarter), door(3, [256.0; 3], quarter / 2.0)], &g);
        assert_eq!(gates.skipped, 1);
        assert_eq!(gates.planes().map(|p| (p.0, p.1)).collect::<Vec<_>>(), [(1, 3), (0, 4)]);
        let set = gates.over(&(1, [7, 2, 0])).unwrap();
        assert_eq!(gates.sets[set as usize], [0]);
        assert_eq!(gates.over(&(1, [5, 2, 0])), None);
        let b = |lo: [usize; 3], hi: [usize; 3]| VBox { lo, hi };
        assert!(gates.on(1, 3, &b([0; 3], [16; 3])));
        assert!(!gates.on(1, 3, &b([10, 0, 0], [16; 3])) && !gates.on(1, 4, &b([0; 3], [16; 3])));
    }

    #[test]
    fn a_gate_leaves_openings_beside_the_door_and_takes_slits() {
        let g = Grid::new([0.0; 3], [512.0; 3], 32.0);
        // rects are on z then x
        let gates = Gates::new(&[door(1, [256.0, 128.0, 0.0], 0.0)], &g);
        let set = gates.over(&(1, [7, 3, 0])).unwrap();
        let parts = |rect: Rect| gates.parts(set, rect, Some(rect));
        assert_eq!(parts([(-8.0, 168.0), (200.0, 312.0)]), (vec![(1, [(-8.0, 168.0), (200.0, 312.0)])], vec![]));
        let (shut, left) = parts([(0.0, 192.0), (208.0, 304.0)]);
        assert_eq!(shut, [(1, [(0.0, 184.0), (208.0, 304.0)])]);
        assert_eq!(gates.parts(set, [(0.0, 192.0), (208.0, 304.0)], None), (shut, vec![]));
        assert_eq!(left, [[(160.0, 192.0), (208.0, 304.0)]]);
        // two leaves of a double door that meet inside a voxel
        let gates = Gates::new(&[door(1, [216.0, 128.0, 0.0], 0.0), door(2, [312.0, 128.0, 0.0], 0.0)], &g);
        let set = gates.over(&(1, [8, 3, 0])).unwrap();
        let (shut, left) = gates.parts(set, [(0.0, 160.0), (160.0, 368.0)], Some([(0.0, 160.0), (160.0, 368.0)]));
        assert_eq!(shut, [(1, [(0.0, 160.0), (160.0, 288.0)]), (2, [(0.0, 160.0), (240.0, 368.0)])]);
        assert_eq!(left, Vec::<Rect>::new());
    }
}
