// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tome from fine voxels and geometry alone, with no sample eyes: a voxel any occluder touches is solid, cells are the
//! connected free voxels of each cube of a lattice, joined while nothing they hide from each other is lost, and a portal is
//! where free voxels of two cells touch. The runtime grows portals by the voxel ([`uvd::TileSpec::block_scale`]), which
//! gives back what touched voxels take off an opening.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use uvd::{CellRef, CellSpec, FaceSpec, KdTree, LocatorTree, TileSpec};

use crate::causes::{Cause, Causes, GAPS, RASTER};
use crate::cells::{VBox, WBox};
use crate::gpu::voxels::{Fill, Gaps, Sealed, Steps};
use crate::previs::Diagnostics;
use crate::scene::Tri;
use crate::sight::{Geometry, Loose, NONE, Ray, Surfaces};
use crate::gpu::listing::{Cubes, Listed, Run as Tris, Space};
use crate::voxel::{Crossed, Grid, tri_box_overlap};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fine {
    /// Voxel edge, the smallest hole.
    pub voxel: f32,
    /// Share of a voxel face that must be covered for it to be solid, 0 for any touch, see [`Grid::rasterise`].
    pub cover: f32,
    /// How far off a side of a voxel a surface along it may be and still be in the voxel behind it alone, not in the one it
    /// faces: a floor on a side otherwise takes a voxel of the room over it. 0 for none.
    pub flush: f32,
    /// Two cells of a tile are joined while what that shows is under this many units squared: the lesser of the areas of
    /// their ways out, by the share of lines between those that solid voxels block.
    pub hides: f32,
    /// The same for cells of two tiles made one.
    pub hides_far: f32,
    /// How much of a joined portal may be closed, see [`crate::unions::fused`].
    pub waste: f32,
    /// Cells a tile may hold.
    pub cap: usize,
    /// Locator nodes a tile made of two may have as [`uvd::encode`] counts them, which refuses a tome with a tile over
    /// [`uvd::MAX_LOCATOR_NODES`]. No tile that was not joined has more than that.
    pub nodes: usize,
    /// Whether a locator halves sides that are no power of two at one, so that every split below is a middle, which the format
    /// need not write.
    pub halves: bool,
    /// Longest side of a tile.
    pub tile: f32,
    /// Longest side of a tile across whose halves cells are joined: a longer one keeps the cells of both as they are; 0 for any.
    pub tile_join: f32,
    /// Free pieces of fewer voxels than this are made solid.
    pub crumb: u32,
    /// Side of the least square hole that stays open however it lies to the voxels, up to two of them: without this one of
    /// under two may have no voxel no occluder touches; 0 for none.
    pub gap: f32,
    /// Share of the lines from space the top of an exterior's grid cannot be reached from that end on the back of a one sided
    /// surface, or on nothing, from which it is made solid; 0 for all of it.
    pub sealed: f32,
    /// Whether what lies in or faces a space so made solid is listed as if the space were still free, so in no cell for that:
    /// else it is listed in the free pieces near it, on the other side of the space's walls.
    pub sink: bool,
    /// Side in voxels of the cube of free ones such a space must hold to stay free whatever its lines end on; 0 for none.
    pub sealed_room: usize,
    /// Share of such a space's voxels below the terrain from which it is made solid whatever its lines end on: the space under
    /// the ground; 0 for none.
    pub sealed_under: f32,
    /// Side in voxels of the blocks such a space is judged by, each on the lines from its own voxels; 0 for as a whole.
    pub sealed_block: usize,
    /// Whether each such space or block of one is printed: the space's voxels, its own, the lines of 256 that end so, the cubes
    /// of 2, 3, 4, 6 and 8 the space holds, whether it was made solid, where it starts, the space's voxels below the terrain
    /// (counted only with [`Fine::sealed_under`]).
    pub sealed_why: bool,
    /// Share of the lines from a free piece of an interior's cube that end on the back of a one sided surface, or on
    /// nothing, from which it is outside the rooms and made solid; 1 for none.
    pub back: f32,
    /// Voxels past its own a target in solid ones is listed in free ones of, and how far those are looked for when there
    /// are none so near.
    pub near: usize,
    pub reach: usize,
    /// Cells of a tile for the solid voxels between two of its cells no opening joins there; 0 for none.
    pub skins: usize,
    /// Solid voxels in a row, along an axis or a diagonal, past which two free ones a line runs clear between get a face between
    /// their cells where the portals there are would not lead along it: a crack narrower than a voxel; 0 for none.
    pub crack: usize,
    /// Lines from each free voxel at a solid one into it: what they show past it that no portals lead to is listed in the last
    /// cell on the way. Backs of one sided surfaces and cracks under a voxel are seen through; 0 for none.
    pub through: usize,
    /// Lines of a voxel side that must show a target for it to be listed so, and of the 64 along a way that must run clear for
    /// [`Fine::crack`].
    pub agree: u32,
    /// Such lines start at no voxel from which more than this share of the lines all round meet the back of a one-sided surface; 1 or
    /// more: at all.
    pub void: f32,
    /// Spots where someone could stand from which lines all round do as those of [`Fine::through`] do, for what
    /// at least [`Fine::fill`] of a spot's [`ABOUT`] lines show; 0 for none.
    pub spots: usize,
    /// Others take other spots.
    pub seed: u64,
    /// Spots each cell someone could stand in has at least, as far as its floors have room for them [`crate::sight::CLOSE`] apart.
    pub each: usize,
    pub fill: u32,
    /// Whether a line meets all see-through surfaces and decals before its end and those laid on what it ends at, not the first few that
    /// are apart.
    pub veils: bool,
    /// Whether such a line, short of its target, has a portal it misses by under a voxel widened to it, and where none is so near gives the cell
    /// one, no wider than those lines, to a cell with what is seen through there and no way on: openings under a voxel.
    pub slits: bool,
    /// Lines from each place such a cell is seen from, a multiple of 64.
    pub past: usize,
    /// Whether every line of [`Fine::spots`] that meets a target counts for how far off it is seen, not only those short of it.
    pub far: bool,
    /// Whether what no tome lists gets cells that reach it, where those on lines from [`Fine::spots`] to it do not: the game hides it behind their
    /// far corners.
    pub unlisted: bool,
    /// How much of the view a shape is to fill along those lines for each that does not get to it, in square degrees.
    pub worth: f32,
    /// What a target listed in a joined cell for the first time counts, in units squared.
    pub list: f32,
    /// Whether that is over the portals the join does away with.
    pub gain: bool,
    /// How near the line between the middles of two voxels a surface must come to part them, for one layer of solid voxels
    /// behind each surface, see [`Grid::rasterise_thin`], in place of every voxel one touches; 0 for those.
    pub thin: f32,
    /// Whether a surface on the side between two voxels that both face one is in the voxel behind it, not in the lower.
    pub sides: bool,
    /// Solid voxels in a row past which the cell of a free voxel gets a face to the cell of the next free one, where no
    /// surface between their middles faces it: the back of a one sided wall is seen through. Needs `thin`; 0 for none.
    pub behind: usize,
    /// A target in a solid voxel is listed in the free ones before it that share a side with the voxel, and only where there
    /// are none in those found as [`Fine::near`] says.
    pub face: bool,
    /// How far round its box a target with no triangles that stay put is listed in the free voxels; under 0 for a voxel.
    pub loose: f32,
    /// How far the runtime grows portals, see [`uvd::TileSpec::block_scale`]; 0 for a voxel. A thin layer puts an opening's
    /// side within half a voxel of where it is.
    pub grow: f32,
    /// Whether a tome beside this one is let in only over the portals of each cell on the border, see [`uvd::Hints::open_sides`].
    pub open_sides: bool,
}

impl Fine {
    /// For an exterior cluster: a thin layer of voxels, lines from spots, what is all but enclosed or under the land made solid.
    pub fn exterior() -> Self {
        Self { past: 65536, voxel: 16.0, cover: 0.0, flush: 0.0, hides: 8192.0, hides_far: 2048.0, waste: 0.5, cap: 80, nodes: 57344, tile: 2048.0, tile_join: 0.0, crumb: 64, gap: 0.0, sealed: 0.25, sink: false, sealed_room: 0, sealed_under: 0.5, sealed_block: 0, sealed_why: false, back: 1.0, near: 2, reach: 3, skins: 8, crack: 0, through: 0, agree: 1, void: 1.0, spots: 16000, seed: 1, each: 0, fill: 1, veils: false, slits: true, far: false, unlisted: false, worth: 1.4, list: 0.0, gain: false, face: false, loose: -1.0, halves: true, thin: 0.5, sides: false, behind: 0, grow: 8.0, open_sides: true }
    }

    /// For an interior: nothing sealed, lists from the nearest free voxels, tiles as wide as vanilla's, lines that
    /// meet every see-through surface and all count for how far off a target is seen.
    pub fn interior() -> Self {
        Self { sealed: 0.0, sealed_under: 0.0, near: 1, tile: 8192.0, agree: 8, void: 0.25, veils: true, far: true, unlisted: true, ..Self::exterior() }
    }
}

/// Voxels along a cube, and cubes along the least tile.
const CUBE: usize = 8;
const STEP: usize = 4;
const RAYS: u32 = 48;
const SOLID: u32 = u32::MAX;
/// Past the tome's sides.
pub(crate) const OUTSIDE: u32 = u32::MAX - 1;
/// Lines from each of [`Fine::spots`].
const ABOUT: usize = 4096;
/// Portals a cell may have before joining stops: the game draws nothing from some views of cells with hundreds.
const MOST_FACES: usize = 120;

/// Where free voxels of two pieces, or of one and the tome's side, touch on the high side of `cube` along `axis`; on its low
/// side for `low`, which only the tome's side is on.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Contact {
    a: u32,
    b: u32,
    axis: u8,
    /// 1 on the low side.
    low: u8,
    cube: [u16; 3],
    /// By the next axis, then by the one after it times [`CUBE`].
    mask: u64,
}

impl Contact {
    fn area(&self) -> u32 {
        self.mask.count_ones()
    }

    fn plane(&self) -> usize {
        (usize::from(self.cube[usize::from(self.axis)]) + usize::from(1 - self.low)) * CUBE
    }

    /// Voxel bounds on the two axes after its own.
    fn rect(&self) -> [[usize; 2]; 2] {
        let k = usize::from(self.axis);
        let row = self.mask.to_le_bytes().iter().fold(0u8, |r, b| r | b);
        let rows = self.mask.trailing_zeros() as usize / CUBE..8 - self.mask.leading_zeros() as usize / CUBE;
        let o = [(k + 1) % 3, (k + 2) % 3].map(|k| usize::from(self.cube[k]) * CUBE);
        [[o[0] + row.trailing_zeros() as usize, o[0] + 8 - row.leading_zeros() as usize], [o[1] + rows.start, o[1] + rows.end]]
    }

    /// The voxel at its `n`th open face, on `a`'s side.
    fn voxel(&self, n: u32) -> [usize; 3] {
        let (bit, k) = (nth(self.mask, n), usize::from(self.axis));
        let mut v = self.cube.map(|c| usize::from(c) * CUBE);
        v[(k + 1) % 3] += bit % CUBE;
        v[(k + 2) % 3] += bit / CUBE;
        v[k] += if self.low == 1 { 0 } else { CUBE - 1 };
        v
    }
}

/// The place of the set bit of `m` that `n` others are below.
fn nth(m: u64, n: u32) -> usize {
    const EACH: u64 = 0x0101_0101_0101_0101;
    const IN_BYTE: [[u8; 8]; 256] = {
        let mut t = [[0; 8]; 256];
        let mut b = 0;
        while b < 256 {
            let (mut bit, mut n) = (0, 0);
            while bit < 8 {
                if b >> bit & 1 != 0 {
                    t[b][n] = bit as u8;
                    n += 1;
                }
                bit += 1;
            }
            b += 1;
        }
        t
    };
    // by byte, the bits set in it and those below it
    let c = m - (m >> 1 & EACH * 0x55);
    let c = (c & EACH * 0x33) + (c >> 2 & EACH * 0x33);
    let c = (c + (c >> 4) & EACH * 0x0f).wrapping_mul(EACH);
    // the first byte with more than `n`
    let from = ((c | EACH * 0x80) - EACH * u64::from(n + 1) & EACH * 0x80).trailing_zeros() & 56;
    let below = (c << 8 >> from) as u8;
    from as usize + usize::from(IN_BYTE[(m >> from) as usize & 0xff][n as usize - usize::from(below)])
}

#[derive(Clone, Copy)]
enum Cube<'a> {
    One(u32),
    Many(Labels<'a>),
}

/// The pieces of a cube with more than one, or with solid voxels too.
#[derive(Clone, Copy)]
struct Labels<'a> {
    first: u32,
    /// By voxel, as [`Cubes`] has them.
    of: &'a [u16],
}

impl Labels<'_> {
    fn name(&self, l: u16) -> u32 {
        if l == Cubes::NONE { SOLID } else { self.first + u32::from(l) }
    }

    fn at(&self, i: usize) -> u32 {
        self.name(self.of[i])
    }

    fn iter(&self) -> impl Iterator<Item = u32> {
        self.of.iter().map(|&l| self.name(l))
    }
}

/// The pieces of free space in each cube.
struct Pieces {
    /// In cubes.
    dims: [usize; 3],
    own: Cubes,
    count: usize,
}

impl Pieces {
    fn new(g: &Grid) -> Self {
        let dims = g.dims.map(|d| d / CUBE);
        let made: Vec<(u32, u32, Option<Box<[u16; CUBE * CUBE * CUBE]>>)> = (0..dims.iter().product::<usize>())
            .into_par_iter()
            .map(|c| {
                let o = [c % dims[0], c / dims[0] % dims[1], c / dims[0] / dims[1]].map(|c| c * CUBE);
                let at = |i: usize| [i % CUBE, i / CUBE % CUBE, i / CUBE / CUBE];
                const { assert!(CUBE == 8, "a row of a cube is a byte") };
                let rows: [u8; CUBE * CUBE] = std::array::from_fn(|r| g.word(o[0], o[1] + r % CUBE, o[2] + r / CUBE) as u8);
                if rows == [u8::MAX; CUBE * CUBE] {
                    return (0, Cubes::SOLID, None);
                }
                if rows == [0; CUBE * CUBE] {
                    return (1, Cubes::ONE, None);
                }
                let mut l = Box::new([Cubes::NONE; CUBE * CUBE * CUBE]);
                let free = |i: usize| rows[i / CUBE] >> (i % CUBE) & 1 == 0;
                let (mut n, mut todo) = (0, Vec::new());
                for s in 0..l.len() {
                    if !free(s) || l[s] != Cubes::NONE {
                        continue;
                    }
                    l[s] = n;
                    todo.push(s);
                    while let Some(i) = todo.pop() {
                        let v = at(i);
                        for (k, step) in [1, CUBE, CUBE * CUBE].into_iter().enumerate() {
                            for j in [(v[k] > 0).then(|| i - step), (v[k] + 1 < CUBE).then(|| i + step)].into_iter().flatten() {
                                if free(j) && l[j] == Cubes::NONE {
                                    l[j] = n;
                                    todo.push(j);
                                }
                            }
                        }
                    }
                    n += 1;
                }
                (u32::from(n), 0, Some(l))
            })
            .collect();
        let mut own = Cubes { cubes: Vec::with_capacity(made.len() + 1), labels: Vec::new() };
        let mut count = 0;
        for (n, how, labels) in made {
            own.cubes.push([count, if labels.is_some() { own.labels.len() as u32 / 2 } else { how }]);
            own.labels.extend(labels.iter().flat_map(|l| l.iter()));
            count += n;
        }
        own.cubes.push([count, Cubes::DEAD]);
        let dead: Vec<usize> = (0..own.cubes.len() - 1)
            .into_par_iter()
            .filter(|&i| {
                let c = [i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]];
                let about = |k: usize| c[k].saturating_sub(1)..(c[k] + 2).min(dims[k]);
                own.cubes[i][1] == Cubes::SOLID && about(2).all(|z| about(1).all(|y| about(0).all(|x| own.cubes[x + dims[0] * (y + dims[1] * z)][1] == Cubes::SOLID)))
            })
            .collect();
        dead.into_iter().for_each(|i| own.cubes[i][1] = Cubes::DEAD);
        Self::of(g, own)
    }

    fn of(g: &Grid, own: Cubes) -> Self {
        Self { dims: g.dims.map(|d| d / CUBE), count: own.cubes[own.cubes.len() - 1][0] as usize, own }
    }

    fn cube(&self, c: [usize; 3]) -> Cube<'_> {
        match self.own.cubes[c[0] + self.dims[0] * (c[1] + self.dims[1] * c[2])] {
            [_, Cubes::SOLID | Cubes::DEAD] => Cube::One(SOLID),
            [first, Cubes::ONE] => Cube::One(first),
            [first, at] => Cube::Many(Labels { first, of: &self.own.labels[2 * at as usize..][..CUBE * CUBE * CUBE] }),
        }
    }

    fn at(&self, v: [usize; 3]) -> u32 {
        match self.cube(v.map(|v| v / CUBE)) {
            Cube::One(l) => l,
            Cube::Many(l) => l.at(v[0] % CUBE + CUBE * (v[1] % CUBE + CUBE * (v[2] % CUBE))),
        }
    }

    /// Adds to `out` what [`Self::at`] has for each voxel of a row.
    fn row(&self, x: std::ops::Range<usize>, y: usize, z: usize, out: &mut Vec<u32>) {
        let mut at = x.start;
        while at < x.end {
            let end = ((at / CUBE + 1) * CUBE).min(x.end);
            match self.cube([at / CUBE, y / CUBE, z / CUBE]) {
                Cube::One(l) => out.resize(out.len() + end - at, l),
                Cube::Many(l) => {
                    let row = CUBE * (y % CUBE + CUBE * (z % CUBE));
                    out.extend(l.of[row + at % CUBE..][..end - at].iter().map(|&o| l.name(o)));
                }
            }
            at = end;
        }
    }

    /// Those of a cube.
    fn number(&self, c: [usize; 3]) -> std::ops::Range<usize> {
        let at = c[0] + self.dims[0] * (c[1] + self.dims[1] * c[2]);
        self.own.cubes[at][0] as usize..self.own.cubes[at + 1][0] as usize
    }

    /// The voxels of each.
    fn bits(&self) -> Vec<Bits> {
        self.own.cubes[..self.own.cubes.len() - 1]
            .par_iter()
            .zip(&self.own.cubes[1..])
            .flat_map_iter(|(&[first, how], &[next, _])| {
                let mut of = vec![[if how == Cubes::ONE { u64::MAX } else { 0 }; CUBE]; (next - first) as usize];
                if !matches!(how, Cubes::ONE | Cubes::SOLID | Cubes::DEAD) {
                    let labels = &self.own.labels[2 * how as usize..][..CUBE * CUBE * CUBE];
                    for (r, row) in labels.chunks_exact(CUBE).enumerate() {
                        let (z, at) = (r / CUBE, r % CUBE * CUBE);
                        if row.iter().fold(0, |d, l| d | (l ^ row[0])) == 0 {
                            if row[0] != Cubes::NONE {
                                of[usize::from(row[0])][z] |= 0xff << at;
                            }
                            continue;
                        }
                        for (x, &l) in row.iter().enumerate().filter(|l| *l.1 != Cubes::NONE) {
                            of[usize::from(l)][z] |= 1 << (at + x);
                        }
                    }
                }
                of
            })
            .collect()
    }

    fn contacts(&self) -> Vec<Contact> {
        (0..self.own.cubes.len() - 1)
            .into_par_iter()
            .flat_map_iter(|i| {
                let c = [i % self.dims[0], i / self.dims[0] % self.dims[1], i / self.dims[0] / self.dims[1]];
                let mut out: Vec<Contact> = Vec::new();
                for (k, low) in [(0, false), (1, false), (2, false), (0, true), (1, true), (2, true)] {
                    let edge = if low { c[k] == 0 } else { c[k] + 1 == self.dims[k] };
                    if low && !edge {
                        continue;
                    }
                    let from = out.len();
                    let mut other = c;
                    other[k] += usize::from(!low);
                    let there = (!edge).then(|| self.cube(other));
                    let label = |c: Cube, v: [usize; 3]| match c {
                        Cube::One(l) => l,
                        Cube::Many(l) => l.at(v[0] + CUBE * (v[1] + CUBE * v[2])),
                    };
                    let here = self.cube(c);
                    if matches!(here, Cube::One(SOLID)) || matches!(there, Some(Cube::One(SOLID))) {
                        continue;
                    }
                    if let (Cube::One(a), None | Some(Cube::One(_))) = (here, there) {
                        let b = match there { Some(Cube::One(b)) => b, _ => OUTSIDE };
                        out.push(Contact { a, b, axis: k as u8, low: low.into(), cube: c.map(|c| c as u16), mask: u64::MAX });
                        continue;
                    }
                    for bit in 0..CUBE * CUBE {
                        let mut v = [0; 3];
                        v[k] = if low { 0 } else { CUBE - 1 };
                        v[(k + 1) % 3] = bit % CUBE;
                        v[(k + 2) % 3] = bit / CUBE;
                        let a = label(here, v);
                        v[k] = 0;
                        let b = there.map_or(OUTSIDE, |t| label(t, v));
                        if a == SOLID || b == SOLID {
                            continue;
                        }
                        match out[from..].iter_mut().find(|c| (c.a, c.b) == (a, b)) {
                            Some(c) => c.mask |= 1 << bit,
                            None => out.push(Contact { a, b, axis: k as u8, low: low.into(), cube: c.map(|c| c as u16), mask: 1 << bit }),
                        }
                    }
                }
                out
            })
            .collect()
    }
}

/// Voxels of a cube, a word for each layer along Z and in it a byte for each row along Y.
type Bits = [u64; CUBE];

fn both_of(a: Bits, b: Bits) -> Bits {
    std::array::from_fn(|z| a[z] & b[z])
}

fn any_of(a: Bits, b: Bits) -> Bits {
    std::array::from_fn(|z| a[z] | b[z])
}

/// The low side of each row.
const LOW: u64 = 0x0101_0101_0101_0101;

/// Those of a cube within a voxel of `m`, of the cube `d` cubes from it on each axis; with `sides` those a side apart alone, for cubes that
/// share one.
fn reached(m: &Bits, d: [isize; 3], sides: bool) -> Bits {
    let along = |w: u64| match d[0] {
        0 if sides => w,
        0 => w | (w & !(LOW << 7)) << 1 | w >> 1 & !(LOW << 7),
        1 => (w & LOW) << 7,
        _ => w >> 7 & LOW,
    };
    let across = |w: u64| match d[1] {
        0 if sides => w,
        0 => w | w << 8 | w >> 8,
        1 => w << 56,
        _ => w >> 56,
    };
    let own = m.map(|w| if w == 0 { 0 } else { across(along(w)) });
    match d[2] {
        0 if sides => own,
        0 => std::array::from_fn(|z| own[z] | if z > 0 { own[z - 1] } else { 0 } | own.get(z + 1).unwrap_or(&0)),
        1 => std::array::from_fn(|z| if z == CUBE - 1 { own[0] } else { 0 }),
        _ => std::array::from_fn(|z| if z == 0 { own[CUBE - 1] } else { 0 }),
    }
}

/// The bounds of some and how many they are.
fn bounds(m: &Bits) -> (VBox, usize) {
    let all = m.iter().fold(0, |a, w| a | w);
    let row = all.to_le_bytes().iter().fold(0u8, |r, b| r | b);
    let layers = m.iter().enumerate().fold(0u8, |l, (z, w)| l | u8::from(*w != 0) << z);
    let of = |b: u8| (b.trailing_zeros() as usize, CUBE - b.leading_zeros() as usize);
    let [x, y, z] = [of(row), (all.trailing_zeros() as usize / CUBE, CUBE - all.leading_zeros() as usize / CUBE), of(layers)];
    (VBox { lo: [x.0, y.0, z.0], hi: [x.1, y.1, z.1] }, m.iter().map(|w| w.count_ones() as usize).sum())
}

/// Those a side apart from `m` in its own cube.
fn beside(m: &Bits) -> Bits {
    std::array::from_fn(|z| {
        let w = m[z];
        (w & !(LOW << 7)) << 1 | w >> 1 & !(LOW << 7) | w << 8 | w >> 8 | if z > 0 { m[z - 1] } else { 0 } | m.get(z + 1).unwrap_or(&0)
    })
}

/// The parts of a cube with voxels of more than one of `names`, of all that halving it by its Z, Y and X in turn makes: the splits of
/// a tree that has them all.
fn parts_of_many(names: &mut [Bits]) -> usize {
    let (mut keep, mut n) = (u64::MAX, 0);
    let mut count = |names: &[Bits], layers: usize| {
        for z in 0..layers {
            let of_many = names.iter().fold((0, 0), |(any, many), m| (any | m[z], many | any & m[z])).1;
            n += u64::count_ones(of_many) as usize;
        }
    };
    for (half, layers) in [(1, 8), (2, 4), (4, 2)] {
        for step in [half, half * CUBE] {
            keep &= match step { 1 => 0x5555_5555_5555_5555, 2 => 0x3333_3333_3333_3333, 4 => 0x0f0f_0f0f_0f0f_0f0f, 8 => 0x00ff_00ff_00ff_00ff, 16 => 0x0000_ffff_0000_ffff, _ => 0xffff_ffff };
            names.iter_mut().flat_map(|m| &mut m[..layers]).for_each(|w| *w = (*w | *w >> step) & keep);
            count(names, layers);
        }
        names.iter_mut().for_each(|m| (0..layers / 2).for_each(|z| m[z] = m[2 * z] | m[2 * z + 1]));
        count(names, layers / 2);
    }
    n
}

pub(crate) fn noise(i: u64) -> u64 {
    let mut z = i.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ z >> 31
}

/// The voxels of a [`Grid`] a cube after another, each in one cache line, as lines are walked.
struct Cubed {
    /// Bits from a cube to the next on each axis.
    by: [usize; 3],
    cubes: Vec<Packed>,
    open: Open,
}

/// How far about a voxel all are free, by blocks of 4 voxels a side.
struct Open {
    /// Words from a row of blocks to the next, and from a layer.
    by: [usize; 2],
    /// A bit for each of 64 blocks in a row, per number of blocks in [`Self::FAR`] whether none that near has a solid voxel.
    words: Vec<[u64; Self::FAR.len()]>,
}

impl Open {
    const FAR: [usize; 4] = [1, 2, 4, 8];

    fn new(cubes: &[Packed], dims: [usize; 3]) -> Self {
        let blocks = dims.map(|d| 2 * d);
        let row = blocks[0].div_ceil(64);
        let layer = row * blocks[1];
        let mut solid = vec![0u64; layer * blocks[2]];
        solid.par_chunks_mut(2 * layer).zip(cubes.par_chunks(dims[0] * dims[1])).for_each(|(solid, cubes)| {
            for (i, c) in cubes.iter().enumerate() {
                let (x, y) = (2 * (i % dims[0]), 2 * (i / dims[0]));
                for z in 0..2 {
                    let of = c.0[4 * z..][..4].iter().fold(0, |a, b| a | b);
                    for y1 in 0..2 {
                        let half = (of >> (32 * y1)) as u32;
                        let two = u64::from(half & 0x0F0F_0F0F != 0) | u64::from(half & 0xF0F0_F0F0 != 0) << 1;
                        solid[x / 64 + row * (y + y1) + layer * z] |= two << (x % 64);
                    }
                }
            }
        });
        // with those of the blocks on both sides along an axis
        let beside = |of: Vec<u64>, step: usize, line: usize| -> Vec<u64> {
            of.par_chunks(line).flat_map_iter(|of| (0..of.len()).map(move |i| of[i] | i.checked_sub(step).map_or(0, |i| of[i]) | of.get(i + step).copied().unwrap_or(0))).collect()
        };
        let mut words = vec![[0; Self::FAR.len()]; solid.len()];
        let mut near = 0;
        for (level, far) in Self::FAR.into_iter().enumerate() {
            while near < far {
                let along: Vec<u64> = solid.par_chunks(row).flat_map_iter(|of| {
                    (0..of.len()).map(move |i| of[i] | of[i] << 1 | of[i] >> 1 | if i > 0 { of[i - 1] >> 63 } else { 0 } | of.get(i + 1).map_or(0, |w| w << 63))
                }).collect();
                let all = along.len();
                solid = beside(beside(along, row, layer), layer, all);
                near += 1;
            }
            words.iter_mut().zip(&solid).for_each(|(w, s)| w[level] = !s);
        }
        Self { by: [row, layer], words }
    }

    /// Steps of up to a voxel on each axis from `v` that pass through free ones alone.
    fn steps(&self, v: [usize; 3]) -> usize {
        let [x, y, z] = v.map(|v| v / 4);
        let w = &self.words[x / 64 + self.by[0] * y + self.by[1] * z];
        let far = w.iter().map(|w| w >> (x % 64) & 1).sum::<u64>();
        2 << far & !3
    }
}

#[derive(Clone, Copy)]
#[repr(align(64))]
struct Packed([u64; CUBE]);

impl Cubed {
    fn new(g: &Grid) -> Self {
        let dims = g.dims.map(|d| d.div_ceil(CUBE));
        let mut cubes = vec![Packed([0; CUBE]); dims[0] * dims[1] * dims[2]];
        cubes.par_chunks_mut(dims[0]).enumerate().for_each(|(i, cubes)| {
            let (y, z) = (i % dims[1] * CUBE, i / dims[1] * CUBE);
            for j in 0..CUBE * CUBE {
                let (y, z) = (y + j % CUBE, z + j / CUBE);
                if y >= g.dims[1] || z >= g.dims[2] {
                    continue;
                }
                for (at, cubes) in cubes.chunks_mut(8).enumerate() {
                    let row = g.word(at * 64, y, z).to_le_bytes();
                    cubes.iter_mut().zip(row).for_each(|(c, r)| c.0[j / CUBE] |= u64::from(r) << (j % CUBE * CUBE));
                }
            }
        });
        const BITS: usize = CUBE * CUBE * CUBE;
        Self { by: [BITS, BITS * dims[0], BITS * dims[0] * dims[1]], open: Open::new(&cubes, dims), cubes }
    }

    /// What `v` on axis `k` adds to the place of a voxel.
    fn along(&self, k: usize, v: usize) -> usize {
        v / CUBE * self.by[k] + (v % CUBE << (3 * k))
    }

    fn get(&self, i: usize) -> bool {
        self.cubes[i / 512].0[i / 64 % CUBE] >> (i % 64) & 1 != 0
    }
}

/// Whether a solid voxel is on the line from `p` to `q`; in a `thin` layer also whether no way through the sides of free
/// voxels leads from one voxel on the line to the next, which a step along two axes may be past.
fn blocked(g: &Cubed, p: [usize; 3], q: [usize; 3], thin: bool) -> bool {
    let n = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap_or(0);
    // the voxel at step i, (p * (n - i) + q * i + n / 2) / n, in fractions of 2^40: `per` is less than one over a division by `n`, so a sum of up
    // to 2^40 / n of it rounds as that does
    const PER: [u64; 1024] = {
        let mut t = [0; 1024];
        let mut n = 1;
        while n < t.len() {
            t[n] = (1 << 40) / n as u64 + 1;
            n += 1;
        }
        t
    };
    let per = PER.get(n).copied().unwrap_or_else(|| (1 << 40) / n as u64 + 1);
    let step: [u64; 3] = std::array::from_fn(|k| (q[k] as u64).wrapping_sub(p[k] as u64).wrapping_mul(per));
    let mut v: [u64; 3] = std::array::from_fn(|k| (p[k] * n + n / 2) as u64 * per);
    debug_assert!((p.into_iter().chain(q).max().unwrap_or(0) * n + n) * n < 1 << 40);
    let mut a: [usize; 3] = std::array::from_fn(|k| g.along(k, p[k]));
    let mut i = 0;
    while i < n {
        if i % 4 == 0 {
            let clear = g.open.steps(v.map(|v| (v >> 40) as usize));
            if clear > 0 {
                i += clear;
                if i >= n {
                    return false;
                }
                (0..3).for_each(|k| v[k] = v[k].wrapping_add(step[k].wrapping_mul(clear as u64)));
                a = std::array::from_fn(|k| g.along(k, (v[k] >> 40) as usize));
                continue;
            }
        }
        // without a branch that depends on the line, but where it ends
        i += 1;
        (0..3).for_each(|k| v[k] = v[k].wrapping_add(step[k]));
        let b: [usize; 3] = std::array::from_fn(|k| g.along(k, (v[k] >> 40) as usize));
        if g.get(b[0] + b[1] + b[2]) & (i < n) {
            return true;
        }
        if thin {
            // the voxels a step along one axis leads to, and those along all but one
            let one = [b[0] + a[1] + a[2], a[0] + b[1] + a[2], a[0] + a[1] + b[2]].map(|i| !g.get(i));
            let two = [a[0] + b[1] + b[2], b[0] + a[1] + b[2], b[0] + b[1] + a[2]].map(|i| !g.get(i));
            let open = one[0] & (two[1] | two[2]) | one[1] & (two[0] | two[2]) | one[2] & (two[0] | two[1]);
            let straight = (0..3).map(|k| usize::from(a[k] != b[k])).sum::<usize>() == 1;
            if !(open | straight) {
                return true;
            }
        }
        a = b;
    }
    false
}

/// Numbers by the piece they were given with, in the order they came.
struct ByPiece {
    from: Vec<usize>,
    all: Vec<u32>,
}

impl ByPiece {
    fn new(pieces: usize, given: impl Iterator<Item = (u32, u32)> + Clone) -> Self {
        let mut from = vec![0; pieces + 1];
        given.clone().for_each(|(p, _)| from[p as usize + 1] += 1);
        (0..pieces).for_each(|p| from[p + 1] += from[p]);
        let (mut next, mut all) = (from.clone(), vec![0; from[pieces]]);
        for (p, n) in given {
            all[next[p as usize]] = n;
            next[p as usize] += 1;
        }
        Self { from, all }
    }

    fn of(&self, p: u32) -> &[u32] {
        &self.all[self.from[p as usize]..self.from[p as usize + 1]]
    }
}

/// Some pieces as one cell.
#[derive(Clone, Default)]
struct Group {
    pieces: Vec<u32>,
    /// Those with anything but itself.
    contacts: Vec<u32>,
    bounds: Option<VBox>,
    volume: usize,
    targets: Vec<u32>,
}

fn around(a: &VBox, b: &VBox) -> VBox {
    VBox { lo: std::array::from_fn(|k| a.lo[k].min(b.lo[k])), hi: std::array::from_fn(|k| a.hi[k].max(b.hi[k])) }
}

/// The cubes with a solid voxel in them or a voxel under their low sides, as how many are below each on every axis.
struct Clear {
    /// In cubes and one more.
    dims: [usize; 3],
    below: Vec<u32>,
}

