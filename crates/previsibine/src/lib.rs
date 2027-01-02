// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Precombine and previs generation for Fallout 4 cells: placed references and a file source in, tomes,
//! precombined meshes and record edits out.

/// Differs between builds of different source or dependencies of this crate.
pub const BUILD: &str = env!("PVB_BUILD");

pub mod asset;
pub mod at_once;
pub mod causes;
pub mod cdx;
pub mod cells;
pub mod coarse;
pub mod compound;
pub mod csg;
pub mod failure;
pub mod fine;
pub mod gates;
pub mod generate;
pub mod gpu;
pub mod havok;
pub mod job;
pub mod keys;
pub mod knit;
pub mod layout;
pub mod meld;
pub mod material;
pub mod nifraw;
pub mod options;
pub mod paths;
pub mod precombine;
pub mod previs;
pub mod repair;
pub mod retarget;
pub mod reuse;
pub mod scene;
pub mod shader;
pub mod sight;
pub mod targets;
pub mod threads;
pub mod unions;
pub mod voxel;
