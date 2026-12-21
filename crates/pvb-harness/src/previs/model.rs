// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tome as the runtime's portal query reads it.

use std::collections::HashMap;
use uvd::{Aabb, LeafValue, Tome};

#[derive(Clone)]
pub struct Item {
    pub region: Aabb,
    /// Split axis, None for a leaf.
    pub axis: Option<usize>,
    pub split: f32,
    /// Low and high child items.
    pub children: [usize; 2],
    pub block: Option<usize>,
    /// Section 0x9C, the LOD distance scale.
    pub lod: f32,
}

#[derive(Clone)]
pub struct Cell {
    /// Quantised box over the block, (min, max) per axis.
    pub q: [(u16, u16); 3],
    pub records: std::ops::Range<usize>,
    pub targets: Vec<u32>,
}

#[derive(Clone)]
pub struct Block {
    pub item: usize,
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// World units per quantum.
    pub s: [f32; 3],
    /// f32@B+0x30.
    pub grow: f32,
    pub cells: Vec<Cell>,
    pub records: Vec<[u32; 4]>,
    /// Faces (bit `FACE_ORDER` index) whose bit-28 records reach the boundary accumulator.
    pub mask: u8,
    /// Cells holding a point, bounds inclusive (1422a2330's start set).
    locator: Option<BlockLocator>,
}

#[derive(Clone)]
struct BlockLocator {
    codes: Vec<u8>,
    prefix: Vec<u32>,
    palette: Vec<f32>,
    leaves: Vec<LeafValue>,
    planes: Vec<([f32; 3], f32)>,
    /// (plane, left, right, flags) of the BSP.
    bsp: Vec<(u16, u16, u16, u16)>,
}

#[derive(Clone)]
pub struct Target {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// Section 0x48 squared distance window, culled outside [min, max).
    pub dist2: (f32, f32),
    pub id: u32,
}

/// One leaf of a boundary face's 0xA8 tree: its region and the cell behind it, None where solid.
pub type FaceLeaf = (Aabb, Option<u32>);

/// A boundary leaf's map onto the LOD blocks above it (0xA4 words 1-3 and the 0xA8 blob, DECODE-2 sections 3-4).
#[derive(Clone)]
pub struct Lift {
    /// Ancestor items with a block, nearest first.
    pub anc: Vec<usize>,
    /// Per cell of the leaf's block, its cell in each of `anc`'s blocks.
    pub cells: Vec<Vec<u32>>,
}

pub struct Model {
    pub aabb: Aabb,
    pub items: Vec<Item>,
    pub blocks: Vec<Block>,
    pub targets: Vec<Target>,
    /// Section 0x70 points.
    pub points: Vec<[f32; 3]>,
    /// Section 0xA8 per (leaf item, face), None for a record without a tree.
    pub faces: HashMap<(usize, usize), Option<Vec<FaceLeaf>>>,
    /// Per boundary leaf item with LOD blocks above it.
    pub lifts: HashMap<usize, Lift>,
    /// Section 0x6C gate ids, `0xFE000000 | door form ID & 0xFFFFFF`.
    pub gates: Vec<u32>,
    /// Section 0x78: indices into `gates`, ranged over by gate records' word 2.
    pub gate_list: Vec<u32>,
}

