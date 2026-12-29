// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tome writer: encodes a tome from a [`TomeSpec`], the inverse of the readers for the structures
//! decoded in `docs/Previs.md`. Each tile is a flag 1 block without a plane BSP, so its
//! point-location tree is a pure kd tree.

use crate::bits::BitArray;
use crate::records::{FaceRecord, FaceTreeRecord, NodeRecord};
use crate::tome::MAGIC;
use crate::{
    Aabb, FACE_ORDER, Face, GateFace, HEADER_LEN, LEAF, LeafValue, Tome, assemble, invalid, palette_split,
};
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::io;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use zerocopy::IntoBytes;
use zerocopy::byteorder::little_endian::{U16, U32};

/// Builder settings string of vanilla tomes (`3.3.17`); the tile size is not read back from it.
pub const DEFAULT_SETTINGS: &str =
    "T 512.0 SO 128.0 SH 16.000 BF 100 F 0 CS 0.0 - 3.3.17 F 1 0 OG 0";

/// Top byte of the ids in section 0x6C.
const GATE_ID: u32 = 0xFE00_0000;
const FLT_MAX_BITS: u32 = 0x7F7F_FFFF;
const BLOCK_HEADER: usize = 0x50;
const SUPERBLOCK: usize = 256;
const SUBBLOCK: usize = 16;
// quantised coordinates this close to a grid line snap to it, absorbing f32 rounding of world values
const SNAP: f64 = 0.02;
const F32_SLACK: f64 = 2.4e-7;

/// A binary kd tree over axis-aligned splits. A point on a split goes to the high side.
#[derive(Debug, Clone, PartialEq)]
pub enum KdTree<V> {
    Leaf(V),
    Split {
        /// 0 to 2 for X, Y, Z.
        axis: u8,
        pos: f32,
        lo: Box<KdTree<V>>,
        hi: Box<KdTree<V>>,
    },
}

/// The point-location tree: leaves name a cell by index, or `None` for solid.
pub type LocatorTree = KdTree<Option<u32>>;

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub aabb: Aabb,
    /// Scene object id.
    pub id: u32,
    /// The runtime skips the target when the eye is at least this far from its box.
    pub cull_distance: Option<f32>,
}

/// A cell of some tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellRef {
    /// Index into [`TomeSpec::tiles`], or their count plus an index into [`TomeSpec::coarse`].
    pub tile: u32,
    pub cell: u16,
}

/// One face of a cell, in world units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceSpec {
    /// 0 to 2 for X, Y, Z.
    pub axis: u8,
    /// 0 for the min side, 1 for the max side.
    pub side: u8,
    /// Cell across the face, `None` on the tome boundary.
    pub neighbour: Option<CellRef>,
    /// Position of the face along `axis`.
    pub plane: f32,
    /// (min, max) along axes `(axis + 1) % 3` and `(axis + 2) % 3`.
    pub rect: [(f32, f32); 2],
    /// Index into [`TomeSpec::gates`] when the way across is shut while a door is closed. The neighbour is then a cell
    /// of the same tile, and the gate's box is written in place of the axis, side, plane and rectangle.
    pub gate: Option<u32>,
}

/// What a gate face is bound to.
#[derive(Debug, Clone, PartialEq)]
pub struct Gate {
    /// Indices into [`TomeSpec::doors`]. The face is open only while all of them are.
    pub doors: Vec<u32>,
    /// Box an open gate is seen through.
    pub aabb: Aabb,
}

/// An axis-aligned free-space cell; its index in [`TileSpec::cells`] is its node index.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSpec {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Written in this order.
    pub faces: Vec<FaceSpec>,
    /// Indices into [`TomeSpec::targets`] the cell draws.
    pub targets: Vec<u32>,
}

/// Header words and per-block values whose meaning is not decoded. The defaults are values that
/// vanilla tomes hold.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Hints {
    /// `u32@0x54 >> 10`, 0 in vanilla one-tile tomes.
    pub runs_hi: u32,
    /// Not of the file: the face trees open a side only where a cell has boundary faces, not over the whole of its box that
    /// the locator gives it, solid space included.
    pub open_sides: bool,
    /// Not of the file: each block holds its locator as [`LocatorTree::regrow`] makes it. The face trees keep the splits
    /// given: how those lie changes the portals the game makes between tomes.
    pub regrow: bool,
}

/// One tile: a block of cells over the tile's region of the tile tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TileSpec {
    pub cells: Vec<CellSpec>,
    pub locator: LocatorTree,
    /// `f32@B+0x30`, the runtime growth of this block's faces.
    pub block_scale: f32,
}

impl Default for TileSpec {
    fn default() -> Self {
        Self {
            cells: Vec::new(),
            locator: KdTree::Leaf(None),
            block_scale: 16.0,
        }
    }
}

/// A block on an internal item of the tile tree: the cells of the tiles below it merged into fewer, which the runtime
/// walks in their place from afar.
#[derive(Debug, Clone, PartialEq)]
pub struct CoarseSpec {
    /// The item's region.
    pub region: Aabb,
    pub cells: Vec<CellSpec>,
    /// Per cell, the cells of [`TomeSpec::tiles`] it stands for.
    pub covers: Vec<Vec<CellRef>>,
    /// `f32@B+0x30`, the runtime growth of this block's faces.
    pub block_scale: f32,
    /// The runtime walks the block from this share of the distance its region's size alone gives, 1 as vanilla's.
    pub near: f32,
}

/// A tome: a tile tree over `aabb` whose leaves name [`TomeSpec::tiles`]. Boundary faces of the
/// cells and the outer faces of the box are the only way out of the tome.
#[derive(Debug, Clone, PartialEq)]
pub struct TomeSpec {
    pub aabb: Aabb,
    /// Header `f32@0x0C`.
    pub tile_size: f32,
    /// NUL-terminated string at `0xBC`.
    pub settings: String,
    pub targets: Vec<Target>,
    pub tree: KdTree<u32>,
    pub tiles: Vec<TileSpec>,
    pub coarse: Vec<CoarseSpec>,
    /// The low 24 bits of the form ID of each gated door's reference.
    pub doors: Vec<u32>,
    pub gates: Vec<Gate>,
    pub hints: Hints,
}

pub(crate) fn bit_length(v: u32) -> u32 {
    32 - v.leading_zeros()
}

fn pad16(v: &mut Vec<u8>) {
    v.resize(v.len().next_multiple_of(16), 0);
}

fn words(w: &[u32]) -> Vec<u8> {
    let mut v: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).collect();
    pad16(&mut v);
    v
}

