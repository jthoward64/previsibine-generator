// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which step of [`crate::fine::build`] made each voxel solid or free, for [`crate::previs::Diagnostics::voxels`].

use std::io::Write;
use std::path::Path;

use rayon::prelude::*;

use crate::voxel::Grid;

/// The last step that changed a voxel.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cause {
    /// Free all along.
    None,
    /// Solid: covered enough, see [`Grid::rasterise`].
    Cover,
    /// Solid: in the layer behind a surface, see [`Grid::rasterise_thin`].
    Thin,
    /// Free: a gap opened, see [`crate::fine::Fine::gap`].
    Gap,
    /// Solid: past a wall beside such a gap.
    Past,
    /// Solid: outside the rooms, see [`crate::fine::Fine::back`].
    Back,
    /// Solid: under the terrain.
    Ground,
    /// Solid: see [`crate::fine::Fine::sealed`].
    Sealed,
    /// Solid: see [`Grid::fill_enclosed`].
    Enclosed,
    /// Solid: see [`crate::fine::Fine::crumb`].
    Crumb,
}

/// Solid as rasterised, after the gaps are opened, and at the end; the [`Cause`] is in the bits over them.
pub const RASTER: u8 = 1;
pub const GAPS: u8 = 2;
pub const SOLID: u8 = 4;
const CAUSE: u32 = 3;
/// The cell of a voxel in none.
pub const NO_CELL: u16 = u16::MAX;

impl Cause {
    const ALL: [Self; 10] = [Self::None, Self::Cover, Self::Thin, Self::Gap, Self::Past, Self::Back, Self::Ground, Self::Sealed, Self::Enclosed, Self::Crumb];

    /// That of a voxel's byte.
    pub fn of(byte: u8) -> Option<Self> {
        Self::ALL.get(usize::from(byte >> CAUSE)).copied()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cover => "cover",
            Self::Thin => "thin",
            Self::Gap => "gap",
            Self::Past => "past",
            Self::Back => "back",
            Self::Ground => "ground",
            Self::Sealed => "sealed",
            Self::Enclosed => "enclosed",
            Self::Crumb => "crumb",
        }
    }
}

/// A byte per voxel, x fastest.
pub(crate) struct Causes(Vec<u8>);

impl Causes {
    pub fn new(g: &Grid) -> Self {
        Self(vec![0; g.dims.iter().product()])
    }

    /// Takes what a step changed in `g`: to solid by `solid`, to free by `free`.
    pub fn step(&mut self, g: &Grid, solid: Cause, free: Cause) {
        self.0.par_iter_mut().enumerate().for_each(|(i, b)| {
            let now = g.get_index(i);
            if now != (*b & SOLID != 0) {
                *b = *b & (RASTER | GAPS) | u8::from(now) * SOLID | (if now { solid } else { free } as u8) << CAUSE;
            }
        });
    }

    /// Sets `bit` of the voxels solid now.
    pub fn mark(&mut self, bit: u8) {
        self.0.par_iter_mut().filter(|b| **b & SOLID != 0).for_each(|b| *b |= bit);
    }

    /// A line of the origin, voxel side and counts, the bytes, then the cell of each voxel in its tile as a u16.
    pub fn write(&self, f: &Path, g: &Grid, cell: impl Fn([usize; 3]) -> Option<u16> + Sync) -> std::io::Result<()> {
        let [nx, ny, _] = g.dims;
        let cells: Vec<u16> = (0..self.0.len()).into_par_iter().map(|i| cell([i % nx, i / nx % ny, i / nx / ny]).unwrap_or(NO_CELL).to_le()).collect();
        let mut f = std::fs::File::create(f)?;
        writeln!(f, "{} {} {} {} {} {} {}", g.origin[0], g.origin[1], g.origin[2], g.size, g.dims[0], g.dims[1], g.dims[2])?;
        f.write_all(&self.0)?;
        f.write_all(bytemuck::cast_slice(&cells))
    }
}
