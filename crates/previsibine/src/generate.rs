// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A cell's tome from its references and assets.

use std::io;
use std::time::{Duration, Instant};

use crate::asset::AssetSource;
use crate::cells::WBox;
use crate::previs::{Previs, Settings};
use crate::scene::{self, Placement};
use crate::targets;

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
    fn occludes(&self) -> bool {
        let m = self.model.to_ascii_lowercase();
        matches!(self.kind, BaseKind::Static | BaseKind::StaticCollection)
            && !m.starts_with("effects\\")
            && !m.starts_with("marker")
    }
}

pub struct Cell<'a> {
    pub form_id: u32,
    pub refs: &'a [Reference],
    /// Physics references (XPRI).
    pub physics: &'a [u32],
    /// Combined mesh hashes (XCRI).
    pub combined: &'a [u32],
}

pub struct Output {
    pub tome: Vec<u8>,
    pub spec: uvd::TomeSpec,
    /// Wall time of each stage, in order.
    pub stages: Vec<(&'static str, Duration)>,
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// The cell's tome targets: its combined mesh shapes, then its physics references.
pub fn targets(cell: &Cell, src: &dyn AssetSource, meshes: &scene::Meshes) -> io::Result<Vec<uvd::Target>> {
    let mut names: Vec<String> =
        cell.combined.iter().map(|h| format!("meshes\\precombined\\{:08x}_{h:08x}_oc.nif", cell.form_id)).collect();
    names.sort();
    let nifs = src.read_all(&names);
    // a combined mesh the cell lists but no archive holds draws nothing, so it gets no target
    let nifs: Vec<&[u8]> = nifs.iter().filter_map(Option::as_deref).collect();
    let sources: Vec<targets::Source> = cell
        .refs
        .iter()
        .filter_map(|r| meshes.get(&r.model)?.as_ref().ok().map(|m| targets::Source { placement: r.placement, mesh: m }))
        .collect();
    let mut out = targets::combined(&nifs, &sources).map_err(invalid)?;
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
    Ok(out)
}

/// The cell's tome. `base`, when given, supplies targets, bounds and hints in place of derived ones.
pub fn tome(cell: &Cell, src: &dyn AssetSource, s: &Settings, base: Option<uvd::TomeSpec>) -> io::Result<Output> {
    let mut stages = Vec::new();
    let mut t = Instant::now();
    let mut lap = |name, stages: &mut Vec<_>| {
        let now = Instant::now();
        stages.push((name, now - t));
        t = now;
    };
    let meshes = scene::load_meshes(cell.refs.iter().map(|r| r.model.as_str()), src, s.max_cut);
    lap("meshes", &mut stages);
    let base = match base {
        Some(b) => b,
        None => uvd::TomeSpec::for_targets(targets(cell, src, &meshes)?, s.tile),
    };
    lap("targets", &mut stages);
    let occluders: Vec<_> = cell
        .refs
        .iter()
        .filter(|r| r.occludes())
        .filter_map(|r| meshes.get(&r.model)?.as_ref().ok().map(|m| (r.placement, m)))
        .collect();
    let boxes: Vec<WBox> = base.targets.iter().map(|t| WBox { min: t.aabb.min, max: t.aabb.max }).collect();
    let region = WBox { min: base.aabb.min, max: base.aabb.max };
    // a tome is one block, so coarser voxels until the cells fit
    let mut s = *s;
    let pv = loop {
        let pv = Previs::build(&occluders, &boxes, region, &s);
        let open = pv.partition.cells.iter().filter(|c| !c.solid).count();
        if open <= s.max_cells || s.voxel >= s.tile {
            break pv;
        }
        s.voxel *= 2.0;
    };
    stages.extend(pv.stages.iter().copied());
    t = Instant::now();
    let mut spec = pv.tome_spec(base);
    if let Some(v) = s.block_scale {
        spec.hints.block_scale = v;
    }
    let tome = uvd::encode(&spec)?;
    stages.push(("encode", t.elapsed()));
    Ok(Output { tome, spec, stages })
}