pub(crate) fn put(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn position(v: f32, lo: f32, hi: f32) -> f64 {
    let ext = f64::from(hi) - f64::from(lo);
    let x = (f64::from(v) - f64::from(lo)) * 65535.0 / ext;
    // a world value off the grid by f32 rounding snaps back; the slack grows with the magnitude
    let tol = (65535.0 * f64::from(v).abs() * F32_SLACK / ext).clamp(SNAP, 0.3);
    let r = x.round();
    if (x - r).abs() < tol { r } else { x }
}

/// Quantised coordinate rounded toward the block's min.
fn q_floor(v: f32, lo: f32, hi: f32) -> u16 {
    position(v, lo, hi).floor().clamp(0.0, 65535.0) as u16
}

/// Quantised coordinate rounded toward the block's max.
fn q_ceil(v: f32, lo: f32, hi: f32) -> u16 {
    position(v, lo, hi).ceil().clamp(0.0, 65535.0) as u16
}

fn dequantise(q: u16, lo: f32, hi: f32) -> f32 {
    (f64::from(lo) + (f64::from(hi) - f64::from(lo)) * f64::from(q) / 65535.0) as f32
}

/// A kd tree in breadth-first order.
struct Flat<V> {
    codes: Vec<u8>,
    /// Split of each node, 0.0 at leaves.
    splits: Vec<f32>,
    leaves: Vec<V>,
    /// Palette length: one past the last split that is not its region's midpoint.
    palette_len: usize,
}

impl<V: Copy> Flat<V> {
    fn new(tree: &KdTree<V>, root: Aabb) -> io::Result<Self> {
        let mut out = Self {
            codes: Vec::new(),
            splits: Vec::new(),
            leaves: Vec::new(),
            palette_len: 0,
        };
        let mut queue = VecDeque::from([(tree, root)]);
        while let Some((node, r)) = queue.pop_front() {
            match node {
                KdTree::Leaf(v) => {
                    out.codes.push(LEAF);
                    out.splits.push(0.0);
                    out.leaves.push(*v);
                }
                KdTree::Split { axis, pos, lo, hi } => {
                    let a = usize::from(*axis);
                    if a > 2 {
                        return Err(invalid(format!("split axis {axis}")));
                    }
                    if (r.min[a] + r.max[a]) / 2.0 != *pos {
                        out.palette_len = out.codes.len() + 1;
                    }
                    out.codes.push(*axis);
                    out.splits.push(*pos);
                    let (mut l, mut h) = (r, r);
                    l.max[a] = *pos;
                    h.min[a] = *pos;
                    queue.push_back((lo, l));
                    queue.push_back((hi, h));
                }
            }
        }
        Ok(out)
    }

    /// Depth of every node (the root is 0), and the number of levels.
    fn depths(&self) -> (Vec<u32>, u32) {
        let mut depth = vec![0; self.codes.len()];
        let mut child = 1;
        for i in 0..self.codes.len() {
            if self.codes[i] != LEAF {
                depth[child] = depth[i] + 1;
                depth[child + 1] = depth[i] + 1;
                child += 2;
            }
        }
        let levels = depth.iter().max().map_or(1, |d| d + 1);
        (depth, levels)
    }

    /// Section 0x98: per node a `levels` bit field, LSB first, holding a marker bit then the node's path from the
    /// root (bit j set when step j + 1 went to the low child), left-aligned.
    fn paths(&self, depth: &[u32], levels: u32) -> Vec<u8> {
        let n = self.codes.len();
        let mut path = vec![0u64; n];
        let mut child = 1;
        for i in 0..n {
            if self.codes[i] != LEAF {
                path[child] = path[i] | 1 << depth[i];
                path[child + 1] = path[i];
                child += 2;
            }
        }
        let w = levels as usize;
        let mut out = vec![0u8; (n * w).div_ceil(8)];
        for i in 0..n {
            let field = (path[i] << 1 | 1) << (levels - 1 - depth[i]);
            for b in 0..w {
                if field >> b & 1 != 0 {
                    let at = w * i + b;
                    out[at / 8] |= 1 << (at % 8);
                }
            }
        }
        pad16(&mut out);
        out
    }

    /// Region of every node, in breadth-first order.
    fn regions(&self, root: Aabb) -> Vec<Aabb> {
        let mut out = vec![root; self.codes.len()];
        let mut child = 1;
        for i in 0..self.codes.len() {
            if self.codes[i] == LEAF {
                continue;
            }
            let a = usize::from(self.codes[i]);
            let (mut l, mut h) = (out[i], out[i]);
            l.max[a] = self.splits[i];
            h.min[a] = self.splits[i];
            out[child] = l;
            out[child + 1] = h;
            child += 2;
        }
        out
    }

    fn palette(&self) -> &[f32] {
        &self.splits[..self.palette_len]
    }

    /// Codes, then the rank directory, padded to 16 bytes.
    fn region_a(&self) -> Vec<u8> {
        let n = self.codes.len();
        let mut out = vec![0u8; n.div_ceil(16) * 4];
        for (i, &c) in self.codes.iter().enumerate() {
            out[i / 4] |= c << (2 * (i % 4));
        }
        let mut prefix = Vec::with_capacity(n + 1);
        prefix.push(0usize);
        for &c in &self.codes {
            prefix.push(prefix.last().unwrap() + usize::from(c != LEAF));
        }
        for p in (SUPERBLOCK..n).step_by(SUPERBLOCK) {
            out.extend_from_slice(&(prefix[p] as u16).to_le_bytes());
        }
        out.resize(out.len().next_multiple_of(4), 0);
        for p in (SUBBLOCK..n)
            .step_by(SUBBLOCK)
            .filter(|p| p % SUPERBLOCK != 0)
        {
            out.push((prefix[p] - prefix[p - p % SUPERBLOCK]) as u8);
        }
        pad16(&mut out);
        out
    }

    fn region_b(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self
            .palette()
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        pad16(&mut out);
        out
    }
}

/// Encodes `spec` as a complete tome.
pub fn encode(spec: &TomeSpec) -> io::Result<Vec<u8>> {
    let aabb = spec.aabb;
    if (0..3).any(|k| aabb.min[k].partial_cmp(&aabb.max[k]) != Some(Ordering::Less)) {
        return Err(invalid("aabb must have min < max on every axis"));
    }
    validate(spec)?;
    let t = spec.targets.len();
    let tree = Flat::new(&spec.tree, aabb)?;
    let items = tree.codes.len();
    let regions = tree.regions(aabb);
    // (item, tile) per leaf, in item order
    let leaf_items: Vec<(usize, usize)> = (0..items)
        .filter(|&i| tree.codes[i] == LEAF)
        .zip(tree.leaves.iter().map(|&x| x as usize))
        .collect();
    let mut item_of = vec![0u32; spec.tiles.len() + spec.coarse.len()];
    for &(i, tile) in &leaf_items {
        item_of[tile] = i as u32;
    }
    // cells and index into `spec.coarse` per item with a block
    let mut held: Vec<Option<(&[CellSpec], Option<usize>)>> = vec![None; items];
    for &(i, tile) in &leaf_items {
        held[i] = Some((&spec.tiles[tile].cells, None));
    }
    for (k, c) in spec.coarse.iter().enumerate() {
        let i = (0..items)
            .find(|&i| tree.codes[i] != LEAF && regions[i] == c.region)
            .ok_or_else(|| invalid(format!("coarse block {k}: no internal tile has its region")))?;
        if held[i].is_some() {
            return Err(invalid(format!("coarse block {k}: its tile has a block already")));
        }
        held[i] = Some((&c.cells, Some(k)));
        item_of[spec.tiles.len() + k] = i as u32;
    }
    let pool = GatePool::new(spec);
    let links = Links { item_of: &item_of, tiles: spec.tiles.len() as u32, gate_words: &pool.words };
    for (tile, s) in spec.tiles.iter().enumerate() {
        let n = s.cells.len();
        if n == 0 || n > 1 << 14 {
            return Err(invalid(format!("tile {tile}: {n} cells, expected 1 to 16384")));
        }
    }

    let all: Vec<&[u32]> = held.iter().flatten().flat_map(|(cells, _)| cells.iter()).map(|c| c.targets.as_slice()).collect();
    let (runs_k, run_values, all_runs) = pack_runs(&all);
    let mut clusters = Vec::with_capacity(leaf_items.len());
    let mut first = 0;
    for &(_, tile) in &leaf_items {
        let c = Clusters::new(&spec.tiles[tile], tile as u32, first);
        first += c.count;
        clusters.push(c);
    }
    let total_clusters = first;
    let mut leaf_of = vec![0; spec.tiles.len()];
    for (k, &(_, tile)) in leaf_items.iter().enumerate() {
        leaf_of[tile] = k;
    }
    let cluster_of = |r: CellRef| clusters[leaf_of[r.tile as usize]].of[usize::from(r.cell)];
    // node words (c, d) of coarse cells: the one cluster, or a place in the cluster runs and how many they add up to
    let mut cluster_runs = Packer::default();
    let coarse_words: Vec<Vec<(u32, u32)>> = spec
        .coarse
        .iter()
        .map(|c| {
            c.covers
                .iter()
                .map(|cover| {
                    let mut ks: Vec<u32> = cover.iter().map(|&r| cluster_of(r)).collect();
                    ks.sort_unstable();
                    ks.dedup();
                    if let [k] = ks[..] {
                        return (k, 0);
                    }
                    let mut runs: Vec<(u32, u32)> = Vec::new();
                    for k in &ks {
                        match runs.last_mut() {
                            Some((s, l)) if *s + *l == *k => *l += 1,
                            _ => runs.push((*k, 1)),
                        }
                    }
                    (cluster_runs.place(&runs) as u32, ks.len() as u32)
                })
                .collect()
        })
        .collect();
    let cluster_runs = cluster_runs.array;
    let (portal_words, portal_ranges) = cluster_portals(spec, &leaf_items, &clusters, &cluster_of);

    // where each item's cells start in `all_runs`, and which leaf it is
    let mut places = Vec::with_capacity(items);
    let (mut run_at, mut leaf) = (0, 0);
    for h in &held {
        places.push((run_at, leaf));
        if let Some((cells, coarse)) = h {
            run_at += cells.len();
            leaf += usize::from(coarse.is_none());
        }
    }
    let blocks: Vec<Vec<u8>> = places
        .into_par_iter()
        .enumerate()
        .map(|(i, (run_at, leaf))| {
            let Some((cells, coarse)) = held[i] else { return Ok(Vec::new()) };
            let n = cells.len();
            let runs = &all_runs[run_at..run_at + n];
            Ok(match coarse {
                Some(k) => encode_block(cells, regions[i], &links, spec.coarse[k].block_scale, runs, Kind::Coarse(&coarse_words[k])),
                None => {
                    let s = &spec.tiles[leaf_items[leaf].1];
                    let regrown = spec.hints.regrow.then(|| s.locator.regrow(regions[i]));
                    let locator = Flat::new(regrown.as_ref().unwrap_or(&s.locator), regions[i])?;
                    if locator.codes.len() > MAX_LOCATOR_NODES {
                        return Err(invalid(format!("tile {}: {} locator nodes, over {MAX_LOCATOR_NODES}", leaf_items[leaf].1, locator.codes.len())));
                    }
                    let kind = Kind::Leaf { clusters: &clusters[leaf], locator: &locator, width: bit_length(2 * n as u32 - 1) };
                    encode_block(cells, regions[i], &links, s.block_scale, runs, kind)
                }
            })
        })
        .collect::<io::Result<_>>()?;

    let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
    parts.push((0x30, tree.region_a()));
    let splits: Vec<u32> =
        (0..items).map(|i| if tree.codes[i] == LEAF { FLT_MAX_BITS } else { tree.splits[i].to_bits() }).collect();
    parts.push((0x3C, words(&splits)));
    let (depth, levels) = tree.depths();
    parts.push((0x98, tree.paths(&depth, levels)));
    // per item with a block: cube root of its region's volume in tiles of tile_size
    let scale: Vec<u32> = (0..items)
        .map(|i| {
            if blocks[i].is_empty() {
                return (-1.0f32).to_bits();
            }
            let r = regions[i];
            let volume: f64 = (0..3).map(|k| f64::from(r.max[k]) - f64::from(r.min[k])).product();
            let near = held[i].and_then(|(_, coarse)| coarse).map_or(1.0, |k| spec.coarse[k].near);
            ((volume / f64::from(spec.tile_size).powi(3)).cbrt() as f32 * near).to_bits()
        })
        .collect();
    parts.push((0x9C, words(&scale)));
    let mut prefix = vec![0u32];
    for i in 0..items {
        prefix.push(prefix[i] + held[i].map_or(0, |(cells, _)| cells.len()) as u32);
    }
    parts.push((0x88, words(&prefix)));
    if !run_values.is_empty() {
        let array = BitArray {
            width: bit_length(*run_values.iter().max().unwrap()),
            values: run_values.clone(),
        };
        parts.push((0x58, array.encode()));
    }
    // start and length widths of a cluster run
    let cluster_widths = (
        bit_length(total_clusters.saturating_sub(1)).max(1),
        bit_length(cluster_runs.iter().map(|r| r.1).max().unwrap_or(0)),
    );
    if !cluster_runs.is_empty() {
        let (ws, wl) = cluster_widths;
        parts.push((0x60, BitArray { width: ws + wl, values: cluster_runs.iter().map(|&(s, l)| l << ws | s).collect() }.encode()));
    }
    let mut c80 = Vec::new();
    for (k, &(_, tile)) in leaf_items.iter().enumerate() {
        c80.extend(clusters[k].records(&spec.tiles[tile], aabb, &portal_ranges));
    }
    parts.push((0x80, words(&c80)));
    if !portal_words.is_empty() {
        parts.push((0x84, words(&portal_words)));
    }
    if !spec.doors.is_empty() {
        let points: Vec<u32> = pool.points.iter().flatten().map(|v| v.to_bits()).collect();
        parts.push((0x70, words(&points)));
        parts.push((0x78, words(&pool.list)));
    }
    if t > 0 {
        let [b44, b48, b50] = target_sections(&spec.targets);
        parts.push((0x44, b44));
        parts.push((0x48, b48));
        parts.push((0x50, b50));
    }
    let here = |parts: &[(u32, Vec<u8>)]| HEADER_LEN + parts.iter().map(|p| p.1.len()).sum::<usize>();
    let table_len = (4 * items).next_multiple_of(16);
    let mut at = here(&parts) + table_len;
    let offsets: Vec<u32> = blocks
        .iter()
        .map(|b| {
            if b.is_empty() {
                return 0;
            }
            let o = at as u32;
            at += b.len();
            o
        })
        .collect();
    let mut b_a0 = words(&offsets);
    for b in &blocks {
        b_a0.extend_from_slice(b);
    }
    parts.push((0xA0, b_a0));
    if !spec.doors.is_empty() {
        let ids: Vec<u32> = spec.doors.iter().map(|d| GATE_ID | d).collect();
        parts.push((0x6C, words(&ids)));
    }
    let faces = boundary_faces(&leaf_items, &regions, aabb);
    let mut parent = vec![usize::MAX; items];
    let mut next = 1;
    for i in (0..items).filter(|&i| tree.codes[i] != LEAF) {
        parent[next] = i;
        parent[next + 1] = i;
        next += 2;
    }
    let covered: Vec<FxHashMap<CellRef, u32>> = spec
        .coarse
        .par_iter()
        .map(|c| {
            let mut of = FxHashMap::default();
            for (cell, cover) in c.covers.iter().enumerate() {
                for &r in cover {
                    of.entry(r).or_insert(cell as u32);
                }
            }
            of
        })
        .collect();
    // per leaf with a tome boundary face, its cells in each block above it, nearest first
    let mut lifts = Vec::with_capacity(leaf_items.len());
    for &(i, tile) in &leaf_items {
        let mut above = Vec::new();
        let mut a = parent[i];
        while a != usize::MAX {
            above.extend(held[a].and_then(|(_, k)| k));
            a = parent[a];
        }
        if above.is_empty() || !faces.iter().any(|f| f.0 == i) {
            lifts.push(None);
            continue;
        }
        let mut values = Vec::new();
        for cell in 0..spec.tiles[tile].cells.len() {
            for &k in &above {
                let r = CellRef { tile: tile as u32, cell: cell as u16 };
                values.push(*covered[k].get(&r).ok_or_else(|| invalid(format!("tile {tile} cell {cell}: not covered by coarse block {k}")))?);
            }
        }
        lifts.push(Some((above.len() as u32, values)));
    }
    let base = here(&parts) + 16 * leaf_items.len();
    let (trees, lifted) = encode_face_trees(spec, &leaf_items, &faces, &regions, &lifts, base)?;
    let mut a4 = Vec::with_capacity(4 * leaf_items.len());
    for (&(i, _), [y, z, w]) in leaf_items.iter().zip(lifted) {
        let mine: Vec<usize> = (0..faces.len()).filter(|&k| faces[k].0 == i).collect();
        a4.extend([mine.first().map_or(0, |&f| (f as u32) << 3 | mine.len() as u32), y, z, w]);
    }
    parts.push((0xA4, words(&a4)));
    parts.push((0xA8, trees));

    let mut header = vec![0u8; HEADER_LEN];
    put(&mut header, 0, MAGIC);
    put(&mut header, 0x0C, spec.tile_size.to_bits());
    for k in 0..3 {
        put(&mut header, 0x14 + 4 * k, aabb.min[k].to_bits());
        put(&mut header, 0x20 + 4 * k, aabb.max[k].to_bits());
    }
    put(&mut header, 0x2C, 32 * items as u32);
    put(&mut header, 0x38, items as u32);
    put(&mut header, 0x40, t as u32);
    // bits 5 to 9: bit width of a run's length field
    let len_bits = run_values.iter().max().map_or(0, |&v| bit_length(v).saturating_sub(runs_k));
    let runs_hi = if cluster_runs.is_empty() { spec.hints.runs_hi } else { cluster_widths.0 | cluster_widths.1 << 5 };
    put(&mut header, 0x54, runs_k | len_bits << 5 | runs_hi << 10);
    put(&mut header, 0x5C, run_values.len() as u32);
    put(&mut header, 0x64, cluster_runs.len() as u32);
    put(&mut header, 0x68, spec.doors.len() as u32);
    put(&mut header, 0x74, pool.points.len() as u32);
    put(&mut header, 0x7C, total_clusters);
    put(&mut header, 0x8C, leaf_items.len() as u32);
    put(&mut header, 0x90, items as u32);
    put(&mut header, 0x94, levels);
    put(&mut header, 0xAC, faces.len() as u32);
    let settings = spec.settings.as_bytes();
    if settings.len() + 1 > HEADER_LEN - 0xBC || settings.contains(&0) {
        return Err(invalid("settings string too long or contains NUL"));
    }
    header[0xBC..0xBC + settings.len()].copy_from_slice(settings);

    let sections: Vec<(u32, &[u8])> = parts.iter().map(|(s, v)| (*s, v.as_slice())).collect();
    Ok(assemble(&header, &sections))
}

/// Leaf faces on the tome box, as (item, face index in [`FACE_ORDER`]): leaves in item order, faces in `FACE_ORDER`.
fn boundary_faces(leaf_items: &[(usize, usize)], regions: &[Aabb], tome: Aabb) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for &(i, _) in leaf_items {
        let r = regions[i];
        for (f, &(axis, high)) in FACE_ORDER.iter().enumerate() {
            let on = if high { r.max[axis] == tome.max[axis] } else { r.min[axis] == tome.min[axis] };
            if on {
                out.push((i, f));
            }
        }
    }
    out
}