impl Clear {
    fn new(g: &Grid) -> Self {
        let dims = g.dims.map(|d| d / CUBE + 1);
        let row = dims[0];
        let layer = row * dims[1];
        let mut below = vec![0; layer * dims[2]];
        below.par_chunks_mut(layer).enumerate().skip(1).for_each(|(z, below)| {
            for (y, below) in below.chunks_mut(row).enumerate().skip(1) {
                for (x, n) in below.iter_mut().enumerate().skip(1) {
                    let lo = [x, y, z].map(|c| ((c - 1) * CUBE).saturating_sub(1));
                    let mask = (1 << (x * CUBE - lo[0])) - 1;
                    *n = u32::from((lo[2]..z * CUBE).any(|z| (lo[1]..y * CUBE).any(|y| g.word(lo[0], y, z) & mask != 0)));
                }
            }
        });
        for (step, line) in [(1, row), (row, layer), (layer, below.len())] {
            (0..below.len()).filter(|i| i % line >= step).for_each(|i| below[i] += below[i - step]);
        }
        Self { dims, below }
    }

    /// Whether no voxel of the cubes `b` is in is solid, nor any just under the low sides of those.
    fn of(&self, b: &VBox) -> bool {
        let (lo, hi) = (b.lo.map(|v| v / CUBE), b.hi.map(|v| v.div_ceil(CUBE)));
        let at = |x: usize, y: usize, z: usize| self.below[x + self.dims[0] * (y + self.dims[1] * z)];
        let to = |z: usize| at(hi[0], hi[1], z) + at(lo[0], lo[1], z) - at(lo[0], hi[1], z) - at(hi[0], lo[1], z);
        to(hi[2]) == to(lo[2])
    }
}

struct Joining<'a> {
    g: &'a Grid,
    /// What blocks the lines a join is reckoned by.
    walls: &'a Cubed,
    /// Of those.
    clear: &'a Clear,
    near: &'a Grid,
    pieces: &'a Pieces,
    /// [`Pieces::bits`].
    bits: &'a [Bits],
    contacts: &'a [Contact],
    /// Per piece, its group's place among those being joined, then its cell.
    of: &'a [AtomicU32],
    /// Per contact, its place among those of the group of its `a`, and of its `b`.
    place: &'a [[AtomicU32; 2]],
    s: &'a Fine,
}

/// Contacts of a group that lead to the other of a pair, in its order: the area of those before each that lead elsewhere, and of
/// those to the other up to it.
type Shared = Vec<(u32, u32)>;

/// The area of a group's contacts up to each, and per [`Sums::STEP`] of it the first that goes past; empty until asked for.
#[derive(Default)]
struct Sums {
    to: Vec<u32>,
    first: Vec<u32>,
}

impl Sums {
    /// The most a contact has.
    const STEP: u32 = (CUBE * CUBE) as u32;

    fn new(areas: impl ExactSizeIterator<Item = u32>) -> Self {
        let mut s = Self { to: Vec::with_capacity(areas.len()), first: Vec::with_capacity(areas.len() + 1) };
        let mut n = 0;
        for (area, at) in areas.zip(0..) {
            n += area;
            s.to.push(n);
            if s.first.len() as u32 * Self::STEP < n {
                s.first.push(at);
            }
        }
        s
    }

    /// The contact the `n`th of the area is in, and how much of that is before it.
    fn at(&self, n: u32) -> (usize, u32) {
        let mut at = self.first[(n / Self::STEP) as usize] as usize;
        while self.to[at] <= n {
            at += 1;
        }
        (at, if at == 0 { 0 } else { self.to[at - 1] })
    }
}

/// Two groups that touch and what joining them costs, by as many of the [`RAYS`] lines as are cast.
struct Way {
    /// What it costs, no more than with every line cast, then how much of the box of both they leave, then the pair: bits of numbers no less
    /// than 0, in whose order they are.
    key: [u64; 2],
    cast: u32,
    shut: u32,
    made: [u32; 2],
    /// Of both, once a line is cast, with the area each has that leads elsewhere, and what they cost whatever the lines find.
    shared: Option<Box<([Shared; 2], [u32; 2], f32)>>,
}

impl Way {
    fn new(left: f32, pair: [u32; 2], made: [u32; 2]) -> Self {
        debug_assert!(left.is_sign_positive());
        Self { key: [u64::from(left.to_bits()), 0], cast: 0, shut: 0, made, shared: None }.of(pair)
    }

    fn of(self, pair: [u32; 2]) -> Self {
        Self { key: [self.key[0], u64::from(pair[0]) << 32 | u64::from(pair[1])], ..self }
    }

    fn pair(&self) -> [u32; 2] {
        [(self.key[1] >> 32) as u32, self.key[1] as u32]
    }

    fn cost(&self) -> f32 {
        f32::from_bits((self.key[0] >> 32) as u32)
    }
}

impl PartialEq for Way {
    fn eq(&self, o: &Self) -> bool {
        self.key == o.key
    }
}

impl Eq for Way {}

impl PartialOrd for Way {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Way {
    fn cmp(&self, o: &Self) -> Ordering {
        let key = |w: &Self| u128::from(w.key[0]) << 64 | u128::from(w.key[1]);
        key(o).cmp(&key(self))
    }
}

impl Joining<'_> {
    /// The group across contact `c` from group `i`, if among those of the box `b` in voxels.
    fn across(&self, c: &Contact, b: &VBox, i: u32) -> Option<u32> {
        let k = usize::from(c.axis);
        if c.b == OUTSIDE || c.plane() <= b.lo[k] || c.plane() >= b.hi[k] {
            return None;
        }
        let (x, y) = (self.of[c.a as usize].load(Relaxed), self.of[c.b as usize].load(Relaxed));
        Some(if x == i { y } else { x })
    }

    /// Drops the contacts of `g`, group `i`, with itself.
    fn tidy(&self, g: &mut Group, i: u32, b: &VBox) {
        g.contacts.retain(|&c| self.across(&self.contacts[c as usize], b, i) != Some(i));
    }

    /// [`Self::tidy`], then the area of `g`'s contacts up to each. Keeps the place of those that lead to other groups.
    fn placed(&self, g: &mut Group, i: u32, b: &VBox) -> Sums {
        self.tidy(g, i, b);
        Sums::new(g.contacts.iter().enumerate().map(|(at, &c)| {
            let own = &self.contacts[c as usize];
            if self.across(own, b, i).is_some() {
                let side = usize::from(self.of[own.a as usize].load(Relaxed) != i);
                self.place[c as usize][side].store(at as u32, Relaxed);
            }
            own.area()
        }))
    }

    /// What the groups of `pair`, each with its [`Self::placed`], have to each other, and the area of the rest of each.
    fn shared(&self, of: [(&Group, &Sums); 2], b: &VBox, pair: [u32; 2]) -> ([Shared; 2], [u32; 2]) {
        let few = usize::from(of[1].0.contacts.len() < of[0].0.contacts.len());
        let mut at: [Shared; 2] = Default::default();
        for &c in &of[few].0.contacts {
            let own = &self.contacts[c as usize];
            if self.across(own, b, pair[few]) == Some(pair[1 - few]) {
                let side = usize::from(self.of[own.a as usize].load(Relaxed) != pair[0]);
                for (k, at) in at.iter_mut().enumerate() {
                    at.push((self.place[c as usize][side ^ k].load(Relaxed), own.area()));
                }
            }
        }
        let mut left = [0; 2];
        for ((at, (_, sums)), left) in at.iter_mut().zip(of).zip(&mut left) {
            at.sort_unstable();
            let mut n = 0;
            for a in at.iter_mut() {
                n += a.1;
                *a = (sums.to[a.0 as usize] - n, n);
            }
            *left = sums.to.last().map_or(0, |s| s - n);
        }
        (at, left)
    }

    /// The voxel at the `n`th open face of a group's contacts but those `shared`.
    fn pick(&self, (g, sums): (&Group, &Sums), shared: &Shared, n: u32) -> [usize; 3] {
        let n = n + shared[..shared.partition_point(|s| s.0 <= n)].last().map_or(0, |s| s.1);
        let (at, before) = sums.at(n);
        self.contacts[g.contacts[at] as usize].voxel(n - before)
    }

    /// Casts the lines of `w`, between two of `groups`, whose [`Self::placed`] is made if needed and not in `sums`, until it costs more than
    /// `most` or none are left.
    fn cast(&self, w: &mut Way, groups: &mut [Group], sums: &mut [Sums], b: &VBox, most: f32) {
        let (pair, left) = (w.pair(), w.key[0] & u64::from(u32::MAX));
        let key = |cost: f32| u64::from(cost.to_bits()) << 32 | left;
        // a contact's voxel may be the one under the group's low side
        let clear = w.cast == 0 && {
            let [x, y] = pair.map(|i| groups[i as usize].bounds.expect("a piece"));
            self.clear.of(&around(&x, &y))
        };
        if !clear || self.s.list > 0.0 {
            for i in pair {
                let sums = &mut sums[i as usize];
                if sums.to.is_empty() {
                    *sums = self.placed(&mut groups[i as usize], i, b);
                }
            }
        }
        let [x, y] = pair.map(|i| &groups[i as usize]);
        let more = || if self.s.list > 0.0 {
            let both = x.targets.iter().filter(|t| y.targets.binary_search(t).is_ok()).count();
            let gone = if self.s.gain { self.gone(x, y, b, pair).max(1) } else { 1 };
            (x.targets.len() + y.targets.len() - 2 * both) as f32 * self.s.list / gone as f32
        } else { 0.0 };
        if clear {
            (w.key[0], w.cast) = (key(more()), RAYS);
            return;
        }
        let both = [(x, &sums[pair[0] as usize]), (y, &sums[pair[1] as usize])];
        let of = w.shared.get_or_insert_with(|| {
            let (shared, left) = self.shared(both, b, pair);
            Box::new((shared, left, more()))
        });
        let ([p, q], [n, m], more) = &**of;
        let (n, m, more) = (*n, *m, *more);
        if n == 0 || m == 0 {
            (w.key[0], w.cast) = (key(more), RAYS);
            return;
        }
        let at = |n: u32, r: u64| (r % u64::from(n)) as u32;
        let seed = u64::from(x.pieces[0]) << 32 | u64::from(y.pieces[0]);
        let unit = self.g.size * self.g.size;
        while w.cast < RAYS {
            let r = u64::from(w.cast);
            w.shut += u32::from(blocked(self.walls, self.pick(both[0], p, at(n, noise(seed ^ r << 20))), self.pick(both[1], q, at(m, noise(seed ^ r << 20 ^ 1 << 19))), self.s.thin > 0.0));
            w.cast += 1;
            let cost = w.shut as f32 / RAYS as f32 * n.min(m) as f32 * unit + more;
            w.key[0] = key(cost);
            if cost > most {
                break;
            }
        }
    }

    /// How many fewer [`Self::planes`] the two of `pair`, `x` and `y`, have as one.
    fn gone(&self, x: &Group, y: &Group, b: &VBox, pair: [u32; 2]) -> usize {
        let of = |g: &Group, own: u32| {
            let mut v: Vec<(u32, u8, usize)> = g.contacts.iter().map(|&c| {
                let c = &self.contacts[c as usize];
                (self.across(c, b, own).unwrap_or(OUTSIDE), c.axis, c.plane())
            }).collect();
            v.sort_unstable();
            v.dedup();
            v
        };
        let (p, q) = (of(x, pair[0]), of(y, pair[1]));
        let mut both: Vec<_> = p.iter().chain(&q).filter(|p| !pair.contains(&p.0)).collect();
        both.sort_unstable();
        both.dedup();
        p.len() + q.len() - both.len()
    }

    /// [`Self::tidy`], and adds the others `g` touches to `beside`, each once. `seen` is false for all.
    fn settle(&self, g: &mut Group, i: u32, b: &VBox, seen: &mut [bool], beside: &mut Vec<u32>) {
        let from = beside.len();
        g.contacts.retain(|&c| {
            let other = self.across(&self.contacts[c as usize], b, i);
            if let Some(o) = other.filter(|&o| o != i && !seen[o as usize]) {
                seen[o as usize] = true;
                beside.push(o);
            }
            other != Some(i)
        });
        beside[from..].iter().for_each(|&o| seen[o as usize] = false);
    }

    /// Joins groups of the box `b`, the least costly pair first, until each costs more than `hides` and `cap` are left. Takes
    /// what is known of pairs of them and gives it for those left.
    fn join(&self, mut groups: Vec<Group>, known: Vec<Way>, b: &VBox, hides: f32, cap: usize) -> (Vec<Group>, Vec<Way>) {
        for (i, g) in groups.iter().enumerate() {
            g.pieces.iter().for_each(|&p| self.of[p as usize].store(i as u32, Relaxed));
        }
        let mut sums: Vec<Sums> = groups.iter().map(|_| Sums::default()).collect();
        let mut made = vec![0u32; groups.len()];
        let mut alive = groups.len();
        let way = |groups: &[Group], made: &[u32], i: u32, j: u32| {
            let (i, j) = (i.min(j), i.max(j));
            let (x, y) = (&groups[i as usize], &groups[j as usize]);
            let whole = around(&x.bounds.expect("a piece"), &y.bounds.expect("a piece")).volume();
            Way::new(1.0 - (x.volume + y.volume) as f32 / whole as f32, [i, j], [made[i as usize], made[j as usize]])
        };
        let had: FxHashSet<[u32; 2]> = known.iter().map(Way::pair).collect();
        let mut ways = known;
        // those each touches are at `lies` of `beside`
        let (mut seen, mut beside, mut lies) = (vec![false; groups.len()], Vec::new(), Vec::with_capacity(groups.len()));
        for i in 0..groups.len() as u32 {
            let from = beside.len();
            self.settle(&mut groups[i as usize], i, b, &mut seen, &mut beside);
            ways.extend(beside[from..].iter().filter(|&&j| j > i && !had.contains(&[i, j])).map(|&j| way(&groups, &made, i, j)));
            lies.push(from..beside.len());
        }
        let mut ways = BinaryHeap::from(ways);
        while let Some(w) = ways.peek() {
            let [i, j] = w.pair();
            if w.made != [made[i as usize], made[j as usize]] {
                ways.pop();
                continue;
            }
            if w.cost() > hides && alive <= cap {
                break;
            }
            if w.cast < RAYS {
                // the next is one of the two below the first
                let next = ways.as_slice().iter().skip(1).take(2).fold(f32::INFINITY, |l, w| l.min(w.cost()));
                self.cast(&mut ways.peek_mut().expect("peeked"), &mut groups, &mut sums, b, if alive <= cap { next.min(hides) } else { next });
                continue;
            }
            ways.pop();
            let y = std::mem::take(&mut groups[j as usize]);
            y.pieces.iter().for_each(|&p| self.of[p as usize].store(i, Relaxed));
            let x = &mut groups[i as usize];
            x.pieces.extend(&y.pieces);
            x.contacts.extend(&y.contacts);
            let from = beside.len();
            for at in lies[i as usize].clone() {
                let k = beside[at];
                if k != j {
                    seen[k as usize] = true;
                    beside.push(k);
                }
            }
            for at in lies[j as usize].clone() {
                let k = beside[at];
                if k == i {
                    continue;
                }
                let own = &mut lies[k as usize];
                let at = own.start + beside[own.clone()].iter().position(|&o| o == j).expect("a contact is of both its groups");
                if seen[k as usize] {
                    own.end -= 1;
                    beside[at] = beside[own.end];
                } else {
                    beside[at] = i;
                    beside.push(k);
                }
            }
            lies[i as usize] = from..beside.len();
            beside[from..].iter().for_each(|&k| seen[k as usize] = false);
            x.bounds = x.bounds.zip(y.bounds).map(|(a, b)| around(&a, &b));
            x.volume += y.volume;
            if self.s.list > 0.0 {
                x.targets.extend(&y.targets);
                x.targets.sort_unstable();
                x.targets.dedup();
            }
            [i, j].iter().for_each(|&i| sums[i as usize] = Sums::default());
            made[i as usize] += 1;
            made[j as usize] = u32::MAX;
            alive -= 1;
            let few = alive > cap || x.contacts.len() <= MOST_FACES || {
                self.tidy(x, i, b);
                x.contacts.len() <= MOST_FACES || self.planes(x, i, b) <= MOST_FACES
            };
            if few {
                ways.extend(beside[from..].iter().map(|&j| way(&groups, &made, i, j)));
            }
        }
        for (i, g) in groups.iter_mut().enumerate().filter(|(i, _)| made[*i] > 0 && sums[*i].to.is_empty()) {
            self.tidy(g, i as u32, b);
        }
        let mut place = vec![0u32; groups.len()];
        let mut n = 0;
        for (p, _) in place.iter_mut().zip(&groups).filter(|(_, g)| !g.pieces.is_empty()) {
            *p = n;
            n += 1;
        }
        let left = ways
            .into_iter()
            .filter(|w| w.cast > 0 && w.made == w.pair().map(|i| made[i as usize]))
            .map(|w| {
                let pair = w.pair().map(|i| place[i as usize]);
                Way { made: [0; 2], shared: None, ..w }.of(pair)
            })
            .collect();
        groups.retain(|g| !g.pieces.is_empty());
        (groups, left)
    }

    /// About the nodes of the locator of the box `b` with cells `groups`, if `most` or fewer: skins to other tiles are left out.
    fn nodes(&self, groups: &[Group], b: &VBox, most: usize) -> Option<usize> {
        for (i, g) in groups.iter().enumerate() {
            g.pieces.iter().for_each(|&p| self.of[p as usize].store(i as u32, Relaxed));
        }
        self.splits(b, *b, (most - 1) / 2).map(|n| 2 * n.unwrap_or(0) + 1)
    }

    /// The splits of [`Named::tree`] of the part `b` of a tile's box `whole`, or its one name; None over `most`.
    fn splits(&self, whole: &VBox, b: VBox, most: usize) -> Option<Result<usize, u32>> {
        let k = longest(&b);
        if b.extent(k) <= CUBE {
            return Some(self.few(whole, &b)).filter(|n| n.is_err() || n.is_ok_and(|n| n <= most));
        }
        let [x, y] = halved(&b, k, self.s.halves);
        let (l, h) = if b.volume() > 1 << 14 { rayon::join(|| self.splits(whole, x, most), || self.splits(whole, y, most)) } else { (self.splits(whole, x, most), self.splits(whole, y, most)) };
        Some(both(l?, h?)).filter(|n| n.is_err() || n.is_ok_and(|n| n <= most))
    }

    /// [`Self::splits`] of a part of no more than [`CUBE`] a side.
    fn few(&self, whole: &VBox, b: &VBox) -> Result<usize, u32> {
        if b.volume() == CUBE * CUBE * CUBE && [b, whole].into_iter().flat_map(|b| b.lo.into_iter().chain(b.hi)).all(|v| v % CUBE == 0) {
            return self.cube(whole, b.lo.map(|v| v / CUBE));
        }
        let mut names = [ANY; CUBE * CUBE * CUBE];
        match self.names(whole, b, &mut names) {
            Some(name) => Err(name),
            None => fold(b, &names, *b, self.s.halves),
        }
    }

    /// [`Self::few`] of the cube `c`, a word of voxels at a time.
    fn cube(&self, whole: &VBox, c: [usize; 3]) -> Result<usize, u32> {
        let pieces = |c: [usize; 3]| {
            let at = c[0] + self.pieces.dims[0] * (c[1] + self.pieces.dims[1] * c[2]);
            let own = &self.pieces.own.cubes[at..at + 2];
            (own[0][0]..own[1][0], own[0][1])
        };
        let name = |p: u32| self.of[p as usize].load(Relaxed);
        let (own, how) = pieces(c);
        match how {
            Cubes::ONE => return Err(name(own.start)),
            Cubes::DEAD => return Err(ANY),
            _ => {}
        }
        fn add(to: &mut Vec<(u32, Bits)>, name: u32, m: Bits) {
            match to.iter_mut().find(|t| t.0 == name) {
                Some(t) => t.1 = any_of(t.1, m),
                None => to.push((name, m)),
            }
        }
        let mut names: Vec<(u32, Bits)> = Vec::with_capacity(8);
        own.for_each(|p| add(&mut names, name(p), self.bits[p as usize]));
        let solid = names.iter().fold([u64::MAX; CUBE], |s, n| std::array::from_fn(|z| s[z] & !n.1[z]));
        if solid != [0; CUBE] {
            // the cubes about it in the tile whose voxels are next to some of `of`
            let about = |of: Bits, sides: bool, to: &mut Vec<(u32, Bits)>| {
                for i in 0..27 {
                    let d = [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1];
                    if i == 13 || sides && d.iter().filter(|d| **d != 0).count() > 1 {
                        continue;
                    }
                    let zone = both_of(of, reached(&[u64::MAX; CUBE], d, sides));
                    let n: [usize; 3] = std::array::from_fn(|k| c[k].wrapping_add_signed(d[k]));
                    if zone == [0; CUBE] || (0..3).any(|k| n[k] < whole.lo[k] / CUBE || n[k] >= whole.hi[k] / CUBE) {
                        continue;
                    }
                    for p in pieces(n).0 {
                        let m = both_of(zone, reached(&self.bits[p as usize], d, sides));
                        if m != [0; CUBE] {
                            add(to, name(p), m);
                        }
                    }
                }
            };
            let mut near: Vec<(u32, Bits)> = names.iter().map(|(n, m)| (*n, both_of(solid, beside(m)))).collect();
            about(solid, true, &mut near);
            near.sort_unstable_by_key(|n| n.0);
            let (one, many) = near.iter().fold(([0; CUBE], [0; CUBE]), |(one, many), n| (any_of(one, n.1), any_of(many, both_of(one, n.1))));
            let mut two = Vec::new();
            if many != [0; CUBE] {
                // the least and the most of those with several
                let first = |of: &mut dyn Iterator<Item = &(u32, Bits)>| {
                    let mut left = many;
                    of.map(|(n, m)| {
                        let own = both_of(left, *m);
                        left = std::array::from_fn(|z| left[z] & !own[z]);
                        (*n, own)
                    }).filter(|n| n.1 != [0; CUBE]).collect::<Vec<_>>()
                };
                let (least, most) = (first(&mut near.iter()), first(&mut near.iter().rev()));
                for (l, a) in &least {
                    two.extend(most.iter().map(|(m, b)| (1 << 31 | l << 15 | m, both_of(*a, *b))).filter(|n| n.1 != [0; CUBE]));
                }
            }
            let left: Bits = std::array::from_fn(|z| solid[z] & !one[z]);
            let mut far = Vec::new();
            if left != [0; CUBE] {
                far.extend(names.iter().map(|(n, m)| (*n, both_of(left, reached(m, [0; 3], false)))));
                about(left, false, &mut far);
                far.sort_unstable_by_key(|n| n.0);
            }
            for (n, m) in near {
                add(&mut names, n, std::array::from_fn(|z| m[z] & !many[z]));
            }
            let mut left = left;
            for (n, m) in far {
                add(&mut names, n, both_of(left, m));
                left = std::array::from_fn(|z| left[z] & !m[z]);
            }
            names.extend(two);
            names.retain(|n| n.1 != [0; CUBE]);
        }
        match names[..] {
            [] => Err(ANY),
            [(n, _)] => Err(n),
            _ => {
                let mut of: Vec<Bits> = names.into_iter().map(|n| n.1).collect();
                Ok(parts_of_many(&mut of))
            }
        }
    }

    /// Gives `names` the voxels of `b`, a part of a tile's box `whole` of no more than [`CUBE`] a side, by their groups, solid ones by
    /// those about them in `whole`: the one, or one name of their own for two across their sides. If all have one it may be returned instead.
    fn names(&self, whole: &VBox, b: &VBox, names: &mut [u32; CUBE * CUBE * CUBE]) -> Option<u32> {
        let c = b.lo.map(|v| v / CUBE);
        let one = match self.pieces.cube(c) {
            Cube::One(l) if (0..3).all(|k| b.hi[k] <= (c[k] + 1) * CUBE) => Some(l),
            _ => None,
        };
        if let Some(l) = one.filter(|&l| l != SOLID) {
            return Some(self.of[l as usize].load(Relaxed));
        }
        let e: [usize; 3] = std::array::from_fn(|k| b.extent(k));
        let mut solid = [0u8; CUBE * CUBE];
        for (i, s) in solid[..e[1] * e[2]].iter_mut().enumerate() {
            let (y, z) = (b.lo[1] + i % e[1], b.lo[2] + i / e[1]);
            *s = (self.near.word(b.lo[0], y, z) & self.g.word(b.lo[0], y, z)) as u8 & u8::MAX >> (CUBE - e[0]);
        }
        if one.is_some() && solid == [0; CUBE * CUBE] {
            return Some(ANY);
        }
        // with a voxel more all about
        const SIDE: usize = CUBE + 2;
        let mut own = [ANY; SIDE * SIDE * SIDE];
        let (lo, hi): ([usize; 3], [usize; 3]) = (std::array::from_fn(|k| b.lo[k].max(whole.lo[k] + 1) - 1), std::array::from_fn(|k| (b.hi[k] + 1).min(whole.hi[k])));
        let mut labels = Vec::with_capacity(SIDE);
        let mut last = (SOLID, ANY);
        for z in lo[2]..hi[2] {
            for y in lo[1]..hi[1] {
                labels.clear();
                self.pieces.row(lo[0]..hi[0], y, z, &mut labels);
                let from = lo[0] + 1 - b.lo[0] + SIDE * (y + 1 - b.lo[1] + SIDE * (z + 1 - b.lo[2]));
                for (to, &l) in own[from..].iter_mut().zip(&labels) {
                    if l != last.0 {
                        last = (l, if l == SOLID { ANY } else { self.of[l as usize].load(Relaxed) });
                    }
                    *to = last.1;
                }
            }
        }
        let beside = |i: usize| {
            let side = [i - SIDE * SIDE, i - SIDE, i - 1, i + 1, i + SIDE, i + SIDE * SIDE].map(|i| own[i]);
            // none is the most there is, and with one more the least
            let (least, most) = side.iter().fold((ANY, 0), |(l, m), &c| (l.min(c), m.max(c.wrapping_add(1))));
            if least == ANY {
                let rows = [i - SIDE * SIDE, i, i + SIDE * SIDE].into_iter().flat_map(|z| [z - SIDE, z, z + SIDE]);
                return rows.flat_map(|y| &own[y - 1..y + 2]).fold(ANY, |l, &c| l.min(c));
            }
            if least + 1 == most { least } else { 1 << 31 | least << 15 | most - 1 }
        };
        for (i, (row, &solid)) in names.chunks_exact_mut(e[0]).zip(&solid[..e[1] * e[2]]).enumerate() {
            let from = 1 + SIDE * (i % e[1] + 1 + SIDE * (i / e[1] + 1));
            row.copy_from_slice(&own[from..from + e[0]]);
            let mut solid = solid;
            while solid != 0 {
                let x = solid.trailing_zeros() as usize;
                solid &= solid - 1;
                row[x] = beside(from + x);
            }
        }
        None
    }

    /// The planes of its faces to each other group of the box `b`, and of those out of it, whose groups are not known, as to one.
    fn planes(&self, g: &Group, i: u32, b: &VBox) -> usize {
        let mut v: Vec<(u32, u8, usize)> = g.contacts.iter().map(|&c| {
            let c = &self.contacts[c as usize];
            (self.across(c, b, i).unwrap_or(OUTSIDE), c.axis, c.plane())
        }).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    }
}

enum Tiles {
    /// With the split it was made of, if it was joined.
    Leaf(VBox, Vec<Group>, Option<Box<Tiles>>),
    Split(usize, usize, [Box<Tiles>; 2]),
}

impl Tiles {
    fn build(first: &(dyn Fn(&VBox) -> Vec<Group> + Sync), b: VBox) -> Self {
        let step = CUBE * STEP;
        let k = (0..3).max_by_key(|&k| (b.extent(k), k)).expect("three axes");
        if b.extent(k) <= step {
            return Self::Leaf(b, first(&b), None);
        }
        let at = b.lo[k] + (b.extent(k) / step).div_ceil(2) * step;
        let (l, h) = rayon::join(|| Self::build(first, b.with(k, b.lo[k], at)), || Self::build(first, b.with(k, at, b.hi[k])));
        Self::Split(k, at, [Box::new(l), Box::new(h)])
    }

    /// Joined, with what is known of the pairs of a leaf's groups and of its locator's nodes.
    fn joined(self, j: &Joining) -> (Self, Vec<Way>, Option<usize>) {
        match self {
            Self::Leaf(b, g, was) => {
                let (g, ways) = j.join(g, Vec::new(), &b, j.s.hides, j.s.cap);
                (Self::Leaf(b, g, was), ways, None)
            }
            Self::Split(k, at, [l, h]) => {
                let ((l, mut ways, n), (h, more, m)) = rayon::join(|| l.joined(j), || h.joined(j));
                let split = |l, h| Self::Split(k, at, [Box::new(l), Box::new(h)]);
                let (Self::Leaf(a, x, _), Self::Leaf(b, y, _)) = (&l, &h) else { return (split(l, h), Vec::new(), None) };
                let whole = around(a, b);
                if (0..3).any(|k| whole.extent(k) as f32 * j.g.size > j.s.tile) || x.len() + y.len() > 2 * j.s.cap {
                    return (split(l, h), Vec::new(), None);
                }
                ways.extend(more.into_iter().map(|w| {
                    let pair = w.pair().map(|i| i + x.len() as u32);
                    w.of(pair)
                }));
                let both: Vec<Group> = x.iter().chain(y).cloned().collect();
                let apart = j.s.tile_join > 0.0 && (0..3).any(|k| whole.extent(k) as f32 * j.g.size > j.s.tile_join);
                let (g, ways) = if apart { (both, ways) } else { j.join(both, ways, &whole, j.s.hides_far, usize::MAX) };
                if g.len() > j.s.cap {
                    return (split(l, h), Vec::new(), None);
                }
                // joining cells takes nodes away, so no more than both had but for the plane between
                let both = n.zip(m).map(|(n, m)| n + m + 1).filter(|&n| n <= j.s.nodes);
                match both.or_else(|| j.nodes(&g, &whole, j.s.nodes)) {
                    Some(n) => (Self::Leaf(whole, g, Some(Box::new(split(l, h)))), ways, Some(n)),
                    None => (split(l, h), Vec::new(), None),
                }
            }
        }
    }

    fn number<'a>(&'a self, g: &Grid, out: &mut Vec<(VBox, Vec<&'a Group>)>) -> KdTree<u32> {
        match self {
            Self::Leaf(b, groups, _) => {
                out.push((*b, groups.iter().collect()));
                KdTree::Leaf(out.len() as u32 - 1)
            }
            Self::Split(k, at, [l, h]) => {
                let lo = Box::new(l.number(g, out));
                KdTree::Split { axis: *k as u8, pos: g.origin[*k] + *at as f32 * g.size, lo, hi: Box::new(h.number(g, out)) }
            }
        }
    }

    /// Undoes the last join of every tile that is `over`, by its number, the next of which is `n`. Gives `from` the number each
    /// tile had, None for those made.
    fn part(&mut self, over: &[bool], n: &mut usize, from: &mut Vec<Option<usize>>) {
        match self {
            Self::Leaf(_, _, was) => {
                *n += 1;
                match over[*n - 1].then(|| was.take()).flatten() {
                    Some(was) => {
                        *self = *was;
                        from.extend([None; 2]);
                    }
                    None => from.push(Some(*n - 1)),
                }
            }
            Self::Split(_, _, [l, h]) => {
                l.part(over, n, from);
                h.part(over, n, from);
            }
        }
    }
}

/// Of a cube's voxels, by z and then a bit each, y after x: the free ones of pieces not listed yet with those made solid, and
/// those from which nothing more can be.
#[derive(Clone, Copy)]
struct Left {
    unseen: [u64; CUBE],
    done: [u64; CUBE],
}

/// What [`seen_from`] has of a run of one target's triangles.
struct Listing<'a> {
    g: &'a Grid,
    p: &'a Pieces,
    sunk: Option<&'a Grid>,
    seen: Vec<u32>,
    /// The voxels gone through, each with a way a triangle in it faces.
    last: FxHashSet<u64>,
    /// Whether some of it is in or faces what was made solid.
    sank: bool,
    left: Vec<Left>,
    /// Where in `left` each cube is, and the last few asked after.
    cubes: FxHashMap<usize, usize>,
    recent: [(usize, usize); 16],
}

impl<'a> Listing<'a> {
    fn new(g: &'a Grid, p: &'a Pieces, sunk: Option<&'a Grid>) -> Self {
        Self { g, p, sunk, seen: Vec::new(), last: Default::default(), sank: false, left: Vec::new(), cubes: Default::default(), recent: [(usize::MAX, 0); 16] }
    }

    /// Where in `left` cube `c` is.
    fn cube(&mut self, c: [usize; 3]) -> usize {
        let id = c[0] + self.p.dims[0] * (c[1] + self.p.dims[1] * c[2]);
        let near = c[0] % 4 + 4 * (c[1] % 2 + 2 * (c[2] % 2));
        if self.recent[near].0 == id {
            return self.recent[near].1;
        }
        let i = *self.cubes.entry(id).or_insert_with(|| {
            let bits = |g: &Grid| std::array::from_fn(|z| (0..CUBE).fold(0, |m, y| m | (g.word(c[0] * CUBE, c[1] * CUBE + y, c[2] * CUBE + z) & 0xff) << (CUBE * y)));
            let mut unseen: [u64; CUBE] = match self.p.cube(c) {
                Cube::One(SOLID) => [0; CUBE],
                Cube::One(_) => [u64::MAX; CUBE],
                Cube::Many(_) => bits(self.g).map(|b| !b),
            };
            if let Some(s) = self.sunk {
                unseen.iter_mut().zip(bits(s)).for_each(|(u, s)| *u |= s);
            }
            self.left.push(Left { unseen, done: [0; CUBE] });
            self.left.len() - 1
        });
        self.recent[near] = (id, i);
        i
    }

    /// Lists the piece of the free voxel `v`, in cube `i` of `left`.
    fn list(&mut self, i: usize, v: [usize; 3]) {
        let piece = self.p.at(v);
        self.seen.push(piece);
        let unseen = &mut self.left[i].unseen;
        match self.p.cube(v.map(|v| v / CUBE)) {
            Cube::One(_) => *unseen = [0; CUBE],
            Cube::Many(l) => {
                let own = (piece - l.first) as u16;
                unseen.iter_mut().zip(l.of.chunks(CUBE * CUBE)).for_each(|(u, l)| *u &= !l.iter().enumerate().fold(0, |m, (b, &l)| m | u64::from(l == own) << b));
            }
        }
    }

