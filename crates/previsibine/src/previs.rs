// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One cell's visibility structure from its occluders and targets.

use rayon::prelude::*;

use crate::cells::{Partition, Portal, SolidSum, VBox, WBox};
use crate::scene::{self, Mesh, Placement};
use crate::voxel::Grid;

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Voxel edge, the smallest hole that stays open.
    pub voxel: f32,
    /// Fraction of a voxel face the triangles inside it must cover, along some axis, for it to be solid. Lattices such
    /// as bars stay open.
    pub min_cover: f32,
    /// Occluders whose second-largest extent is below this are ignored, unless closed (see `min_closed_occluder`).
    pub min_occluder: f32,
    /// Occluders smaller than `min_occluder` but with a second-largest extent of at least this are kept when no shape
    /// is see-through and no more than `max_open` of their projection is open ([`Mesh::open_share`]).
    pub min_closed_occluder: f32,
    pub max_open: f32,
    /// An alpha tested material whose diffuse texture has more than this share of its texels below the test reference
    /// is see-through, and its shapes neither occlude nor block oracle rays.
    pub max_cut: f32,
    /// Leave out shapes whose material is marked as no occluder.
    pub non_occluders: bool,
    /// The region is snapped outward to multiples of this.
    pub tile: f32,
    /// Solid voxels a cell may hold inside and still be left open.
    pub speck: u32,
    /// Openings between the same two cells on the same plane are merged into their bounding rect while they lie
    /// within this many voxels of each other; `None` keeps every opening apart.
    pub merge_gap: Option<usize>,
    /// Written to `f32@B+0x30`, which the runtime grows every portal by; `None` keeps the base tome's.
    pub block_scale: Option<f32>,
    /// Portals are grown by this on each side, within the two cells' shared boundary, to undo the voxels' thickening.
    pub portal_grow: f32,
    /// Cells with more portals than this are halved until none has. The game draws nothing from some views of tomes
    /// whose cells have hundreds of faces; vanilla's largest has 157.
    pub max_portals: usize,
    /// A target is listed in every open cell its box comes within this of.
    pub list_margin: f32,
    /// Free components of at most this many voxels enclosed in a cell at most two voxels thick are made solid before
    /// the cells are rebuilt; 0 keeps them.
    pub fill_holes: usize,
    /// Open cells a tome block may hold; the game hangs loading blocks of about 2050 or more. Cells at most two voxels
    /// thick that hold solid voxels are split apart while the total, after the portal count splits, stays within it.
    pub max_cells: usize,
}

impl Settings {
    /// Whether a part of an occluding mesh fills voxels.
    pub fn solid(&self, p: &scene::Part) -> bool {
        !p.see_through && !(self.non_occluders && p.non_occluder)
    }

    /// Whether `mesh` placed by `p` is solid enough to occlude.
    pub fn occludes(&self, p: &Placement, mesh: &Mesh) -> bool {
        mesh.bounds().is_some_and(|(lo, hi)| {
            let mut e: [f32; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) * p.scale);
            e.sort_by(f32::total_cmp);
            e[1] >= self.min_occluder || (e[1] >= self.min_closed_occluder
                    && !mesh.parts.iter().any(|p| p.see_through)
                    && mesh.open_share() <= self.max_open)
        })
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            voxel: 16.0,
            min_cover: 0.5,
            min_occluder: 128.0,
            min_closed_occluder: 128.0,
            max_open: 0.15,
            max_cut: 0.05,
            non_occluders: false,
            tile: 512.0,
            speck: 16,
            merge_gap: None,
            block_scale: Some(0.0),
            portal_grow: 8.0,
            max_portals: 128,
            list_margin: 16.0,
            fill_holes: 16,
            max_cells: 1900,
        }
    }
}