/// A cluster's portal records by (face, destination cluster, plane).
type PortalGroups = std::collections::BTreeMap<(u32, u32, u32), [u32; 4]>;

/// Section 0x84: per cluster in order, one record per plane with cell faces leading to another cluster, the rectangle
/// around them, by face, then destination. Returns the words and each cluster's (start, count) in records. Ways through gates are left out.
fn cluster_portals(
    spec: &TomeSpec,
    leaf_items: &[(usize, usize)],
    clusters: &[Clusters],
    cluster_of: &dyn Fn(CellRef) -> u32,
) -> (Vec<u32>, Vec<(u32, u32)>) {
    let (lo, hi) = (spec.aabb.min, spec.aabb.max);
    let mut out = Vec::new();
    let mut ranges = Vec::new();
    for (k, &(_, tile)) in leaf_items.iter().enumerate() {
        let c = &clusters[k];
        let mut groups: Vec<PortalGroups> = vec![Default::default(); c.count as usize];
        for (cell, &from) in spec.tiles[tile].cells.iter().zip(&c.of) {
            for f in &cell.faces {
                // links into coarse blocks are not between clusters
                let Some(nb) = f.neighbour.filter(|nb| (nb.tile as usize) < spec.tiles.len() && f.gate.is_none()) else { continue };
                let to = cluster_of(nb);
                if to == from {
                    continue;
                }
                let a = usize::from(f.axis);
                let face = u32::from(f.axis) * 2 + u32::from(f.side);
                let rect = |j: usize| {
                    let k = (a + 1 + j) % 3;
                    u32::from(q_floor(f.rect[j].0, lo[k], hi[k])) << 16 | u32::from(q_floor(f.rect[j].1, lo[k], hi[k]))
                };
                let plane = u32::from(q_floor(f.plane, lo[a], hi[a]));
                let (u, v) = (rect(0), rect(1));
                let around = |a: u32, b: u32| (a >> 16).min(b >> 16) << 16 | (a & 0xFFFF).max(b & 0xFFFF);
                groups[(from - c.first) as usize]
                    .entry((face, to, plane))
                    .and_modify(|r| (r[2], r[3]) = (around(r[2], u), around(r[3], v)))
                    .or_insert([face << 29 | to, 0xFFFF << 16 | plane, u, v]);
            }
        }
        for g in groups {
            let start = (out.len() / 4) as u32;
            for r in g.into_values() {
                out.extend(r);
            }
            ranges.push((start, (out.len() / 4) as u32 - start));
        }
    }
    (out, ranges)
}