    /// Calls `f` with each cube's place in `left`, its first voxel, a z in it and which voxels there are in `lo..=hi`, until it
    /// returns true; whether it did.
    fn within(&mut self, lo: [usize; 3], hi: [usize; 3], mut f: impl FnMut(&mut Self, usize, [usize; 3], usize, u64) -> bool) -> bool {
        // the voxels of a cube along an axis, as bits
        let span = |k: usize, c: usize| 0xffu64 >> (CUBE - 1 - (hi[k] - c * CUBE).min(CUBE - 1)) & 0xff << lo[k].saturating_sub(c * CUBE);
        for z in lo[2] / CUBE..=hi[2] / CUBE {
            for y in lo[1] / CUBE..=hi[1] / CUBE {
                let rows = (0..CUBE).fold(0, |m, b| m | (span(1, y) >> b & 1) * 0xff << (CUBE * b));
                for x in lo[0] / CUBE..=hi[0] / CUBE {
                    let mask = rows & span(0, x) * 0x0101_0101_0101_0101;
                    let i = self.cube([x, y, z]);
                    for w in lo[2].max(z * CUBE)..=hi[2].min(z * CUBE + CUBE - 1) {
                        if f(self, i, [x, y, z].map(|c| c * CUBE), w % CUBE, mask) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

/// Per target, the pieces of free space it can be seen from: those of free voxels it is in, and of the nearest ones in front
/// of it where it is in solid ones.
fn seen_from(g: &Grid, p: &Pieces, targets: &[WBox], shapes: Option<&Geometry>, near: usize, reach: usize, thin: bool, face: bool, loose: f32, sunk: Option<&Grid>) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![Vec::new(); targets.len()];
    // voxels of spaces made solid stand for the pieces they were: what would be listed there is listed nowhere
    let sank: Vec<std::sync::atomic::AtomicBool> = targets.iter().map(|_| Default::default()).collect();
    let at = |k: usize, v: f32| (((v - g.origin[k]) / g.size).max(0.0) as usize).min(g.dims[k] - 1);
    let of = |t: &Tri, to: &mut Listing| {
        let n = crate::sight::normal(t);
        let lo: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].min(t[1][k]).min(t[2][k]) - 0.01));
        let hi: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].max(t[1][k]).max(t[2][k]) + 0.01));
        let way = n.iter().fold(0, |w, n| w << 8 | u64::from((n * 4.0).round() as i8 as u8));
        // the plane of one far longer than high goes by rounding
        let sliver = (0..3).map(|i| (0..3).map(|k| (t[(i + 1) % 3][k] - t[i][k]).powi(2)).sum::<f32>()).fold(0.0, f32::max) > 256.0 * n.iter().map(|c| c * c).sum::<f32>().sqrt();
        // where the plane leaves a row of voxels, a voxel more either way; all of one it runs nearly along
        let within = |y: usize, z: usize| {
            let long = n.iter().map(|c| c.abs()).sum::<f32>();
            if sliver || n[0].abs() <= 0.05 * long {
                return lo[0]..hi[0] + 1;
            }
            let off = |k: usize, v: usize| n[k] * (g.origin[k] + (v as f32 + 0.5) * g.size - t[0][k]);
            let mid = (t[0][0] - (off(1, y) + off(2, z)) / n[0] - g.origin[0]) / g.size - 0.5;
            let half = (0.5 + 0.01 / g.size) * long / n[0].abs() + 1.0;
            lo[0].max((mid - half).max(0.0) as usize)..(hi[0] + 1).min((mid + half + 1.0).max(0.0) as usize)
        };
        // how far to the front a voxel's furthest corner is, by axis; its middle in a thin layer
        let front = |k: usize, v: usize| {
            let a = g.origin[k] + v as f32 * g.size;
            n[k] * (if thin { a + g.size / 2.0 } else if n[k] > 0.0 { a + g.size } else { a } - t[0][k])
        };
        let faced = |[x, y, z]: [usize; 3]| front(0, x) + front(1, y) + front(2, z) > 0.0;
        // of voxels in a row the one furthest to the front
        let first = |row: u64| if n[0] > 0.0 { 63 - row.leading_zeros() } else { row.trailing_zeros() } as usize;
        let about = |v: [usize; 3], r: usize| -> [[usize; 3]; 2] { [v.map(|v| v.saturating_sub(r)), std::array::from_fn(|k| (v[k] + r).min(g.dims[k] - 1))] };
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in within(y, z) {
                    let v = [x, y, z];
                    let (i, bit) = (to.cube(v.map(|v| v / CUBE)), 1u64 << (x % CUBE + y % CUBE * CUBE));
                    if to.left[i].done[z % CUBE] & bit != 0 {
                        continue;
                    }
                    let key = ((x + g.dims[0] * (y + g.dims[1] * z)) as u64) << 24 | way;
                    let (a, b) = g.voxel_box(v);
                    let c: [f32; 3] = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
                    // with a corner well inside no axis parts them
                    let holds = t.iter().any(|q| (0..3).all(|k| (q[k] - c[k]).abs() < g.size / 2.0));
                    if !holds && (to.last.contains(&key) || !tri_box_overlap(c, [g.size / 2.0 + 0.01; 3], t)) || !to.last.insert(key) {
                        continue;
                    }
                    let free = !g.get(v);
                    // a free voxel of a thin layer may have its middle behind what it touches
                    if free && !(thin && (0..3).map(|k| n[k] * (c[k] - t[0][k])).sum::<f32>() < 0.0) {
                        if to.left[i].unseen[z % CUBE] & bit != 0 {
                            to.list(i, v);
                        }
                        if !thin {
                            to.left[i].done[z % CUBE] |= bit;
                        }
                        continue;
                    }
                    if sunk.is_some_and(|s| s.get(v)) {
                        to.sank = true;
                        continue;
                    }
                    let [from, upto] = about(v, near.max(reach).max(usize::from(face)));
                    let mut any = false;
                    let more = to.within(from, upto, |to, i, o, z, mask| {
                        let left = to.left[i].unseen[z] & mask;
                        any |= left != 0;
                        left != 0 && (face || (0..CUBE).any(|y| { let row = left >> (CUBE * y) & 0xff; row != 0 && faced([o[0] + first(row), o[1] + y, o[2] + z]) }))
                    });
                    if !any {
                        to.left[i].done[z % CUBE] |= bit;
                    }
                    if !more {
                        continue;
                    }
                    let mut found = false;
                    if face {
                        for k in 0..3 {
                            for u in [v[k].checked_sub(1), Some(v[k] + 1).filter(|&u| u < g.dims[k])].into_iter().flatten() {
                                let mut w = v;
                                w[k] = u;
                                let a = g.voxel_box(w);
                                if !g.get(w) && (0..3).map(|k| n[k] * (if n[k] > 0.0 { a.1[k] } else { a.0[k] } - t[0][k])).sum::<f32>() > 0.0 {
                                    let i = to.cube(w.map(|w| w / CUBE));
                                    if to.left[i].unseen[w[2] % CUBE] >> (w[0] % CUBE + w[1] % CUBE * CUBE) & 1 != 0 {
                                        to.list(i, w);
                                    }
                                    found = true;
                                }
                            }
                        }
                    }
                    if found {
                        continue;
                    }
                    for r in near..=reach.max(near) {
                        let [lo, hi] = about(v, r);
                        to.within(lo, hi, |to, i, o, z, mask| {
                            let mut left = to.left[i].unseen[z] & mask;
                            while left != 0 {
                                let b = left.trailing_zeros() as usize;
                                left &= left - 1;
                                let u = [o[0] + b % CUBE, o[1] + b / CUBE, o[2] + z];
                                if faced(u) {
                                    found = true;
                                    if g.get(u) {
                                        to.sank = true;
                                    } else {
                                        to.list(i, u);
                                        left &= to.left[i].unseen[z];
                                    }
                                }
                            }
                            false
                        });
                        // one of a piece listed before ends it too
                        if found || (lo[2]..=hi[2]).any(|z| (lo[1]..=hi[1]).any(|y| (lo[0]..=hi[0]).step_by(64).any(|x| {
                            let free = !g.word(x, y, z) & u64::MAX >> (63 - (hi[0] - x).min(63));
                            free != 0 && faced([x + first(free), y, z])
                        }))) {
                            break;
                        }
                    }
                }
            }
        }
    };
    if let Some(shapes) = shapes {
        let runs = runs(shapes);
        let found: Vec<(u32, Vec<u32>)> = runs
            .par_iter()
            .map(|&(o, tris)| {
                let mut to = Listing::new(g, p, sunk);
                tris.iter().for_each(|t| of(t, &mut to));
                if to.sank {
                    sank[o as usize].store(true, Relaxed);
                }
                (o, to.seen)
            })
            .collect();
        for (o, f) in found {
            out[o as usize].extend(f);
        }
    }
    let sank: Vec<bool> = sank.into_iter().map(|s| s.into_inner()).collect();
    seen_about(g, p, targets, loose, &sank, &mut out);
    out
}

/// [`seen_from`] on the GPU, but for what is listed nowhere, with `near` and `reach` alone; None with nothing to look at.
fn ask<'a>(gpu: &'a crate::gpu::Gpu, g: &Grid, p: &Pieces, space: &Space, shapes: &Geometry, near: usize, reach: usize, thin: bool, room: Option<usize>) -> Option<Listed<'a>> {
    let runs = runs(shapes);
    // most triangles are in a cube or two
    let room = room.unwrap_or_else(|| 2 * runs.iter().map(|r| r.1.len()).sum::<usize>() + (1 << 20));
    (!runs.is_empty()).then(|| gpu.list(g, &p.own, space, &runs, near, reach, thin, room))
}

/// The triangles of each target that is listed by them, as they are looked at.
fn runs(shapes: &Geometry) -> Vec<Tris<'_>> {
    let mut runs: Vec<Tris> = Vec::new();
    for s in shapes.surfaces() {
        let mut i = 0;
        while i < s.target.len() {
            let o = s.target[i];
            let j = i + s.target[i..].iter().take_while(|&&x| x == o).count();
            if o != NONE && (shapes.fixed[o as usize] || shapes.still.get(o as usize) == Some(&true)) {
                runs.extend(s.tris[i..j].chunks(2048).map(|t| (o, t)));
            }
            i = j;
        }
    }
    runs
}

/// Lists what was listed nowhere and did not sink in the pieces about its box, each list in order.
fn seen_about(g: &Grid, p: &Pieces, targets: &[WBox], loose: f32, sank: &[bool], out: &mut [Vec<u32>]) {
    let at = |k: usize, v: f32| (((v - g.origin[k]) / g.size).max(0.0) as usize).min(g.dims[k] - 1);
    out.par_iter_mut().zip(targets).zip(sank).filter(|((o, t), s)| o.is_empty() && t.min[0] <= t.max[0] && !**s).for_each(|((o, t), _)| {
        let mut margin = if loose < 0.0 { g.size } else { loose };
        while o.is_empty() && margin < 1e6 {
            let lo: [usize; 3] = std::array::from_fn(|k| at(k, t.min[k] - margin));
            let hi: [usize; 3] = std::array::from_fn(|k| at(k, t.max[k] + margin));
            let mut seen = FxHashSet::default();
            for z in lo[2] / CUBE..=hi[2] / CUBE {
                for y in lo[1] / CUBE..=hi[1] / CUBE {
                    for x in lo[0] / CUBE..=hi[0] / CUBE {
                        match p.cube([x, y, z]) {
                            Cube::One(l) => _ = seen.insert(l),
                            Cube::Many(l) => seen.extend(l.iter().enumerate().filter_map(|(i, l)| {
                                let v = [x * CUBE + i % CUBE, y * CUBE + i / CUBE % CUBE, z * CUBE + i / CUBE / CUBE];
                                (0..3).all(|k| (lo[k]..=hi[k]).contains(&v[k])).then_some(l)
                            })),
                        }
                    }
                }
            }
            seen.remove(&SOLID);
            *o = seen.into_iter().collect();
            margin = (margin * 4.0).max(g.size);
        }
    });
    out.par_iter_mut().for_each(|o| {
        o.sort_unstable();
        o.dedup();
    });
}

/// [`fold`] of a cube and of all its parts, from its voxels up.
struct Folded {
    /// Those of as many parts as there are of a size from that number on; a part's name only if it has no splits.
    names: [u32; 2 * CUBE * CUBE * CUBE],
    splits: [u32; 2 * CUBE * CUBE * CUBE],
}

impl Folded {
    /// How far apart the halves of each of 2^i parts are among those, which are by x, then y, then z.
    const STEPS: [usize; 9] = [1, 1, 1, 4, 2, 1, 16, 4, 1];

    fn new(voxels: &[u32; CUBE * CUBE * CUBE]) -> Self {
        let mut f = Self { names: [ANY; 2 * CUBE * CUBE * CUBE], splits: [0; 2 * CUBE * CUBE * CUBE] };
        f.names[voxels.len()..].copy_from_slice(voxels);
        for (i, step) in Self::STEPS.into_iter().enumerate().rev() {
            let n = 1 << i;
            let ((names, lower), (splits, below)) = (f.names.split_at_mut(2 * n), f.splits.split_at_mut(2 * n));
            let of = ((&mut names[n..], &lower[..2 * n]), (&mut splits[n..], &below[..2 * n]));
            match step {
                1 => Self::halve::<1>(of),
                2 => Self::halve::<2>(of),
                4 => Self::halve::<4>(of),
                _ => Self::halve::<16>(of),
            }
        }
        f
    }

    /// Joins the halves of parts, `STEP` apart, by their names and splits.
    #[inline(always)]
    fn halve<const STEP: usize>(((names, lower), (splits, below)): ((&mut [u32], &[u32]), (&mut [u32], &[u32]))) {
        let of = names.as_chunks_mut::<STEP>().0.iter_mut().zip(splits.as_chunks_mut::<STEP>().0);
        for ((names, splits), (l, b)) in of.zip(lower.as_chunks::<STEP>().0.as_chunks::<2>().0.iter().zip(below.as_chunks::<STEP>().0.as_chunks::<2>().0)) {
            for j in 0..STEP {
                let (x, y, below) = (l[0][j], l[1][j], b[0][j] + b[1][j]);
                let one = (below == 0) & ((x == y) | (x == ANY) | (y == ANY));
                // every bit of none is set
                names[j] = x & y;
                splits[j] = if one { 0 } else { below + 1 };
            }
        }
    }

    fn whole(&self) -> Result<usize, u32> {
        if self.splits[1] == 0 { Err(self.names[1]) } else { Ok(self.splits[1] as usize) }
    }

    /// The locator of the `at`th of 2^`i` parts, the box `b`.
    fn tree(&self, g: &Grid, i: usize, at: usize, b: &VBox) -> LocatorTree {
        let of = (1 << i) + at;
        if self.splits[of] == 0 {
            return KdTree::Leaf((self.names[of] != ANY).then_some(self.names[of]));
        }
        let (k, step) = (longest(b), Self::STEPS[i]);
        let [x, y] = halved(b, k, true);
        let l = 2 * at - at % step;
        KdTree::Split { axis: k as u8, pos: g.origin[k] + y.lo[k] as f32 * g.size, lo: Box::new(self.tree(g, i + 1, l, &x)), hi: Box::new(self.tree(g, i + 1, l + step, &y)) }
    }
}

/// The cells of a box by voxel, solid voxels near free ones named with them.
struct Named {
    b: VBox,
    /// By voxel, or where `cubes` has them.
    at: Vec<u32>,
    /// Per cube, unless empty, twice where its names start, and one more if it has one for each voxel and not one for all.
    cubes: Vec<u32>,
    halves: bool,
}

const ANY: u32 = u32::MAX;

/// Voxels named at once for the locators of tiles, or those of two tiles if that is more.
const NAMED: usize = 1 << 26;

fn longest(b: &VBox) -> usize {
    (0..3).max_by_key(|&k| (b.extent(k), k)).expect("three axes")
}

/// `b` split along `k` as a locator does, with [`Fine::halves`] or not.
fn halved(b: &VBox, k: usize, halves: bool) -> [VBox; 2] {
    let side = b.extent(k);
    let at = b.lo[k] + if halves { side.next_power_of_two() / 2 } else { side.div_ceil(2) };
    [b.with(k, b.lo[k], at), b.with(k, at, b.hi[k])]
}

/// The splits of a box, or its one name, by those of its halves.
fn both(l: Result<usize, u32>, h: Result<usize, u32>) -> Result<usize, u32> {
    match (l, h) {
        (Err(x), Err(y)) if x == y || y == ANY => Err(x),
        (Err(ANY), Err(y)) => Err(y),
        (l, h) => Ok(1 + l.unwrap_or(0) + h.unwrap_or(0)),
    }
}

/// [`both`] of the part `b` of the box `all`, whose voxels have `names`.
fn fold(all: &VBox, names: &[u32], b: VBox, halves: bool) -> Result<usize, u32> {
    let k = longest(&b);
    if b.extent(k) == 1 {
        let v: [usize; 3] = std::array::from_fn(|k| b.lo[k] - all.lo[k]);
        return Err(names[v[0] + all.extent(0) * (v[1] + all.extent(1) * v[2])]);
    }
    let [x, y] = halved(&b, k, halves);
    both(fold(all, names, x, halves), fold(all, names, y, halves))
}

impl Named {
    fn tree(&self, g: &Grid, b: VBox) -> LocatorTree {
        fn walk(n: &Named, g: &Grid, b: VBox) -> Result<LocatorTree, u32> {
            let k = longest(&b);
            if b.extent(k) == 1 {
                return Err(n.at[n.index(b.lo)]);
            }
            if b.volume() == CUBE * CUBE * CUBE && b.extent(k) == CUBE {
                let voxels = match n.cube(b.lo) {
                    Some(&[one]) => return Err(one),
                    Some(all) => all.try_into().expect("a name a voxel"),
                    None => &std::array::from_fn(|i| n.at[n.index([b.lo[0] + i % CUBE, b.lo[1] + i / CUBE % CUBE, b.lo[2] + i / CUBE / CUBE])]),
                };
                if voxels.iter().fold(0, |d, v| d | (v ^ voxels[0])) == 0 {
                    return Err(voxels[0]);
                }
                let f = Folded::new(voxels);
                return f.whole().map(|_| f.tree(g, 0, 0, &b));
            }
            let [x, y] = halved(&b, k, n.halves);
            let at = y.lo[k];
            let (l, h) = if b.volume() > 1 << 14 { rayon::join(|| walk(n, g, x), || walk(n, g, y)) } else { (walk(n, g, x), walk(n, g, y)) };
            let (l, h) = match (l, h) {
                (Err(x), Err(y)) if x == y || y == ANY => return Err(x),
                (Err(ANY), Err(y)) => return Err(y),
                (l, h) => (l, h),
            };
            let leaf = |l: Result<LocatorTree, u32>| l.unwrap_or_else(|c| KdTree::Leaf((c != ANY).then_some(c)));
            Ok(KdTree::Split { axis: k as u8, pos: g.origin[k] + at as f32 * g.size, lo: Box::new(leaf(l)), hi: Box::new(leaf(h)) })
        }
        walk(self, g, b).unwrap_or_else(|c| KdTree::Leaf((c != ANY).then_some(c)))
    }

    fn index(&self, v: [usize; 3]) -> usize {
        if self.cubes.is_empty() {
            return self.within(v, 1);
        }
        let c = self.cubes[self.within(v, CUBE)] as usize;
        c / 2 + if c % 2 == 0 { 0 } else { v[0] % CUBE + CUBE * (v[1] % CUBE + CUBE * (v[2] % CUBE)) }
    }

    /// Where `v` is among the parts of the box of `side` voxels a side.
    fn within(&self, v: [usize; 3], side: usize) -> usize {
        let [x, y, z] = std::array::from_fn(|k| (v[k] - self.b.lo[k]) / side);
        x + self.b.extent(0) / side * (y + self.b.extent(1) / side * z)
    }

    /// The names of the cube from `lo` on, or the one of all of it, where they are one after another.
    fn cube(&self, lo: [usize; 3]) -> Option<&[u32]> {
        if self.cubes.is_empty() || lo.iter().any(|v| v % CUBE != 0) {
            return None;
        }
        let c = self.cubes[self.within(lo, CUBE)] as usize;
        Some(&self.at[c / 2..][..if c % 2 == 0 { 1 } else { CUBE * CUBE * CUBE }])
    }
}

/// A free piece of a cube of [`CUBE`] voxels and its widest contact with the cubes beside it.
pub struct Piece {
    /// Its least extent in voxels.
    pub thin: usize,
    pub voxels: Vec<[usize; 3]>,
    /// The voxels at that contact, its own then the one across, and the contact's plane.
    pub across: Vec<[[usize; 3]; 2]>,
    pub axis: usize,
    pub plane: usize,
}

/// Every free piece of `g` with something beside it, whose dimensions are whole cubes.
pub fn pieces(g: &Grid) -> Vec<Piece> {
    let p = Pieces::new(g);
    let contacts = p.contacts();
    let mut widest: Vec<Option<(u32, usize)>> = vec![None; p.count];
    for (i, c) in contacts.iter().enumerate().filter(|(_, c)| c.b != OUTSIDE) {
        for l in [c.a, c.b] {
            let w = &mut widest[l as usize];
            *w = (*w).max(Some((c.area(), i)));
        }
    }
    let mut voxels: Vec<Vec<[usize; 3]>> = vec![Vec::new(); p.count];
    for z in 0..g.dims[2] {
        for y in 0..g.dims[1] {
            for x in 0..g.dims[0] {
                let l = p.at([x, y, z]);
                if l != SOLID && widest[l as usize].is_some() {
                    voxels[l as usize].push([x, y, z]);
                }
            }
        }
    }
    voxels
        .into_iter()
        .zip(widest)
        .enumerate()
        .filter_map(|(l, (voxels, w))| {
            let c = &contacts[w?.1];
            let axis = usize::from(c.axis);
            let across = (0..c.area())
                .map(|n| {
                    let a = c.voxel(n);
                    let mut b = a;
                    b[axis] += 1;
                    if c.a as usize == l { [a, b] } else { [b, a] }
                })
                .collect();
            let extent = |k: usize| voxels.iter().map(|v| v[k]).max().unwrap_or(0) - voxels.iter().map(|v| v[k]).min().unwrap_or(0) + 1;
            Some(Piece { thin: (0..3).map(extent).min().unwrap_or(0), across, axis, plane: c.plane(), voxels })
        })
        .collect()
}

#[derive(Clone)]
pub struct Scene<'a> {
    pub region: WBox,
    pub ground: &'a [crate::voxel::Heightfield],
    pub ground_depth: usize,
    /// See [`Grid::fill_enclosed`].
    pub enclosed: bool,
    /// Whether it is an interior, with nothing to see outside its rooms.
    pub inside: bool,
    pub targets: &'a [WBox],
    /// Dropped by the build once nothing of it is left to use them.
    pub shapes: Option<Cow<'a, Geometry>>,
    /// The scene of `shapes` on the GPU, when there is one already, and what is held while there are others but the occluders'.
    pub drawn: Option<(&'a crate::gpu::Scene<'a>, &'a Mutex<()>)>,
    /// The occluders that part rooms, when what joining two cells shows is reckoned by them alone.
    pub structure: Option<Vec<Tri>>,
    pub told: &'a Diagnostics,
}

impl Scene<'_> {
    fn alone(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        self.drawn.map(|(_, m)| m.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// Gives `spec` its box, tile tree and tiles.
/// `tris` to the nearest 64th of a unit. A corner less than a rounding error under a voxel's side is otherwise taken for the
/// next voxel's, which the triangle does not touch.
fn snapped(mut tris: Vec<Tri>) -> Vec<Tri> {
    tris.par_iter_mut().for_each(|t| *t = t.map(|v| v.map(|c| (c * 64.0).round() / 64.0)));
    tris
}

/// `tris` with those within `flush` of a voxel's side and along it put just behind it.
fn set_back(mut tris: Vec<Tri>, voxel: f32, flush: f32) -> Vec<Tri> {
    const BEHIND: f32 = 0.25;
    tris.par_iter_mut().for_each(|t| {
        let n = crate::sight::normal(t);
        let len = n.iter().map(|c| c * c).sum::<f32>().sqrt();
        let Some(k) = (0..3).find(|&k| n[k].abs() > 0.9 * len) else { return };
        let side = (t[0][k] / voxel).round() * voxel;
        if t.iter().all(|v| (v[k] - side).abs() <= flush) {
            t.iter_mut().for_each(|v| v[k] = side - BEHIND.copysign(n[k]));
        }
    });
    tris
}

/// `tris` as voxels are made of them.
fn settled(tris: Vec<Tri>, s: &Fine) -> Vec<Tri> {
    let tris = snapped(tris);
    if s.flush > 0.0 { set_back(tris, s.voxel, s.flush) } else { tris }
}

/// From one corner of a grid to the other.
fn diagonal(g: &Grid) -> f32 {
    g.dims.iter().map(|&d| (d as f32 * g.size).powi(2)).sum::<f32>().sqrt()
}

/// Makes solid the free pieces of cubes from which at least `share` of the lines end on the back of a one sided surface or on
/// nothing; the lines start at `middles` of voxels or anywhere in them.
fn fill_outside(g: &Grid, gpu: &crate::gpu::Gpu, shapes: &Geometry, share: f32, middles: bool) {
    // a cast passes backs: they are fronts here, past those that are
    let fronts = shapes.opaque.tris.len();
    let mut tris = shapes.opaque.tris.clone();
    tris.extend(shapes.opaque.tris.iter().map(|t| [t[0], t[2], t[1]]));
    let sheets = Surfaces { target: shapes.sheets.target.clone(), tris: shapes.sheets.tris.clone() };
    let turned = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, sheets, ..Default::default() };
    let scene = gpu.scene(&turned);
    const LINES: usize = 64;
    let p = Pieces::new(g);
    let mut voxels: Vec<Vec<[usize; 3]>> = vec![Vec::new(); p.count];
    for i in 0..p.own.cubes.len() - 1 {
        let c = [i % p.dims[0], i / p.dims[0] % p.dims[1], i / p.dims[0] / p.dims[1]];
        if matches!(p.cube(c), Cube::One(SOLID)) {
            continue;
        }
        for i in 0..CUBE * CUBE * CUBE {
            let v = [c[0] * CUBE + i % CUBE, c[1] * CUBE + i / CUBE % CUBE, c[2] * CUBE + i / CUBE / CUBE];
            let l = p.at(v);
            if l != SOLID {
                voxels[l as usize].push(v);
            }
        }
    }
    let far = diagonal(g);
    let unit = |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
    for (n, some) in voxels.chunks(1 << 14).enumerate() {
        let rays: Vec<Ray> = (0..some.len() * LINES)
            .into_par_iter()
            .map(|i| {
                let v = &some[i / LINES];
                let s = 6 * ((n << 14) * LINES + i) as u64;
                let v = v[(noise(s) % v.len() as u64) as usize];
                let z = 1.0 - 2.0 * unit(s + 1);
                let (sin, cos) = (unit(s + 2) * std::f32::consts::TAU).sin_cos();
                let r = (1.0 - z * z).sqrt();
                // in a thin layer only a voxel's middle is surely on its own side of a surface
                Ray::new(std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + if middles { 0.5 } else { unit(s + 3 + k as u64) }) * g.size), [r * cos, r * sin, z], far)
            })
            .collect();
        let hits = scene.cast(&rays);
        some.par_iter().enumerate().for_each(|(i, v)| {
            let of = i * LINES..(i + 1) * LINES;
            let out = hits[of].iter().filter(|h| h.tri == NONE || (fronts..2 * fronts).contains(&(h.tri as usize)));
            if out.count() as f32 >= share * LINES as f32 {
                v.iter().for_each(|&v| g.set(v));
            }
        });
    }
}

/// The one sided surfaces of `shapes` turned about: a cast passes backs, and one scene of both would have more triangles than
/// the GPU can name.
fn backs<'a>(gpu: &'a crate::gpu::Gpu, shapes: &Geometry) -> crate::gpu::Scene<'a> {
    gpu.scene_of(&shapes.opaque.tris, crate::gpu::Sides::Back)
}

/// The voxels of `all`, by place, from which more than `share` of the lines all round end on the back of a one sided surface or, `inside`, on
/// nothing: those between the shells of rooms, where no eye is.
/// `backs` are those of [`backs`].
fn voids(g: &Grid, [fronts, backs]: [&crate::gpu::Scene; 2], all: Vec<u32>, share: f32, inside: bool) -> Grid {
    use crate::gpu::LINES_BEHIND as LINES;
    // most voxels are told by the first lines: rounds of these, up to so many of all
    const ROUNDS: [usize; 3] = [12, 24, LINES];
    let far = diagonal(g);
    let most = share * LINES as f32;
    let out = g.blank();
    let mut left: Vec<(u32, u32)> = all.into_iter().map(|v| (v, 0)).collect();
    let mut from = 0;
    for to in ROUNDS {
        for some in left.chunks_mut(1 << 21) {
            let batches = some.chunks(1 << 18).map(|some| {
                let points: Vec<[u32; 4]> = some
                    .par_iter()
                    .map(|&(i, _)| {
                        let v = g.voxel(i);
                        let [x, y, z] = std::array::from_fn(|k| (g.origin[k] + (v[k] as f32 + 0.5) * g.size).to_bits());
                        [x, y, z, i]
                    })
                    .collect();
                (points, some.iter().map(|v| v.1).collect())
            });
            let met = fronts.behind(backs, batches, from..to, most, far, inside);
            some.par_iter_mut().zip(met).for_each(|(v, n)| v.1 = n);
        }
        left.par_iter().filter(|v| v.1 as f32 > most).for_each(|v| out.set(g.voxel(v.0)));
        left.retain(|v| v.1 as f32 <= most && (v.1 as usize + LINES - to) as f32 > most);
        from = to;
    }
    out
}

/// `tris` as a ray meets them from either side: a cast passes backs.
fn both_ways<'a>(gpu: &'a crate::gpu::Gpu, tris: &[Tri]) -> crate::gpu::Scene<'a> {
    gpu.scene_of(tris, crate::gpu::Sides::Both)
}

/// Solid voxels in a row a gap is looked for through.
const DEEP: usize = 6;
/// Lines a side of the square of two voxels a gap is looked for in, about each voxel.
const ACROSS: usize = 8;

/// A free voxel, an axis and how far along it the next free one is, with solid ones between.
type Run = ([u16; 3], u8, u8);

/// Each free voxel with 1 to [`DEEP`] solid ones and then a free one after it along an axis.
fn solid_runs(g: &Grid) -> Vec<Run> {
    let [nx, ny, nz] = g.dims;
    // 64 voxels of a row, those solid and those in the grid
    let row = |x: usize, y: usize, z: usize| if x < nx && y < ny && z < nz { (g.word(x, y, z), u64::MAX >> (64 - (nx - x).min(64))) } else { (0, 0) };
    (0..nz)
        .into_par_iter()
        .flat_map_iter(|z| {
            let mut out = Vec::new();
            for (y, x) in (0..ny).flat_map(|y| (0..nx).step_by(64).map(move |x| (y, x))) {
                let (solid, within) = row(x, y, z);
                for k in 0..3 {
                    // those free with only solid ones after them so far
                    let mut on = !solid & within;
                    for d in 1..=DEEP + 1 {
                        if on == 0 {
                            break;
                        }
                        let step = |of: usize| if of == k { d } else { 0 };
                        let (solid, within) = row(x + step(0), y + step(1), z + step(2));
                        let mut ends = if d > 1 { on & !solid & within } else { 0 };
                        while ends != 0 {
                            out.push(([x + ends.trailing_zeros() as usize, y, z].map(|v| v as u16), k as u8, d as u8));
                            ends &= ends - 1;
                        }
                        on &= solid;
                    }
                }
            }
            out
        })
        .collect()
}

/// How far off a run in voxels of `size` each of the [`ACROSS`] lines is, and how far lines go by how far on its end is.
fn across(size: f32) -> ([f32; ACROSS], [f32; DEEP + 2]) {
    let step = 2.0 * size / ACROSS as f32;
    (std::array::from_fn(|i| (i as f32 + 0.5) * step - size / 2.0), std::array::from_fn(|long| (long as f32 - 1.0) * size))
}

/// The square of side `least` that must go through a gap in voxels of `size`, in lines.
fn square(size: f32, least: f32) -> Gaps {
    let step = 2.0 * size / ACROSS as f32;
    let side = ((least / step).round() as usize).clamp(1, ACROSS);
    // where the least corner of the square may be for its middle to be in the voxel
    let (low, high) = ((ACROSS / 4).saturating_sub(side / 2), (3 * ACROSS / 4 - side / 2).min(ACROSS - side));
    // every place of the square holds one of these lines, so a run they are all shut along is shut
    let probes: Vec<usize> = (low + side - 1..high + side).step_by(side).collect();
    let probes = probes.iter().flat_map(|j| probes.iter().map(move |i| (j * ACROSS + i) as u32)).collect();
    let (offs, fars) = across(size);
    Gaps { side, low, high, probes, offs, fars }
}

/// Per run of `runs`, a bit for each of `lines` that meets none of `walls` between its free ends. Line `n` is the one at `n % ACROSS`
/// and `n / ACROSS` of the [`ACROSS`] a side of the run's cross-section, two voxels wide.
fn clear_lines(g: &Grid, walls: &crate::gpu::Scene, runs: &[Run], lines: &[u32]) -> Vec<u64> {
    let (offs, fars) = across(g.size);
    let runs: Vec<[u32; 4]> = runs
        .par_iter()
        .map(|&(v, k, long)| {
            let mut p: [f32; 3] = std::array::from_fn(|k| g.origin[k] + f32::from(v[k]) * g.size);
            p[usize::from(k)] += g.size;
            [p[0].to_bits(), p[1].to_bits(), p[2].to_bits(), u32::from(k) | u32::from(long) << 2]
        })
        .collect();
    walls.clear(&runs, lines, offs, fars)
}