/// 0xA4 words 1-3 per leaf tile (leaf order): the blob offset, its bits per value and the level count.
fn lifts(t: &Tome, data: &[u8], items: &[Item], blocks: &[Block]) -> HashMap<usize, Lift> {
    let mut parent = vec![usize::MAX; items.len()];
    for (i, it) in items.iter().enumerate() {
        if it.axis.is_some() {
            for c in it.children {
                parent[c] = i;
            }
        }
    }
    let a4: Vec<u32> = t
        .section(0xA4)
        .unwrap_or_default()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_le_bytes(*b))
        .collect();
    let leaves = (0..items.len()).filter(|&i| items[i].axis.is_none());
    let mut out = HashMap::new();
    for (n, leaf) in leaves.enumerate() {
        let Some(&[_, y, z, w]) = a4.get(4 * n..4 * n + 4).map(|s| <&[u32; 4]>::try_from(s).expect("4 words")) else { break };
        if w == 0 {
            continue;
        }
        let Some(bi) = items[leaf].block else { continue };
        let mut anc = Vec::new();
        let mut a = parent[leaf];
        while a != usize::MAX {
            if items[a].block.is_some() {
                anc.push(a);
            }
            a = parent[a];
        }
        if anc.len() != w as usize {
            continue;
        }
        let (w, z) = (w as usize, z as usize);
        let cells = (0..blocks[bi].cells.len())
            .map(|i| {
                (0..w)
                    .map(|j| {
                        let bit = z * (w * i + j);
                        (0..z).fold(0u32, |v, k| {
                            let p = bit + k;
                            let byte = data.get(y as usize + p / 8).copied().unwrap_or(0);
                            v | ((byte >> (p % 8) & 1) as u32) << k
                        })
                    })
                    .collect()
            })
            .collect();
        out.insert(leaf, Lift { anc, cells });
    }
    out
}