fn leaves<V>(tree: &KdTree<V>) -> Vec<&V> {
    let mut out = Vec::new();
    let mut stack = vec![tree];
    while let Some(node) = stack.pop() {
        match node {
            KdTree::Leaf(v) => out.push(v),
            KdTree::Split { lo, hi, .. } => stack.extend([hi.as_ref(), lo.as_ref()]),
        }
    }
    out
}

fn validate(spec: &TomeSpec) -> io::Result<()> {
    let t = spec.targets.len();
    let mut named: Vec<u32> = leaves(&spec.tree).into_iter().copied().collect();
    named.sort_unstable();
    if named != (0..spec.tiles.len() as u32).collect::<Vec<_>>() {
        return Err(invalid("tile tree leaves must name every tile once"));
    }
    let tiles = spec.tiles.len();
    let cells_of = |tile: u32| match (tile as usize).checked_sub(tiles) {
        None => spec.tiles[tile as usize].cells.len(),
        Some(k) => spec.coarse.get(k).map_or(0, |x| x.cells.len()),
    };
    for (k, c) in spec.coarse.iter().enumerate() {
        let n = c.cells.len();
        if n == 0 || n > 1 << 16 || c.covers.len() != n {
            return Err(invalid(format!("coarse block {k}: {n} cells and {} covers, expected 1 to 65536 of each", c.covers.len())));
        }
        if c.covers.iter().flatten().any(|r| r.tile as usize >= tiles || usize::from(r.cell) >= cells_of(r.tile)) {
            return Err(invalid(format!("coarse block {k}: covers a cell out of range")));
        }
        if c.covers.iter().any(Vec::is_empty) {
            return Err(invalid(format!("coarse block {k}: a cell covers nothing")));
        }
    }
    if let Some(d) = spec.doors.iter().find(|&&d| d >> 24 != 0) {
        return Err(invalid(format!("door {d:#x}: over 24 bits")));
    }
    if spec.doors.is_empty() != spec.gates.is_empty() {
        return Err(invalid("doors and gates go together"));
    }
    for (i, g) in spec.gates.iter().enumerate() {
        if g.doors.is_empty() || g.doors.len() >= 1 << 12 || g.doors.iter().any(|&d| d as usize >= spec.doors.len()) {
            return Err(invalid(format!("gate {i}: no doors, too many or one out of range")));
        }
        if (0..3).any(|k| !matches!(g.aabb.min[k].partial_cmp(&g.aabb.max[k]), Some(Ordering::Less | Ordering::Equal))) {
            return Err(invalid(format!("gate {i}: bad box")));
        }
    }
    // the ranges of a gate record's words hold their starts in 20 bits
    if 2 * spec.gates.len() > 1 << 20 || spec.doors.len() + spec.gates.iter().map(|g| g.doors.len()).sum::<usize>() > 1 << 20 {
        return Err(invalid(format!("{} gates are too many", spec.gates.len())));
    }
    let blocks = spec.tiles.iter().map(|x| &x.cells).chain(spec.coarse.iter().map(|x| &x.cells));
    for (ti, cells) in blocks.enumerate() {
        for (i, c) in cells.iter().enumerate() {
            if c.targets.iter().any(|&x| x as usize >= t) {
                return Err(invalid(format!(
                    "tile {ti} cell {i}: target index out of range"
                )));
            }
            for f in &c.faces {
                if f.axis > 2 || f.side > 1 {
                    return Err(invalid(format!(
                        "tile {ti} cell {i}: bad face axis or side"
                    )));
                }
                if f.neighbour
                    .is_some_and(|x| usize::from(x.cell) >= cells_of(x.tile))
                {
                    return Err(invalid(format!(
                        "tile {ti} cell {i}: neighbour out of range"
                    )));
                }
                if f.gate.is_some_and(|g| g as usize >= spec.gates.len()) {
                    return Err(invalid(format!("tile {ti} cell {i}: gate out of range")));
                }
                if f.gate.is_some() && f.neighbour.is_none_or(|x| x.tile as usize != ti) {
                    return Err(invalid(format!("tile {ti} cell {i}: a gate leads out of its tile")));
                }
            }
        }
    }
    for (ti, tile) in spec.tiles.iter().enumerate() {
        let n = tile.cells.len();
        if leaves(&tile.locator)
            .into_iter()
            .flatten()
            .any(|&c| c as usize >= n)
        {
            return Err(invalid(format!(
                "tile {ti}: locator leaf names a cell out of range"
            )));
        }
    }
    Ok(())
}