/// Frees the voxels between free ones on two sides of up to [`DEEP`] solid ones, that no free voxel about them joins, where a
/// square of side `least` centred in their cross-section goes through meeting none of `walls`, see [`both_ways`].
fn open_gaps(g: &Grid, walls: &crate::gpu::Scene, least: f32, why: bool) {
    let t0 = std::time::Instant::now();
    let Gaps { side, low: lo, high: hi, probes, .. } = square(g.size, least);
    let runs = solid_runs(g);
    let scanned = t0.elapsed();
    let row = |i: usize| ((1u32 << side) - 1) << i;
    let mut maybe: Vec<Run> = Vec::new();
    for some in runs.chunks(1 << 20) {
        let clear = clear_lines(g, walls, some, &probes);
        // the lines are quicker to rule a run out
        maybe.par_extend(some.par_iter().zip(clear).filter(|&(&(v, k, long), c)| c != 0 && !joined_about(g, v.map(usize::from), usize::from(k), usize::from(long))).map(|(r, _)| *r));
    }
    let probed = t0.elapsed();
    let lines: Vec<u32> = (0..(ACROSS * ACROSS) as u32).collect();
    let mut open: Vec<([usize; 3], usize, usize)> = Vec::new();
    for some in maybe.chunks(1 << 20) {
        let clear = clear_lines(g, walls, some, &lines);
        open.extend(some.iter().zip(clear).filter(|(_, c)| {
            let clear: [u32; ACROSS] = std::array::from_fn(|j| (c >> (j * ACROSS)) as u32 & 0xff);
            (lo..=hi).any(|j| (lo..=hi).any(|i| clear[j..j + side].iter().all(|c| c & row(i) == row(i))))
        }).map(|(&(v, k, long), _)| (v.map(usize::from), usize::from(k), usize::from(long))));
    }
    let t = std::time::Instant::now();
    let (shut, past) = walled(g, walls, &open);
    if why {
        eprintln!("gaps: {} runs, {} not shut by {} lines, {} open; scan {scanned:?}, probes {:?}, lines {:?}, walled {:?}, all {:?}", runs.len(), maybe.len(), probes.len(), open.len(), probed - scanned, t - t0 - probed, t.elapsed(), t0.elapsed());
    }
    let voxels = |&(v, k, long): &([usize; 3], usize, usize)| (1..long).map(move |i| { let mut v = v; v[k] += i; v });
    let open: Vec<_> = open.iter().filter(|r| voxels(r).all(|v| !shut.contains(&v))).collect();
    open.iter().for_each(|r| voxels(r).for_each(|v| g.free(v)));
    let open: FxHashSet<[usize; 3]> = open.iter().flat_map(|r| voxels(r)).collect();
    past.iter().filter(|(v, _)| open.contains(v)).for_each(|(_, u)| g.set(*u));
}

/// Of `open`, those with one of its own across a side a wall covers the whole of, but for the one the wall faces; and each with
/// a free voxel across such a side, which is solid once it is open.
fn walled(g: &Grid, walls: &crate::gpu::Scene, open: &[([usize; 3], usize, usize)]) -> (FxHashSet<[usize; 3]>, Vec<([usize; 3], [usize; 3])>) {
    const POINTS: usize = 4;
    // a wall may be in the very middle
    const PAST: f32 = 0.05;
    let all: FxHashSet<[usize; 3]> = open.iter().flat_map(|&(v, k, long)| (1..long).map(move |i| { let mut v = v; v[k] += i; v })).collect();
    let mut sides: Vec<([usize; 3], [usize; 3], usize)> = all
        .par_iter()
        .flat_map_iter(|&v| (0..6).map(move |i| (v, i / 2, i % 2 == 1)))
        .filter_map(|(v, k, up)| {
            let mut u = v;
            u[k] = if up { v[k] + 1 } else { v[k].wrapping_sub(1) };
            (u[k] < g.dims[k] && (!g.get(u) || up && all.contains(&u))).then_some((v, u, k))
        })
        .collect();
    sides.par_sort_unstable();
    let (mut shut, mut past) = (FxHashSet::default(), Vec::new());
    for some in sides.chunks(1 << 15) {
        // from the middle of each to the other's
        let rays: Vec<Ray> = (0..some.len() * 2 * POINTS * POINTS)
            .into_par_iter()
            .map(|i| {
                let (v, u, k) = some[i / (2 * POINTS * POINTS)];
                let (a, b) = if i / (POINTS * POINTS) % 2 == 0 { (v, u) } else { (u, v) };
                let n = i % (POINTS * POINTS);
                let mut p: [f32; 3] = std::array::from_fn(|k| g.origin[k] + (a[k] as f32 + 0.5) * g.size);
                p[(k + 1) % 3] += (((n % POINTS) as f32 + 0.5) / POINTS as f32 - 0.5) * g.size;
                p[(k + 2) % 3] += (((n / POINTS) as f32 + 0.5) / POINTS as f32 - 0.5) * g.size;
                let mut dir = [0.0; 3];
                dir[k] = if b[k] > a[k] { 1.0 } else { -1.0 };
                p[k] -= dir[k] * PAST;
                Ray::new(p, dir, g.size + 2.0 * PAST)
            })
            .collect();
        let hits = walls.cast(&rays);
        for (&(v, u, _), h) in some.iter().zip(hits.chunks(2 * POINTS * POINTS)) {
            let (there, back) = h.split_at(POINTS * POINTS);
            if there.iter().any(|h| h.tri == NONE) {
                continue;
            }
            // the first of each two is the wall as it faces
            let faces = |h: &[crate::sight::Hit]| h.iter().filter(|h| h.tri % 2 == 0).count();
            if all.contains(&u) {
                shut.insert(if faces(there) < faces(back) { v } else { u });
            } else {
                past.push((v, u));
            }
        }
    }
    (shut, past)
}

/// Whether free voxels within one of the line of `long` from `v` along `k` join its ends.
fn joined_about(g: &Grid, v: [usize; 3], k: usize, long: usize) -> bool {
    let (u, w) = ((k + 1) % 3, (k + 2) % 3);
    let mut free = [[0u16; 3]; 3];
    for (i, row) in free.iter_mut().enumerate() {
        for (j, bits) in row.iter_mut().enumerate() {
            for l in 0..=long {
                let mut p = v;
                p[k] += l;
                let (Some(x), Some(y)) = ((v[u] + i).checked_sub(1), (v[w] + j).checked_sub(1)) else { continue };
                (p[u], p[w]) = (x, y);
                *bits |= u16::from(x < g.dims[u] && y < g.dims[w] && !g.get(p)) << l;
            }
        }
    }
    let mut seen = [[0u16; 3]; 3];
    seen[1][1] = 1;
    loop {
        let was = seen;
        for i in 0..3 {
            for j in 0..3 {
                let mut s = seen[i][j];
                s |= s << 1 | s >> 1;
                s |= if i > 0 { seen[i - 1][j] } else { 0 } | if i < 2 { seen[i + 1][j] } else { 0 };
                s |= if j > 0 { seen[i][j - 1] } else { 0 } | if j < 2 { seen[i][j + 1] } else { 0 };
                seen[i][j] = s & free[i][j];
            }
        }
        if seen[1][1] >> long & 1 != 0 {
            return true;
        }
        if seen == was {
            return false;
        }
    }
}

/// Makes solid the spaces the top of the grid cannot be reached from, from which at least `share` of the lines end on the
/// back of a one sided surface or on nothing: the insides of things and what is under the terrain, but no rooms.
/// Voxels of one free space the top of the grid cannot be reached from, all of it or what lies in one block: where its lines are
/// seeded, and its runs along x as the voxels before each, its ends and its row.
struct Part {
    seed: u64,
    space: usize,
    size: u32,
    runs: Vec<(u32, u32, u32, usize)>,
}

/// Lines each such space is judged by.
const SEALED_LINES: usize = 256;

/// Whether runs of free voxels hold a cube of `n` free ones a side.
fn holds_cube(g: &Grid, runs: &[(u32, u32, u32, usize)], n: usize) -> bool {
    let [_, ny, nz] = g.dims;
    runs.iter().any(|&(_, lo, hi, r)| {
        let (y, z, lo, hi) = (r % ny, r / ny, lo as usize, hi as usize);
        y + n <= ny && z + n <= nz && hi - lo >= n && (lo..=hi - n).any(|x| (0..n * n * n).all(|i| !g.get([x + i % n, y + i / n % n, z + i / n / n])))
    })
}

/// Makes solid the spaces the top of the grid cannot be reached from, from which at least `share` of the lines end on the
/// back of a one sided surface or on nothing: the insides of things and what is under the terrain, but no rooms. A space is
/// judged block by block of `block` voxels a side, 0 for as a whole, and goes whole if it holds no cube of `room` free voxels
/// a side, 0 for any.
#[allow(clippy::too_many_arguments)] // the settings of one rule
fn fill_sealed(g: &Grid, walls: &crate::gpu::Scene, drawn: &crate::gpu::Scene, share: f32, room: usize, block: usize, below: &[u32], under: f32, why: bool) {
    use SEALED_LINES as LINES;
    let [nx, ny, nz] = g.dims;
    let free = g.free_runs();
    let mut top = vec![false; free.runs.len()];
    (free.first[(nz - 1) * ny]..free.first[nz * ny]).for_each(|i| top[free.group[i] as usize] = true);
    let mut spaces: FxHashMap<u32, Vec<(u32, u32, u32, usize)>> = FxHashMap::default();
    for r in 0..ny * nz {
        for i in free.first[r]..free.first[r + 1] {
            let o = free.group[i];
            if !top[o as usize] {
                let runs = spaces.entry(o).or_default();
                let before = runs.last().map_or(0, |l| l.0 + l.2 - l.1);
                runs.push((before, free.runs[i].0, free.runs[i].1, r));
            }
        }
    }
    let mut spaces: Vec<(u32, Vec<(u32, u32, u32, usize)>)> = spaces.into_iter().collect();
    spaces.sort_unstable_by_key(|s| s.0);
    // each space's voxels below the terrain, and all of them
    let deep: Vec<(usize, usize)> = spaces
        .par_iter()
        .map(|(_, runs)| {
            let buried = |&(_, lo, hi, r): &(u32, u32, u32, usize)| (lo as usize..hi as usize).filter(|x| r / ny < below[x + nx * (r % ny)] as usize).count();
            (if under > 0.0 { runs.iter().map(buried).sum() } else { 0 }, runs.last().map_or(0, |l| l.0 + l.2 - l.1) as usize)
        })
        .collect();
    // spaces that stay free if their lines let them
    let roomy: Vec<bool> = spaces.par_iter().zip(&deep).map(|((_, runs), &(deep, all))| (room == 0 || holds_cube(g, runs, room)) && (under <= 0.0 || (deep as f32) < under * all as f32)).collect();
    let parts: Vec<Part> = spaces
        .par_iter()
        .enumerate()
        .flat_map_iter(|(space, (o, runs))| {
            let whole = |runs: Vec<(u32, u32, u32, usize)>, seed: u64| Part { seed, space, size: runs.last().map_or(0, |l| l.0 + l.2 - l.1), runs };
            if block == 0 {
                return vec![whole(runs.clone(), u64::from(*o) << 12)];
            }
            let mut by: BTreeMap<[usize; 3], Vec<(u32, u32, u32, usize)>> = BTreeMap::new();
            for &(_, lo, hi, r) in runs {
                let mut x = lo as usize;
                while x < hi as usize {
                    let end = ((x / block + 1) * block).min(hi as usize);
                    let part = by.entry([r / ny / block, r % ny / block, x / block]).or_default();
                    let before = part.last().map_or(0, |l| l.0 + l.2 - l.1);
                    part.push((before, x as u32, end as u32, r));
                    x = end;
                }
            }
            by.into_iter().map(|(at, runs)| whole(runs, noise(u64::from(*o) << 32 | (at[2] + nx * (at[1] + ny * at[0])) as u64) << 12)).collect()
        })
        .collect();
    let far = diagonal(g);
    // as many as make the share, all of them counted where they are to be printed
    let need = (share * LINES as f32).ceil() as u32;
    let mut fill: Vec<bool> = parts.iter().map(|p| !roomy[p.space]).collect();
    let mut backs = vec![0; parts.len()];
    let left: Vec<usize> = (0..parts.len()).filter(|&i| why || !fill[i]).collect();
    // no more runs than the GPU may be given at once
    let mut from = 0;
    while from < left.len() {
        let (mut asked, mut runs): (Vec<[u32; 5]>, Vec<[u32; 3]>) = Default::default();
        while let Some(p) = left.get(from + asked.len()).map(|&i| &parts[i]).filter(|p| runs.is_empty() || runs.len() + p.runs.len() <= 1 << 22) {
            asked.push([p.seed as u32, (p.seed >> 32) as u32, p.size, runs.len() as u32, p.runs.len() as u32]);
            runs.extend(p.runs.iter().map(|&(before, lo, _, r)| [before, lo, r as u32]));
        }
        let some = &left[from..from + asked.len()];
        from += some.len();
        for (&i, n) in some.iter().zip(walls.sealed(drawn, &asked, &runs, g, far, if why { u32::MAX } else { need }, LINES as u32)) {
            backs[i] = n;
            fill[i] |= n >= need;
        }
    }
    if why {
        parts.par_iter().zip(&fill).zip(&backs).for_each(|((p, &fill), backs)| {
            let (_, x, _, r) = p.runs[0];
            let at: [f32; 3] = std::array::from_fn(|k| g.origin[k] + [x as usize, r % ny, r / ny][k] as f32 * g.size);
            let cubes: Vec<u8> = [2, 3, 4, 6, 8].iter().map(|&n| u8::from(holds_cube(g, &spaces[p.space].1, n))).collect();
            let (deep, whole) = deep[p.space];
            eprintln!("sealed\t{whole}\t{}\t{backs}\t{cubes:?}\t{}\t{at:?}\t{deep}", p.size, u8::from(fill));
        });
    }
    parts.par_iter().zip(&fill).filter(|(_, f)| **f).for_each(|(p, _)| {
        for &(_, lo, hi, r) in &p.runs {
            (lo..hi).for_each(|x| g.set([x as usize, r % ny, r / ny]));
        }
    });
}

/// The time, or with `cpu` the CPU time of every thread of the process so far, so that stages are timed by what they cost.
fn clock(cpu: bool) -> std::time::Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    let ticks = || {
        let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
        let mut f = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(11);
        Some(f.next()?.parse::<u64>().ok()? + f.next()?.parse::<u64>().ok()?)
    };
    // utime and stime, in hundredths of a second
    cpu.then(ticks).flatten().map_or_else(|| start.elapsed(), |t| std::time::Duration::from_millis(10 * t))
}

/// The time each stage took, and how far off lines of [`Fine::slits`] or [`Fine::far`] show each target, 0 where none do; empty without any.
pub fn build(spec: &mut uvd::TomeSpec, tris: Vec<Tri>, mut scene: Scene, s: &Fine, gpu: Option<&crate::gpu::Gpu>) -> (Vec<(&'static str, std::time::Duration)>, Vec<f32>) {
    let told = scene.told;
    spec.hints.open_sides = s.open_sides;
    let mut stages = Vec::new();
    let mut t = clock(told.stage_cpu);
    let mut lap = |name: &'static str| {
        let now = clock(told.stage_cpu);
        stages.push((name, now.saturating_sub(t)));
        t = now;
    };
    let tile = s.voxel * (CUBE * STEP) as f32;
    let lo = scene.region.min.map(|v| (v / tile).floor() * tile);
    let hi: [f32; 3] = std::array::from_fn(|k| ((scene.region.max[k] / tile).ceil() * tile).max(lo[k] + tile));
    let g = Grid::new(lo, hi, s.voxel);
    let bare = scene.structure.take().map(|tris| {
        let b = Grid::new(lo, hi, s.voxel);
        b.rasterise(&settled(tris, s), s.cover, gpu);
        b
    });
    let sealed = scene.enclosed && s.sealed > 0.0;
    let shapes = scene.shapes.as_deref().filter(|_| sealed && scene.drawn.is_none());
    // not on the pool, whose threads would wait for the memory
    let (below, mut drawn) = std::thread::scope(|scope| {
        let drawn = gpu.zip(shapes).map(|(gpu, shapes)| scope.spawn(|| { crate::threads::begun(); gpu.scene(shapes) }));
        (g.below(scene.ground), drawn.map(|d| d.join().unwrap_or_else(|p| std::panic::resume_unwind(p))))
    });
    let mut causes = told.voxels.as_ref().map(|_| Causes::new(&g));
    // what only the CPU does is left to it, from the gaps on or from the start
    let filled = !s.sink && s.sealed_room == 0 && s.sealed_block == 0 && !s.sealed_why && !(scene.inside && s.back < 1.0);
    let done = gpu.filter(|_| (s.thin <= 0.0 || s.behind == 0) && causes.is_none()).and_then(|gpu| {
        let sealed_by = drawn.as_ref().or(scene.drawn.map(|d| d.0)).filter(|_| filled && sealed).map(|drawn| Sealed { drawn, far: diagonal(&g), need: (s.sealed * SEALED_LINES as f32).ceil() as u32, lines: SEALED_LINES as u32, under: s.sealed_under });
        let steps = Steps {
            need: crate::voxel::samples(s.cover),
            thin: s.thin,
            sides: s.sides,
            snap: Some(s.flush.max(0.0)),
            walls: s.gap > 0.0 || sealed,
            gaps: (s.gap > 0.0).then(|| square(g.size, s.gap)),
            pieces: filled,
            fill: filled.then(|| Fill { below: &below, depth: scene.ground_depth, closed: scene.enclosed, sealed: sealed_by, crumb: s.crumb }),
        };
        gpu.voxelise(&g, &tris, &steps)
    });
    let whole = done.is_some() && filled;
    if let (true, Some((_, n, _))) = (told.fine, &done) {
        eprintln!("voxels: {} runs, {} not shut by the first lines, {} open; {} free ones, {} spaces cast from", n.solid, n.maybe, n.open, n.free, n.spaces);
    }
    lap("voxels");
    let mut step = |solid, free, bit| {
        if let Some(c) = &mut causes {
            c.step(&g, solid, free);
            c.mark(bit);
        }
    };
    let mut parts = None;
    let (crossed, walls, tris) = if let Some((walls, _, made)) = done {
        parts = made;
        let tris = if walls.is_some() { Vec::new() } else { settled(tris, s) };
        (None, walls, tris)
    } else {
        let tris = settled(tris, s);
        let crossed = if s.thin > 0.0 {
            Some(g.rasterise_thin(&tris, s.thin, s.sides))
        } else {
            g.rasterise(&tris, s.cover, gpu);
            None
        };
        lap("raster");
        step(if s.thin > 0.0 { Cause::Thin } else { Cause::Cover }, Cause::None, RASTER);
        let walls = gpu.filter(|_| s.gap > 0.0 || sealed).map(|gpu| both_ways(gpu, &tris));
        lap("walls");
        if let (true, Some(walls)) = (s.gap > 0.0, &walls) {
            open_gaps(&g, walls, s.gap, told.fine);
        }
        lap("gaps");
        step(Cause::Past, Cause::Gap, GAPS);
        (crossed, walls, if gpu.is_some() && (s.gap > 0.0 || sealed) { Vec::new() } else { tris })
    };
    let mut sunk = None;
    if !whole {
        if let (true, Some(gpu), Some(shapes)) = (scene.inside && s.back < 1.0, gpu, &scene.shapes) {
            let _alone = scene.alone();
            fill_outside(&g, gpu, shapes, s.back, s.thin > 0.0);
            step(Cause::Back, Cause::None, 0);
        }
        g.fill_below(&below, scene.ground_depth);
        step(Cause::Ground, Cause::None, 0);
        let before = s.sink.then(|| g.copy());
        match (drawn.as_ref().or(scene.drawn.map(|d| d.0)), &walls) {
            (Some(drawn), Some(walls)) if sealed => {
                fill_sealed(&g, walls, drawn, s.sealed, s.sealed_room, s.sealed_block, &below, s.sealed_under, s.sealed_why);
                step(Cause::Sealed, Cause::None, 0);
            }
            _ if scene.enclosed => {
                g.fill_enclosed();
                step(Cause::Enclosed, Cause::None, 0);
            }
            _ => {}
        }
        sunk = before.map(|b| g.since(&b));
        g.fill_crumbs(s.crumb);
        step(Cause::Crumb, Cause::None, 0);
        lap("fill");
    }
    let (pieces, contacts, space) = match parts {
        Some(p) => (Pieces::of(&g, p.cubes), bytemuck::cast_vec(p.contacts), Some(p.space)),
        None => {
            let pieces = Pieces::new(&g);
            let contacts = pieces.contacts();
            (pieces, contacts, None)
        }
    };
    lap("pieces");
    // what the shader goes by, and nothing before the cells
    let plain = !s.face && sunk.is_none() && s.list == 0.0 && (1..=CUBE).contains(&s.near) && s.reach <= CUBE;
    let space = gpu.filter(|_| g.dims.iter().product::<usize>() <= u32::MAX as usize).map(|gpu| (gpu, space.unwrap_or_else(|| gpu.space(&g, &pieces.own))));
    let ask = |room: Option<usize>| space.as_ref().zip(scene.shapes.as_deref()).and_then(|((gpu, space), shapes)| ask(gpu, &g, &pieces, space, shapes, s.near, s.reach, s.thin > 0.0, room));
    let asked = plain.then(|| ask(None)).flatten();
    let mut listed = if asked.is_some() { Vec::new() } else { seen_from(&g, &pieces, scene.targets, scene.shapes.as_deref(), s.near, s.reach, s.thin > 0.0, s.face, s.loose, sunk.as_ref()) };
    lap("lists");

    let touching = || ByPiece::new(pieces.count, contacts.iter().enumerate().flat_map(|(i, c)| [Some(c.a), (c.b != OUTSIDE).then_some(c.b)].into_iter().flatten().map(move |p| (p, i as u32))));
    let told_of = if s.list > 0.0 { &listed[..] } else { &[] };
    let listing = ByPiece::new(pieces.count, told_of.iter().enumerate().flat_map(|(t, l)| l.iter().map(move |&p| (p, t as u32))));
    let of: Vec<AtomicU32> = (0..pieces.count).map(|_| AtomicU32::new(0)).collect();
    let place: Vec<[AtomicU32; 2]> = contacts.iter().map(|_| Default::default()).collect();
    let walls_of = bare.as_ref().unwrap_or(&g);
    let (touching, (near, (clear, (walled, bits)))) = rayon::join(touching, || rayon::join(|| g.near(false), || rayon::join(|| Clear::new(walls_of), || rayon::join(|| Cubed::new(walls_of), || pieces.bits()))));
    let joining = Joining { g: &g, walls: &walled, clear: &clear, near: &near, pieces: &pieces, bits: &bits, contacts: &contacts, of: &of, place: &place, s };
    let first = |b: &VBox| {
        let mut out: Vec<Group> = Vec::new();
        let mut add = |p: u32, bounds: VBox, volume: usize| out.push(Group { pieces: vec![p], contacts: touching.of(p).to_vec(), bounds: Some(bounds), volume, targets: listing.of(p).to_vec() });
        for z in b.lo[2] / CUBE..b.hi[2] / CUBE {
            for y in b.lo[1] / CUBE..b.hi[1] / CUBE {
                for x in b.lo[0] / CUBE..b.hi[0] / CUBE {
                    let o = [x, y, z].map(|c| c * CUBE);
                    match pieces.cube([x, y, z]) {
                        Cube::One(SOLID) => {}
                        Cube::One(l) => add(l, VBox { lo: o, hi: o.map(|o| o + CUBE) }, CUBE * CUBE * CUBE),
                        Cube::Many(l) => {
                            let own = pieces.number([x, y, z]);
                            for (p, m) in (l.first..).zip(&bits[own]) {
                                let (b, volume) = bounds(m);
                                add(p, VBox { lo: std::array::from_fn(|k| o[k] + b.lo[k]), hi: std::array::from_fn(|k| o[k] + b.hi[k]) }, volume);
                            }
                        }
                    }
                }
            }
        }
        out
    };
    lap("groups");
    let tree = Tiles::build(&first, VBox { lo: [0; 3], hi: g.dims });
    let (mut tree, ..) = tree.joined(&joining);
    drop((bare, place));
    lap("join");
    // what a locator names a tile's solid voxels by is known once the cells beside it are
    let far = space.is_none().then(|| near.near(true).near(true));
    if let Some(asked) = asked {
        listed = vec![Vec::new(); scene.targets.len()];
        if let Err(room) = asked.read(&mut listed) {
            ask(Some(room)).expect("asked before").read(&mut listed).expect("the room it asked for");
        }
        seen_about(&g, &pieces, scene.targets, s.loose, &vec![false; listed.len()], &mut listed);
    }
    if s.through == 0 && s.spots == 0 && !(s.crack > 0 && s.void < 1.0) {
        (scene.shapes, drawn) = (None, None);
    }
    lap("listed");
    let mut kept: Vec<Option<TileSpec>> = Vec::new();
    let at = loop {
        let new: Vec<bool> = kept.iter().map(Option::is_none).collect();
        let by = match (&space, &far) {
            (Some((gpu, space)), _) => Naming::Gpu(gpu, space),
            (None, far) => Naming::Here([&near, far.as_ref().expect("made without a GPU")]),
        };
        let (boxes, at) = cells(spec, &tree, &g, by, &pieces, &contacts, &of, &listed, s, kept);
        let over: Vec<bool> = spec
            .tiles
            .par_iter_mut()
            .zip(&boxes)
            .enumerate()
            .map(|(i, (t, b))| {
                if new.get(i) == Some(&false) {
                    return false;
                }
                let compact = t.locator.compact(*b);
                let over = compact.as_ref().unwrap_or(&t.locator).nodes() > s.nodes;
                if let Some(c) = compact.filter(|c| c.is_compact(*b)) {
                    t.locator = c;
                }
                over
            })
            .collect();
        let mut from = Vec::new();
        tree.part(&over, &mut 0, &mut from);
        if from.len() == boxes.len() {
            break at;
        }
        let mut to = vec![None; boxes.len()];
        from.iter().enumerate().for_each(|(i, f)| if let Some(f) = f { to[*f] = Some(i as u32) });
        let parted: Vec<_> = boxes.iter().zip(&to).filter(|(_, t)| t.is_none()).map(|(b, _)| *b).collect();
        let mut was: Vec<Option<TileSpec>> = std::mem::take(&mut spec.tiles).into_iter().map(Some).collect();
        kept = from
            .into_iter()
            .map(|f| {
                let b = &boxes[f?];
                if parted.iter().any(|p| (0..3).all(|k| p.min[k] <= b.max[k] && b.min[k] <= p.max[k])) {
                    return None;
                }
                let mut t = was[f?].take()?;
                t.cells.iter_mut().flat_map(|c| &mut c.faces).filter_map(|f| f.neighbour.as_mut()).for_each(|n| n.tile = to[n.tile as usize].expect("not beside one parted"));
                Some(t)
            })
            .collect();
    };
    drop((tree, near, far, contacts, listed));
    let cell = |v: [usize; 3]| {
        let p = pieces.at(v);
        (p != SOLID).then(|| at[of[p as usize].load(Relaxed) as usize])
    };
    if let Some((c, f)) = causes.as_ref().zip(told.voxels.as_ref()) && let Err(e) = c.write(f, &g, |v| cell(v).map(|c| c.cell)) {
        eprintln!("{}: {e}", f.display());
    }
    spec.aabb = uvd::Aabb { min: g.origin, max: std::array::from_fn(|k| g.origin[k] + g.dims[k] as f32 * g.size) };
    lap("cells");
    if let (true, Some(crossed)) = (s.behind > 0, &crossed) {
        let n = see_behind(spec, &g, crossed, s);
        if told.fine {
            eprintln!("behind: {n} faces");
        }
        lap("behind");
    }
    if let (true, Some(gpu)) = (s.crack > 0, gpu) {
        let made;
        let walls = match &walls {
            Some(w) => w,
            None => {
                made = both_ways(gpu, &tris);
                &made
            }
        };
        let n = see_cracks(spec, &g, &cell, gpu, walls, &scene, s);
        if told.fine {
            eprintln!("cracks: {n} faces");
        }
        lap("cracks");
    }
    if let (true, Some(gpu), Some(shapes)) = (s.through > 0, gpu, &scene.shapes) {
        let _alone = scene.alone();
        see_through(spec, &g, gpu, shapes, s, scene.inside);
        lap("through");
    }
    let mut seen = Vec::new();
    if let (true, Some(gpu), Some(shapes)) = (s.spots > 0, gpu, &scene.shapes) {
        let _alone = scene.alone();
        let cell = |v: [usize; 3]| {
            let p = pieces.at(v);
            (p != SOLID).then(|| at[of[p as usize].load(Relaxed) as usize])
        };
        let of: Vec<CellRef> = of.par_iter().map(|c| at[c.load(Relaxed) as usize]).collect();
        let (n, made) = see_about(spec, &g, &cell, space.as_ref().map(|(_, s)| (s, &of[..])), gpu, shapes, scene.drawn.map(|d| d.0).or(drawn.as_ref()), scene.region, s, scene.inside);
        if told.fine {
            eprintln!("spots: {n} listed, portals {} short {} shut {} places {} wider {} cells {} faces {} to loose shapes", made.lines, made.shut, made.places, made.wider, made.cells, made.faces, made.loose);
        }
        seen = made.seen;
        lap("spots");
    }
    (stages, seen)
}