fn f32s(sec: Option<&[u8]>) -> Vec<f32> {
    sec.unwrap_or_default().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

impl Model {
    pub fn load(data: &[u8]) -> Result<Self, String> {
        let t = Tome::parse(data).map_err(|e| e.to_string())?;
        let (shape, splits) = t.tile_tree().ok_or("tile tree missing")?;
        let regions = t.tile_regions().ok_or("tile tree missing")?;
        let prefix = shape.internal_prefix();
        let lod = f32s(t.section(0x9C));
        let mut items: Vec<Item> = (0..shape.len())
            .map(|i| {
                let code = shape.code(i) as usize;
                let axis = (code < 3).then_some(code);
                let r = regions[i];
                Item {
                    region: r,
                    axis,
                    split: axis.map_or(0.0, |a| splits.get(i).map_or((r.min[a] + r.max[a]) / 2.0, |v| v.get())),
                    children: [2 * prefix[i] as usize + 1, 2 * prefix[i] as usize + 2],
                    block: None,
                    lod: lod.get(i).copied().unwrap_or(-1.0),
                }
            })
            .collect();
        let runs = t.runs().map_err(|e| e.to_string())?;
        let mut blocks = Vec::new();
        for b in t.blocks().map_err(|e| e.to_string())? {
            let lo = b.aabb.min;
            let hi = b.aabb.max;
            let s = std::array::from_fn(|k| (hi[k] - lo[k]) * (1.0 / 65535.0));
            let cells = b
                .nodes
                .iter()
                .map(|n| {
                    let targets = match &runs {
                        Some(r) => r
                            .cell_runs(n)
                            .map_err(|e| e.to_string())?
                            .iter()
                            .flat_map(|run| run.targets(r.targets))
                            .collect(),
                        None => Vec::new(),
                    };
                    let first = n.first_record as usize;
                    Ok(Cell { q: n.xyz(), records: first..first + n.record_count as usize, targets })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let locator = b.tree().map_err(|e| e.to_string())?.map(|tree| BlockLocator {
                codes: (0..tree.shape.len()).map(|i| tree.shape.code(i)).collect(),
                prefix: tree.shape.internal_prefix(),
                palette: tree.palette.iter().map(|v| v.get()).collect(),
                leaves: tree.leaves.iter().map(|&v| tree.classify(v)).collect(),
                planes: b.planes.iter().map(|p| (p.normal.map(|v| v.get()), p.d.get())).collect(),
                bsp: b.bsp.iter().map(|n| (n.plane.get(), n.left.get(), n.right.get(), n.flags.get())).collect(),
            });
            let item = b.index;
            items[item].block = Some(blocks.len());
            blocks.push(Block {
                item,
                lo,
                hi,
                s,
                grow: f32::from_bits(b.header[6]),
                cells,
                records: (0..b.record_count()).map(|i| b.record(i)).collect(),
                mask: 0x3F,
                locator,
            });
        }
        let boxes = t.target_boxes().map_err(|e| e.to_string())?;
        let ids = t.target_ids().map_err(|e| e.to_string())?;
        let windows = f32s(t.section(0x48));
        let targets = boxes
            .iter()
            .enumerate()
            .map(|(i, b)| Target {
                lo: b.min,
                hi: b.max,
                dist2: if windows.len() >= 8 * (i + 1) {
                    (windows[8 * i + 3], windows[8 * i + 7])
                } else {
                    (0.0, f32::MAX)
                },
                id: ids.get(i).map_or(0, |v| v.get()),
            })
            .collect();
        let points = f32s(t.section(0x70)).as_chunks::<3>().0.to_vec();
        let faces = t
            .face_trees()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|f| {
                let leaves = f.tree.as_ref().map(|d| {
                    let none = d.sentinel();
                    d.leaf_regions(f.region)
                        .into_iter()
                        .zip(&d.leaves)
                        .map(|(r, &v)| (r, (v != none).then_some(v)))
                        .collect()
                });
                ((f.tile, f.face), leaves)
            })
            .collect();
        let lifts = lifts(&t, data, &items, &blocks);
        let u32s = |slot| -> Vec<u32> {
            t.section(slot).unwrap_or_default().as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
        };
        let mut gates = u32s(0x6C);
        gates.truncate(t.word(0x68) as usize);
        let gate_list = u32s(0x78);
        Ok(Self { aabb: t.aabb(), items, blocks, targets, points, faces, lifts, gates, gate_list })
    }
}

impl Block {
    /// A collection's hole: one cell over the whole region, no records, no growth.
    pub fn empty(item: usize, r: Aabb) -> Self {
        Self {
            item,
            lo: r.min,
            hi: r.max,
            s: std::array::from_fn(|k| (r.max[k] - r.min[k]) * (1.0 / 65535.0)),
            grow: 0.0,
            cells: vec![Cell { q: [(0, 0xFFFF); 3], records: 0..0, targets: Vec::new() }],
            records: Vec::new(),
            mask: 0,
            locator: None,
        }
    }

    /// Every cell holding `p` with bounds inclusive, in tree order.
    pub fn cells_at(&self, p: [f32; 3]) -> Vec<u32> {
        let Some(l) = &self.locator else {
            return if self.cells.len() == 1 { vec![0] } else { Vec::new() };
        };
        let mut out = Vec::new();
        let mut stack = vec![(0usize, Aabb { min: self.lo, max: self.hi })];
        while let Some((i, r)) = stack.pop() {
            let code = l.codes[i] as usize;
            if code == 3 {
                let ord = i - l.prefix[i] as usize;
                let cell = match l.leaves[ord] {
                    LeafValue::Cell(c) => Some(c),
                    LeafValue::Solid => None,
                    LeafValue::Bsp(root) => l.bsp_cell(root, p),
                };
                if let Some(c) = cell.filter(|c| !out.contains(c)) {
                    out.push(c);
                }
                continue;
            }
            let s = l.palette.get(i).copied().unwrap_or((r.min[code] + r.max[code]) / 2.0);
            let child = 2 * l.prefix[i] as usize + 1;
            let (mut lo, mut hi) = (r, r);
            lo.max[code] = s;
            hi.min[code] = s;
            // high side pushed first so the low side comes out first
            if p[code] >= s {
                stack.push((child + 1, hi));
            }
            if p[code] <= s {
                stack.push((child, lo));
            }
        }
        out
    }
}

impl BlockLocator {
    fn bsp_cell(&self, root: u32, p: [f32; 3]) -> Option<u32> {
        let mut i = root as usize;
        for _ in 0..=self.bsp.len() {
            let (plane, left, right, flags) = *self.bsp.get(i)?;
            let (n, d) = *self.planes.get(plane as usize)?;
            let neg = n[0] * p[0] + n[1] * p[1] + n[2] * p[2] + d < 0.0;
            let (child, cell) = if neg { (left, flags & 0x4000 != 0) } else { (right, flags & 0x8000 != 0) };
            if cell {
                return Some(u32::from(child));
            }
            i = child as usize;
        }
        None
    }
}