/// Sections 0x44, 0x48 and 0x50 of `targets`.
pub(crate) fn target_sections(targets: &[Target]) -> [Vec<u8>; 3] {
    let t = targets.len();
    let mut b44 = Vec::with_capacity(24 * t);
    let mut b48 = Vec::with_capacity(32 * t);
    let mut b50 = Vec::with_capacity(4 * t);
    for tg in targets {
        for v in tg.aabb.min.into_iter().chain(tg.aabb.max) {
            b44.extend_from_slice(&v.to_le_bytes());
        }
        for v in tg.aabb.min {
            b48.extend_from_slice(&v.to_le_bytes());
        }
        b48.extend_from_slice(&0f32.to_le_bytes());
        for v in tg.aabb.max {
            b48.extend_from_slice(&v.to_le_bytes());
        }
        let w = tg.cull_distance.map_or(FLT_MAX_BITS, |d| (d * d).to_bits());
        b48.extend_from_slice(&w.to_le_bytes());
        b50.extend_from_slice(&tg.id.to_le_bytes());
    }
    pad16(&mut b44);
    pad16(&mut b50);
    [b44, b48, b50]
}

/// Runs of every cell's targets, shared where one cell's runs occur inside another's. Returns the
/// start field width `k`, the section 0x58 values and each cell's `(first run, target count)`.
pub(crate) fn pack_runs(cells: &[&[u32]]) -> (u32, Vec<u32>, Vec<(u32, u32)>) {
    let per_cell: Vec<Vec<(u32, u32)>> = cells
        .par_iter()
        .map(|c| {
            let mut ts = c.to_vec();
            ts.sort_unstable();
            ts.dedup();
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for t in ts {
                match runs.last_mut() {
                    Some((s, l)) if *s + *l == t => *l += 1,
                    _ => runs.push((t, 1)),
                }
            }
            runs
        })
        .collect();
    // longest first so shorter lists find a place inside
    let mut order: Vec<usize> = (0..per_cell.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(per_cell[i].len()));
    let mut packer = Packer::default();
    let mut cell_runs = vec![(0, 0); per_cell.len()];
    for i in order {
        let runs = &per_cell[i];
        if !runs.is_empty() {
            cell_runs[i] = (packer.place(runs) as u32, runs.iter().map(|r| r.1).sum());
        }
    }
    let array = packer.array;
    let k = bit_length(array.iter().map(|r| r.0).max().unwrap_or(0)).max(1);
    let values = array.iter().map(|&(s, l)| l << k | s).collect();
    (if array.is_empty() { 0 } else { k }, values, cell_runs)
}

/// The shared run array, with where each run occurs in it.
#[derive(Default)]
struct Packer {
    array: Vec<(u32, u32)>,
    /// Number of each run of `array`.
    named: Vec<u32>,
    names: FxHashMap<(u32, u32), u32>,
    /// By number, where in `array` it is.
    at: Vec<Vec<usize>>,
    /// By number, the last list placed that holds it and the last window tried it was met in.
    want: Vec<u32>,
    met: Vec<u32>,
    lists: u32,
    windows: u32,
}

impl Packer {
    fn number(&mut self, run: (u32, u32)) -> u32 {
        let id = *self.names.entry(run).or_insert(self.at.len() as u32);
        if id as usize == self.at.len() {
            self.at.push(Vec::new());
            self.want.push(0);
            self.met.push(0);
        }
        id
    }

    /// Index of the leftmost window holding exactly `runs` (distinct) in any order, extending the
    /// array when there is none: the longest tail already inside `runs` is reused.
    fn place(&mut self, runs: &[(u32, u32)]) -> usize {
        let n = runs.len();
        self.lists += 1;
        let ids: Vec<u32> = runs
            .iter()
            .map(|&r| {
                let id = self.number(r);
                self.want[id as usize] = self.lists;
                id
            })
            .collect();
        let Self { array, named, at, want, met, lists, windows, .. } = self;
        let mut new = |id: u32, window: u32| want[id as usize] == *lists && std::mem::replace(&mut met[id as usize], window) != window;
        // a matching window holds every run once, so it starts within n - 1 before an occurrence of the rarest
        let rarest = ids.iter().map(|&id| &at[id as usize]).min_by_key(|v| v.len());
        let mut next = 0;
        for &p in rarest.into_iter().flatten() {
            for s in p.saturating_sub(n - 1).max(next)..=p {
                if s + n > named.len() {
                    break;
                }
                *windows += 1;
                if named[s..s + n].iter().all(|&id| new(id, *windows)) {
                    return s;
                }
            }
            next = p + 1;
        }
        *windows += 1;
        let tail = named.iter().rev().take(n.min(named.len()).saturating_sub(1)).take_while(|&&id| new(id, *windows)).count();
        let start = named.len() - tail;
        for (&r, &id) in runs.iter().zip(&ids).filter(|&(_, &id)| met[id as usize] != *windows) {
            at[id as usize].push(array.len());
            array.push(r);
            named.push(id);
        }
        start
    }
}

/// Sections 0x70 and 0x78, and words 2 and 3 of each gate's records.
struct GatePool {
    points: Vec<[f32; 3]>,
    /// One entry per door, then a run per other set of doors.
    list: Vec<u32>,
    words: Vec<[u32; 2]>,
}

impl GatePool {
    fn new(spec: &TomeSpec) -> Self {
        let mut points = Vec::new();
        let mut list: Vec<u32> = (0..spec.doors.len() as u32).collect();
        let mut boxes = HashMap::new();
        let mut sets: HashMap<&[u32], u32> = HashMap::new();
        let words = spec
            .gates
            .iter()
            .map(|g| {
                let set = match g.doors[..] {
                    [d] => d,
                    _ => *sets.entry(&g.doors).or_insert_with(|| {
                        list.extend(&g.doors);
                        (list.len() - g.doors.len()) as u32
                    }),
                };
                let bits = [g.aabb.min, g.aabb.max].map(|p| p.map(f32::to_bits));
                let at = *boxes.entry(bits).or_insert_with(|| {
                    points.extend([g.aabb.min, g.aabb.max]);
                    points.len() as u32 - 2
                });
                [set << 12 | g.doors.len() as u32, at << 12 | 2]
            })
            .collect();
        Self { points, list, words }
    }
}