pub struct Previs {
    pub grid: Grid,
    pub partition: Partition,
    pub portals: Vec<Portal>,
    pub lists: Vec<Vec<u32>>,
    /// Wall time of each stage of [`Previs::build`], in order.
    pub stages: Vec<(&'static str, std::time::Duration)>,
    portal_grow: f32,
}

impl Previs {
    /// `region` is grown to whole tiles and must hold every target and occluder of interest.
    pub fn build(occluders: &[(Placement, &Mesh)], targets: &[WBox], region: WBox, s: &Settings) -> Self {
        let placed: Vec<(Placement, &Mesh)> = occluders
            .iter()
            .filter(|(p, m)| s.occludes(p, m))
            .copied()
            .collect();
        let mut stages = Vec::new();
        let mut t = std::time::Instant::now();
        let mut lap = |name: &'static str| {
            stages.push((name, t.elapsed()));
            t = std::time::Instant::now();
        };
        let tris = scene::world_tris(&placed, |p| s.solid(p));
        lap("triangles");
        let lo = region.min.map(|v| (v / s.tile).floor() * s.tile);
        let hi = region.max.map(|v| (v / s.tile).ceil() * s.tile);
        let open = |p: &Partition| p.cells.iter().filter(|c| !c.solid).count();
        // a tome is one block, so coarser voxels until the open cells fit
        let mut voxel = s.voxel;
        let (grid, partition, from) = loop {
            let coarser = voxel * 2.0 <= s.tile;
            let grid = Grid::new(lo, hi, voxel);
            grid.rasterise(&tris, s.min_cover);
            lap("rasterise");
            let mut sum = SolidSum::new(&grid);
            lap("sum");
            let mut partition = Partition::build(&sum, VBox { lo: [0; 3], hi: grid.dims }, s.speck);
            if s.fill_holes > 0 {
                for v in partition.small_holes(&grid, s.fill_holes) {
                    grid.set(v);
                }
                sum = SolidSum::new(&grid);
                partition = Partition::build(&sum, VBox { lo: [0; 3], hi: grid.dims }, s.speck);
            }
            lap("partition");
            let unrefined = partition;
            if coarser && open(&unrefined) > s.max_cells {
                voxel *= 2.0;
                continue;
            }
            let mut budget = s.max_cells;
            let (partition, from) = loop {
                let mut partition = unrefined.clone();
                partition.refine_thin(&grid, &sum, budget);
                let from = portals_capped(&grid, &mut partition, s);
                let over = open(&partition).saturating_sub(s.max_cells);
                if over == 0 || budget <= open(&unrefined) {
                    break (partition, from);
                }
                // halving adds about as many cells again, so aim a little under
                budget = budget.saturating_sub(over + over / 8 + 1);
            };
            lap("partition and portals");
            if coarser && open(&partition) > s.max_cells {
                voxel *= 2.0;
                continue;
            }
            break (grid, partition, from);
        };
        let portals: Vec<Portal> = from.into_iter().flatten().collect();
        let lists = partition.lists(&grid, targets, s.list_margin);
        lap("lists");
        Self { grid, partition, portals, lists, stages, portal_grow: s.portal_grow }
    }
}

/// Portals from each cell's high side, halving cells with more than `max_portals` until none has.
fn portals_capped(grid: &Grid, partition: &mut Partition, s: &Settings) -> Vec<Vec<Portal>> {
    // merging never joins portals of different low cells, so it is per list
    let from_cell = |partition: &Partition, c: usize| {
        let p = partition.portals_from(grid, c);
        match s.merge_gap {
            Some(gap) => merged(p, gap),
            None => p,
        }
    };
    let mut from: Vec<Vec<Portal>> =
        (0..partition.cells.len()).into_par_iter().map(|c| from_cell(partition, c)).collect();
    loop {
        let mut count = vec![0usize; partition.cells.len()];
        for p in from.iter().flatten() {
            count[p.cells[0]] += 1;
            count[p.cells[1]] += 1;
        }
        let before = partition.cells.len();
        let mut halved = vec![false; before];
        for c in 0..before {
            halved[c] = count[c] > s.max_portals && partition.halve(c);
        }
        if !halved.contains(&true) {
            return from;
        }
        // the halves, and cells with portals into a halved cell, get new portals
        let mut dirty = halved.clone();
        for (a, list) in from.iter().enumerate() {
            dirty[a] |= list.iter().any(|p| halved[p.cells[1]]);
        }
        dirty.resize(partition.cells.len(), true);
        from.resize(partition.cells.len(), Vec::new());
        let redo: Vec<usize> = (0..dirty.len()).filter(|&c| dirty[c]).collect();
        let fresh: Vec<Vec<Portal>> = redo.par_iter().map(|&c| from_cell(partition, c)).collect();
        for (c, list) in redo.into_iter().zip(fresh) {
            from[c] = list;
        }
    }
}