/// Where the names of voxels come from.
enum Naming<'a> {
    Gpu(&'a crate::gpu::Gpu, &'a Space),
    /// Worked out here, by the voxels within one of a free one, and those within two of such.
    Here([&'a Grid; 2]),
}

impl Named {
    /// Takes the names the GPU gave, with the cell of a cube of one piece as `cell` has it, the first of the box's being
    /// `first`. Gives the voxels between cells not joined about them, with those.
    fn read(&mut self, g: &Grid, pieces: &Pieces, first: u32, skins: bool, there: Gave, cell: &(impl Fn(u32) -> u32 + Sync)) -> Vec<([usize; 3], Vec<u32>)> {
        let b = self.b;
        let id = |c: [usize; 3]| c[0] + pieces.dims[0] * (c[1] + pieces.dims[1] * c[2]);
        let n: [usize; 3] = std::array::from_fn(|k| b.extent(k) / CUBE);
        let layer = |z: usize| (0..n[0] * n[1]).map(move |i| [b.lo[0] / CUBE + i % n[0], b.lo[1] / CUBE + i / n[0], z]);
        self.cubes.clear();
        let mut starts = Vec::with_capacity(n[2]);
        let mut all = 0;
        for z in b.lo[2] / CUBE..b.hi[2] / CUBE {
            starts.push(all);
            for c in layer(z) {
                let many = there(id(c)).is_some();
                self.cubes.push((2 * all + usize::from(many)) as u32);
                all += if many { CUBE * CUBE * CUBE } else { 1 };
            }
        }
        // each is written below
        self.at.resize(all, ANY);
        let mut layers = Vec::with_capacity(n[2]);
        let mut rest = &mut self.at[..];
        for (i, from) in starts.iter().enumerate() {
            let (own, more) = rest.split_at_mut(starts.get(i + 1).unwrap_or(&all) - from);
            layers.push(own);
            rest = more;
        }
        layers
            .into_par_iter()
            .zip(b.lo[2] / CUBE..b.hi[2] / CUBE)
            .flat_map_iter(|(mut at, z)| {
                let mut between = Vec::new();
                for c in layer(z) {
                    let o = c.map(|c| c * CUBE);
                    let given = there(id(c));
                    let (own, more) = std::mem::take(&mut at).split_at_mut(if given.is_some() { CUBE * CUBE * CUBE } else { 1 });
                    at = more;
                    let Some((names, bits)) = given else {
                        own[0] = match pieces.cube(c) {
                            Cube::One(l) if l != SOLID => cell(l) - first,
                            _ => ANY,
                        };
                        continue;
                    };
                    own.iter_mut().zip(names).for_each(|(t, &n)| *t = if n == u16::MAX { ANY } else { u32::from(n) });
                    for (w, &word) in bits.iter().enumerate().filter(|_| skins) {
                        let mut left = word;
                        while left != 0 {
                            let i = 32 * w + left.trailing_zeros() as usize;
                            left &= left - 1;
                            let v = [o[0] + i % CUBE, o[1] + i / CUBE % CUBE, o[2] + i / CUBE / CUBE];
                            let mut faced: Vec<u32> = (0..3)
                                .flat_map(|k| [v[k].checked_sub(1), Some(v[k] + 1).filter(|&u| u < g.dims[k])].into_iter().flatten().map(move |u| (k, u)))
                                .filter_map(|(k, u)| {
                                    let mut w = v;
                                    w[k] = u;
                                    Some(pieces.at(w)).filter(|&p| p != SOLID).map(cell)
                                })
                                .collect();
                            faced.sort_unstable();
                            faced.dedup();
                            between.push((v, faced));
                        }
                    }
                }
                between
            })
            .collect()
    }

    /// What [`Self::read`] gives, worked out here; the box's own cells are `cells`.
    fn work_out(&mut self, g: &Grid, pieces: &Pieces, [near_free, far]: [&Grid; 2], cells: std::ops::Range<u32>, skins: bool, cell: &(impl Fn(u32) -> u32 + Sync)) -> Vec<([usize; 3], Vec<u32>)> {
        let b = self.b;
        self.cubes.clear();
        self.at.clear();
        self.at.resize(b.volume(), ANY);
        // the cells of a layer of the box and a voxel about it, solid ones and those out of the tome as none
        let e: [usize; 2] = std::array::from_fn(|k| b.extent(k) + 2);
        let cells_of = |layer: &mut [u32], z: usize| {
            layer.fill(ANY);
            let mut labels = Vec::with_capacity(e[0]);
            // the piece last met and its cell: a run of voxels is mostly of one
            let mut last = (SOLID, ANY);
            let x = b.lo[0].saturating_sub(1)..(b.hi[0] + 1).min(g.dims[0]);
            // both one past what they stand for
            for (row, y) in layer.chunks_mut(e[0]).zip(b.lo[1]..) {
                if y == 0 || y > g.dims[1] || z == 0 || z > g.dims[2] {
                    continue;
                }
                labels.clear();
                pieces.row(x.clone(), y - 1, z - 1, &mut labels);
                for (to, &l) in row[x.start + 1 - b.lo[0]..].iter_mut().zip(&labels) {
                    if l != last.0 {
                        last = (l, if l == SOLID { ANY } else { cell(l) });
                    }
                    *to = last.1;
                }
            }
        };
        let layer = b.extent(0) * b.extent(1);
        // by some layers, the voxels between cells not joined about them, with those, and the ones left without a name two from free ones
        let found: Vec<(Vec<([usize; 3], Vec<u32>)>, Vec<usize>)> = self
            .at
            .par_chunks_mut(layer * CUBE)
            .enumerate()
            .map(|(some, names)| {
                let (mut between, mut bare) = (Vec::new(), Vec::new());
                let mut beside: [(u32, u32, bool); 27] = [(ANY, 0, false); 27];
                // of the layer below, its own and the one above
                let mut about = vec![ANY; 3 * e[0] * e[1]];
                let mut at = usize::MAX;
                for (i, name) in names.iter_mut().enumerate() {
                    let (l, i) = (some * CUBE + i / layer, i % layer);
                    let z = b.lo[2] + l;
                    if at != l {
                        if at == usize::MAX {
                            about.chunks_mut(e[0] * e[1]).zip(z..).for_each(|(a, z)| cells_of(a, z));
                        } else {
                            about.copy_within(e[0] * e[1].., 0);
                            cells_of(&mut about[2 * e[0] * e[1]..], z + 2);
                        }
                        at = l;
                    }
                    let v = [b.lo[0] + i % b.extent(0), b.lo[1] + i / b.extent(0), z];
                    let here = v[0] - b.lo[0] + 1 + e[0] * (v[1] - b.lo[1] + 1 + e[1]);
                    if about[here] != ANY {
                        *name = about[here] - cells.start;
                        continue;
                    }
                    if near_free.get(v) {
                        // the cells about it, by how near and how often
                        let mut n = 0;
                        for (z, dz) in [(here - e[0] * e[1], 1), (here, 0), (here + e[0] * e[1], 1)] {
                            for (y, dy) in [(z - e[0], 1), (z, 0), (z + e[0], 1)] {
                                for (x, dx) in [(y - 1, 1), (y, 0), (y + 1, 1)] {
                                    let c = about[x];
                                    if c == ANY {
                                        continue;
                                    }
                                    let off = dx + dy + dz;
                                    let e = match beside[..n].iter().position(|e| e.0 == c) {
                                        Some(e) => e,
                                        None => {
                                            beside[n] = (c, 0, false);
                                            n += 1;
                                            n - 1
                                        }
                                    };
                                    beside[e] = (c, beside[e].1 + [0, 16, 4, 1][off], beside[e].2 || off == 1);
                                }
                            }
                        }
                        if let Some(c) = beside[..n].iter().filter(|e| cells.contains(&e.0)).max_by_key(|e| (e.1, e.0)) {
                            *name = c.0 - cells.start;
                        }
                        if skins && beside[..n].iter().filter(|e| e.2).count() > 1 {
                            let (lo, hi): ([usize; 3], [usize; 3]) = (v.map(|v| v.saturating_sub(1)), std::array::from_fn(|k| (v[k] + 1).min(g.dims[k] - 1)));
                            if parted(pieces, v, lo, hi, cell) {
                                let mut faced: Vec<u32> = beside[..n].iter().filter(|e| e.2).map(|e| e.0).collect();
                                faced.sort_unstable();
                                between.push((v, faced));
                            }
                        }
                    }
                    if *name == ANY && far.get(v) {
                        bare.push(l * layer + i);
                    }
                }
                (between, bare)
            })
            .collect();
        let (mut all, mut bare) = (Vec::new(), Vec::new());
        for (between, more) in found {
            all.extend(between);
            bare.extend(more);
        }
        // solid voxels two from free ones, then the rest of the way
        for _ in 0..2 {
            let was = &self.at;
            let e = [b.extent(0), b.extent(1), b.extent(2)];
            let step = [1, e[0], e[0] * e[1]];
            let named_so: Vec<(usize, u32)> = bare
                .iter()
                .filter_map(|&i| {
                    let v = [i % e[0], i / e[0] % e[1], i / e[0] / e[1]];
                    let c = (0..3).flat_map(|k| [(v[k] > 0).then(|| was[i - step[k]]), (v[k] + 1 < e[k]).then(|| was[i + step[k]])]).flatten().find(|&c| c != ANY)?;
                    Some((i, c))
                })
                .collect();
            named_so.into_iter().for_each(|(i, c)| self.at[i] = c);
            bare.retain(|&i| self.at[i] == ANY);
        }
        all
    }
}

/// What gives a cube's names, see [`crate::gpu::naming::Names::with`].
type Gave<'a> = &'a (dyn Fn(usize) -> Option<(&'a [u16], &'a [u32])> + Sync);

/// Gives `spec` the tiles of `tree`, those `kept` as they are, and returns their boxes. Also gives where each cell
/// that `of` numbers is.
#[allow(clippy::too_many_arguments)] // all of [`build`]'s
fn cells(spec: &mut uvd::TomeSpec, tree: &Tiles, g: &Grid, by: Naming, pieces: &Pieces, contacts: &[Contact], of: &[AtomicU32], listed: &[Vec<u32>], s: &Fine, mut kept: Vec<Option<TileSpec>>) -> (Vec<uvd::Aabb>, Vec<CellRef>) {
    let mut tiles = Vec::new();
    spec.tree = tree.number(g, &mut tiles);

    // cells on the tome's sides first: face trees name them in 7 bits
    let mut first = Vec::with_capacity(tiles.len());
    let mut cells = 0u32;
    let mut at: Vec<CellRef> = Vec::new();
    for (t, (_, groups)) in tiles.iter_mut().enumerate() {
        groups.sort_by_key(|g| !g.contacts.iter().any(|&c| contacts[c as usize].b == OUTSIDE));
        first.push(cells);
        for (i, g) in groups.iter().enumerate() {
            g.pieces.iter().for_each(|&p| of[p as usize].store(cells + i as u32, Relaxed));
            at.push(CellRef { tile: t as u32, cell: i as u16 });
        }
        cells += groups.len() as u32;
    }
    let cell = |piece: u32| of[piece as usize].load(Relaxed);
    kept.resize_with(tiles.len(), || None);
    // under way while the lists are made
    let asked = match by {
        Naming::Gpu(gpu, space) => {
            let new: Vec<crate::gpu::naming::Tile> = tiles.iter().zip(&first).zip(&kept).filter(|(_, k)| k.is_none()).map(|(((b, groups), &first), _)| ([b.lo, b.hi].map(|v| v.map(|v| v / CUBE)), first, groups.len() as u32)).collect();
            Some(gpu.name(&pieces.own, space, g.dims, &new, &of.iter().map(|c| c.load(Relaxed)).collect::<Vec<_>>()))
        }
        Naming::Here(_) => None,
    };
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); cells as usize];
    for (t, l) in listed.iter().enumerate() {
        let mut c: Vec<u32> = l.iter().map(|&p| cell(p)).collect();
        c.sort_unstable();
        c.dedup();
        c.into_iter().for_each(|c| lists[c as usize].push(t as u32));
    }
    let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
    let face = |k: usize, side: bool, plane: usize, r: [[usize; 2]; 2], neighbour| FaceSpec {
        axis: k as u8,
        side: u8::from(side),
        neighbour,
        plane: w(k, plane),
        rect: std::array::from_fn(|i| (w((k + 1 + i) % 3, r[i][0]), w((k + 1 + i) % 3, r[i][1]))),
        gate: None,
    };
    let joined = |mut r: Vec<FaceSpec>| {
        crate::unions::fused(&mut r, s.waste);
        if r.len() > MOST_FACES {
            crate::unions::fused(&mut r, 1.0);
        }
        r
    };
    let todo: Vec<usize> = (0..tiles.len()).filter(|&t| kept[t].is_none()).collect();
    let largest = todo.iter().map(|&t| tiles[t].0.volume()).max().unwrap_or(0);
    let own: Vec<Mutex<Vec<CellSpec>>> = todo
        .par_iter()
        .map(|&t| {
            let (groups, first) = (&tiles[t].1, first[t]);
            groups
                .iter()
                .enumerate()
                .map(|(i, group)| {
                    let own = first + i as u32;
                    let v = group.bounds.expect("a piece");
                    let faces = group.contacts.iter().map(|&c| {
                        let c = &contacts[c as usize];
                        let low = c.b != OUTSIDE && cell(c.a) != own;
                        let to = (c.b != OUTSIDE).then(|| at[cell(if low { c.a } else { c.b }) as usize]);
                        face(usize::from(c.axis), !low && c.low == 0, c.plane(), c.rect(), to)
                    });
                    CellSpec { min: std::array::from_fn(|k| w(k, v.lo[k])), max: std::array::from_fn(|k| w(k, v.hi[k])), faces: joined(faces.collect()), targets: lists[own as usize].clone() }
                })
                .collect()
        })
        .map(Mutex::new)
        .collect();
    let make = |there: Gave| {
        let made: Vec<Mutex<Option<TileSpec>>> = kept.into_iter().map(Mutex::new).collect();
        let spare = Mutex::new(Vec::new());
        crate::at_once::few(todo.len(), (NAMED / largest.max(1)).max(2), |i| {
            let ((b, groups), first) = (&tiles[todo[i]], first[todo[i]]);
            let mut out = std::mem::take(&mut *own[i].lock().unwrap());
            let (names, cubes) = spare.lock().unwrap().pop().unwrap_or_default();
            let mut named = Named { b: *b, at: names, cubes, halves: s.halves };
            let between = match &by {
                Naming::Gpu(..) => named.read(g, pieces, first, s.skins > 0, there, &cell),
                Naming::Here(near) => named.work_out(g, pieces, *near, first..first + groups.len() as u32, s.skins > 0, &cell),
            };
            let mut near: FxHashMap<Vec<u32>, (VBox, BTreeMap<(u32, usize, bool, usize), [[usize; 2]; 2]>, Vec<usize>)> = FxHashMap::default();
            for (v, faced) in between {
                let one = VBox { lo: v, hi: v.map(|v| v + 1) };
                let e = near.entry(faced).or_insert((one, BTreeMap::new(), Vec::new()));
                e.0 = around(&e.0, &one);
                e.2.push(named.index(v));
                for (k, side) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
                    let mut u = v;
                    u[k] = if side { v[k] + 1 } else { v[k].wrapping_sub(1) };
                    if u[k] >= g.dims[k] || pieces.at(u) == SOLID {
                        continue;
                    }
                    let (p, q) = (v[(k + 1) % 3], v[(k + 2) % 3]);
                    let r = e.1.entry((cell(pieces.at(u)), k, side, v[k] + usize::from(side))).or_insert([[p, p + 1], [q, q + 1]]);
                    *r = [[r[0][0].min(p), r[0][1].max(p + 1)], [r[1][0].min(q), r[1][1].max(q + 1)]];
                }
            }
            let mut near: Vec<_> = near.into_iter().collect();
            near.sort_by(|a, b| b.1.2.len().cmp(&a.1.2.len()).then_with(|| a.0.cmp(&b.0)));
            let slots = s.skins.min(near.len());
            let mut merged: Vec<(VBox, Vec<FaceSpec>, Vec<u32>)> = Vec::new();
            for (n, (to, (v, exits, voxels))) in near.into_iter().enumerate() {
                let faces = exits.into_iter().map(|((c, k, side, plane), r)| face(k, side, plane, r, Some(at[c as usize])));
                let targets = to.iter().flat_map(|&c| lists[c as usize].iter().copied());
                if n < slots {
                    merged.push((v, faces.collect(), targets.collect()));
                } else {
                    let m = &mut merged[n % slots];
                    m.0 = around(&m.0, &v);
                    m.1.extend(faces);
                    m.2.extend(targets);
                }
                voxels.into_iter().for_each(|i| named.at[i] = (out.len() + n % slots) as u32);
            }
            for (v, mut faces, mut targets) in merged {
                crate::unions::fused(&mut faces, 1.0);
                targets.sort_unstable();
                targets.dedup();
                out.push(CellSpec { min: std::array::from_fn(|k| w(k, v.lo[k])), max: std::array::from_fn(|k| w(k, v.hi[k])), faces, targets });
            }
            if out.is_empty() {
                out.push(CellSpec { min: std::array::from_fn(|k| w(k, b.lo[k])), max: std::array::from_fn(|k| w(k, b.hi[k])), faces: Vec::new(), targets: Vec::new() });
            }
            let locator = named.tree(g, *b);
            spare.lock().unwrap().push((named.at, named.cubes));
            *made[todo[i]].lock().unwrap() = Some(TileSpec { cells: out, locator, block_scale: if s.grow > 0.0 { s.grow } else { s.voxel } });
        });
        made.into_iter().map(|t| t.into_inner().unwrap().expect("made or kept")).collect()
    };
    spec.tiles = match asked {
        Some(asked) => asked.with(make),
        None => make(&|_| None),
    };
    let boxes = tiles.iter().map(|(b, _)| uvd::Aabb { min: std::array::from_fn(|k| w(k, b.lo[k])), max: std::array::from_fn(|k| w(k, b.hi[k])) }).collect();
    (boxes, at)
}

/// Lists what [`Fine::through`] lines from each free voxel at a solid one into it show in the last cell portals lead to on the way, when
/// that is short of one with it. Voxels that find something get [`MORE`] times the lines. Returns how many it listed.
fn see_through(spec: &mut uvd::TomeSpec, g: &Grid, gpu: &crate::gpu::Gpu, shapes: &Geometry, s: &Fine, inside: bool) -> usize {
    const MORE: usize = 8;
    let soft = Geometry { opaque: Surfaces { tris: shapes.soft.tris.clone(), target: shapes.soft.target.clone() }, ..Default::default() };
    let (hard, softs) = (gpu.scene(shapes), gpu.scene(&soft));
    let ways = [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)];
    let mut from: Vec<([usize; 3], usize, bool)> = (0..g.dims[2])
        .into_par_iter()
        .flat_map_iter(|z| (0..g.dims[1]).flat_map(move |y| (0..g.dims[0]).map(move |x| [x, y, z])))
        .filter(|&v| !g.get(v))
        .flat_map_iter(|v| {
            ways.into_iter().filter_map(move |(k, up)| {
                let mut u = v;
                u[k] = if up { v[k] + 1 } else { v[k].wrapping_sub(1) };
                (u[k] < g.dims[k] && g.get(u)).then_some((v, k, up))
            })
        })
        .collect();
    if s.void < 1.0 {
        let mut all: Vec<u32> = from.iter().map(|f| u32::try_from((f.0[2] * g.dims[1] + f.0[1]) * g.dims[0] + f.0[0]).expect("under 2^32 voxels")).collect();
        all.dedup();
        let out = voids(g, [&hard, &backs(gpu, shapes)], all, s.void, inside);
        from.retain(|f| !out.get(f.0));
    }
    let far = g.dims.iter().map(|&d| (d as f32 * g.size).powi(2)).sum::<f32>().sqrt();
    let unit = |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
    let mut listed = 0;
    for (round, lines) in [s.through, s.through * MORE].into_iter().enumerate() {
        let mut found: FxHashSet<(u32, u16, u32)> = FxHashSet::default();
        let mut again = Vec::new();
        for some in from.chunks((1 << 24) / lines) {
            let rays: Vec<Ray> = (0..some.len() * lines)
                .into_par_iter()
                .map(|i| {
                    let (v, k, up) = some[i / lines];
                    let n = ((v[2] * g.dims[1] + v[1]) * g.dims[0] + v[0]) * 6 + k * 2 + usize::from(up);
                    let s = (((n as u64) << 12 | (i % lines) as u64) << 1 | round as u64) * 5;
                    let (sin, cos) = (unit(s) * std::f32::consts::TAU).sin_cos();
                    let r = unit(s + 1);
                    let mut d = [0.0; 3];
                    d[k] = if up { (1.0 - r).sqrt() } else { -(1.0 - r).sqrt() };
                    d[(k + 1) % 3] = r.sqrt() * cos;
                    d[(k + 2) % 3] = r.sqrt() * sin;
                    Ray::new(std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + unit(s + 2 + k as u64)) * g.size), d, far)
                })
                .collect();
            let (hits, before) = (hard.cast(&rays), softs.cast(&rays));
            let spec = &*spec;
            let got: Vec<(usize, (u32, u16, u32))> = rays
                .par_iter()
                .zip(hits.par_iter().zip(&before))
                .enumerate()
                .flat_map_iter(|(i, (r, (h, b)))| {
                    let hit = h.tri as usize;
                    let of = (h.tri != NONE).then(|| shapes.opaque.target.get(hit).or_else(|| shapes.sheets.target.get(hit - shapes.opaque.target.len()))).flatten();
                    let soft = (b.tri != NONE && (h.tri == NONE || b.t < h.t)).then(|| shapes.soft.target.get(b.tri as usize)).flatten();
                    [(of, h.t), (soft, b.t)].into_iter().filter_map(move |(of, t)| {
                        let target = *of.filter(|&&o| o != NONE)?;
                        let last = short_of(spec, cell_at(spec, r.origin)?, r, t, target, g.size)?;
                        Some((i / lines, (last.tile, last.cell, target)))
                    })
                })
                .collect();
            again.extend(got.iter().map(|g| some[g.0]));
            if s.agree < 2 {
                found.extend(got.into_iter().map(|g| g.1));
            } else if round > 0 {
                let mut n: FxHashMap<(usize, (u32, u16, u32)), u32> = FxHashMap::default();
                got.into_iter().for_each(|g| *n.entry(g).or_default() += 1);
                found.extend(n.into_iter().filter(|n| n.1 >= s.agree).map(|n| n.0.1));
            }
        }
        listed += found.len();
        for (t, c, target) in found {
            spec.tiles[t as usize].cells[c as usize].targets.push(target);
        }
        spec.tiles.par_iter_mut().flat_map_iter(|t| &mut t.cells).for_each(|c| {
            c.targets.sort_unstable();
            c.targets.dedup();
        });
        again.dedup();
        from = again;
    }
    listed
}

/// Lists what lines from [`Fine::spots`] show in the last cell portals lead to on the way, when that is short of one with it: the
/// back of a one sided surface hides nothing, and a voxel closes cracks an eye sees through. `drawn` is the scene of `shapes`, made
/// here without one. `cell` has each free voxel's, as `space` with the cell of each piece does. Returns how many it listed, and what [`Mended`] counts.
#[allow(clippy::too_many_arguments)] // all of [`build`]'s
fn see_about(spec: &mut uvd::TomeSpec, g: &Grid, cell: &(impl Fn([usize; 3]) -> Option<CellRef> + Sync), space: Option<(&Space, &[CellRef])>, gpu: &crate::gpu::Gpu, shapes: &Geometry, drawn: Option<&crate::gpu::Scene>, region: WBox, s: &Fine, inside: bool) -> (usize, Mended) {
    use crate::gpu::{Lines, Spot, Voxels, Way, Ways};
    let made;
    let hard = match drawn {
        Some(d) => d,
        None => {
            made = gpu.scene(shapes);
            &made
        }
    };
    let veils = s.veils.then(|| {
        let laid = shapes.soft.tris.par_iter().map(|t| crate::sight::before(t, crate::sight::LAID)).collect();
        gpu.scene(&Geometry { opaque: Surfaces { tris: laid, target: shapes.soft.target.clone() }, ..Default::default() })
    });
    let far = (0..3).map(|k| (region.max[k] - region.min[k]).powi(2)).sum::<f32>().sqrt();
    let mut spots = crate::sight::standing(hard, shapes, &region, s.spots, s.seed, inside);
    // the cells one after another
    let refs: Vec<CellRef> = spec.tiles.iter().zip(0..).flat_map(|(t, tile)| (0..t.cells.len()).map(move |c| CellRef { tile, cell: c as u16 })).collect();
    let starts: Vec<u32> = spec.tiles.iter().scan(0, |n, t| Some(std::mem::replace(n, *n + t.cells.len() as u32))).collect();
    let number = |c: CellRef| starts[c.tile as usize] + u32::from(c.cell);
    // what the runtime lets through, where that is made good
    let slack = if s.slits && s.grow > 0.0 { s.grow } else { s.voxel };
    let mut ways = Ways { slack, ..Default::default() };
    for c in spec.tiles.iter().flat_map(|t| &t.cells) {
        ways.cells.push([ways.faces.len() as u32, ways.targets.len() as u32]);
        ways.faces.extend(c.faces.iter().filter_map(|f| {
            let to = number(f.neighbour?);
            Some(Way { plane: f.plane, to, lo: f.rect.map(|r| r.0 - slack), hi: f.rect.map(|r| r.1 + slack), axis: f.axis.into(), side: f.side.into() })
        }));
        ways.targets.extend(&c.targets);
    }
    ways.cells.push([ways.faces.len() as u32, ways.targets.len() as u32]);
    if s.each > 0 {
        let cells = |at: &[[f32; 3]]| -> Vec<Option<CellRef>> { at.par_iter().map(|&p| cell_at(spec, p)).collect() };
        let mut has = vec![0; refs.len()];
        cells(&spots).into_iter().flatten().for_each(|c| has[number(c) as usize] += 1);
        let mut more = crate::sight::floors(hard, shapes, &region, s.seed);
        let mut of = cells(&more).into_iter();
        more.retain(|_| {
            of.next().flatten().is_some_and(|c| {
                let n = &mut has[number(c) as usize];
                *n += 1;
                *n <= s.each
            })
        });
        spots.extend(crate::sight::roomy(hard, more, inside));
    }
    let spots: Vec<Spot> = spots.par_iter().map(|&at| Spot { at, cell: cell_at(spec, at).map_or(NONE, number) }).collect();
    let lines = Lines { per: ABOUT, far, targets: shapes.fixed.len(), fill: s.fill, veils: veils.as_ref() };
    let of: Vec<u32> = space.filter(|_| s.slits).map(|(_, of)| of.par_iter().map(|&c| number(c)).collect()).unwrap_or_default();
    let voxels = space.filter(|_| s.slits).map(|(space, _)| Voxels { grid: g, space, cell_of: &of });
    let boxes: Vec<WBox> = if s.far { spec.targets.iter().map(|t| WBox { min: t.aabb.min, max: t.aabb.max }).collect() } else { Vec::new() };
    let (mut short, seen) = hard.about(&spots, &ways, &lines, &boxes, voxels.as_ref());
    let mut mended = Mended { seen, ..Default::default() };
    let found: FxHashSet<(u32, u16, u32)> = if s.slits {
        let line = |c: &crate::gpu::Short| {
            let from = spots[c.line as usize / ABOUT];
            (refs[from.cell as usize], Ray::new(from.at, crate::gpu::direction(c.line as usize, ABOUT), c.t), c.target)
        };
        if !s.far {
            mended.seen = vec![0.0; spec.targets.len()];
            for c in &short {
                let (b, seen) = (&spec.targets[c.target as usize].aabb, &mut mended.seen[c.target as usize]);
                *seen = seen.max(crate::sight::away(&WBox { min: b.min, max: b.max }, &spots[c.line as usize / ABOUT].at));
            }
        }
        // most lead to the last cell on their way
        let mut left = FxHashSet::default();
        if voxels.is_some() {
            short.retain(|c| match (refs.get(c.cell as usize), c.ends) {
                (Some(last), [end, start]) if start < 0.0 => {
                    if end >= 0.0 {
                        mended.lines += 1;
                        left.insert((last.tile, last.cell, c.target));
                    }
                    false
                }
                _ => true,
            });
        }
        // the first of those alike count
        short.par_sort_unstable_by_key(|c| (c.line, c.target));
        let short: Vec<(Line, Went)> = {
            let spec = &*spec;
            let far = |c: &crate::gpu::Short, l: &Line| match refs.get(c.cell as usize).filter(|_| voxels.is_some()) {
                Some(&last) => Some((Vec::new(), Some((last, Some(c.ends.into()))))),
                None => went(spec, g, cell, l, slack, s.voxel),
            };
            short.par_iter().map(|c| (c, line(c))).filter_map(|(c, l)| far(c, &l).map(|w| (l, w))).collect()
        };
        let past = |places: &[crate::gpu::Place], rows: usize| hard.past(places, rows, &ways, &Lines { per: s.past, ..lines });
        see_slits(spec, g, short, left, &number, &past, slack, s, &mut mended)
    } else {
        short
            .par_iter()
            .filter_map(|c| {
                let last = match refs.get(c.cell as usize) {
                    Some(&last) => last,
                    None => {
                        let from = spots[c.line as usize / ABOUT];
                        short_of(spec, refs[from.cell as usize], &Ray::new(from.at, crate::gpu::direction(c.line as usize, ABOUT), far), c.t, c.target, s.voxel)?
                    }
                };
                Some((last.tile, last.cell, c.target))
            })
            .collect()
    };
    let listed = found.len();
    for (t, c, target) in found {
        spec.tiles[t as usize].cells[usize::from(c)].targets.push(target);
    }
    spec.tiles.par_iter_mut().flat_map_iter(|t| &mut t.cells).for_each(|c| {
        c.targets.sort_unstable();
        c.targets.dedup();
    });
    if s.unlisted {
        mended.loose = see_loose(spec, hard, &shapes.loose, &spots, &ways, &refs, s);
    }
    (listed, mended)
}

/// Gives what no tome lists cells of its own: the game hides that behind the far corners of the cells it has walked, and a line to a target ends in the
/// first that lists it. Where on a line from one of `spots` to a shape of `loose` no cell portals lead to reaches the ball around the shape, the
/// last of them gets portals as wide as the lines to a cell that lists nothing and reaches the ball. `ways` are those of the cells of `refs`.
/// Returns how many cells it made.
fn see_loose(spec: &mut uvd::TomeSpec, hard: &crate::gpu::Scene, loose: &[Loose], spots: &[crate::gpu::Spot], ways: &crate::gpu::Ways, refs: &[CellRef], s: &Fine) -> usize {
    /// How far off a shape a line starts at most, over how large it is.
    const FAR: f32 = 20.0;
    let boxes: Vec<_> = refs.iter().map(|r| &spec.tiles[r.tile as usize].cells[usize::from(r.cell)]).map(|c| [c.min, c.max].map(|v| [v[0], v[1], v[2], 0.0])).collect();
    let mut lines = hard.loose(loose, spots, ways, &boxes, FAR);
    lines.par_sort_unstable();
    let worth = s.worth * 1f32.to_radians().powi(2) * crate::gpu::BLOCKED as f32;
    // the last cell on each line, the shape and the line up to the ball around it
    let shown: Vec<((u32, u16, u32), Ray)> = lines
        .par_chunk_by(|a, b| a[..2] == b[..2])
        .flat_map_iter(|of| {
            let l = &loose[of[0][0] as usize];
            let there = of.partition_point(|l| l[2] != NONE);
            let mut fills = 0.0;
            let lines: Vec<(u32, CellRef, Ray)> = of[..there]
                .iter()
                .map(|&[i, _, s, n]| {
                    let ((to, faces), from) = (l.at[n as usize], spots[s as usize]);
                    let d: [f32; 3] = std::array::from_fn(|k| to[k] - from.at[k]);
                    let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                    let d = d.map(|c| c / len);
                    fills += (0..3).map(|k| d[k] * faces[k]).sum::<f32>().abs() * l.area / (len * len);
                    (i, refs[from.cell as usize], Ray::new(from.at, d, len))
                })
                .collect();
            (fills >= worth * (of.len() - there) as f32).then_some(lines).into_iter().flatten()
        })
        .filter_map(|(i, from, r)| {
            let l = &loose[i as usize];
            let near = (0..3).map(|k| (l.centre[k] - r.origin[k]) * r.dir[k]).sum::<f32>() - l.radius;
            let reaches = |c: &CellSpec| (0..3).map(|k| ((c.min[k] - r.origin[k]) * r.dir[k]).max((c.max[k] - r.origin[k]) * r.dir[k])).sum::<f32>() >= near;
            let r = Ray::new(r.origin, r.dir, near.clamp(0.0, r.max));
            let last = last_on(spec, from, &r, r.max, ways.slack, reaches)?;
            Some(((last.tile, last.cell, i), r))
        })
        .collect();
    let regions = regions(spec);
    // the lines of each axis and side
    let mut by: BTreeMap<(u32, u16, u32), [Vec<&Ray>; 6]> = BTreeMap::new();
    for (at, r) in &shown {
        let k = (0..3).max_by(|&i, &j| r.dir[i].abs().total_cmp(&r.dir[j].abs())).expect("three axes");
        by.entry(*at).or_default()[2 * k + usize::from(r.dir[k] > 0.0)].push(r);
    }
    let made = by.len();
    for ((t, c, _), sides) in by {
        let region = &regions[t as usize];
        let cells = &mut spec.tiles[t as usize].cells;
        let to = CellRef { tile: t, cell: cells.len() as u16 };
        let mut end = CellSpec { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3], faces: Vec::new(), targets: Vec::new() };
        for p in sides.iter().flatten().map(|r| along(r, r.max)) {
            (0..3).for_each(|k| (end.min[k], end.max[k]) = (end.min[k].min(p[k]), end.max[k].max(p[k])));
        }
        cells.push(end);
        for (i, lines) in sides.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            let (k, up) = (i / 2, i % 2 == 1);
            // no portal is past the tile
            let out = |r: &Ray| (0..3).filter(|&k| r.dir[k] != 0.0).map(|k| ((if r.dir[k] > 0.0 { region.max[k] } else { region.min[k] }) - r.origin[k]) / r.dir[k]).fold(r.max, f32::min).max(0.0);
            let plane = lines.iter().map(|r| along(r, out(r))[k]).reduce(if up { f32::min } else { f32::max }).expect("not empty");
            let mut rect = [(f32::INFINITY, f32::NEG_INFINITY); 2];
            // some may start past it
            for p in lines.iter().map(|r| (r, (plane - r.origin[k]) / r.dir[k])).filter(|(_, t)| *t >= 0.0).map(|(r, t)| along(r, t)) {
                rect.iter_mut().enumerate().for_each(|(i, b)| *b = (b.0.min(p[(k + 1 + i) % 3]), b.1.max(p[(k + 1 + i) % 3])));
            }
            if rect[0].0 <= rect[0].1 {
                cells[usize::from(c)].faces.push(FaceSpec { axis: k as u8, side: u8::from(up), neighbour: Some(to), plane, rect, gate: None });
            }
        }
    }
    made
}

/// What [`see_slits`] did: lines the runtime would not let through, those that stop where no portal is near, the places on them lines are cast
/// from, portals widened, cells and portals made, cells [`see_loose`] made, and how far off those lines show each target.
#[derive(Debug, Default)]
struct Mended {
    lines: usize,
    shut: usize,
    places: usize,
    wider: usize,
    cells: usize,
    faces: usize,
    loose: usize,
    seen: Vec<f32>,
}

/// A line from a place in a cell to a target.
type Line = (CellRef, Ray, u32);

/// Whether the runtime takes in along `r` a portal it grows by `grow` on every axis.
fn takes(f: &FaceSpec, r: &Ray, far: f32, grow: f32) -> bool {
    let k = usize::from(f.axis);
    if r.dir[k] == 0.0 || (r.dir[k] > 0.0) != (f.side == 1) {
        return false;
    }
    let (mut from, mut to) = (0.0f32, far);
    for (k, lo, hi) in [(k, f.plane, f.plane), ((k + 1) % 3, f.rect[0].0, f.rect[0].1), ((k + 2) % 3, f.rect[1].0, f.rect[1].1)] {
        let (a, b) = (lo - grow - r.origin[k], hi + grow - r.origin[k]);
        if r.dir[k] == 0.0 {
            if a > 0.0 || b < 0.0 {
                return false;
            }
            continue;
        }
        let (a, b) = (a / r.dir[k], b / r.dir[k]);
        (from, to) = (from.max(a.min(b)), to.min(a.max(b)));
    }
    from <= to
}

/// The free voxels of `r` up to its end, those of one cell in a row as one: the cell, where it starts and where it ends.
fn passed(g: &Grid, cell: &impl Fn([usize; 3]) -> Option<CellRef>, r: &Ray, far: f32) -> Vec<(CellRef, f32, f32)> {
    let mut v: [isize; 3] = std::array::from_fn(|k| ((r.origin[k] - g.origin[k]) / g.size).floor() as isize);
    let side = |k: usize, v: isize| if r.dir[k] == 0.0 { f32::INFINITY } else { (g.origin[k] + (v + isize::from(r.dir[k] > 0.0)) as f32 * g.size - r.origin[k]) / r.dir[k] };
    let mut out: Vec<(CellRef, f32, f32)> = Vec::new();
    let (mut t, mut last) = (0.0, None);
    while t < far && (0..3).all(|k| v[k] >= 0 && v[k] < g.dims[k] as isize) {
        let next: [f32; 3] = std::array::from_fn(|k| side(k, v[k]));
        let k = (0..3).min_by(|&a, &b| next[a].total_cmp(&next[b])).expect("three axes");
        let c = cell(v.map(|v| v as usize));
        if let Some(c) = c {
            match out.last_mut().filter(|_| last == Some(c)) {
                Some(o) => o.2 = next[k].min(far),
                None => out.push((c, t, next[k].min(far))),
            }
        }
        last = c;
        t = next[k];
        v[k] += if r.dir[k] > 0.0 { 1 } else { -1 };
    }
    out
}

/// Where a line goes that portals do not lead along: those of a cell to widen to a point each, and if it is short even so the last cell they
/// lead to, with from where to where on the line neither that nor the next is, none where no cell is past it.
type Went = (Vec<((u32, u16), usize, [f32; 2])>, Option<(CellRef, Option<(f32, f32)>)>);

/// None if portals the runtime grows by `grow` lead along a line to a cell with its target.
fn went(spec: &uvd::TomeSpec, g: &Grid, cell: &impl Fn([usize; 3]) -> Option<CellRef>, (from, r, target): &Line, grow: f32, voxel: f32) -> Option<Went> {
    let mut on = vec![*from];
    let mut i = 0;
    let (mut wider, mut path) = (Vec::new(), None);
    loop {
        while let Some(&c) = on.get(i) {
            i += 1;
            let c = &spec.tiles[c.tile as usize].cells[usize::from(c.cell)];
            if c.targets.binary_search(target).is_ok() {
                return (!wider.is_empty()).then_some((wider, None));
            }
            for f in &c.faces {
                if let Some(n) = f.neighbour && !on.contains(&n) && takes(f, r, r.max, grow) {
                    on.push(n);
                }
            }
        }
        let path = path.get_or_insert_with(|| {
            let mut p = passed(g, cell, r, r.max);
            if p.first().is_none_or(|p| p.0 != *from) {
                p.insert(0, (*from, 0.0, 0.0));
            }
            p
        });
        let last = path.iter().rposition(|p| on.contains(&p.0)).expect("the first is");
        let (c, _, end) = path[last];
        let Some(&(to, start, _)) = path.get(last + 1) else { return Some((wider, Some((c, None)))) };
        let near = spec.tiles[c.tile as usize].cells[usize::from(c.cell)].faces.iter().enumerate().filter(|(_, f)| f.neighbour == Some(to) && takes(f, r, r.max, voxel)).map(|(i, f)| {
            let k = usize::from(f.axis);
            let p = along(r, (f.plane - r.origin[k]) / r.dir[k]);
            let p = [p[(k + 1) % 3], p[(k + 2) % 3]];
            (i, p, (0..2).map(|i| (f.rect[i].0 - p[i]).max(p[i] - f.rect[i].1)).fold(0.0, f32::max))
        });
        let Some((i, p, _)) = near.min_by(|a, b| a.2.total_cmp(&b.2)) else { return Some((wider, Some((c, Some((end, start)))))) };
        wider.push(((c.tile, c.cell), i, p));
        on.push(to);
    }
}

fn along(r: &Ray, t: f32) -> [f32; 3] {
    std::array::from_fn(|k| r.origin[k] + r.dir[k] * t)
}