/// A tile's clusters: the connected components of its cells over its own faces other than gates, numbered from `first` in order of
/// their lowest cell.
struct Clusters {
    /// Global cluster of each cell.
    of: Vec<u32>,
    first: u32,
    count: u32,
}

impl Clusters {
    fn new(tile: &TileSpec, tile_index: u32, first: u32) -> Self {
        let n = tile.cells.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        for (i, c) in tile.cells.iter().enumerate() {
            for f in &c.faces {
                if let Some(nb) = f.neighbour.filter(|nb| nb.tile == tile_index && f.gate.is_none()) {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, usize::from(nb.cell)));
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
        let mut number = vec![u32::MAX; n];
        let mut of = Vec::with_capacity(n);
        let mut count = 0;
        for i in 0..n {
            let r = root(&mut parent, i);
            if number[r] == u32::MAX {
                number[r] = first + count;
                count += 1;
            }
            of.push(number[r]);
        }
        Self { of, first, count }
    }

    /// Section 0x80 words for these clusters: the cluster's `(start, count)` in `portals` (indexed by global
    /// cluster), and the union of its cell boxes quantised over the tome box `tome`, packed like a node's bounds.
    fn records(&self, tile: &TileSpec, tome: Aabb, portals: &[(u32, u32)]) -> Vec<u32> {
        let mut boxes = vec![([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]); self.count as usize];
        for (c, &k) in tile.cells.iter().zip(&self.of) {
            let b = &mut boxes[(k - self.first) as usize];
            for a in 0..3 {
                b.0[a] = b.0[a].min(c.min[a]);
                b.1[a] = b.1[a].max(c.max[a]);
            }
        }
        let (lo, hi) = (tome.min, tome.max);
        boxes
            .iter()
            .zip(&portals[self.first as usize..])
            .flat_map(|((mn, mx), &(start, count))| {
                let q = |a: usize| (u32::from(q_floor(mn[a], lo[a], hi[a])), u32::from(q_ceil(mx[a], lo[a], hi[a])));
                let (x, y, z) = (q(0), q(1), q(2));
                [start, count, y.0 | x.0 << 16, x.1 | z.0 << 16, z.1 | y.1 << 16]
            })
            .collect()
    }
}

/// Which tile item a [`CellRef`] is in, whether its block is a coarse one, and [`GatePool::words`].
struct Links<'a> {
    item_of: &'a [u32],
    tiles: u32,
    gate_words: &'a [[u32; 2]],
}

/// What a leaf block has and a coarse one lacks, or a coarse block's node words (c, d).
enum Kind<'a> {
    Leaf { clusters: &'a Clusters, locator: &'a Flat<Option<u32>>, width: u32 },
    Coarse(&'a [(u32, u32)]),
}

fn encode_block(cells: &[CellSpec], region: Aabb, links: &Links, block_scale: f32, cell_runs: &[(u32, u32)], kind: Kind) -> Vec<u8> {
    let (lo, hi) = (region.min, region.max);
    let mut nodes = Vec::new();
    let mut records = Vec::new();
    for (i, (cell, &(first_run, target_count))) in cells.iter().zip(cell_runs).enumerate() {
        let (c, d) = match &kind {
            Kind::Leaf { clusters, .. } => (clusters.of[i], 0),
            Kind::Coarse(words) => words[i],
        };
        let q = |k: usize| {
            (
                q_floor(cell.min[k], lo[k], hi[k]),
                q_ceil(cell.max[k], lo[k], hi[k]),
            )
        };
        let (x, y, z) = (q(0), q(1), q(2));
        nodes.push(NodeRecord {
            first_record: U32::new((records.len() / 16) as u32),
            record_count: U32::new(cell.faces.len() as u32),
            first_run: U32::new(first_run),
            target_count: U32::new(target_count),
            c: U32::new(c),
            d: U32::new(d),
            bounds: [y.0, x.0, x.1, z.0, z.1, y.1].map(U16::new),
        });
        for f in &cell.faces {
            records.extend_from_slice(face_record(f, links, lo, hi).as_bytes());
        }
    }
    let mut table: Vec<u8> = nodes.iter().flat_map(|n| n.as_bytes().to_vec()).collect();
    pad16(&mut table);
    let rec_start = BLOCK_HEADER + table.len();
    let mut out = vec![0u8; BLOCK_HEADER];
    for k in 0..3 {
        put(&mut out, 4 * k, lo[k].to_bits());
        put(&mut out, 12 + 4 * k, hi[k].to_bits());
    }
    put(&mut out, 0x30, block_scale.to_bits());
    put(&mut out, 0x38, BLOCK_HEADER as u32);
    put(&mut out, 0x3C, rec_start as u32);
    let Kind::Leaf { clusters, locator, width } = kind else {
        put(&mut out, 0x2C, ((rec_start + records.len()) as u32) << 8);
        put(&mut out, 0x34, nodes.len() as u32);
        out.extend_from_slice(&table);
        out.extend_from_slice(&records);
        return out;
    };
    let a = rec_start + records.len();
    let region_a = locator.region_a();
    let region_b = locator.region_b();
    let leaves = BitArray {
        width,
        values: locator
            .leaves
            .iter()
            .map(|l| l.unwrap_or((1 << width) - 1))
            .collect(),
    }
    .encode();
    let palette_len = locator.palette_len;
    let b = a + region_a.len();
    let c = b + region_b.len();
    let len = c + leaves.len();

    put(
        &mut out,
        0x18,
        width | (2 * locator.codes.len() as u32) << 4,
    );
    put(&mut out, 0x1C, a as u32);
    put(&mut out, 0x20, c as u32);
    put(&mut out, 0x24, palette_len as u32);
    put(&mut out, 0x28, if palette_len == 0 { 0 } else { b as u32 });
    put(&mut out, 0x2C, (len as u32) << 8 | 1);
    put(
        &mut out,
        0x34,
        nodes.len() as u32 | clusters.count << 16,
    );
    for part in [&table, &records, &region_a, &region_b, &leaves] {
        out.extend_from_slice(part);
    }
    out
}

/// Word 0 names the neighbour's tile item, its own block's for faces inside a tile, with bit 26 for a coarse block.
fn face_record(f: &FaceSpec, links: &Links, lo: [f32; 3], hi: [f32; 3]) -> FaceRecord {
    if let (Some(g), Some(n)) = (f.gate, f.neighbour) {
        let [doors, points] = links.gate_words[g as usize];
        let w0 = 1 << 27 | u32::from(n.tile >= links.tiles) << 26 | links.item_of[n.tile as usize];
        return FaceRecord { words: [w0, u32::from(n.cell) << 16, doors, points].map(U32::new) };
    }
    let a = usize::from(f.axis);
    let face = u32::from(f.axis) * 2 + u32::from(f.side);
    let (w0, neighbour) = match f.neighbour {
        Some(n) => (face << 29 | u32::from(n.tile >= links.tiles) << 26 | links.item_of[n.tile as usize], u32::from(n.cell)),
        None => (face << 29 | 1 << 28 | 0x03FF_FFFF, 0),
    };
    let rect = |j: usize| {
        let k = (a + 1 + j) % 3;
        let (r0, r1) = f.rect[j];
        u32::from(q_floor(r0, lo[k], hi[k])) << 16 | u32::from(q_floor(r1, lo[k], hi[k]))
    };
    FaceRecord {
        words: [
            w0,
            neighbour << 16 | u32::from(q_floor(f.plane, lo[a], hi[a])),
            rect(0),
            rect(1),
        ]
        .map(U32::new),
    }
}