fn merged(portals: Vec<Portal>, gap: usize) -> Vec<Portal> {
    let mut by: std::collections::BTreeMap<([usize; 2], usize, usize), Vec<Portal>> = Default::default();
    for p in portals {
        by.entry((p.cells, p.axis, p.at)).or_default().push(p);
    }
    let near = |a: &Portal, b: &Portal| {
        (0..2).all(|i| a.lo[i].saturating_sub(b.hi[i]) <= gap && b.lo[i].saturating_sub(a.hi[i]) <= gap)
    };
    let mut out = Vec::new();
    for mut group in by.into_values() {
        let mut i = 0;
        while i < group.len() {
            match (i + 1..group.len()).find(|&j| near(&group[i], &group[j])) {
                Some(j) => {
                    let q = group.swap_remove(j);
                    let p = &mut group[i];
                    p.lo = std::array::from_fn(|k| p.lo[k].min(q.lo[k]));
                    p.hi = std::array::from_fn(|k| p.hi[k].max(q.hi[k]));
                    i = 0;
                }
                None => i += 1,
            }
        }
        out.extend(group);
    }
    out
}

impl Previs {
    /// The tome for this structure, one tile. `base` supplies targets (in list order), settings, hints and its first
    /// tile's block scale; its tiles are replaced.
    pub fn tome_spec(&self, mut base: uvd::TomeSpec) -> uvd::TomeSpec {
        use crate::cells::Node;
        let g = &self.grid;
        let cells = &self.partition.cells;
        // cells on the tome boundary first: 0xA8 face trees name cells in at most 7 bits
        let on_edge = |i: &usize| (0..3).any(|k| cells[*i].bounds.lo[k] == 0 || cells[*i].bounds.hi[k] == g.dims[k]);
        let (mut open, inner): (Vec<usize>, Vec<usize>) = (0..cells.len()).filter(|&i| !cells[i].solid).partition(on_edge);
        open.extend(inner);
        let mut index = vec![None; cells.len()];
        for (n, &i) in open.iter().enumerate() {
            index[i] = Some(n as u32);
        }
        let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
        let mut specs: Vec<uvd::CellSpec> = open
            .iter()
            .map(|&i| {
                let b = self.partition.world_box(g, i);
                uvd::CellSpec { min: b.min, max: b.max, faces: Vec::new(), targets: self.lists[i].clone() }
            })
            .collect();
        for p in &self.portals {
            let (Some(a), Some(b)) = (index[p.cells[0]], index[p.cells[1]]) else { continue };
            let k = p.axis;
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            let (ba, bb) = (&cells[open[a as usize]].bounds, &cells[open[b as usize]].bounds);
            let grown = |ax: usize, lo: usize, hi: usize| {
                let (slo, shi) = (w(ax, ba.lo[ax].max(bb.lo[ax])), w(ax, ba.hi[ax].min(bb.hi[ax])));
                ((w(ax, lo) - self.portal_grow).max(slo), (w(ax, hi) + self.portal_grow).min(shi))
            };
            let rect = [grown(u, p.lo[0], p.hi[0]), grown(v, p.lo[1], p.hi[1])];
            let plane = w(k, p.at);
            for (from, to, side) in [(a, b, 1u8), (b, a, 0u8)] {
                specs[from as usize].faces.push(uvd::FaceSpec {
                    axis: k as u8,
                    side,
                    neighbour: Some(uvd::CellRef { tile: 0, cell: to as u16 }),
                    plane,
                    rect,
                });
            }
        }
        for (ci, &i) in open.iter().enumerate() {
            let b = cells[i].bounds;
            for k in 0..3 {
                let (u, v) = ((k + 1) % 3, (k + 2) % 3);
                let rect = [(w(u, b.lo[u]), w(u, b.hi[u])), (w(v, b.lo[v]), w(v, b.hi[v]))];
                for (side, at, edge) in [(0u8, b.lo[k], 0), (1u8, b.hi[k], g.dims[k])] {
                    if at == edge {
                        specs[ci].faces.push(uvd::FaceSpec { axis: k as u8, side, neighbour: None, plane: w(k, at), rect });
                    }
                }
            }
        }
        fn locator(n: &Node, g: &Grid, index: &[Option<u32>]) -> uvd::LocatorTree {
            match n {
                Node::Leaf { cell } => uvd::KdTree::Leaf(index[*cell]),
                Node::Split { axis, at, children } => uvd::KdTree::Split {
                    axis: *axis as u8,
                    pos: g.origin[*axis] + *at as f32 * g.size,
                    lo: Box::new(locator(&children[0], g, index)),
                    hi: Box::new(locator(&children[1], g, index)),
                },
            }
        }
        base.aabb = uvd::Aabb {
            min: g.origin,
            max: std::array::from_fn(|k| g.origin[k] + g.dims[k] as f32 * g.size),
        };
        let block_scale = base.tiles.first().map_or(16.0, |t| t.block_scale);
        base.tree = uvd::KdTree::Leaf(0);
        base.tiles = vec![uvd::TileSpec { cells: specs, locator: locator(&self.partition.root, g, &index), block_scale }];
        base
    }
}
