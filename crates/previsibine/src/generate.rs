// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tome from cells' references, terrain and assets: one interior cell, or the cells around an exterior cluster.

use std::io;
use std::time::{Duration, Instant};

use crate::asset::AssetSource;
use crate::cells::WBox;
use crate::csg::Csg;
use crate::previs::{Previs, Settings};
use crate::scene::{self, Mesh, Part, Placement, Tri};
use crate::targets;
use crate::voxel::Heightfield;

/// What a reference's base object is, as far as previs cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseKind {
    Static,
    StaticCollection,
    Furniture,
    Other,
}

#[derive(Debug, Clone)]
pub struct Reference {
    pub form_id: u32,
    pub kind: BaseKind,
    /// Model path below `meshes\`.
    pub model: String,
    pub placement: Placement,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: Option<[f32; 6]>,
}

impl Reference {
    pub fn occludes(&self) -> bool {
        let m = self.model.to_ascii_lowercase();
        matches!(self.kind, BaseKind::Static | BaseKind::StaticCollection)
            && !m.starts_with("effects\\")
            && !m.starts_with("marker")
    }
}

/// Exterior cell edge length.
pub const CELL_SIZE: f32 = 4096.0;
/// Terrain vertices along a cell edge.
pub const LAND_GRID: usize = 33;
/// How far outside an exterior region a target's box may reach.
pub const REGION_MARGIN: f32 = 32.0;

/// A cell's terrain.
pub struct Land {
    pub form_id: u32,
    /// World heights of the [`LAND_GRID`] square of vertices, x fastest.
    pub heights: Vec<f32>,
}

pub struct Cell<'a> {
    pub form_id: u32,
    /// File name of the plugin the cell's form id belongs to.
    pub plugin: &'a str,
    /// Exterior grid position.
    pub grid: Option<(i32, i32)>,
    pub land: Option<Land>,
    pub refs: &'a [Reference],
    /// Physics references (XPRI).
    pub physics: &'a [u32],
    /// Combined mesh hashes (XCRI).
    pub combined: &'a [u32],
}

pub struct Output {
    pub tome: Vec<u8>,
    pub spec: uvd::TomeSpec,
    pub previs: Previs,
    /// Wall time of each stage, in order.
    pub stages: Vec<(&'static str, Duration)>,
}

impl Cell<'_> {
    /// Tome id of the `n`th shape of the cell's combined meshes.
    pub fn combined_id(&self, n: u32) -> u32 {
        match self.grid {
            None => targets::combined_id(n),
            Some((x, y)) => 0xFD00_0000 | (x as u32 & 31) << 19 | (y as u32 & 31) << 14 | n,
        }
    }

    fn origin(&self) -> Option<[f32; 2]> {
        self.grid.map(|(x, y)| [x as f32 * CELL_SIZE, y as f32 * CELL_SIZE])
    }