/// Widens portals to the lines of `all` that miss them by under a voxel, and gives each cell some then stop at, before others, a cell with their
/// targets and those `past` finds there, by portals to it between the free voxels, as the runtime grows them by `grow`. Adds what is still in no
/// cell on its line to `left`, with the last.
#[allow(clippy::too_many_arguments)] // all of [`see_about`]'s
fn see_slits(spec: &mut uvd::TomeSpec, g: &Grid, all: Vec<(Line, Went)>, mut left: FxHashSet<(u32, u16, u32)>, number: &(impl Fn(CellRef) -> u32 + Sync), past: &dyn Fn(&[crate::gpu::Place], usize) -> Vec<u32>, grow: f32, s: &Fine, mended: &mut Mended) -> FxHashSet<(u32, u16, u32)> {
    /// How far before the end of a cell on a line others are cast from.
    const BEFORE: f32 = 0.5;
    mended.lines += all.len();
    let mut shut: BTreeMap<(u32, u16), Vec<(&Line, f32, f32)>> = BTreeMap::new();
    for (l, (wider, end)) in &all {
        mended.wider += wider.len();
        for &((t, c), i, p) in wider {
            let rect = &mut spec.tiles[t as usize].cells[usize::from(c)].faces[i].rect;
            rect.iter_mut().zip(p).for_each(|(r, p)| *r = (r.0.min(p), r.1.max(p)));
        }
        match end {
            Some((c, Some((from, to)))) => shut.entry((c.tile, c.cell)).or_default().push((l, *from, *to)),
            Some((c, None)) => {
                left.insert((c.tile, c.cell, l.2));
            }
            None => (),
        }
    }
    if shut.is_empty() {
        return left;
    }
    let shut: Vec<_> = shut.into_iter().collect();
    mended.shut = shut.iter().map(|s| s.1.len()).sum();
    let places: Vec<crate::gpu::Place> = shut
        .par_iter()
        .enumerate()
        .flat_map_iter(|(row, &((tile, own), ref lines))| {
            // one a voxel
            let mut at: BTreeMap<[i32; 3], crate::gpu::Place> = BTreeMap::new();
            for (l, from, _) in lines {
                let p = along(&l.1, (from - BEFORE).max(0.0));
                at.entry(p.map(|p| (p / g.size).floor() as i32)).or_insert(crate::gpu::Place { at: p, cell: number(CellRef { tile, cell: own }), way: l.1.dir, row: row as u32 });
            }
            at.into_values()
        })
        .collect();
    mended.places = places.len();
    let met = past(&places, shut.len());
    let regions = regions(spec);
    let words = met.len() / shut.len();
    // the number of each new cell
    let first: Vec<usize> = shut.iter().enumerate().map(|(i, s)| spec.tiles[s.0.0 as usize].cells.len() + i - shut.partition_point(|o| o.0.0 < s.0.0)).collect();
    let new: Vec<(Vec<FaceSpec>, Vec<u32>)> = shut
        .par_iter()
        .zip(met.par_chunks(words))
        .zip(&first)
        .map(|((&((t, _), ref lines), met), &to)| {
            let mut targets: Vec<u32> = lines.iter().map(|l| l.0.2).chain((0..32 * words as u32).filter(|&i| met[i as usize / 32] >> (i % 32) & 1 != 0)).collect();
            targets.sort_unstable();
            targets.dedup();
            (openings(lines, CellRef { tile: t, cell: to as u16 }, &regions[t as usize], grow, s.waste), targets)
        })
        .collect();
    for (&((t, c), _), (new, targets)) in shut.iter().zip(new) {
        let cells = &mut spec.tiles[t as usize].cells;
        mended.faces += new.len();
        let (min, max) = (cells[usize::from(c)].min, cells[usize::from(c)].max);
        cells.push(CellSpec { min, max, faces: Vec::new(), targets });
        let faces = &mut cells[usize::from(c)].faces;
        faces.extend(new);
        if faces.len() > MOST_FACES {
            crate::unions::fused(faces, 1.0);
        }
    }
    mended.cells = shut.len();
    left
}

/// The box of each tile of `spec`.
fn regions(spec: &uvd::TomeSpec) -> Vec<uvd::Aabb> {
    let mut regions = vec![spec.aabb; spec.tiles.len()];
    let mut todo = vec![(&spec.tree, spec.aabb)];
    while let Some((n, b)) = todo.pop() {
        match n {
            KdTree::Leaf(t) => regions[*t as usize] = b,
            KdTree::Split { axis, pos, lo, hi } => {
                let (mut l, mut h) = (b, b);
                (l.max[usize::from(*axis)], h.min[usize::from(*axis)]) = (*pos, *pos);
                todo.extend([(&**lo, l), (&**hi, h)]);
            }
        }
    }
    regions
}

/// Portals to `to` across each of `lines` where it is neither in one cell nor in the next, in `region`, few enough planes for all. Two are
/// joined as [`crate::unions::fused`] does those the runtime grew by `grow`.
fn openings(lines: &[(&Line, f32, f32)], to: CellRef, region: &uvd::Aabb, grow: f32, waste: f32) -> Vec<FaceSpec> {
    // by axis and side, from where to where on it each line may have one
    let mut open: [Vec<(f32, f32, &Ray)>; 6] = Default::default();
    for &((_, r, _), from, upto) in lines {
        let k = (0..3).max_by(|&i, &j| r.dir[i].abs().total_cmp(&r.dir[j].abs())).expect("three axes");
        let out = (0..3).filter(|&k| r.dir[k] != 0.0).map(|k| ((if r.dir[k] > 0.0 { region.max[k] } else { region.min[k] }) - r.origin[k]) / r.dir[k]).fold(f32::INFINITY, f32::min);
        let (a, b) = (along(r, from)[k], along(r, upto.min(out).max(from))[k]);
        open[2 * k + usize::from(r.dir[k] > 0.0)].push((a.min(b), a.max(b), r));
    }
    let mut out = Vec::new();
    for (i, mut open) in open.into_iter().enumerate() {
        let k = i / 2;
        open.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut rest = &open[..];
        let mut made = Vec::new();
        while !rest.is_empty() {
            let (mut lo, mut hi, mut n) = (rest[0].0, rest[0].1, 0);
            while let Some(o) = rest.get(n).filter(|o| o.0 <= hi) {
                (lo, hi, n) = (lo.max(o.0), hi.min(o.1), n + 1);
            }
            let plane = (lo + hi) / 2.0;
            made.extend(rest[..n].iter().map(|(.., r)| {
                let p = along(r, (plane - r.origin[k]) / r.dir[k]);
                let rect = std::array::from_fn(|i| (p[(k + 1 + i) % 3] - grow, p[(k + 1 + i) % 3] + grow));
                FaceSpec { axis: k as u8, side: (i % 2) as u8, neighbour: Some(to), plane, rect, gate: None }
            }));
            rest = &rest[n..];
        }
        crate::unions::fused(&mut made, waste);
        made.iter_mut().flat_map(|f| &mut f.rect).for_each(|r| *r = (r.0 + grow, r.1 - grow));
        out.extend(made);
    }
    out
}

/// Whether the portals of `spec` lead from cell `c` along `r` to `to` within `far`, each grown by `slack`.
fn leads(spec: &uvd::TomeSpec, c: CellRef, r: &Ray, far: f32, to: CellRef, slack: f32) -> bool {
    let same = |a: CellRef, b: CellRef| (a.tile, a.cell) == (b.tile, b.cell);
    let mut on = vec![c];
    let mut i = 0;
    while let Some(&c) = on.get(i) {
        i += 1;
        for f in &spec.tiles[c.tile as usize].cells[usize::from(c.cell)].faces {
            let (Some(n), k) = (f.neighbour, usize::from(f.axis)) else { continue };
            if r.dir[k] == 0.0 || (r.dir[k] > 0.0) != (f.side == 1) || on.iter().any(|&o| same(o, n)) {
                continue;
            }
            let t = (f.plane - r.origin[k]) / r.dir[k];
            let at = |k: usize| r.origin[k] + r.dir[k] * t;
            if t >= -slack && t <= far + slack && (0..2).all(|i| (f.rect[i].0 - slack..=f.rect[i].1 + slack).contains(&at((k + 1 + i) % 3))) {
                if same(n, to) {
                    return true;
                }
                on.push(n);
            }
        }
    }
    false
}

/// Gives the cells of two free voxels with up to [`Fine::crack`] solid ones between them, along an axis or a diagonal, faces to each
/// other where a line from one to the other meets nothing and no portals lead along it: a voxel any occluder touches is solid,
/// so a crack under one, or a wider one that lies across the voxels, is shut. `cell` has each free voxel's. Returns how many faces it made.
fn see_cracks(spec: &mut uvd::TomeSpec, g: &Grid, cell: &(impl Fn([usize; 3]) -> Option<CellRef> + Sync), gpu: &crate::gpu::Gpu, walls: &crate::gpu::Scene, scene: &Scene, s: &Fine) -> usize {
    /// Lines a side of a square of a voxel about the way between.
    const SIDE: usize = 8;
    /// About half of what is between two lines.
    const HALF: f32 = 1.0;
    // one of each two opposite ways
    let ways: Vec<[isize; 3]> = (14..27).map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1]).collect();
    let mut t = std::time::Instant::now();
    let told = scene.told.fine;
    let mut why = |what: &str, n: usize| {
        if told {
            eprintln!("cracks: {what} {n} {:?}", t.elapsed());
        }
        t = std::time::Instant::now();
    };
    let middle = |v: [usize; 3]| -> [f32; 3] { std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + 0.5) * g.size) };
    let between = |v: [usize; 3], u: [usize; 3]| {
        let (a, b) = (middle(v), middle(u));
        let d: [f32; 3] = std::array::from_fn(|k| b[k] - a[k]);
        let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
        (a, d.map(|c| c / len), len)
    };
    // 64 voxels from (x, y, z), those solid and those in the grid
    let row = |x: isize, y: usize, z: usize| -> (u64, u64) {
        let (at, by) = (x.max(0) as usize, x.min(0).unsigned_abs());
        if at >= g.dims[0] { (0, 0) } else { (g.word(at, y, z) << by, u64::MAX >> (64 - (g.dims[0] - at).min(64)) << by) }
    };
    // a voxel and the free one past up to `crack` solid ones along a way, in one number
    let pairs = ways.len() * s.crack;
    let pack = |v: [usize; 3], way: usize, n: usize| (((v[2] * g.dims[1] + v[1]) * g.dims[0] + v[0]) * pairs + way * s.crack + n) as u64;
    let unpack = |p: u64| -> [[usize; 3]; 2] {
        let p = p as usize;
        let (i, d, n) = (p / pairs, ways[p % pairs / s.crack], p % s.crack);
        let v = [i % g.dims[0], i / g.dims[0] % g.dims[1], i / g.dims[0] / g.dims[1]];
        [v, std::array::from_fn(|k| v[k].wrapping_add_signed(d[k] * (n as isize + 2)))]
    };
    let mut found: Vec<u64> = {
        let (spec, ways, pack, unpack) = (&*spec, &ways, &pack, &unpack);
        (0..g.dims[2])
            .into_par_iter()
            .flat_map_iter(|z| {
                let mut out = Vec::new();
                // per way and voxels between, the free voxels of 64 with that many solid ones and then a free one after them
                let mut ends = vec![0u64; ways.len() * s.crack];
                for (y, x) in (0..g.dims[1]).flat_map(|y| (0..g.dims[0]).step_by(64).map(move |x| (y, x))) {
                    let (solid, within) = row(x as isize, y, z);
                    let mut any = 0;
                    for (d, ends) in ways.iter().zip(ends.chunks_mut(s.crack)) {
                        let after = |n: usize| {
                            let [dx, dy, dz] = d.map(|d| d * n as isize);
                            match (y.checked_add_signed(dy), z.checked_add_signed(dz)) {
                                (Some(y), Some(z)) if y < g.dims[1] && z < g.dims[2] => row(x as isize + dx, y, z),
                                _ => (0, 0),
                            }
                        };
                        let mut on = !solid & within;
                        for (n, e) in ends.iter_mut().enumerate() {
                            on &= if on != 0 { after(n + 1).0 } else { 0 };
                            *e = if on != 0 { let (solid, within) = after(n + 2); on & !solid & within } else { 0 };
                            any |= *e;
                        }
                    }
                    while any != 0 {
                        let b = any.trailing_zeros() as usize;
                        any &= any - 1;
                        let v = [x + b, y, z];
                        let Some(from) = cell(v) else { continue };
                        for (way, ends) in ends.chunks(s.crack).enumerate() {
                            let Some(n) = ends.iter().position(|e| e >> b & 1 != 0) else { continue };
                            let pair = pack(v, way, n);
                            let [_, u] = unpack(pair);
                            let Some(to) = cell(u) else { continue };
                            let (a, d, len) = between(v, u);
                            if (from.tile, from.cell) != (to.tile, to.cell) && !leads(spec, from, &Ray::new(a, d, len), len, to, g.size) {
                                out.push(pair);
                            }
                        }
                    }
                }
                out
            })
            .collect()
    };
    why("scan", found.len());
    if let (true, Some(shapes)) = (s.void < 1.0, &scene.shapes) {
        let _alone = scene.alone();
        let own;
        let fronts = match scene.drawn {
            Some((d, _)) => d,
            None => {
                own = gpu.scene(shapes);
                &own
            }
        };
        let backs = backs(gpu, shapes);
        let mut n = 0;
        // the far ends only of those whose near one is in a room
        for end in [0, 1] {
            let ends = g.blank();
            found.par_iter().for_each(|&f| ends.set(unpack(f)[end]));
            let all = ends.marked();
            n += all.len();
            let out = voids(g, [fronts, &backs], all, s.void, scene.inside);
            found = found.into_par_iter().filter(|&f| !out.get(unpack(f)[end])).collect();
        }
        why("voids", n);
    }
    let mut by: FxHashMap<(u32, u16), Vec<FaceSpec>> = FxHashMap::default();
    // a way with two across it, as [`Scene::beside`] has them
    let way = |f: u64| -> [[f32; 4]; 4] {
        let [v, u] = unpack(f);
        let (a, d, len) = between(v, u);
        let k = (0..3).min_by(|&i, &j| d[i].abs().total_cmp(&d[j].abs())).expect("three axes");
        let mut e = [0.0; 3];
        e[k] = 1.0;
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let p = cross(d, e);
        let l = p.iter().map(|c| c * c).sum::<f32>().sqrt();
        let p = p.map(|c| c / l);
        let q = cross(d, p);
        [[a[0], a[1], a[2], len], [d[0], d[1], d[2], 0.0], [p[0], p[1], p[2], 0.0], [q[0], q[1], q[2], 0.0]]
    };
    let offs: [f32; SIDE] = std::array::from_fn(|n| ((n as f32 + 0.5) / SIDE as f32 - 0.5) * g.size);
    for some in found.chunks(1 << 17) {
        let ways: Vec<_> = some.par_iter().map(|&f| way(f)).collect();
        for ((&f, &[a, _, p, q]), open) in some.iter().zip(&ways).zip(walls.beside(&ways, offs)) {
            if open.count_ones() < s.agree.max(1) {
                continue;
            }
            let [v, u] = unpack(f);
            let [from, to] = [v, u].map(|v| cell(v).expect("a free voxel's cell"));
            // the plane midway on the axis the way runs most along, no wider than the clear lines there: the runtime grows it by a voxel
            let (_, d, _) = between(v, u);
            let k = (0..3).max_by(|&i, &j| d[i].abs().total_cmp(&d[j].abs())).expect("three axes");
            let plane = g.origin[k] + (v[k] + u[k]).div_ceil(2) as f32 * g.size;
            let mut rect = [(f32::INFINITY, f32::NEG_INFINITY); 2];
            for n in (0..SIDE * SIDE).filter(|n| open >> n & 1 != 0) {
                let from: [f32; 3] = std::array::from_fn(|k| a[k] + p[k] * offs[n % SIDE] + q[k] * offs[n / SIDE]);
                let t = (plane - from[k]) / d[k];
                for (i, b) in rect.iter_mut().enumerate() {
                    let p = from[(k + 1 + i) % 3] + d[(k + 1 + i) % 3] * t;
                    *b = (b.0.min(p - HALF), b.1.max(p + HALF));
                }
            }
            for (own, other, up) in [(from, to, u[k] > v[k]), (to, from, u[k] < v[k])] {
                by.entry((own.tile, own.cell)).or_default().push(FaceSpec { axis: k as u8, side: u8::from(up), neighbour: Some(other), plane, rect, gate: None });
            }
        }
    }
    why("lines", found.len());
    let mut made = 0;
    for ((t, c), mut new) in by {
        crate::unions::fused(&mut new, s.waste);
        made += new.len();
        let faces = &mut spec.tiles[t as usize].cells[usize::from(c)].faces;
        faces.extend(new);
        crate::unions::fused(faces, if faces.len() > MOST_FACES { 1.0 } else { s.waste });
    }
    made
}

/// Gives the cell of each free voxel at a solid one a face to the cell of the first free voxel past up to [`Fine::behind`]
/// solid ones along an axis, where a surface between their middles shows its back and none its front. Returns how many
/// faces it made.
fn see_behind(spec: &mut uvd::TomeSpec, g: &Grid, crossed: &Crossed, s: &Fine) -> usize {
    let ways = [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)];
    let middle = |v: [usize; 3]| std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + 0.5) * g.size);
    let found: Vec<(CellRef, FaceSpec)> = {
        let spec = &*spec;
        (0..g.dims[2])
            .into_par_iter()
            .flat_map_iter(|z| (0..g.dims[1]).flat_map(move |y| (0..g.dims[0]).map(move |x| [x, y, z])))
            .filter(|&v| !g.get(v))
            .flat_map_iter(|v| {
                ways.into_iter().filter_map(move |(k, up)| {
                    let (mut u, mut back) = (v, false);
                    for past in 0..=s.behind {
                        if !(if up { u[k] + 1 < g.dims[k] } else { u[k] > 0 }) || !crossed.passes(k, u, up) {
                            return None;
                        }
                        back |= crossed.backs(k, u, up);
                        u[k] = if up { u[k] + 1 } else { u[k] - 1 };
                        if !g.get(u) {
                            // with no back on the way they are of one space, joined round the solid ones
                            if past == 0 || !back {
                                return None;
                            }
                            let (from, to) = (cell_at(spec, middle(v))?, cell_at(spec, middle(u))?);
                            let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
                            let rect = std::array::from_fn(|i| (w((k + 1 + i) % 3, v[(k + 1 + i) % 3]), w((k + 1 + i) % 3, v[(k + 1 + i) % 3] + 1)));
                            let face = FaceSpec { axis: k as u8, side: u8::from(up), neighbour: Some(to), plane: w(k, v[k] + usize::from(up)), rect, gate: None };
                            return ((from.tile, from.cell) != (to.tile, to.cell)).then_some((from, face));
                        }
                    }
                    None
                })
            })
            .collect()
    };
    let mut by: FxHashMap<(u32, u16), Vec<FaceSpec>> = FxHashMap::default();
    found.into_iter().for_each(|(c, f)| by.entry((c.tile, c.cell)).or_default().push(f));
    let mut made = 0;
    for ((t, c), mut new) in by {
        crate::unions::fused(&mut new, s.waste);
        made += new.len();
        let faces = &mut spec.tiles[t as usize].cells[usize::from(c)].faces;
        faces.extend(new);
        crate::unions::fused(faces, if faces.len() > MOST_FACES { 1.0 } else { s.waste });
    }
    made
}

fn cell_at(spec: &uvd::TomeSpec, p: [f32; 3]) -> Option<CellRef> {
    let mut n = &spec.tree;
    let tile = loop {
        match n {
            KdTree::Leaf(t) => break *t,
            KdTree::Split { axis, pos, lo, hi } => n = if p[usize::from(*axis)] < *pos { lo } else { hi },
        }
    };
    let mut n = &spec.tiles[tile as usize].locator;
    loop {
        match n {
            KdTree::Leaf(c) => return c.map(|c| CellRef { tile, cell: c as u16 }),
            KdTree::Split { axis, pos, lo, hi } => n = if p[usize::from(*axis)] < *pos { lo } else { hi },
        }
    }
}

/// The last cell portals lead to along `r` from `c`, none if one on the way has `target`, met after `far`.
fn short_of(spec: &uvd::TomeSpec, c: CellRef, r: &Ray, far: f32, target: u32, slack: f32) -> Option<CellRef> {
    last_on(spec, c, r, far, slack, |c| c.targets.binary_search(&target).is_ok())
}

/// The last cell portals lead to along `r` up to `far` from `c`, none if one on the way `has` it.
fn last_on(spec: &uvd::TomeSpec, c: CellRef, r: &Ray, far: f32, slack: f32, has: impl Fn(&CellSpec) -> bool) -> Option<CellRef> {
    let mut on: Vec<(CellRef, f32)> = vec![(c, 0.0)];
    let mut i = 0;
    while let Some(&(c, _)) = on.get(i) {
        i += 1;
        let cell = &spec.tiles[c.tile as usize].cells[c.cell as usize];
        if has(cell) {
            return None;
        }
        for f in &cell.faces {
            let (Some(n), k) = (f.neighbour, usize::from(f.axis)) else { continue };
            if r.dir[k] == 0.0 || (r.dir[k] > 0.0) != (f.side == 1) {
                continue;
            }
            let t = (f.plane - r.origin[k]) / r.dir[k];
            let at = |k: usize| r.origin[k] + r.dir[k] * t;
            if t >= -slack && t <= far + slack && (0..2).all(|i| (f.rect[i].0 - slack..=f.rect[i].1 + slack).contains(&at((k + 1 + i) % 3))) {
                match on.iter_mut().find(|o| (o.0.tile, o.0.cell) == (n.tile, n.cell)) {
                    Some(o) => o.1 = o.1.max(t),
                    None => on.push((n, t)),
                }
            }
        }
    }
    on.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|o| o.0)
}