/// The face tree of one tome face: the locator sliced at the face, each leaf as `leaf` divides
/// it.
fn slice(
    tree: &LocatorTree,
    region: Aabb,
    axis: u8,
    high: bool,
    leaf: &dyn Fn(u32, Aabb) -> KdTree<Option<u32>>,
) -> KdTree<Option<u32>> {
    match tree {
        KdTree::Leaf(Some(c)) => leaf(*c, region),
        KdTree::Leaf(None) => KdTree::Leaf(None),
        KdTree::Split {
            axis: a, lo, hi, ..
        } if *a == axis => slice(if high { hi } else { lo }, region, axis, high, leaf),
        KdTree::Split {
            axis: a,
            pos,
            lo,
            hi,
        } => {
            let k = *a as usize;
            let (mut rl, mut rh) = (region, region);
            rl.max[k] = *pos;
            rh.min[k] = *pos;
            let (l, h) = (
                slice(lo, rl, axis, high, leaf),
                slice(hi, rh, axis, high, leaf),
            );
            match (&l, &h) {
                (KdTree::Leaf(x), KdTree::Leaf(y)) if x == y => l,
                _ => KdTree::Split {
                    axis: *a,
                    pos: *pos,
                    lo: Box::new(l),
                    hi: Box::new(h),
                },
            }
        }
    }
}

/// Leaf `c` over `region`, split at the edges of `cell` on the face plane's axes, closed outside.
fn clip(c: u32, cell: Aabb, region: Aabb, axis: u8) -> KdTree<Option<u32>> {
    let mut t = KdTree::Leaf(Some(c));
    for k in [(axis as usize + 1) % 3, (axis as usize + 2) % 3] {
        if cell.max[k] < region.max[k] && cell.max[k] > region.min[k] {
            t = KdTree::Split {
                axis: k as u8,
                pos: cell.max[k],
                lo: Box::new(t),
                hi: Box::new(KdTree::Leaf(None)),
            };
        }
        if cell.min[k] > region.min[k] && cell.min[k] < region.max[k] {
            t = KdTree::Split {
                axis: k as u8,
                pos: cell.min[k],
                lo: Box::new(KdTree::Leaf(None)),
                hi: Box::new(t),
            };
        }
    }
    t
}

/// Leaf `c` over `region`, split at the edges of `open` on the face plane's axes, closed outside.
fn opened(c: u32, open: &[Aabb], region: Aabb, axis: u8) -> KdTree<Option<u32>> {
    let axes = [(axis as usize + 1) % 3, (axis as usize + 2) % 3];
    let Some(i) = open.iter().position(|o| axes.iter().all(|&k| o.min[k] < region.max[k] && region.min[k] < o.max[k])) else {
        return KdTree::Leaf(None);
    };
    for k in [axes[1], axes[0]] {
        if let Some(pos) = [open[i].min[k], open[i].max[k]].into_iter().find(|&p| region.min[k] < p && p < region.max[k]) {
            let (mut lo, mut hi) = (region, region);
            lo.max[k] = pos;
            hi.min[k] = pos;
            return KdTree::Split {
                axis: k as u8,
                pos,
                lo: Box::new(opened(c, &open[i..], lo, axis)),
                hi: Box::new(opened(c, &open[i..], hi, axis)),
            };
        }
    }
    KdTree::Leaf(Some(c))
}

/// Largest cell index a 0xA8 face tree can name: leaves are at most 7 bits and all ones is the closed sentinel.
pub const MAX_FACE_CELL: u32 = 126;
/// Nodes a tile's locator may have. With more the game reads other cells than the ones named, or crashes; shipped tomes have up
/// to 44469.
pub const MAX_LOCATOR_NODES: usize = 1 << 16;

/// Section 0xA8: one record per leaf face on the tome box (`faces`, from [`boundary_faces`]). Boundary area behind a
/// cell above [`MAX_FACE_CELL`] is written closed, which only matters where a neighbouring tome looks in.
/// `base` is the file offset the section will be placed at. After each leaf's trees comes its map onto the coarse
/// blocks above it, from `lifts`: per leaf, their count and its cells' cells in them, nearest block first. Also
/// returns each leaf's 0xA4 words 1 to 3: the map's file offset, its bits per value and the count.
fn encode_face_trees(
    spec: &TomeSpec,
    leaf_items: &[(usize, usize)],
    faces: &[(usize, usize)],
    regions: &[Aabb],
    lifts: &[Option<(u32, Vec<u32>)>],
    base: usize,
) -> io::Result<(Vec<u8>, Vec<[u32; 3]>)> {
    let mut table = vec![0u8; (faces.len() * 20).next_multiple_of(16)];
    let mut data: Vec<u8> = Vec::new();
    let data_at = base + table.len();
    let mut lifted = Vec::with_capacity(leaf_items.len());
    for (&(leaf, tile), lift) in leaf_items.iter().zip(lifts) {
        for (i, &(item, f)) in faces.iter().enumerate().filter(|(_, f)| f.0 == leaf) {
          let (axis, high) = FACE_ORDER[f];
          let tile = &spec.tiles[tile];
          let region = regions[item];
          let side = u8::from(high);
          let leaf = |c: u32, at: Aabb| {
              let s = &tile.cells[c as usize];
              let whole = Aabb { min: s.min, max: s.max };
              let open: Vec<Aabb> = s
                  .faces
                  .iter()
                  .filter(|f| f.axis as usize == axis && f.side == side && f.neighbour.is_none())
                  .map(|f| {
                      let mut o = whole;
                      for (i, r) in f.rect.iter().enumerate() {
                          (o.min[(axis + 1 + i) % 3], o.max[(axis + 1 + i) % 3]) = *r;
                      }
                      o
                  })
                  .collect();
              if open.is_empty() {
                  KdTree::Leaf(None)
              } else if spec.hints.open_sides {
                  opened(c, &open, at, axis as u8)
              } else {
                  clip(c, whole, at, axis as u8)
              }
          };
          let tree = slice(&tile.locator, region, axis as u8, high, &leaf);
          if tree == KdTree::Leaf(None) {
              continue;
          }
          let flat = Flat::new(&tree, region)?;
          // the record's flags hold the leaf width in three bits, so cells above MAX_FACE_CELL read as closed here
          let cells = flat
              .leaves
              .iter()
              .flatten()
              .filter(|&&c| c <= MAX_FACE_CELL);
          let w = bit_length(cells.max().map_or(0, |m| m + 1));
          let internal = flat.codes.len() / 2;
          let leaves = BitArray {
              width: w,
              values: flat
                  .leaves
                  .iter()
                  .map(|l| l.filter(|&c| c <= MAX_FACE_CELL).unwrap_or((1 << w) - 1))
                  .collect(),
          }
          .encode();
          let (region_a, region_b) = (flat.region_a(), flat.region_b());
          let a = data_at + data.len();
          let c = a + region_a.len();
          let b = c + region_b.len();
          let rec = FaceTreeRecord {
              flags: U32::new((internal as u32) << 6 | 0x20 | w),
              codes: U32::new(a as u32),
              leaves: U32::new(b as u32),
              palette_len: U32::new(flat.palette_len as u32),
              palette: U32::new(if flat.palette_len == 0 { 0 } else { c as u32 }),
          };
          table[20 * i..20 * (i + 1)].copy_from_slice(rec.as_bytes());
          for part in [&region_a, &region_b, &leaves] {
              data.extend_from_slice(part);
          }
        }
        lifted.push(match lift {
            None => [0; 3],
            Some((w, values)) => {
                let z = bit_length(values.iter().copied().max().unwrap_or(0));
                let y = if z == 0 { 0 } else { (data_at + data.len()) as u32 };
                if z > 0 {
                    data.extend_from_slice(&BitArray { width: z, values: values.clone() }.encode());
                }
                [y, z, *w]
            }
        });
    }
    table.extend_from_slice(&data);
    Ok((table, lifted))
}