    /// The terrain as world vertices, x fastest, and triangles over them.
    pub fn land_grid(&self) -> Option<(Vec<[f32; 3]>, Vec<[u16; 3]>)> {
        let (land, [ox, oy]) = (self.land.as_ref()?, self.origin()?);
        let step = CELL_SIZE / (LAND_GRID - 1) as f32;
        let vertices = (0..LAND_GRID * LAND_GRID)
            .map(|k| {
                let (i, j) = (k % LAND_GRID, k / LAND_GRID);
                [ox + i as f32 * step, oy + j as f32 * step, land.heights[k]]
            })
            .collect();
        let at = |i: usize, j: usize| (j * LAND_GRID + i) as u16;
        let mut triangles = Vec::with_capacity(2 * (LAND_GRID - 1) * (LAND_GRID - 1));
        for j in 0..LAND_GRID - 1 {
            for i in 0..LAND_GRID - 1 {
                triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        Some((vertices, triangles))
    }

    fn heightfield(&self) -> Option<Heightfield> {
        let (land, origin) = (self.land.as_ref()?, self.origin()?);
        Some(Heightfield { origin, step: CELL_SIZE / (LAND_GRID - 1) as f32, n: LAND_GRID, heights: land.heights.clone() })
    }

    fn land_mesh(&self) -> Option<Mesh> {
        let (v, t) = self.land_grid()?;
        let tris: Vec<Tri> = t.iter().map(|t| t.map(|i| v[usize::from(i)])).collect();
        let part = Part { triangles: tris.len(), tris: 0..tris.len(), ..Default::default() };
        Some(Mesh { tris, parts: vec![part] })
    }

    /// The terrain's target: the cell's square by the terrain's height range.
    fn land_target(&self) -> Option<uvd::Target> {
        let (land, [ox, oy]) = (self.land.as_ref()?, self.origin()?);
        let lo = land.heights.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = land.heights.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        Some(uvd::Target {
            aabb: uvd::Aabb { min: [ox, oy, lo], max: [ox + CELL_SIZE, oy + CELL_SIZE, hi] },
            id: land.form_id,
            cull_distance: None,
        })
    }
}

impl Land {
    /// Heights from a LAND record's VHGT: the offset and the [`LAND_GRID`] square of deltas, x fastest.
    pub fn from_vhgt(form_id: u32, offset: f32, deltas: &[i8]) -> Option<Self> {
        if deltas.len() != LAND_GRID * LAND_GRID {
            return None;
        }
        let mut heights = Vec::with_capacity(deltas.len());
        let mut row = offset;
        for d in deltas.chunks(LAND_GRID) {
            row += f32::from(d[0]);
            let mut v = row;
            heights.push(8.0 * v);
            for &x in &d[1..] {
                v += f32::from(x);
                heights.push(8.0 * v);
            }
        }
        Some(Self { form_id, heights })
    }
}

/// An exterior cluster's region: the 3x3 cells around `centre` in x and y.
pub fn cluster_region(centre: (i32, i32)) -> ([f32; 2], [f32; 2]) {
    let lo = [(centre.0 - 1) as f32 * CELL_SIZE, (centre.1 - 1) as f32 * CELL_SIZE];
    (lo, lo.map(|v| v + 3.0 * CELL_SIZE))
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// The cell's tome targets: its combined mesh shapes, then its physics references, then its terrain. `csgs` hold the
/// geometry of shared combined objects; a shape's box covers only its geometry inside `clip`.
pub fn targets(
    cell: &Cell,
    clip: Option<targets::Clip>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    meshes: &scene::Meshes,
    s: &Settings,
) -> io::Result<Vec<uvd::Target>> {
    let names: Vec<String> =
        cell.combined.iter().map(|&h| crate::precombine::oc_path(cell.plugin, cell.form_id, h)).collect();
    let nifs = src.read_all(&names);
    // a combined mesh the cell lists but no archive holds draws nothing, so it gets no target
    let nifs: Vec<&[u8]> = nifs.iter().filter_map(Option::as_deref).collect();
    let sources: Vec<targets::Source> = cell
        .refs
        .iter()
        .filter_map(|r| meshes.get(&r.model)?.as_ref().ok().map(|m| targets::Source { placement: r.placement, mesh: m }))
        .collect();
    let mut out = targets::combined(&nifs, &sources, csgs, clip).map_err(invalid)?;
    for t in &mut out {
        t.id = cell.combined_id(t.id & 0xFF_FFFF);
    }
    // a physics reference placed in another cell gets no target, so it is never culled
    for r in cell.physics.iter().filter_map(|&id| cell.refs.iter().find(|r| r.form_id == id)) {
        let id = r.form_id;
        out.push(targets::physics(&targets::PhysicsRef {
            form_id: r.form_id,
            placement: r.placement,
            obnd: r.obnd.ok_or_else(|| invalid(format!("physics reference {id:08x} has no object bounds")))?,
            furniture: r.kind == BaseKind::Furniture,
            mesh: meshes.get(&r.model).and_then(|m| m.as_ref().ok()),
        }));
    }
    for t in &mut out {
        if (0..3).all(|k| t.aabb.max[k] - t.aabb.min[k] < crate::previs::SMALL_EXTENT) {
            t.cull_distance = s.small_cull_distance;
        }
    }
    out.extend(cell.land_target());
    Ok(out)
}

/// Targets of `cells` for a tome over `region` (x and y), or of the one cell when there is none: everything of the
/// cells inside it, and what reaches within [`REGION_MARGIN`] of it from the cells around, all clipped to that.
pub fn scene_targets(
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    meshes: &scene::Meshes,
    s: &Settings,
) -> io::Result<Vec<uvd::Target>> {
    let clip = region.map(|(lo, hi)| (lo.map(|v| v - REGION_MARGIN), hi.map(|v| v + REGION_MARGIN)));
    let mut out = Vec::new();
    for c in cells {
        let mut ts = targets(c, clip, src, csgs, meshes, s)?;
        if let (Some((lo, hi)), Some([ox, oy])) = (clip, c.origin()) {
            let inside = (0..2).all(|k| [ox, oy][k] >= lo[k] && [ox, oy][k] + CELL_SIZE <= hi[k]);
            ts.retain(|t| {
                (inside || c.land.as_ref().is_none_or(|l| t.id != l.form_id))
                    && (0..2).all(|k| t.aabb.max[k] >= lo[k] && t.aabb.min[k] <= hi[k])
            });
            for t in &mut ts {
                for k in 0..2 {
                    t.aabb.min[k] = t.aabb.min[k].max(lo[k]);
                    t.aabb.max[k] = t.aabb.max[k].min(hi[k]);
                }
            }
        }
        out.extend(ts);
    }
    Ok(out)
}

/// The tome of `cells` over `region` (an exterior cluster's x and y, see [`cluster_region`]) or of the one interior
/// cell. `base`, when given, supplies targets, bounds and hints in place of derived ones.
pub fn tome(
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    s: &Settings,
    base: Option<uvd::TomeSpec>,
) -> io::Result<Output> {
    let mut stages = Vec::new();
    let mut t = Instant::now();
    let mut lap = |name, stages: &mut Vec<_>| {
        let now = Instant::now();
        stages.push((name, now - t));
        t = now;
    };
    let meshes = scene::load_meshes(cells.iter().flat_map(|c| c.refs).map(|r| r.model.as_str()), src, s.max_cut);
    lap("meshes", &mut stages);
    let base = match base {
        Some(b) => b,
        None => {
            let mut b = uvd::TomeSpec::for_targets(scene_targets(cells, region, src, csgs, &meshes, s)?, s.tile);
            if let Some((lo, hi)) = region {
                b.aabb.min[..2].copy_from_slice(&lo);
                b.aabb.max[..2].copy_from_slice(&hi);
            }
            b
        }
    };
    lap("targets", &mut stages);
    let lands: Vec<Mesh> = cells.iter().filter_map(Cell::land_mesh).collect();
    let flat = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
    let occluders: Vec<_> = cells
        .iter()
        .flat_map(|c| c.refs)
        .filter(|r| r.occludes())
        .filter_map(|r| meshes.get(&r.model)?.as_ref().ok().map(|m| (r.placement, m)))
        .chain(lands.iter().map(|m| (flat, m)))
        .collect();
    let boxes: Vec<WBox> = base.targets.iter().map(|t| WBox { min: t.aabb.min, max: t.aabb.max }).collect();
    let region = WBox { min: base.aabb.min, max: base.aabb.max };
    let ground: Vec<Heightfield> = cells.iter().filter_map(Cell::heightfield).collect();
    let pv = Previs::build(&occluders, &boxes, region, &ground, s);
    stages.extend(pv.stages.iter().copied());
    t = Instant::now();
    let mut spec = pv.tome_spec(base);
    if let Some(v) = s.block_scale {
        for t in &mut spec.tiles {
            t.block_scale = v;
        }
    }
    let tome = uvd::encode(&spec)?;
    stages.push(("encode", t.elapsed()));
    Ok(Output { tome, spec, previs: pv, stages })
}