/// Whether the free voxels of `lo..=hi` about the solid voxel `v` that lie on its faces are of cells not joined to each other
/// inside it.
fn parted(p: &Pieces, v: [usize; 3], lo: [usize; 3], hi: [usize; 3], cell: &impl Fn(u32) -> u32) -> bool {
    let mut reached = [false; 27];
    let index = |u: [usize; 3]| u[0] + 1 - v[0] + 3 * (u[1] + 1 - v[1] + 3 * (u[2] + 1 - v[2]));
    let mut groups: Vec<FxHashSet<u32>> = Vec::new();
    for (k, side) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
        let mut s = v;
        s[k] = if side { v[k] + 1 } else { v[k].wrapping_sub(1) };
        if s[k] < lo[k] || s[k] > hi[k] || p.at(s) == SOLID || reached[index(s)] {
            continue;
        }
        let (mut todo, mut own) = (vec![s], FxHashSet::default());
        reached[index(s)] = true;
        while let Some(u) = todo.pop() {
            own.insert(cell(p.at(u)));
            for k in 0..3 {
                for w in [u[k].checked_sub(1), Some(u[k] + 1)].into_iter().flatten().filter(|w| (lo[k]..=hi[k]).contains(w)) {
                    let mut n = u;
                    n[k] = w;
                    if n != v && p.at(n) != SOLID && !reached[index(n)] {
                        reached[index(n)] = true;
                        todo.push(n);
                    }
                }
            }
        }
        groups.push(own);
    }
    (1..groups.len()).any(|i| groups[i] != groups[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Fine = Fine { past: ABOUT, voxel: 16.0, cover: 0.0, flush: 0.0, hides: 8192.0, hides_far: 2048.0, waste: 0.5, cap: 80, nodes: 57344, tile: 2048.0, tile_join: 0.0, crumb: 0, gap: 0.0, sealed: 0.0, sink: false, sealed_room: 0, sealed_under: 0.0, sealed_block: 0, sealed_why: false, back: 1.0, near: 1, reach: 3, skins: 0, crack: 0, through: 0, agree: 1, void: 1.0, spots: 0, seed: 1, each: 0, fill: 1, veils: false, slits: false, far: false, unlisted: false, worth: 1.4, list: 0.0, gain: false, face: false, loose: -1.0, halves: false, thin: 0.0, sides: false, behind: 0, grow: 0.0, open_sides: false };

    /// The rectangle at `x` over `y` and `z`.
    fn wall(x: f32, y: [f32; 2], z: [f32; 2]) -> [Tri; 2] {
        let p = |a: usize, b: usize| [x, y[a], z[b]];
        [[p(0, 0), p(1, 0), p(1, 1)], [p(0, 0), p(1, 1), p(0, 1)]]
    }

    fn tome(tris: &[Tri]) -> uvd::TomeSpec {
        let target = uvd::Target { aabb: uvd::Aabb { min: [400.0, 200.0, 200.0], max: [420.0, 220.0, 220.0] }, id: 1, cull_distance: None };
        let boxes = [WBox { min: target.aabb.min, max: target.aabb.max }];
        let mut spec = uvd::TomeSpec::for_targets(vec![target], 512.0);
        let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: true, targets: &boxes, shapes: None, drawn: None, structure: None, told: &Diagnostics::default() };
        build(&mut spec, tris.to_vec(), scene.clone(), &S, None);
        uvd::encode(&spec).unwrap();
        spec
    }

    fn cell(spec: &uvd::TomeSpec, p: [f32; 3]) -> u32 {
        let [t] = &spec.tiles[..] else { panic!("{} tiles", spec.tiles.len()) };
        let mut n = &t.locator;
        loop {
            match n {
                KdTree::Leaf(c) => return c.expect("free space"),
                KdTree::Split { axis, pos, lo, hi } => n = if p[usize::from(*axis)] < *pos { lo } else { hi },
            }
        }
    }

    #[test]
    fn solid_runs_are_those_between_the_free_voxels_of_each_line() {
        for (dims, seed) in [([70usize, 9, 11], 1u64), ([64, 5, 3], 2), ([130, 3, 8], 3), ([5, 70, 66], 4)] {
            let g = Grid::new([0.0; 3], dims.map(|d| d as f32), 1.0);
            let n = dims[0] * dims[1] * dims[2];
            (0..n).filter(|&i| noise(seed << 32 | i as u64) % 3 != 0).for_each(|i| g.set([i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]]));
            let mut want = Vec::new();
            for k in 0..3 {
                let (u, w) = ((k + 1) % 3, (k + 2) % 3);
                for r in 0..dims[u] * dims[w] {
                    let at = |i: usize| { let mut v = [0; 3]; v[k] = i; v[u] = r % dims[u]; v[w] = r / dims[u]; v };
                    let mut from = None::<usize>;
                    for i in (0..dims[k]).filter(|&i| !g.get(at(i))) {
                        if let Some(f) = from.filter(|f| (2..=DEEP + 1).contains(&(i - f))) {
                            want.push((at(f).map(|v| v as u16), k as u8, (i - f) as u8));
                        }
                        from = Some(i);
                    }
                }
            }
            assert!(!want.is_empty());
            let mut runs = solid_runs(&g);
            runs.sort_unstable();
            want.sort_unstable();
            assert_eq!(runs, want, "{dims:?}");
        }
    }

    /// A grid of 64 voxels a side with boxes of solid ones.
    fn strewn(seed: u64) -> Grid {
        let g = Grid::new([0.0; 3], [64.0; 3], 1.0);
        for i in 0..400 {
            let lo: [usize; 3] = std::array::from_fn(|k| noise(seed << 32 | i * 6 + k as u64) as usize % 64);
            let hi: [usize; 3] = std::array::from_fn(|k| (lo[k] + 1 + noise(seed << 32 | i * 6 + 3 + k as u64) as usize % 12).min(64));
            (lo[2]..hi[2]).for_each(|z| (lo[1]..hi[1]).for_each(|y| (lo[0]..hi[0]).for_each(|x| g.set([x, y, z]))));
        }
        g
    }

    #[test]
    fn the_nth_bit_is_the_one_n_are_below() {
        for i in 0..4000 {
            let m = match i % 4 { 0 => noise(i), 1 => noise(i) & noise(!i), 2 => noise(i) | noise(!i), _ => u64::MAX << (i / 4 % 64) };
            let plain: Vec<usize> = (0..64).filter(|b| m >> b & 1 != 0).collect();
            assert_eq!((0..m.count_ones()).map(|n| nth(m, n)).collect::<Vec<_>>(), plain, "{m:x}");
        }
    }

    #[test]
    fn a_line_is_blocked_by_the_voxels_nearest_to_its_even_steps() {
        let mut shut = 0;
        for (dims, solid) in [([700, 5, 9], 300), ([64, 64, 64], 60), ([3, 640, 40], 200), ([9, 4, 520], 100)] {
            let g = Grid::new([0.0; 3], dims.map(|d| d as f32), 1.0);
            let any = |i: u64| -> [usize; 3] { std::array::from_fn(|k| noise(i * 3 + k as u64) as usize % dims[k]) };
            (0..solid).for_each(|i| g.set(any(i)));
            let c = Cubed::new(&g);
            for i in 0..20000 {
                let (p, q) = (any(1000 + 2 * i), any(1001 + 2 * i));
                let n = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap();
                let plain = (1..n).any(|i| g.get(std::array::from_fn(|k| (p[k] * (n - i) + q[k] * i + n / 2) / n)));
                assert_eq!(blocked(&c, p, q, false), plain, "{p:?} to {q:?}");
                shut += usize::from(plain);
            }
        }
        assert!((10000..70000).contains(&shut), "{shut} shut");
    }

    #[test]
    fn a_line_in_a_thin_layer_is_blocked_where_no_sides_lead_along_it() {
        let g = Grid::new([0.0; 3], [40.0, 24.0, 16.0], 1.0);
        let any = |i: u64, k: usize, n: usize| noise(i * 4 + k as u64) as usize % n;
        let mut seen = [0; 2];
        // the last leaves room to go many steps at once
        for (share, long) in [(6, 9), (3, 9), (300, 33)] {
            (0..40 * 24 * 16 / share as u64).for_each(|i| g.set(std::array::from_fn(|k| any(i + share as u64 * 100_000, k, g.dims[k]))));
            let c = Cubed::new(&g);
            for i in 0..40000 {
                let p: [usize; 3] = std::array::from_fn(|k| any(i, k, g.dims[k]));
                let q: [usize; 3] = std::array::from_fn(|k| (p[k] + any(!i >> 3, k, long)).saturating_sub(long / 2).min(g.dims[k] - 1));
                let n = (0..3).map(|k| p[k].abs_diff(q[k])).max().unwrap();
                let on: Vec<[usize; 3]> = (0..=n).map(|i| if n == 0 { p } else { std::array::from_fn(|k| (p[k] * (n - i) + q[k] * i + n / 2) / n) }).collect();
                // all free voxels of the box of two on the line that sides lead to from the one
                let leads = |a: [usize; 3], b: [usize; 3]| {
                    let mut to = vec![a];
                    let mut i = 0;
                    while let Some(&v) = to.get(i) {
                        i += 1;
                        for k in 0..3 {
                            let mut u = v;
                            u[k] = if v[k] == a[k] { b[k] } else { a[k] };
                            if !to.contains(&u) && (u == b || !g.get(u)) {
                                to.push(u);
                            }
                        }
                    }
                    to.contains(&b)
                };
                let solid = on[1.min(n)..n.max(1)].iter().any(|&v| n > 0 && g.get(v));
                let plain = solid || on.windows(2).any(|w| !leads(w[0], w[1]));
                assert_eq!(blocked(&c, p, q, true), plain, "{p:?} to {q:?}");
                seen[usize::from(!solid && plain)] += 1;
            }
        }
        assert!(seen[1] > 1000, "{seen:?}");
    }

    #[test]
    fn a_row_of_pieces_is_what_each_voxel_has() {
        let p = Pieces::new(&strewn(1));
        for i in 0..500u64 {
            let [y, z, a, b]: [usize; 4] = std::array::from_fn(|k| noise(i * 4 + k as u64) as usize % 64);
            let x = a.min(b)..a.max(b) + 1;
            let mut row = vec![7];
            p.row(x.clone(), y, z, &mut row);
            assert_eq!(row[1..], x.map(|x| p.at([x, y, z])).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_line_of_a_pair_starts_where_a_list_of_what_leads_elsewhere_has_it() {
        let mut pairs = 0;
        for seed in 0..6 {
            let g = strewn(seed);
            let (pieces, near) = (Pieces::new(&g), g.near(false));
            let contacts = pieces.contacts();
            let of: Vec<AtomicU32> = (0..pieces.count as u64).map(|p| AtomicU32::new((noise(seed << 32 | p) % 7) as u32)).collect();
            let place: Vec<[AtomicU32; 2]> = contacts.iter().map(|_| Default::default()).collect();
            let j = Joining { g: &g, walls: &Cubed::new(&g), clear: &Clear::new(&g), near: &near, pieces: &pieces, bits: &pieces.bits(), contacts: &contacts, of: &of, place: &place, s: &S };
            let b = VBox { lo: [0; 3], hi: [if seed % 2 == 0 { 64 } else { 32 }, 64, 64] };
            let mut groups = vec![Group::default(); 7];
            for (c, i) in contacts.iter().zip(0..) {
                let cube = usize::from(c.cube[0]) * CUBE;
                for (p, x) in [(c.a, cube), (c.b, cube + if c.axis == 0 { CUBE } else { 0 })] {
                    if p != OUTSIDE && x < b.hi[0] {
                        groups[of[p as usize].load(Relaxed) as usize].contacts.push(i);
                    }
                }
            }
            for (own, g) in groups.iter_mut().enumerate() {
                g.contacts.retain(|&c| j.across(&contacts[c as usize], &b, own as u32) != Some(own as u32));
                g.contacts.sort_by_key(|&c| noise(u64::from(c)));
            }
            let sums: Vec<Sums> = groups.iter_mut().zip(0..).map(|(g, i)| j.placed(g, i, &b)).collect();
            for pair in (0..7).flat_map(|y| (0..y).map(move |x| [x, y])) {
                let of = pair.map(|i| (&groups[i as usize], &sums[i as usize]));
                let (shared, areas) = j.shared(of, &b, pair);
                pairs += usize::from(!shared[0].is_empty());
                for (k, (own, other)) in [(pair[0], pair[1]), (pair[1], pair[0])].into_iter().enumerate() {
                    let plain: Vec<[usize; 3]> = of[k].0.contacts.iter().map(|&c| &contacts[c as usize]).filter(|c| j.across(c, &b, own) != Some(other)).flat_map(|c| (0..c.area()).map(|n| c.voxel(n))).collect();
                    assert_eq!((0..areas[k]).map(|n| j.pick(of[k], &shared[k], n)).collect::<Vec<_>>(), plain, "{own} beside {other}");
                }
            }
        }
        assert!(pairs > 60, "{pairs} pairs");
    }

    #[test]
    fn voxels_are_named_by_the_groups_about_them() {
        let mut two = 0;
        for seed in 0..4 {
            let g = strewn(seed);
            let (pieces, near) = (Pieces::new(&g), g.near(false));
            let of: Vec<AtomicU32> = (0..pieces.count as u64).map(|p| AtomicU32::new((noise(seed << 32 | p) % 40) as u32)).collect();
            let j = Joining { g: &g, walls: &Cubed::new(&g), clear: &Clear::new(&g), near: &near, pieces: &pieces, bits: &pieces.bits(), contacts: &[], of: &of, place: &[], s: &S };
            let b = [VBox { lo: [0; 3], hi: [64; 3] }, VBox { lo: [32, 0, 32], hi: [64, 32, 64] }][seed as usize % 2];
            let c = |v: [usize; 3]| v.map(|v| v / CUBE * CUBE);
            let name = |v: [usize; 3]| {
                let mut names = [7; CUBE * CUBE * CUBE];
                let (lo, at) = (c(v), v.map(|v| v % CUBE));
                j.names(&b, &VBox { lo, hi: lo.map(|v| v + CUBE) }, &mut names).unwrap_or_else(|| names[at[0] + CUBE * (at[1] + CUBE * at[2])])
            };
            let plain = |v: [usize; 3]| {
                let (mut near, mut sides) = (ANY, [ANY; 2]);
                for z in v[2].max(b.lo[2] + 1) - 1..(v[2] + 2).min(b.hi[2]) {
                    for y in v[1].max(b.lo[1] + 1) - 1..(v[1] + 2).min(b.hi[1]) {
                        for x in v[0].max(b.lo[0] + 1) - 1..(v[0] + 2).min(b.hi[0]) {
                            let l = j.pieces.at([x, y, z]);
                            if l == SOLID {
                                continue;
                            }
                            let c = j.of[l as usize].load(Relaxed);
                            near = near.min(c);
                            if x.abs_diff(v[0]) + y.abs_diff(v[1]) + z.abs_diff(v[2]) == 1 {
                                sides = [sides[0].min(c), if sides[1] == ANY { c } else { sides[1].max(c) }];
                            }
                        }
                    }
                }
                if sides[0] != sides[1] { 1 << 31 | sides[0] << 15 | sides[1] } else if sides[0] != ANY { sides[0] } else { near }
            };
            for z in b.lo[2]..b.hi[2] {
                for y in b.lo[1]..b.hi[1] {
                    for x in b.lo[0]..b.hi[0] {
                        let l = pieces.at([x, y, z]);
                        let want = if l != SOLID { of[l as usize].load(Relaxed) } else if near.get([x, y, z]) { plain([x, y, z]) } else { ANY };
                        assert_eq!(name([x, y, z]), want, "{x} {y} {z}");
                        two += usize::from(want != ANY && want >> 31 != 0);
                    }
                }
            }
        }
        assert!(two > 1000, "{two} between two");
    }

    #[test]
    fn a_locators_splits_are_those_of_its_tree() {
        for seed in 0..8 {
            let g = strewn(seed);
            let (pieces, near) = (Pieces::new(&g), g.near(false));
            let of: Vec<AtomicU32> = (0..pieces.count).map(|_| AtomicU32::new(0)).collect();
            let s = Fine { halves: seed % 2 == 0, ..S };
            let j = Joining { g: &g, walls: &Cubed::new(&g), clear: &Clear::new(&g), near: &near, pieces: &pieces, bits: &pieces.bits(), contacts: &[], of: &of, place: &[], s: &s };
            let mut groups = vec![Group::default(); 5];
            (0..pieces.count as u64).for_each(|p| groups[(noise(seed << 32 | p) % 5) as usize].pieces.push(p as u32));
            let b = VBox { lo: [0, 32, 0], hi: [[64; 3], [64, 64, 32], [40, 64, 56]][seed as usize % 3] };
            let nodes = j.nodes(&groups, &b, usize::MAX).unwrap();
            let mut named = Named { b, at: vec![ANY; b.volume()], cubes: Vec::new(), halves: s.halves };
            for z in b.lo[2]..b.hi[2] {
                for y in b.lo[1]..b.hi[1] {
                    for x in b.lo[0]..b.hi[0] {
                        let mut name = [ANY; CUBE * CUBE * CUBE];
                        let v = named.index([x, y, z]);
                        named.at[v] = j.names(&b, &VBox { lo: [x, y, z], hi: [x + 1, y + 1, z + 1] }, &mut name).unwrap_or(name[0]);
                    }
                }
            }
            assert_eq!(named.tree(&g, b).nodes(), nodes);
            assert_eq!(j.nodes(&groups, &b, nodes), Some(nodes));
            assert_eq!(j.nodes(&groups, &b, nodes - 2), None);
        }
    }

    #[test]
    fn a_cube_folds_from_its_voxels_as_by_halves() {
        let (g, b) = (Grid::new([0.0; 3], [CUBE as f32; 3], 1.0), VBox { lo: [0; 3], hi: [CUBE; 3] });
        for i in 0..600u64 {
            let run = [1, 3, 40, 300][i as usize % 4];
            let names: [u32; CUBE * CUBE * CUBE] = std::array::from_fn(|v| match noise(i << 32 | v as u64 / run) % 3 { 0 => ANY, n => (n as u32) << (31 * (i / 4 % 2)) });
            let f = Folded::new(&names);
            assert_eq!(f.whole(), fold(&b, &names, b, true));
            let tree = f.tree(&g, 0, 0, &b);
            assert_eq!(tree.nodes(), 2 * f.whole().unwrap_or(0) + 1);
            for (v, &name) in names.iter().enumerate().filter(|(_, n)| **n != ANY) {
                let (v, mut at) = ([v % CUBE, v / CUBE % CUBE, v / CUBE / CUBE], &tree);
                while let KdTree::Split { axis, pos, lo, hi } = at {
                    at = if (v[usize::from(*axis)] as f32) < *pos { lo } else { hi };
                }
                assert!(matches!(at, KdTree::Leaf(Some(n)) if *n == name), "{v:?}");
            }
        }
    }

    #[test]
    fn a_box_is_clear_when_none_in_its_cubes_or_under_them_is_solid() {
        let mut clear = 0;
        for seed in 0..60 {
            let g = Grid::new([0.0; 3], [40.0, 32.0, 24.0], 1.0);
            let any = |i: u64| -> [usize; 3] { std::array::from_fn(|k| noise(seed << 32 | i * 3 + k as u64) as usize % g.dims[k]) };
            (0..4).for_each(|i| g.set(any(i)));
            let c = Clear::new(&g);
            for i in 0..200 {
                let (p, q) = (any(100 + 2 * i), any(101 + 2 * i));
                let b = VBox { lo: std::array::from_fn(|k| p[k].min(q[k])), hi: std::array::from_fn(|k| p[k].max(q[k]) + 1) };
                let (lo, hi) = (b.lo.map(|v| (v / CUBE * CUBE).saturating_sub(1)), b.hi.map(|v| v.div_ceil(CUBE) * CUBE));
                let plain = (lo[2]..hi[2]).all(|z| (lo[1]..hi[1]).all(|y| (lo[0]..hi[0]).all(|x| !g.get([x, y, z]))));
                assert_eq!(c.of(&b), plain, "{b:?}");
                clear += usize::from(plain);
            }
        }
        assert!((1000..11000).contains(&clear), "{clear} clear");
    }

    #[test]
    fn open_space_is_one_cell_and_a_wall_off_the_lattice_makes_two_with_no_way_between() {
        assert_eq!(tome(&[]).tiles[0].cells.len(), 1);
        let spec = tome(&wall(290.0, [0.0, 512.0], [0.0, 512.0]));
        let cells = &spec.tiles[0].cells;
        assert_eq!(cells.len(), 2, "the 32 units past the wall's cube go with a side");
        assert!(cells.iter().flat_map(|c| &c.faces).all(|f| f.neighbour.is_none()));
        let (a, b) = (cell(&spec, [280.0, 256.0, 256.0]), cell(&spec, [310.0, 256.0, 256.0]));
        assert_ne!(a, b);
        assert_eq!((&cells[a as usize].targets[..], &cells[b as usize].targets[..]), (&[][..], &[0][..]));
    }

    #[test]
    fn tiles_made_one_past_the_joining_side_keep_their_cells() {
        let scene = Scene { region: WBox { min: [0.0; 3], max: [1024.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: true, targets: &[], shapes: None, drawn: None, structure: None, told: &Diagnostics::default() };
        for (tile_join, cells) in [(0.0, 1), (512.0, 8)] {
            let mut spec = uvd::TomeSpec::for_targets(Vec::new(), 512.0);
            build(&mut spec, Vec::new(), scene.clone(), &Fine { tile_join, ..S }, None);
            uvd::encode(&spec).unwrap();
            assert_eq!((spec.tiles.len(), spec.tiles[0].cells.len()), (1, cells));
        }
    }

    #[test]
    fn a_space_holds_the_cubes_that_fit_it() {
        let g = Grid::new([0.0; 3], [8.0; 3], 1.0);
        let room = |v: [usize; 3]| (0..3).all(|k| (2..5).contains(&v[k])) || v == [5, 3, 3];
        (0..512).map(|i| [i % 8, i / 8 % 8, i / 64]).filter(|&v| !room(v)).for_each(|v| g.set(v));
        let free = g.free_runs();
        let runs: Vec<(u32, u32, u32, usize)> = (0..64).flat_map(|r| (free.first[r]..free.first[r + 1]).map(move |i| (i, r))).map(|(i, r)| (0, free.runs[i].0, free.runs[i].1, r)).collect();
        assert_eq!([1, 3, 4].map(|n| holds_cube(&g, &runs, n)), [true, true, false]);
    }

    #[test]
    fn what_a_filled_space_holds_is_listed_past_its_walls_or_with_a_sink_nowhere() {
        // a closed box, and in it a sheet that faces one of its walls from four voxels off
        let side = |k: usize, at: f32, lo: f32, hi: f32| wall(at, [lo, hi], [lo, hi]).map(|t| t.map(|p| std::array::from_fn(|i| p[(i + 3 - k) % 3])));
        let mut tris: Vec<Tri> = (0..3).flat_map(|k| [100.0, 220.0].map(|at| side(k, at, 100.0, 220.0))).flatten().collect();
        tris.extend(wall(150.0, [130.0, 190.0], [130.0, 190.0]));
        let shapes = Geometry { opaque: Surfaces { target: [vec![0; 12], vec![1; 2]].concat(), tris: tris.clone() }, fixed: vec![true, true], ..Default::default() };
        let targets = [WBox { min: [100.0; 3], max: [220.0; 3] }, WBox { min: [150.0, 130.0, 130.0], max: [150.0, 190.0, 190.0] }];
        let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: true, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
        for sink in [false, true] {
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            build(&mut spec, tris.clone(), scene.clone(), &Fine { sink, ..S }, None);
            let listed = |t: u32| spec.tiles[0].cells.iter().any(|c| c.targets.contains(&t));
            assert_eq!([listed(0), listed(1)], [true, !sink]);
        }
    }

    #[test]
    fn a_doorway_leads_through_by_no_more_than_itself() {
        let tris: Vec<Tri> = [wall(260.0, [0.0, 256.0], [0.0, 512.0]), wall(260.0, [352.0, 512.0], [0.0, 512.0]), wall(260.0, [256.0, 352.0], [128.0, 512.0])].concat();
        let spec = tome(&tris);
        let (a, b) = (cell(&spec, [40.0, 40.0, 300.0]), cell(&spec, [480.0, 40.0, 300.0]));
        assert_ne!(a, b);
        let ways: Vec<_> = spec.tiles[0].cells.iter().flat_map(|c| &c.faces).filter(|f| f.neighbour.is_some() && f.axis == 0 && f.plane == 256.0).collect();
        assert!(!ways.is_empty());
        assert!(ways.iter().all(|f| f.rect[0].0 >= 256.0 && f.rect[0].1 <= 352.0 && f.rect[1].1 <= 128.0), "{ways:?}");
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_slit_is_open_by_its_width_however_it_lies_to_the_voxels() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for off in [0.0, 3.0, 8.0, 13.0] {
            for (wide, open) in [(28.0, true), (20.0, true), (10.0, false), (2.0, false)] {
                let tris = [wall(290.0, [0.0, 256.0 + off], [0.0, 512.0]), wall(290.0, [256.0 + off + wide, 512.0], [0.0, 512.0])].concat();
                let g = Grid::new([0.0; 3], [512.0; 3], 16.0);
                g.rasterise(&tris, 0.0, None);
                open_gaps(&g, &both_ways(&gpu, &tris), 16.0, false);
                assert_eq!((0..32).any(|y| !g.get([18, y, 8])), open, "{wide} wide {off} off");
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn the_voxels_told_say_which_step_made_them_so_and_leave_the_tome_as_it_is() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // a wall with a slit, and off it a closed box with room for 6 x 6 x 6 voxels
        let side = |k: usize, at: f32| wall(at, [100.0, 220.0], [100.0, 220.0]).map(|t| t.map(|p| std::array::from_fn(|i| p[(i + 3 - k) % 3])));
        let mut tris: Vec<Tri> = (0..3).flat_map(|k| [side(k, 220.0), side(k, 100.0).map(|[a, b, c]| [a, c, b])]).flatten().collect();
        tris.extend([wall(290.0, [0.0, 264.0], [0.0, 512.0]), wall(290.0, [284.0, 512.0], [0.0, 512.0])].concat());
        let (inside, slit, open) = ([10, 10, 10], [18, 17, 8], [2, 2, 2]);
        for (name, enclosed, s, want) in [
            ("cover", false, S, [Cause::None, Cause::Cover]),
            ("gap", true, Fine { gap: 16.0, ..S }, [Cause::Enclosed, Cause::Gap]),
            ("crumb", false, Fine { crumb: 1000, thin: 0.5, ..S }, [Cause::Crumb, Cause::None]),
        ] {
            let f = std::env::temp_dir().join(format!("previsibine-{}-{name}.voxels", std::process::id()));
            let [plain, told] = [None, Some(f.clone())].map(|voxels| {
                let told = Diagnostics { voxels, ..Diagnostics::default() };
                let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed, inside: true, targets: &[], shapes: None, drawn: None, structure: None, told: &told };
                let mut spec = uvd::TomeSpec::for_targets(Vec::new(), 512.0);
                build(&mut spec, tris.clone(), scene, &s, Some(&gpu));
                uvd::encode(&spec).unwrap()
            });
            assert_eq!(plain, told, "{name}");
            let d = std::fs::read(&f).unwrap();
            std::fs::remove_file(&f).unwrap();
            let n = d.iter().position(|b| *b == b'\n').unwrap() + 1;
            assert_eq!(d.len() - n, 3 * 32 * 32 * 32);
            let at = |[x, y, z]: [usize; 3]| x + 32 * (y + 32 * z);
            assert_eq!([inside, slit].map(|v| Cause::of(d[n + at(v)]).unwrap()), want, "{name}");
            for v in [inside, slit, open] {
                let cell = u16::from_le_bytes(*d[n + 32 * 32 * 32 + 2 * at(v)..].first_chunk().unwrap());
                assert_eq!(cell == crate::causes::NO_CELL, d[n + at(v)] & crate::causes::SOLID != 0, "{name} {v:?}");
            }
            assert_eq!(d[n + at(open)], 0);
        }
    }

    /// Boxes, some without a side, walls with slits, loose triangles and duplicates, off the lattice by no more than `off`.
    fn clutter(seed: u64, off: f32) -> Vec<Tri> {
        let unit = |i: u64| (noise(seed << 32 | i) >> 40) as f32 / (1u64 << 24) as f32;
        let mut tris = Vec::new();
        for b in 0..60 {
            let at = |n: u64| unit(b * 64 + n);
            let lo: [f32; 3] = std::array::from_fn(|k| (at(k as u64) * 56.0).floor() * 16.0 + at(3 + k as u64) * off);
            let hi: [f32; 3] = std::array::from_fn(|k| lo[k] + (1.0 + at(6 + k as u64) * [6.0, 16.0][(b % 2) as usize]).floor() * 16.0 + at(9 + k as u64) * off);
            for side in (0..6).filter(|&s| at(12 + s) > 0.15) {
                let (k, up) = ((side / 2) as usize, side % 2 == 1);
                let p = |u: bool, w: bool| {
                    let mut p = if up { hi } else { lo };
                    p[(k + 1) % 3] = if u { hi } else { lo }[(k + 1) % 3];
                    p[(k + 2) % 3] = if w { hi } else { lo }[(k + 2) % 3];
                    p
                };
                let (a, b, c, d) = (p(false, false), p(true, false), p(true, true), p(false, true));
                tris.extend(if up == (at(20) < 0.9) { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
            }
        }
        for i in 0..400 {
            let at: [f32; 3] = std::array::from_fn(|k| unit(10_000 + i * 12 + k as u64) * 1024.0);
            tris.push(std::array::from_fn(|c| std::array::from_fn(|k| at[k] + 60.0 * unit(10_003 + i * 12 + (c * 3 + k) as u64))));
        }
        tris
    }

    fn same_pieces(g: &Grid, made: crate::gpu::voxels::Parts) -> [usize; 2] {
        let (a, b) = (Pieces::new(g), Pieces::of(g, made.cubes));
        assert_eq!((a.dims, a.count, a.own.cubes.len()), (b.dims, b.count, b.own.cubes.len()));
        for (i, (x, y)) in a.own.cubes.iter().zip(&b.own.cubes).enumerate() {
            assert_eq!(x[0], y[0], "the first of cube {i}");
            assert!(x[1] == y[1] || x[1].max(y[1]) < Cubes::DEAD, "cube {i}: {x:?} {y:?}");
        }
        let [nx, ny, nz] = g.dims;
        for i in 0..nx * ny * nz {
            let v = [i % nx, i / nx % ny, i / nx / ny];
            assert_eq!(a.at(v), b.at(v), "{v:?}");
        }
        let (x, y): (Vec<Contact>, Vec<Contact>) = (a.contacts(), bytemuck::cast_vec(made.contacts));
        assert_eq!(x.len(), y.len());
        assert!(x == y, "{:?}", x.iter().zip(&y).find(|(x, y)| x != y));
        [a.count, x.len()]
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn pieces_made_on_the_gpu_are_the_cpus() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // walks of a voxel's width, voxels at random, every second one, boxes
        let snake = |[x, y, z]: [usize; 3]| if z % 2 == 1 { [x % 8, y % 8] != if z % 4 == 1 { [7, 7] } else { [0, 0] } } else { y % 2 == 1 && x % 8 != if y % 4 == 1 { 7 } else { 0 } };
        let strewn = strewn(1);
        let kinds: [&dyn Fn([usize; 3]) -> bool; 5] = [&snake, &|v| noise((v[0] + 64 * (v[1] + 64 * v[2])) as u64).is_multiple_of(3), &|v| noise((v[0] + 64 * (v[1] + 64 * v[2])) as u64) % 3 > 0, &|v| (v[0] + v[1] + v[2] + v[0] / 8) % 2 == 0, &|v| strewn.get(v)];
        for (i, solid) in kinds.into_iter().enumerate() {
            let g = Grid::new([0.0; 3], [64.0; 3], 1.0);
            let tris: Vec<Tri> = (0..64 * 64 * 64)
                .map(|i| [i % 64, i / 64 % 64, i / 64 / 64])
                .filter(|&v| solid(v))
                .map(|v| [[0.3; 3], [0.6, 0.3, 0.3], [0.3, 0.6, 0.4]].map(|c| std::array::from_fn(|k| v[k] as f32 + c[k])))
                .collect();
            let (_, _, parts) = gpu.voxelise(&g, &tris, &Steps { pieces: true, ..Default::default() }).unwrap();
            assert_eq!(g.words().iter().map(|w| w.count_ones() as usize).sum::<usize>(), tris.len());
            let n = same_pieces(&g, parts.unwrap());
            assert!(n.iter().all(|&n| n > 500), "{i}: {n:?}");
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn voxels_made_in_one_go_on_the_gpu_are_those_made_step_by_step() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let mut filled = [0; 4];
        for (seed, off, flush, gap) in [(1, 0.0, 1.5, 8.0), (2, 1.4, 1.5, 8.0), (3, 16.0, 0.0, 16.0), (4, 5.0, 1.5, 16.0), (5, 0.3, 1.5, 0.0)] {
            let tris = clutter(seed, off);
            let s = Fine { flush, gap, ..Fine::exterior() };
            let origin = [-512.0, 256.0, 0.0];
            let tris: Vec<Tri> = tris.iter().map(|t| t.map(|p| std::array::from_fn(|k| p[k] + origin[k]))).collect();
            let drawn = gpu.scene(&Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris: tris.clone() }, ..Default::default() });
            let grid = || Grid::new(origin, origin.map(|v| v + 1024.0), 16.0);
            let below: Vec<u32> = (0..64 * 64).map(|i| (noise(seed << 40 | i / 64) % 12) as u32).collect();
            let settled = settled(tris.clone(), &s);
            let walls = both_ways(&gpu, &settled);
            let gaps = || (gap > 0.0).then(|| square(16.0, gap));
            let differ = |a: &Grid, b: &Grid| a.words().iter().zip(b.words()).map(|(a, b)| (a ^ b).count_ones()).sum::<u32>();
            let count = |g: &Grid| g.words().iter().map(|w| w.count_ones()).sum::<u32>();

            let (a, b) = (grid(), grid());
            a.rasterise(&settled, 0.0, None);
            let (_, _, _) = gpu.voxelise(&b, &tris, &Steps { need: 0, snap: Some(flush), ..Default::default() }).unwrap();
            assert_eq!(differ(&a, &b), 0, "touched, {seed}");

            let before = count(&a);
            if gap > 0.0 {
                open_gaps(&a, &walls, gap, false);
                let b = grid();
                let (_, n, _) = gpu.voxelise(&b, &tris, &Steps { snap: Some(flush), walls: true, gaps: gaps(), ..Default::default() }).unwrap();
                assert_eq!(n.solid as usize, solid_runs(&{ let g = grid(); g.rasterise(&settled, 0.0, None); g }).len());
                assert_eq!(differ(&a, &b), 0, "gaps, {seed}");
                filled[0] += before.abs_diff(count(&a));
            }
            for (closed, share, under, crumb) in [(false, 0.0, 0.0, 64), (true, 0.0, 0.0, 0), (true, 0.25, 0.5, 64), (true, 0.25, 0.0, 0), (true, 0.6, 0.0, 8)] {
                let (a, b) = (a.copy(), grid());
                let before = count(&a);
                a.fill_below(&below, 4);
                if share > 0.0 {
                    fill_sealed(&a, &walls, &drawn, share, 0, 0, &below, under, false);
                } else if closed {
                    a.fill_enclosed();
                }
                a.fill_crumbs(crumb);
                let sealed = (share > 0.0).then(|| Sealed { drawn: &drawn, far: diagonal(&a), need: (share * SEALED_LINES as f32).ceil() as u32, lines: SEALED_LINES as u32, under });
                if crumb == 64 {
                    gpu.cramp();
                }
                let (_, n, parts) = gpu.voxelise(&b, &tris, &Steps { snap: Some(flush), walls: true, gaps: gaps(), fill: Some(Fill { below: &below, depth: 4, closed, sealed, crumb }), pieces: true, ..Default::default() }).unwrap();
                assert_eq!(differ(&a, &b), 0, "filled, {seed} {closed} {share} {under} {crumb}: {n:?}");
                same_pieces(&a, parts.unwrap());
                filled[1] += count(&a) - before;
                filled[2] += n.spaces;
                filled[3] += n.free;
            }
        }
        assert!(filled.iter().all(|&n| n > 100), "{filled:?}");
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_thin_layer_made_on_the_gpu_is_the_cpus() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for (seed, off) in [(1, 0.0), (2, 1.4), (3, 16.0)] {
            let tris = snapped(clutter(seed, off));
            // sides of voxels on the lattice, then their middles, and grids that much is past every side of
            for (lo, hi, size) in [([0.0; 3], [1024.0; 3], 16.0), ([-8.0; 3], [1024.0; 3], 16.0), ([200.0, 312.0, 408.0], [600.0, 700.0, 640.0], 8.0), ([301.0, 250.0, 333.0], [700.0, 610.0, 701.0], 11.0)] {
                for (wide, sides) in [(0.5, false), (0.5, true), (3.0, false), (3.0, true)] {
                    let [a, b] = [0; 2].map(|_| { let mut g = Grid::new(lo, hi, size); g.origin = lo; g });
                    a.rasterise_thin(&tris, wide, sides);
                    gpu.voxelise(&b, &tris, &Steps { thin: wide, sides, ..Default::default() }).unwrap();
                    let n: u32 = a.words().iter().map(|w| w.count_ones()).sum();
                    let differ: u32 = a.words().iter().zip(b.words()).map(|(a, b)| (a ^ b).count_ones()).sum();
                    assert!(n > 1000 && differ == 0, "{seed} {lo:?} {wide}: {differ} of {n}");
                }
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_runs_clear_lines_are_those_cast_one_by_one() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let unit = |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
        let tris: Vec<Tri> = (0..3000).map(|i| { let at: [f32; 3] = std::array::from_fn(|k| unit(i * 12 + k as u64) * 512.0); std::array::from_fn(|c| std::array::from_fn(|k| at[k] + 40.0 * unit(i * 12 + 3 + (c * 3 + k) as u64))) }).collect();
        for (origin, size) in [([-1536.0, 1024.0, 512.0], 16.0), ([-100.0, 70.0, 33.0], 11.0)] {
            let tris: Vec<Tri> = tris.iter().map(|t| t.map(|p| std::array::from_fn(|k| p[k] + origin[k]))).collect();
            let g = Grid::new(origin, origin.map(|v| v + 512.0), size);
            let walls = both_ways(&gpu, &tris);
            let runs: Vec<Run> = (0..5000).map(|i| (std::array::from_fn(|k| (noise(i * 5 + k as u64) as usize % (g.dims[k] - 8)) as u16), (noise(i * 5 + 3) as usize % 3) as u8, (2 + noise(i * 5 + 4) as usize % DEEP) as u8)).collect();
            let step = 2.0 * g.size / ACROSS as f32;
            for lines in [(0..64).collect::<Vec<u32>>(), vec![18, 21, 42]] {
                let rays: Vec<Ray> = runs
                    .iter()
                    .flat_map(|r| lines.iter().map(move |&n| (r, n as usize)))
                    .map(|(&(v, k, long), n)| {
                        let k = usize::from(k);
                        let mut p: [f32; 3] = std::array::from_fn(|k| g.origin[k] + f32::from(v[k]) * g.size);
                        p[k] += g.size;
                        p[(k + 1) % 3] += ((n % ACROSS) as f32 + 0.5) * step - g.size / 2.0;
                        p[(k + 2) % 3] += ((n / ACROSS) as f32 + 0.5) * step - g.size / 2.0;
                        let mut dir = [0.0; 3];
                        dir[k] = 1.0;
                        Ray::new(p, dir, f32::from(long - 1) * g.size)
                    })
                    .collect();
                let want: Vec<u64> = walls.cast(&rays).chunks(lines.len()).map(|h| h.iter().zip(&lines).fold(0, |m, (h, n)| m | u64::from(h.tri == NONE) << n)).collect();
                assert!(want.iter().any(|w| *w != 0) && want.iter().any(|w| w.count_ones() < lines.len() as u32));
                assert_eq!(clear_lines(&g, &walls, &runs, &lines), want, "voxels of {size}");
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_wall_along_two_slits_is_not_opened_with_them() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let along: Vec<Tri> = [255.0, 257.0].iter().flat_map(|&y| wall(y, [272.0, 304.0], [0.0, 512.0]).map(|t| t.map(|[x, y, z]| [y, x, z]))).collect();
        let tris = [wall(290.0, [0.0, 236.0], [0.0, 512.0]).to_vec(), wall(290.0, [276.0, 512.0], [0.0, 512.0]).to_vec(), along].concat();
        let g = Grid::new([0.0; 3], [512.0; 3], 16.0);
        g.rasterise(&tris, 0.0, None);
        open_gaps(&g, &both_ways(&gpu, &tris), 16.0, false);
        assert!(!g.get([18, 15, 8]) != !g.get([18, 16, 8]), "one of the two stays open");
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn no_line_starts_between_the_shells_of_rooms() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // a room whose walls face in
        let mut tris = Vec::new();
        for k in 0..3 {
            for (at, up) in [(128.0, true), (384.0, false)] {
                tris.extend(wall(at, [128.0, 384.0], [128.0, 384.0]).map(|t| {
                    let t = if (crate::sight::normal(&t)[0] > 0.0) == up { t } else { [t[0], t[2], t[1]] };
                    t.map(|p| std::array::from_fn(|i| p[(i + 3 - k) % 3]))
                }));
            }
        }
        let shapes = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() };
        let g = Grid::new([0.0; 3], [512.0; 3], 16.0);
        let [room, beside] = [[16, 16, 16], [16, 16, 6]].map(|v: [u32; 3]| v[0] + 32 * (v[1] + 32 * v[2]));
        let of = |share, inside| voids(&g, [&gpu.scene(&shapes), &backs(&gpu, &shapes)], vec![room, beside], share, inside).marked();
        assert_eq!(of(0.25, true), [beside]);
        // under an open sky what meets nothing says nothing
        assert!(of(0.6, false).is_empty());
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn the_gpu_names_voxels_as_they_are_here() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for seed in 0..4u64 {
            let mut i = seed << 32;
            let mut some = |n: usize| {
                i += 1;
                (noise(i) >> 33) as usize % n
            };
            // mostly solid with rooms and thin ways, by the tome's sides too
            let g = Grid::new([0.0; 3], [1024.0, 768.0, 512.0], 16.0);
            (0..g.dims.iter().product()).for_each(|i| g.set([i % g.dims[0], i / g.dims[0] % g.dims[1], i / g.dims[0] / g.dims[1]]));
            for n in 0..220 {
                let lo = g.dims.map(|d| some(d));
                let size: [usize; 3] = std::array::from_fn(|k| if n % 3 == k { 1 } else { 1 + some(14) });
                for v in (0..size.iter().product()).map(|i| [lo[0] + i % size[0], lo[1] + i / size[0] % size[1], lo[2] + i / size[0] / size[1]]) {
                    if (0..3).all(|k| v[k] < g.dims[k]) && some(12) > 0 {
                        g.free(v);
                    }
                }
            }
            let p = Pieces::new(&g);
            let space = gpu.space(&g, &p.own);
            // two tiles whose pieces fall into some cells each
            let boxes = [[0, 0, 0], [32, 0, 0]].map(|lo| VBox { lo, hi: [lo[0] + 32, g.dims[1], g.dims[2]] });
            let cells = [0..9u32, 9..14];
            let of: Vec<u32> = (0..p.dims.iter().product::<usize>())
                .flat_map(|c| {
                    let own: std::collections::BTreeSet<u32> = match p.cube([c % p.dims[0], c / p.dims[0] % p.dims[1], c / p.dims[0] / p.dims[1]]) {
                        Cube::One(l) => [l].into(),
                        Cube::Many(l) => l.iter().collect(),
                    };
                    let within = &cells[c % p.dims[0] / 4];
                    own.into_iter().filter(|&l| l != SOLID).map(|_| within.start + some(within.len()) as u32).collect::<Vec<_>>()
                })
                .collect();
            assert_eq!(of.len(), p.count);
            let (near, cell) = (g.near(false), |l: u32| of[l as usize]);
            let far = near.near(true).near(true);
            let tiles: Vec<crate::gpu::naming::Tile> = boxes.iter().zip(&cells).map(|(b, c)| ([b.lo, b.hi].map(|v| v.map(|v| v / CUBE)), c.start, c.len() as u32)).collect();
            gpu.name(&p.own, &space, g.dims, &tiles, &of).with(|there| {
                for (b, c) in boxes.iter().zip(&cells) {
                    let [mut here, mut on] = [0, 1].map(|_| Named { b: *b, at: Vec::new(), cubes: Vec::new(), halves: true });
                    let mut between = here.work_out(&g, &p, [&near, &far], c.clone(), true, &cell);
                    let mut also = on.read(&g, &p, c.start, true, there, &cell);
                    between.sort();
                    also.sort();
                    assert!(between.len() > 100 && here.at.contains(&ANY), "{} between", between.len());
                    assert_eq!(between, also);
                    assert_eq!(unlike(&here, &on), 0, "seed {seed}");
                    for halves in [true, false] {
                        (here.halves, on.halves) = (halves, halves);
                        assert_eq!(here.tree(&g, *b), on.tree(&g, *b), "seed {seed}");
                    }
                }
            });
        }
    }

    /// How many voxels two name otherwise.
    fn unlike(x: &Named, y: &Named) -> usize {
        let (b, e) = (x.b, [x.b.extent(0), x.b.extent(1)]);
        let voxels = (0..b.volume()).map(|i| [b.lo[0] + i % e[0], b.lo[1] + i / e[0] % e[1], b.lo[2] + i / e[0] / e[1]]);
        voxels.filter(|&v| x.at[x.index(v)] != y.at[y.index(v)]).count()
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn the_gpu_names_what_has_no_mixed_cubes() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // all free, all solid, and solid from the third cube on
        for from in [64, 0, 16] {
            let g = Grid::new([0.0; 3], [1024.0, 256.0, 256.0], 16.0);
            (0..g.dims.iter().product()).map(|i| [i % 64, i / 64 % 16, i / 64 / 16]).filter(|v| v[0] >= from).for_each(|v| g.set(v));
            let p = Pieces::new(&g);
            assert!(p.own.labels.is_empty());
            let space = gpu.space(&g, &p.own);
            let (b, of) = (VBox { lo: [0; 3], hi: g.dims }, vec![0; p.count]);
            let (near, cell) = (g.near(false), |l: u32| of[l as usize]);
            let far = near.near(true).near(true);
            gpu.name(&p.own, &space, g.dims, &[([[0; 3], p.dims], 0, 1)], &of).with(|there| {
                let [mut here, mut on] = [0, 1].map(|_| Named { b, at: Vec::new(), cubes: Vec::new(), halves: true });
                assert_eq!(here.work_out(&g, &p, [&near, &far], 0..1, true, &cell), on.read(&g, &p, 0, true, there, &cell));
                assert_eq!(unlike(&here, &on), 0, "solid from {from}");
                assert_eq!(here.tree(&g, b), on.tree(&g, b), "solid from {from}");
            });
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn pieces_many_triangles_are_seen_from_are_the_cpus() {
        let g = Grid::new([0.0; 3], [1024.0; 3], 16.0);
        g.rasterise_thin(&clutter(1, 1.4)[..700], 0.5, false);
        let p = Pieces::new(&g);
        // sides on the lattice and off it, many in the same place, and small ones
        let tris: Vec<Tri> = (1..=120).flat_map(|seed| clutter(seed % 90, [0.0, 1.4][seed as usize % 2])).collect();
        let target: Vec<u32> = (0..tris.len() as u32).map(|n| n / 3000).collect();
        let n = target.last().unwrap() + 1;
        let boxes = vec![WBox::NONE; n as usize];
        let shapes = Geometry { opaque: Surfaces { target, tris }, fixed: vec![true; n as usize], ..Default::default() };
        let gpu = crate::gpu::Gpu::new().unwrap();
        let space = gpu.space(&g, &p.own);
        for (near, reach, thin) in [(1, 3, true), (2, 3, true), (2, 3, false)] {
            let lists = seen_from(&g, &p, &boxes, Some(&shapes), near, reach, thin, false, -1.0, None);
            let mut on = vec![Vec::new(); n as usize];
            let room = ask(&gpu, &g, &p, &space, &shapes, near, reach, thin, Some(1)).unwrap().read(&mut on).unwrap_err();
            assert!(room > 1 << 17, "{room} is too few for one to go through several");
            assert_eq!(ask(&gpu, &g, &p, &space, &shapes, near, reach, thin, Some(room)).unwrap().read(&mut on), Ok(()));
            seen_about(&g, &p, &boxes, -1.0, &vec![false; n as usize], &mut on);
            assert!(on == lists && on.iter().all(|l| l.len() > 1), "near {near} reach {reach} thin {thin}");
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn pieces_seen_by_rows_are_those_seen_voxel_by_voxel() {
        let mut i = 0;
        let mut some = |n: f32| {
            i += 1;
            (noise(i) >> 40) as f32 / (1u64 << 24) as f32 * n
        };
        // not at the origin, and one side longer than a word
        let g = Grid::new([-304.0, 64.0, 0.0], [1360.0, 448.0, 384.0], 16.0);
        let within = |lo: [usize; 3], hi: [usize; 3]| (lo[2]..=hi[2]).flat_map(move |z| (lo[1]..=hi[1]).flat_map(move |y| (lo[0]..=hi[0]).map(move |x| [x, y, z])));
        let last_of = |k: usize, v: usize| v.min(g.dims[k] - 1);
        let (far, sunk) = (g.dims.map(|d| d as f32), g.blank());
        // solid blocks with holes, a part of them made solid later
        for n in 0..90 {
            let lo = far.map(|d| some(d) as usize);
            let hi = std::array::from_fn(|k| last_of(k, lo[k] + some(9.0) as usize));
            for v in within(lo, hi) {
                if some(1.0) < 0.9 && !g.get(v) {
                    g.set(v);
                    if n % 9 == 0 { sunk.set(v) }
                }
            }
        }
        let p = Pieces::new(&g);
        let tris: Vec<Tri> = (0..600)
            .map(|n| {
                let at: [f32; 3] = std::array::from_fn(|k| g.origin[k] + some(far[k] * 16.0));
                let size = [12.0, 60.0, 250.0][n % 3];
                std::array::from_fn(|_| at.map(|c| c + some(size) - size / 2.0))
            })
            .collect();
        let target: Vec<u32> = (0..600).map(|n| n / 5).collect();
        let boxes = vec![WBox::NONE; 120];
        let shapes = Geometry { opaque: Surfaces { target, tris: tris.clone() }, fixed: vec![true; 120], ..Default::default() };
        let gpu = crate::gpu::Gpu::new().unwrap();
        let space = gpu.space(&g, &p.own);
        for (near, reach, thin, face, sunk, of) in [(1, 3, false, false, None, 120), (2, 3, false, false, None, 120), (1, 3, true, false, None, 120), (2, 3, true, false, None, 120), (1, 2, false, false, Some(&sunk), 120), (2, 3, true, true, Some(&sunk), 120), (2, 3, false, true, None, 120), (33, 33, false, false, None, 6)] {
            let lists = seen_from(&g, &p, &boxes, Some(&shapes), near, reach, thin, face, -1.0, sunk);
            if !face && sunk.is_none() && reach <= CUBE {
                let mut on = vec![Vec::new(); 120];
                let room = ask(&gpu, &g, &p, &space, &shapes, near, reach, thin, Some(1)).unwrap().read(&mut on).unwrap_err();
                assert_eq!(ask(&gpu, &g, &p, &space, &shapes, near, reach, thin, Some(room)).unwrap().read(&mut on), Ok(()));
                seen_about(&g, &p, &boxes, -1.0, &[false; 120], &mut on);
                assert!(on == lists && on.iter().any(|l| l.len() > 1), "near {near} reach {reach} thin {thin} on the GPU");
            }
            for (tris, list) in tris.chunks(5).zip(&lists).take(of) {
                let (mut seen, mut last) = (std::collections::BTreeSet::new(), FxHashSet::default());
                for t in tris {
                    let n = crate::sight::normal(t);
                    let at = |k: usize, v: f32| (((v - g.origin[k]) / g.size).max(0.0) as usize).min(g.dims[k] - 1);
                    let lo: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].min(t[1][k]).min(t[2][k]) - 0.01));
                    let hi: [usize; 3] = std::array::from_fn(|k| at(k, t[0][k].max(t[1][k]).max(t[2][k]) + 0.01));
                    for v in within(lo, hi) {
                        let (a, b) = g.voxel_box(v);
                        let c: [f32; 3] = std::array::from_fn(|k| (a[k] + b[k]) / 2.0);
                        if last.contains(&(v, n.map(|n| (n * 4.0).round() as i8))) || !tri_box_overlap(c, [g.size / 2.0 + 0.01; 3], t) {
                            continue;
                        }
                        last.insert((v, n.map(|n| (n * 4.0).round() as i8)));
                        if p.at(v) != SOLID && !(thin && (0..3).map(|k| n[k] * (c[k] - t[0][k])).sum::<f32>() < 0.0) {
                            seen.insert(p.at(v));
                            continue;
                        }
                        if sunk.is_some_and(|s| s.get(v)) {
                            continue;
                        }
                        let mut found = false;
                        for (k, u) in (0..3).flat_map(|k| [v[k].wrapping_sub(1), v[k] + 1].map(|u| (k, u))).filter(|&(k, u)| face && u < g.dims[k]) {
                            let mut w = v;
                            w[k] = u;
                            let (a, b) = g.voxel_box(w);
                            if p.at(w) != SOLID && (0..3).map(|k| n[k] * (if n[k] > 0.0 { b[k] } else { a[k] } - t[0][k])).sum::<f32>() > 0.0 {
                                seen.insert(p.at(w));
                                found = true;
                            }
                        }
                        for r in near..=reach {
                            if found {
                                break;
                            }
                            for u in within(v.map(|v| v.saturating_sub(r)), std::array::from_fn(|k| last_of(k, v[k] + r))) {
                                let f = |k: usize| {
                                    let a = g.origin[k] + u[k] as f32 * g.size;
                                    n[k] * (if thin { a + g.size / 2.0 } else if n[k] > 0.0 { a + g.size } else { a } - t[0][k])
                                };
                                if f(0) + f(1) + f(2) <= 0.0 {
                                    continue;
                                }
                                if p.at(u) != SOLID {
                                    seen.insert(p.at(u));
                                    found = true;
                                }
                                found |= sunk.is_some_and(|s| s.get(u));
                            }
                        }
                    }
                }
                assert_eq!(*list, seen.into_iter().collect::<Vec<_>>(), "near {near} reach {reach} thin {thin} face {face} sunk {}", sunk.is_some());
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn lines_the_gpu_makes_from_the_parts_of_spaces_end_as_the_same_cast_do() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // walls drawn from one side alone: two within the grid and three all along its far sides, open elsewhere
        let beyond = wall(560.0, [-900.0, 1400.0], [-900.0, 1400.0]).map(|t| [t[0], t[2], t[1]]);
        let turned = |w: [Tri; 2]| w.map(|t| t.map(|p| [p[1], p[2], p[0]]));
        let tris = [wall(203.0, [60.0, 400.0], [40.0, 300.0]), turned(wall(150.0, [0.0, 512.0], [0.0, 350.0])), beyond, turned(beyond), turned(turned(beyond))].concat();
        let shapes = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris: tris.clone() }, ..Default::default() };
        let (walls, drawn) = (both_ways(&gpu, &tris), gpu.scene(&shapes));
        let g = Grid::new([-64.0, 32.0, 0.0], [448.0, 544.0, 512.0], 16.0);
        // of one run, of some with gaps between, and of one voxel
        let runs = [[0u32, 3, 40], [0, 1, 7], [5, 20, 7], [9, 2, 900], [0, 31, 1023]];
        let parts = [(5u64 << 12, 12u32, 0usize, 1usize), (0x1234_5678_9abc_d000, 30, 1, 3), (77 << 12, 1, 4, 1)];
        let asked = parts.map(|(seed, size, first, n)| [seed as u32, (seed >> 32) as u32, size, first as u32, n as u32]);
        let far = 1000.0;
        let unit = |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
        let want = parts.map(|(seed, size, first, n)| {
            let rays: Vec<Ray> = (0..256u64)
                .map(|i| {
                    let s = seed | (i * 6);
                    let at = (noise(s) % u64::from(size)) as u32;
                    let [before, lo, r] = *runs[first..first + n].iter().rfind(|r| r[0] <= at).unwrap();
                    let v = [lo + at - before, r % g.dims[1] as u32, r / g.dims[1] as u32];
                    let z = 1.0 - 2.0 * unit(s + 1);
                    let (sin, cos) = (unit(s + 2) * std::f32::consts::TAU).sin_cos();
                    let l = (1.0 - z * z).sqrt();
                    Ray::new(std::array::from_fn(|k| g.origin[k] + (v[k] as f32 + unit(s + 3 + k as u64)) * g.size), [l * cos, l * sin, z], far)
                })
                .collect();
            walls.cast(&rays).iter().zip(drawn.cast(&rays)).filter(|(m, s)| s.tri == NONE || m.tri != NONE && m.t < s.t - 0.1).count() as u32
        });
        assert!(want.iter().all(|&n| n > 16 && n < 256), "{want:?}");
        assert_eq!(walls.sealed(&drawn, &asked, &runs, &g, far, u32::MAX, 256), want);
        // no more than are asked for
        assert_eq!(walls.sealed(&drawn, &asked, &runs, &g, far, 16, 256), [16; 3]);
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn lines_the_gpu_makes_tell_voids_as_the_same_cast_whole_do() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        // a floor and a wall seen from both of their sides, open elsewhere
        let mut tris = wall(203.0, [60.0, 400.0], [40.0, 300.0]).to_vec();
        tris.extend(wall(150.0, [0.0, 512.0], [0.0, 350.0]).map(|t| t.map(|p| [p[1], p[2], p[0]])));
        let shapes = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() };
        let (fronts, backs) = (gpu.scene(&shapes), backs(&gpu, &shapes));
        let g = Grid::new([0.0; 3], [512.0; 3], 16.0);
        let all: Vec<u32> = (0..32 * 32 * 32).step_by(7).collect();
        let far = 512.0 * 3f32.sqrt();
        let unit = |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
        let rays: Vec<Ray> = all
            .iter()
            .flat_map(|&at| {
                let v = g.voxel(at);
                (0..32).map(move |i| {
                    let s = u64::from((at * 32 + i) * 2);
                    let z = 1.0 - 2.0 * unit(s);
                    let (sin, cos) = (unit(s + 1) * std::f32::consts::TAU).sin_cos();
                    let r = (1.0 - z * z).sqrt();
                    Ray::new(v.map(|c| (c as f32 + 0.5) * 16.0), [r * cos, r * sin, z], far)
                })
            })
            .collect();
        let (f, b) = (fronts.cast(&rays), backs.cast(&rays));
        for (share, inside) in [(0.25, true), (0.25, false), (0.5, true)] {
            let met = |(f, b): (&crate::sight::Hit, &crate::sight::Hit)| if f.tri == NONE { inside || b.tri != NONE } else { b.tri != NONE && b.t < f.t };
            let whole: Vec<u32> = all
                .iter()
                .zip(f.chunks(32).zip(b.chunks(32)))
                .filter(|(_, (f, b))| f.iter().zip(*b).filter(|h| met(*h)).count() as f32 > share * 32.0)
                .map(|(v, _)| *v)
                .collect();
            assert!(!whole.is_empty() && whole.len() < all.len());
            assert_eq!(voids(&g, [&fronts, &backs], all.clone(), share, inside).marked(), whole);
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_crack_across_the_voxels_leads_through_and_a_shut_one_does_not() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for (wide, open) in [(5.0, true), (0.0, false)] {
            // a wall across both axes with a crack of `wide` in its middle
            let side = |a: [f32; 2], b: [f32; 2]| [[[a[0], a[1], 0.0], [b[0], b[1], 0.0], [b[0], b[1], 512.0]], [[a[0], a[1], 0.0], [b[0], b[1], 512.0], [a[0], a[1], 512.0]]];
            let (lo, hi) = (258.0 - wide / 8f32.sqrt(), 258.0 + wide / 8f32.sqrt());
            let tris = [side([4.0, 4.0], [lo, lo]), side([hi, hi], [512.0, 512.0])].concat();
            let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: true, targets: &[], shapes: None, drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(Vec::new(), 512.0);
            build(&mut spec, tris.clone(), scene.clone(), &Fine { crack: 4, ..S }, Some(&gpu));
            let d = [std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2, 0.0];
            let ray = Ray::new([218.0, 298.0, 200.0], d, 113.0);
            let (from, to) = (cell_at(&spec, ray.origin).unwrap(), cell_at(&spec, [298.0, 218.0, 200.0]).unwrap());
            assert_ne!((from.tile, from.cell), (to.tile, to.cell));
            assert_eq!(leads(&spec, from, &ray, 113.0, to, 16.0), open, "{wide} wide");
        }
    }

    #[test]
    fn openings_are_where_lines_cross_and_let_all_of_them_through() {
        let from = CellRef { tile: 0, cell: 0 };
        let region = uvd::Aabb { min: [0.0; 3], max: [512.0; 3] };
        let line = |y: f32, z: f32| (from, Ray::new([100.0, y, z], [1.0, 0.0, 0.0], 400.0), 0);
        let lines = [line(200.0, 50.0), line(203.0, 50.0), line(400.0, 50.0)];
        // the last may only have a portal past the others
        let at: Vec<_> = lines.iter().zip([(50.0, 90.0), (60.0, 100.0), (120.0, 150.0)]).map(|(l, (a, b))| (l, a, b)).collect();
        let to = CellRef { tile: 0, cell: 1 };
        let faces = super::openings(&at, to, &region, 8.0, 0.5);
        let mut of: Vec<_> = faces.iter().map(|f| (f.axis, f.side, f.plane, f.rect)).collect();
        of.sort_by(|a, b| a.2.total_cmp(&b.2));
        assert_eq!(of, [(0, 1, 175.0, [(200.0, 203.0), (50.0, 50.0)]), (0, 1, 235.0, [(400.0, 400.0), (50.0, 50.0)])]);
        assert!(lines.iter().all(|l| faces.iter().any(|f| super::takes(f, &l.1, 400.0, 8.0))));
        assert!(!faces.iter().any(|f| super::takes(f, &line(215.0, 50.0).1, 400.0, 8.0)));
        assert!(faces.iter().any(|f| super::takes(f, &line(215.0, 50.0).1, 400.0, 16.0)));
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn targets_with_nothing_that_stays_put_are_listed_about_their_boxes() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let tris = wall(290.0, [0.0, 512.0], [0.0, 512.0]).to_vec();
        let shapes = Geometry { opaque: Surfaces { target: vec![0; tris.len()], tris: tris.clone() }, fixed: vec![false], ..Default::default() };
        let targets = [WBox { min: [100.0; 3], max: [120.0; 3] }];
        let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
        let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
        build(&mut spec, tris, scene, &S, Some(&gpu));
        let c = cell(&spec, [110.0; 3]);
        assert_eq!(spec.tiles[0].cells[c as usize].targets, [0]);
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_pane_past_its_own_back_is_listed_before_it_by_its_triangles_alone() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let tris = wall(290.0, [0.0, 512.0], [0.0, 512.0]).map(|t| if crate::sight::normal(&t)[0] > 0.0 { t } else { [t[0], t[2], t[1]] }).to_vec();
        // what is drawn both ways round lies a unit past what is drawn from one side
        let soft: Vec<Tri> = wall(291.0, [0.0, 512.0], [0.0, 512.0]).into_iter().flat_map(|t| [t, [t[0], t[2], t[1]]]).collect();
        let targets = [WBox { min: [290.0, 0.0, 0.0], max: [291.0, 512.0, 512.0] }];
        for still in [true, false] {
            let shapes = Geometry { opaque: Surfaces { target: vec![0; 2], tris: tris.clone() }, soft: Surfaces { target: vec![0; 4], tris: soft.clone() }, fixed: vec![false], still: vec![still], ..Default::default() };
            let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            build(&mut spec, tris.clone(), scene, &Fine { thin: 0.5, ..S }, Some(&gpu));
            let lists = |x: f32| spec.tiles[0].cells[cell(&spec, [x, 256.0, 256.0]) as usize].targets.contains(&0);
            assert_eq!([lists(100.0), lists(400.0)], [still, true]);
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn what_shows_through_the_back_of_a_wall_is_listed_before_it() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let walls = [wall(290.0, [0.0, 512.0], [0.0, 512.0]).to_vec(), wall(450.0, [0.0, 512.0], [0.0, 512.0]).to_vec()];
        let facing = |t: &Tri, up: bool| if (crate::sight::normal(t)[0] > 0.0) == up { *t } else { [t[0], t[2], t[1]] };
        // the first wall faces away from the cell or to it, the second to it
        for away in [true, false] {
            let tris: Vec<Tri> = walls[0].iter().map(|t| facing(t, away)).chain(walls[1].iter().map(|t| facing(t, false))).collect();
            let soft = wall(400.0, [0.0, 512.0], [0.0, 512.0]).map(|t| facing(&t, false)).to_vec();
            let shapes = Geometry { opaque: Surfaces { target: vec![0, 0, 1, 1], tris: tris.clone() }, soft: Surfaces { target: vec![2, 2], tris: soft }, fixed: vec![true, true, false], ..Default::default() };
            let targets = [290.0, 450.0, 400.0].map(|x| WBox { min: [x, 0.0, 0.0], max: [x, 512.0, 512.0] });
            let scene = Scene { region: WBox { min: [0.0; 3], max: [512.0; 3] }, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            build(&mut spec, tris.clone(), scene.clone(), &Fine { through: 16, ..S }, Some(&gpu));
            let c = cell(&spec, [100.0, 256.0, 256.0]);
            assert_eq!([1, 2].map(|t| spec.tiles[0].cells[c as usize].targets.contains(&t)), [away; 2]);
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn the_gpu_follows_short_lines_as_they_are_here() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let mut sum = [0; 4];
        for seed in 0..4 {
            let tris = snapped(clutter(seed, 16.0));
            let n = tris.len().div_ceil(8);
            let shapes = Geometry { opaque: Surfaces { target: (0..tris.len() as u32).map(|i| i / 8).collect(), tris: tris.clone() }, fixed: vec![true; n], ..Default::default() };
            let targets = vec![WBox { min: [0.0; 3], max: [1024.0; 3] }; n];
            let region = WBox { min: [0.0; 3], max: [1024.0; 3] };
            let scene = Scene { region, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            let s = Fine { thin: 0.5, grow: 8.0, slits: true, ..S };
            build(&mut spec, tris.clone(), scene, &s, Some(&gpu));
            let g = Grid::new([0.0; 3], [1024.0; 3], 16.0);
            g.rasterise_thin(&tris, 0.5, false);
            let pieces = Pieces::new(&g);
            let space = gpu.space(&g, &pieces.own);
            let cell = |v: [usize; 3]| (!g.get(v)).then(|| cell_at(&spec, v.map(|v| v as f32 * 16.0 + 8.0)).unwrap());
            let mut of = vec![CellRef { tile: 0, cell: 0 }; pieces.count];
            for v in (0..64 * 64 * 64).map(|i| [i % 64, i / 64 % 64, i / 64 / 64]) {
                if let Some(c) = cell(v) {
                    of[pieces.at(v) as usize] = c;
                }
            }
            let [(there, by_gpu), (here, by_cpu)] = [Some((&space, &of[..])), None].map(|space| {
                let mut to = spec.clone();
                let made = see_about(&mut to, &g, &cell, space, &gpu, &shapes, None, region, &Fine { spots: 500, ..s }, false);
                (to, (made.0, [made.1.lines, made.1.shut, made.1.places, made.1.wider, made.1.cells, made.1.faces]))
            });
            assert_eq!(by_gpu, by_cpu);
            assert!(there == here, "seed {seed}");
            let (listed, [lines, shut, _, wider, ..]) = by_gpu;
            sum.iter_mut().zip([listed, lines, shut, wider]).for_each(|(s, n)| *s += n);
        }
        assert!(sum.iter().all(|&n| n > 100), "{sum:?}");
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn what_someone_standing_sees_through_the_back_of_a_wall_is_listed_before_it() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let turn = |t: Tri| [t[0], t[2], t[1]];
        let facing = |t: Tri, up: bool| if (crate::sight::normal(&t)[0] > 0.0) == up { t } else { turn(t) };
        let (x, yz) = ([0.0, 1536.0], [0.0, 512.0]);
        let inner: [f32; 3] = [768.0, 256.0, 256.0];
        // a room from within, by the axis of each pair of sides
        let mut room: Vec<Tri> = Vec::new();
        for (k, a, b) in [(0, yz, yz), (1, yz, x), (2, x, yz)] {
            for at in [0.0, if k == 0 { x[1] } else { yz[1] }] {
                room.extend(wall(at, a, b).map(|t| {
                    let t: Tri = t.map(|v| { let mut o = [0.0; 3]; (0..3).for_each(|i| o[(k + i) % 3] = v[i]); o });
                    let n = crate::sight::normal(&t);
                    if (0..3).map(|i| n[i] * (inner[i] - t[0][i])).sum::<f32>() > 0.0 { t } else { turn(t) }
                }));
            }
        }
        // a wall that faces away from the room or to it, then a surface behind two see-through ones
        for away in [true, false] {
            let mut tris = room.clone();
            tris.extend(wall(1298.0, yz, yz).map(|t| facing(t, away)));
            tris.extend(wall(1474.0, yz, yz).map(|t| facing(t, false)));
            let soft: Vec<Tri> = [1400.0, 1430.0].into_iter().flat_map(|x| wall(x, yz, yz)).map(|t| facing(t, false)).collect();
            let mut target = vec![0; room.len()];
            target.extend([1, 1, 2, 2]);
            let shapes = Geometry { opaque: Surfaces { target, tris: tris.clone() }, soft: Surfaces { target: vec![3, 3, 4, 4], tris: soft }, fixed: vec![true, true, true, false, false], ..Default::default() };
            let across = |x: f32| WBox { min: [x, 0.0, 0.0], max: [x, 512.0, 512.0] };
            let targets = [WBox { min: [0.0; 3], max: [1536.0, 512.0, 512.0] }, across(1298.0), across(1474.0), across(1400.0), across(1430.0)];
            let region = WBox { min: [0.0, 0.0, -16.0], max: targets[0].max };
            let scene = Scene { region, ground: &[], ground_depth: 0, enclosed: false, inside: true, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            for (spots, each, slits) in [(0, 0, false), (200, 0, false), (200, 0, true), (1, 200, true)] {
                let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
                build(&mut spec, tris.clone(), scene.clone(), &Fine { spots, each, slits, ..S }, Some(&gpu));
                let c = super::cell_at(&spec, [1288.0, 256.0, 256.0]).unwrap();
                let own = &spec.tiles[c.tile as usize].cells[usize::from(c.cell)];
                let past = own.faces.iter().filter_map(|f| f.neighbour).map(|n| &spec.tiles[n.tile as usize].cells[usize::from(n.cell)]).find(|n| n.faces.is_empty());
                assert_eq!(past.is_some(), away && slits, "away {away}");
                let listed = &past.unwrap_or(own).targets;
                assert_eq!([2, 3, 4].map(|t| listed.contains(&t)), [away && spots > 0; 3], "away {away} spots {spots}");
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn what_no_tome_lists_gets_a_cell_that_lists_nothing_behind_an_opening() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let size = [1536.0, 512.0, 512.0];
        // seen from inside
        let room: Vec<Tri> = (0..6)
            .flat_map(|side: usize| {
                let (k, high) = (side % 3, side >= 3);
                let p = |a: f32, b: f32| { let mut p = [0.0; 3]; (p[k], p[(k + 1) % 3], p[(k + 2) % 3]) = (if high { size[k] } else { 0.0 }, a * size[(k + 1) % 3], b * size[(k + 2) % 3]); p };
                [[p(0.0, 0.0), p(1.0, 0.0), p(1.0, 1.0)], [p(0.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)]].map(|t| if (crate::sight::normal(&t)[k] > 0.0) != high { t } else { [t[0], t[2], t[1]] })
            })
            .collect();
        let facing = |t: Tri, up: bool| if (crate::sight::normal(&t)[0] > 0.0) == up { t } else { [t[0], t[2], t[1]] };
        // a wall across it, seen through from the longer part or not, and a crate past it
        for (away, crate_there, unlisted) in [(true, true, true), (true, false, true), (false, true, true), (true, true, false)] {
            let tris = [room.clone(), wall(1298.0, [0.0, 512.0], [0.0, 512.0]).map(|t| facing(t, away)).to_vec()].concat();
            let shapes = Geometry {
                opaque: Surfaces { target: [vec![0; room.len()], vec![1; 2]].concat(), tris: tris.clone() },
                loose: Loose::new(wall(1500.0, [200.0, 300.0], [100.0, 200.0]).map(|t| facing(t, false)).into_iter().filter(|_| crate_there), false).into_iter().collect(),
                fixed: vec![true; 2],
                ..Default::default()
            };
            let region = WBox { min: [-16.0; 3], max: size.map(|s| s + 16.0) };
            let targets = [region, WBox { min: [1298.0, 0.0, 0.0], max: [1298.0, 512.0, 512.0] }];
            let scene = Scene { region, ground: &[], ground_depth: 0, enclosed: false, inside: true, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            build(&mut spec, tris, scene, &Fine { spots: 200, unlisted, ..S }, Some(&gpu));
            let c = super::cell_at(&spec, [1200.0, 256.0, 256.0]).unwrap();
            let own = &spec.tiles[c.tile as usize].cells[usize::from(c.cell)];
            assert!(own.max[0] < 1400.0);
            // the ways on without a target, to their last cells
            let mut to: Vec<_> = own.faces.iter().filter_map(|f| f.neighbour.map(|n| (f, n))).map(|(f, n)| (f, &spec.tiles[n.tile as usize].cells[usize::from(n.cell)])).filter(|(_, c)| c.targets.is_empty()).collect();
            while let Some(i) = to.iter().position(|(_, c)| !c.faces.is_empty()) {
                let (_, c) = to.remove(i);
                to.extend(c.faces.iter().map(|f| (f, f.neighbour.unwrap())).map(|(f, n)| (f, &spec.tiles[n.tile as usize].cells[usize::from(n.cell)])));
            }
            assert_eq!(to.iter().any(|(_, c)| c.max[0] > 1400.0), away && crate_there && unlisted, "away {away} crate {crate_there} {unlisted}");
            // no wider than the lines to it
            assert!(to.iter().all(|(f, c)| c.targets.is_empty() && f.rect.iter().all(|r| r.1 - r.0 < 400.0)));
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn lines_meet_every_see_through_surface_and_those_laid_on_what_they_end_at() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let (x, yz) = ([0.0, 1536.0], [0.0, 512.0]);
        let floor: Vec<Tri> = vec![[[0.0, 0.0, 0.0], [1536.0, 0.0, 0.0], [1536.0, 512.0, 0.0]], [[0.0, 0.0, 0.0], [1536.0, 512.0, 0.0], [0.0, 512.0, 0.0]]];
        let toward = |t: Tri| if crate::sight::normal(&t)[0] < 0.0 { t } else { [t[0], t[2], t[1]] };
        let end: Vec<Tri> = wall(1474.0, yz, yz).map(toward).to_vec();
        // twelve one after another, the last where the wall is
        let at: Vec<f32> = (0..11).map(|i| 1200.0 + 20.0 * i as f32).chain([1474.0]).collect();
        let soft: Vec<Tri> = at.iter().flat_map(|&x| wall(x, yz, yz)).map(toward).collect();
        let tris = [floor, end].concat();
        let shapes = Geometry {
            opaque: Surfaces { target: vec![0; tris.len()], tris: tris.clone() },
            soft: Surfaces { target: (1..=12).flat_map(|t| [t, t]).collect(), tris: soft },
            fixed: vec![true; 13],
            ..Default::default()
        };
        let region = WBox { min: [0.0, 0.0, -16.0], max: [x[1], 512.0, 512.0] };
        let targets: Vec<WBox> = std::iter::once(region).chain(at.iter().map(|&x| WBox { min: [x, 0.0, 0.0], max: [x, 512.0, 512.0] })).collect();
        // a solid block of voxels between the room and what is behind it leaves the lists to the lines
        let shut: Vec<Tri> = wall(1100.0, yz, yz).to_vec();
        let scene = Scene { region, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
        for (veils, listed) in [(false, 8), (true, 12)] {
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            build(&mut spec, [tris.clone(), shut.clone()].concat(), scene.clone(), &Fine { spots: 200, veils, ..S }, Some(&gpu));
            let c = super::cell_at(&spec, [600.0, 256.0, 256.0]).unwrap();
            let own = &spec.tiles[c.tile as usize].cells[usize::from(c.cell)].targets;
            assert_eq!((1..=12).filter(|t| own.contains(t)).count(), listed, "veils {veils}");
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn every_line_that_meets_a_target_tells_how_far_off_it_is_seen() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        let (x, yz) = ([0.0, 1536.0], [0.0, 512.0]);
        let up = |t: Tri| if crate::sight::normal(&t)[2] > 0.0 { t } else { [t[0], t[2], t[1]] };
        let floor = wall(8.0, x, yz).map(|t| up(t.map(|v| [v[1], v[2], v[0]])));
        // faces those before it
        let end = wall(1298.0, yz, yz).map(|t| if crate::sight::normal(&t)[0] < 0.0 { t } else { [t[0], t[2], t[1]] });
        let tris: Vec<Tri> = floor.into_iter().chain(end).collect();
        let shapes = Geometry { opaque: Surfaces { target: vec![0, 0, 1, 1], tris: tris.clone() }, fixed: vec![true; 2], ..Default::default() };
        let targets = [WBox { min: [0.0, 0.0, 8.0], max: [1536.0, 512.0, 8.0] }, WBox { min: [1298.0, 0.0, 0.0], max: [1298.0, 512.0, 512.0] }];
        let region = WBox { min: [0.0; 3], max: [1536.0, 512.0, 512.0] };
        let before = crate::sight::standing(&gpu.scene(&shapes), &shapes, &region, 200, 1, false).iter().map(|e| 1298.0 - e[0]).fold(0.0, f32::max);
        assert!(before > 1000.0);
        for (far, slits) in [(false, true), (true, true), (true, false)] {
            let scene = Scene { region, ground: &[], ground_depth: 0, enclosed: false, inside: false, targets: &targets, shapes: Some(Cow::Borrowed(&shapes)), drawn: None, structure: None, told: &Diagnostics::default() };
            let mut spec = uvd::TomeSpec::for_targets(targets.iter().map(|b| uvd::Target { aabb: uvd::Aabb { min: b.min, max: b.max }, id: 1, cull_distance: None }).collect(), 512.0);
            let (_, seen) = build(&mut spec, tris.clone(), scene, &Fine { spots: 200, slits, far, ..S }, Some(&gpu));
            // lines are short of the wall only from within its voxels
            assert!(if far { (seen[1] - before).abs() < 0.01 } else { seen[1] < S.voxel }, "far {far} slits {slits}: {} of {before}", seen[1]);
        }
    }

    #[test]
    fn a_wall_on_a_voxel_or_cube_plane_parts_its_sides() {
        for x in [256.0, 272.0, 384.0] {
            let spec = tome(&wall(x, [0.0, 512.0], [0.0, 512.0]));
            let (a, b) = (cell(&spec, [x - 60.0, 256.0, 256.0]), cell(&spec, [x + 60.0, 256.0, 256.0]));
            assert_ne!(a, b, "wall at {x}");
            assert!(spec.tiles[0].cells.iter().flat_map(|c| &c.faces).all(|f| f.neighbour.is_none()), "wall at {x}");
        }
    }

    #[test]
    fn a_surface_on_a_side_takes_the_voxel_behind_it_alone() {
        // faces up x, then down it
        let one = wall(256.0, [0.0, 512.0], [0.0, 512.0]).to_vec();
        for (tris, solid) in [(one.clone(), 15), (one.iter().map(|t| [t[0], t[2], t[1]]).collect(), 16)] {
            for off in [0.0, 0.75, -0.75] {
                let g = Grid::new([0.0; 3], [512.0; 3], 16.0);
                let tris: Vec<Tri> = tris.iter().map(|t| t.map(|v| [v[0] + off, v[1], v[2]])).collect();
                g.rasterise(&set_back(tris, 16.0, 1.0), 0.0, None);
                assert_eq!((0..32).filter(|&x| g.get([x, 5, 5])).collect::<Vec<_>>(), [solid], "{off} off");
                assert_eq!((0..32 * 32).filter(|i| g.get([solid, i % 32, i / 32])).count(), 1024);
            }
        }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_wall_parts_its_sides_by_the_gpu_too() {
        let gpu = crate::gpu::Gpu::new().unwrap();
        for x in [256.0, 260.0, 272.0, 384.0] {
            for cut in [16.0, 128.0, 512.0] {
                let at = |i: usize| i as f32 * cut;
                let n = (512.0 / cut) as usize;
                let tris: Vec<Tri> = (0..n * n).flat_map(|i| wall(x, [at(i % n), at(i % n + 1)], [at(i / n), at(i / n + 1)])).collect();
                let (a, b) = (Grid::new([0.0; 3], [512.0; 3], 16.0), Grid::new([0.0; 3], [512.0; 3], 16.0));
                a.rasterise(&tris, 0.0, None);
                b.rasterise(&tris, 0.0, Some(&gpu));
                let n = |g: &Grid| (0..32 * 32 * 32).filter(|i| g.get([i % 32, i / 32 % 32, i / 1024])).count();
                assert_eq!((n(&a), n(&b)), (n(&a).max(1024), n(&a).max(1024)), "wall at {x} of {cut}");
            }
        }
    }

    #[test]
    fn a_wall_a_hair_off_a_plane_parts_its_sides() {
        let at = |v: f32| WBox { min: [v; 3], max: [v + 512.0; 3] };
        let region = at(-2048.0);
        let tris = wall(f32::from_bits(1792f32.to_bits() - 1).mul_add(-1.0, 0.0), [-2048.0, -1536.0], [-2048.0, -1536.0]);
        let below = wall(383.99988, [0.0, 512.0], [0.0, 512.0]);
        for (region, tris, x) in [(region, tris, -1792.0), (WBox { min: [-2048.0, 0.0, 0.0], max: [512.0; 3] }, below, 384.0)] {
            let g = Grid::new(region.min, region.max, 16.0);
            g.rasterise(&snapped(tris.to_vec()), 0.0, None);
            let v = |x: f32| ((x - region.min[0]) / 16.0) as usize;
            assert!(g.get([v(x), 4, 4]) || g.get([v(x) - 1, 4, 4]), "wall by {x}");
        }
    }
}
