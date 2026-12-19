// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One cell's visibility structure from its occluders and targets.

use crate::cells::{Partition, Portal, SolidSum, VBox, WBox};
use crate::scene::{self, Mesh, Placement};
use crate::voxel::Grid;

#[derive(Debug, Clone, Copy)]
pub struct Settings {
    /// Voxel edge, the smallest hole that stays open.
    pub voxel: f32,
    /// Growth of solid around each triangle.
    pub pad: f32,
    /// Occluders whose second-largest extent is below this are ignored.
    pub min_occluder: f32,
    /// The region is snapped outward to multiples of this.
    pub tile: f32,
    /// Solid voxels a cell may hold inside and still be left open.
    pub speck: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { voxel: 16.0, pad: 8.0, min_occluder: 128.0, tile: 512.0, speck: 16 }
    }
}

pub struct Previs {
    pub grid: Grid,
    pub partition: Partition,
    pub portals: Vec<Portal>,
    pub lists: Vec<Vec<u32>>,
}

impl Previs {
    /// `region` is grown to whole tiles and must hold every target and occluder of interest.
    pub fn build(occluders: &[(Placement, &Mesh)], targets: &[WBox], region: WBox, s: &Settings) -> Self {
        let placed: Vec<(Placement, &Mesh)> = occluders
            .iter()
            .filter(|(p, m)| {
                m.bounds().is_some_and(|(lo, hi)| {
                    let mut e: [f32; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) * p.scale);
                    e.sort_by(f32::total_cmp);
                    e[1] >= s.min_occluder
                })
            })
            .copied()
            .collect();
        let tris = scene::world_tris(&placed);
        let lo = region.min.map(|v| (v / s.tile).floor() * s.tile);
        let hi = region.max.map(|v| (v / s.tile).ceil() * s.tile);
        let grid = Grid::new(lo, hi, s.voxel);
        grid.rasterise(&tris, s.pad);
        let sum = SolidSum::new(&grid);
        let partition = Partition::build(&sum, VBox { lo: [0; 3], hi: grid.dims }, s.speck);
        let portals = partition.portals(&grid);
        let lists = partition.lists(&grid, targets);
        Self { grid, partition, portals, lists }
    }
}