impl TomeSpec {
    /// A tome holding `targets` and nothing else yet: bounds are the target boxes rounded out to tiles of
    /// `tile_size`, as in vanilla interior tomes.
    pub fn for_targets(targets: Vec<Target>, tile_size: f32) -> Self {
        let mut aabb = Aabb {
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for t in &targets {
            for k in 0..3 {
                aabb.min[k] = aabb.min[k].min(t.aabb.min[k]);
                aabb.max[k] = aabb.max[k].max(t.aabb.max[k]);
            }
        }
        if targets.is_empty() {
            aabb = Aabb {
                min: [0.0; 3],
                max: [tile_size; 3],
            };
        }
        Self {
            aabb: Aabb {
                min: aabb.min.map(|v| (v / tile_size).floor() * tile_size),
                max: aabb.max.map(|v| (v / tile_size).ceil() * tile_size),
            },
            tile_size,
            settings: DEFAULT_SETTINGS.to_owned(),
            targets,
            tree: KdTree::Leaf(0),
            tiles: vec![TileSpec::default()],
            coarse: Vec::new(),
            doors: Vec::new(),
            gates: Vec::new(),
            hints: Hints::default(),
        }
    }

    /// What any tome, of any tile count, gives a rebuild: bounds, tile size, settings and targets. One tile with no
    /// cells, and the hints are the defaults.
    pub fn shell(t: &Tome) -> io::Result<Self> {
        let boxes = t.target_boxes()?;
        let ids = t.target_ids()?;
        let cull = t.target_cull_distances()?;
        Ok(Self {
            aabb: t.aabb(),
            tile_size: t.tile_size(),
            settings: t.settings().to_owned(),
            targets: (0..t.targets() as usize)
                .map(|i| Target {
                    aabb: boxes[i],
                    id: ids[i].get(),
                    cull_distance: cull[i],
                })
                .collect(),
            tree: KdTree::Leaf(0),
            tiles: vec![TileSpec::default()],
            coarse: Vec::new(),
            doors: Vec::new(),
            gates: Vec::new(),
            hints: Hints::default(),
        })
    }

    /// Decodes a one-tile tome with a block that has no plane BSP. Quantised values come back as
    /// the world positions they stand for, so `encode` of the result reproduces them. A gate face's plane and rectangle
    /// are the middle and the sides of its box across the box's thinnest axis.
    pub fn from_tome(t: &Tome) -> io::Result<Self> {
        let aabb = t.aabb();
        let blocks = t.blocks()?;
        let [block] = blocks.as_slice() else {
            return Err(invalid("expected exactly one block"));
        };
        if t.items() != 1 || block.flag != 1 || !block.bsp.is_empty() {
            return Err(invalid("expected one tile with a flag 1 block and no BSP"));
        }
        let (lo, hi) = (aabb.min, aabb.max);
        let runs = t.runs()?;
        let (list, points) = (t.gate_list()?, t.points()?);
        // by where the box is, so that the pool comes out in the same order
        let mut keys: Vec<(usize, Vec<u32>)> = Vec::new();
        for g in (0..block.record_count()).filter_map(|i| GateFace::from_words(block.record(i))) {
            let doors = list.get(g.doors.clone()).ok_or_else(|| invalid("gate record past the end of 0x78"))?;
            if g.points.len() != 2 || g.points.end > points.len() {
                return Err(invalid("gate record without a box in 0x70"));
            }
            keys.push((g.points.start, doors.iter().map(|d| d.get()).collect()));
        }
        keys.sort_unstable();
        keys.dedup();
        let gates: Vec<Gate> = keys
            .iter()
            .map(|(at, doors)| {
                let p = |i: usize| points[i].map(|v| v.get());
                Gate { doors: doors.clone(), aabb: Aabb { min: p(*at), max: p(at + 1) } }
            })
            .collect();
        let mut cells = Vec::with_capacity(block.nodes.len());
        for (i, node) in block.nodes.iter().enumerate() {
            let q = node.xyz();
            let mut faces = Vec::new();
            for r in node.first_record..node.first_record + node.record_count {
                let w = block.record(r as usize);
                if let Some(g) = GateFace::from_words(w) {
                    let doors: Vec<u32> = list[g.doors].iter().map(|d| d.get()).collect();
                    let gate = keys.binary_search(&(g.points.start, doors)).expect("every gate record is in it");
                    let b = gates[gate].aabb;
                    let a = (0..3).min_by(|&j, &k| (b.max[j] - b.min[j]).total_cmp(&(b.max[k] - b.min[k]))).unwrap();
                    let nb = block.nodes.get(usize::from(g.neighbour)).ok_or_else(|| invalid("gate to no cell"))?;
                    let mid = |n: &crate::Node| u32::from(n.xyz()[a].0) + u32::from(n.xyz()[a].1);
                    faces.push(FaceSpec {
                        axis: a as u8,
                        side: u8::from(mid(nb) > mid(node)),
                        neighbour: Some(CellRef { tile: 0, cell: g.neighbour }),
                        plane: b.center()[a],
                        rect: [1, 2].map(|j| (b.min[(a + j) % 3], b.max[(a + j) % 3])),
                        gate: Some(gate as u32),
                    });
                    continue;
                }
                let f = Face::from_words(w).ok_or_else(|| invalid(format!("cell {i}: record is not a face")))?;
                let a = usize::from(f.axis);
                let rect = |j: usize| {
                    let k = (a + 1 + j) % 3;
                    let (r0, r1) = f.rect[j];
                    (dequantise(r0, lo[k], hi[k]), dequantise(r1, lo[k], hi[k]))
                };
                faces.push(FaceSpec {
                    axis: f.axis,
                    side: f.side,
                    neighbour: (!f.boundary).then_some(CellRef {
                        tile: 0,
                        cell: f.neighbour,
                    }),
                    plane: dequantise(f.plane, lo[a], hi[a]),
                    rect: [rect(0), rect(1)],
                    gate: None,
                });
            }
            cells.push(CellSpec {
                min: std::array::from_fn(|k| dequantise(q[k].0, lo[k], hi[k])),
                max: std::array::from_fn(|k| dequantise(q[k].1, lo[k], hi[k])),
                faces,
                targets: match &runs {
                    Some(r) => r.cell_targets(node)?,
                    None => Vec::new(),
                },
            });
        }
        let tree = block
            .tree()?
            .ok_or_else(|| invalid("block has no point-location tree"))?;
        let prefix = tree.shape.internal_prefix();
        let locator = decode_locator(&tree, &prefix, 0, block.aabb);
        Ok(Self {
            tiles: vec![TileSpec {
                cells,
                locator,
                block_scale: f32::from_bits(block.header[6]),
            }],
            doors: t.gate_ids()?.iter().map(|d| d.get() & !GATE_ID).collect(),
            gates,
            hints: Hints { runs_hi: t.word(0x54) >> 10, ..Hints::default() },
            ..Self::shell(t)?
        })
    }
}

pub(crate) fn decode_locator(tree: &crate::BlockTree, prefix: &[u32], i: usize, r: Aabb) -> LocatorTree {
    let axis = tree.shape.code(i);
    if axis == LEAF {
        return KdTree::Leaf(match tree.classify(tree.leaves[i - prefix[i] as usize]) {
            LeafValue::Cell(c) => Some(c),
            LeafValue::Solid | LeafValue::Bsp(_) => None,
        });
    }
    let a = usize::from(axis);
    let pos = palette_split(tree.palette)(i, a, &r);
    let child = 2 * prefix[i] as usize + 1;
    let (mut l, mut h) = (r, r);
    l.max[a] = pos;
    h.min[a] = pos;
    KdTree::Split {
        axis,
        pos,
        lo: Box::new(decode_locator(tree, prefix, child, l)),
        hi: Box::new(decode_locator(tree, prefix, child + 1, h)),
    }
}

#[cfg(test)]
mod tests {
    use super::Packer;

    #[test]
    fn place_never_reuses_a_window_with_a_repeated_run() {
        let (a, b, c) = ((0, 1), (5, 1), (9, 1));
        let mut p = Packer::default();
        for r in [a, a, b] {
            let id = p.number(r);
            p.at[id as usize].push(p.array.len());
            p.array.push(r);
            p.named.push(id);
        }
        let at = p.place(&[a, b, c]);
        let mut got = p.array[at..at + 3].to_vec();
        got.sort_unstable();
        assert_eq!(got, vec![a, b, c]);
    }
}
