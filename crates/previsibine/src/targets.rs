// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The objects a tome lists: the shapes of a cell's combined meshes and its physics references (XPRI).

use std::collections::HashMap;

use nifly::extra_data::BsPackedCombinedSharedGeomDataExtra;
use nifly::prelude::*;
use rayon::prelude::*;

use crate::scene::{Mesh, Placement};

/// Id of the `n`th shape of a cell's combined meshes.
pub fn combined_id(n: u32) -> u32 {
    0xFD00_0000 | n
}

/// A reference whose model went into a combined mesh.
pub struct Source<'a> {
    pub placement: Placement,
    pub mesh: &'a Mesh,
}

/// A reference the tome lists by its FormID.
pub struct PhysicsRef<'a> {
    pub form_id: u32,
    pub placement: Placement,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: [f32; 6],
    /// Furniture is bounded by its model's triangles, everything else by its object bounds.
    pub furniture: bool,
    pub mesh: Option<&'a Mesh>,
}

#[derive(Clone, Copy)]
struct Bounds([f32; 3], [f32; 3]);

impl Bounds {
    const EMPTY: Self = Self([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);

    fn add(&mut self, p: [f32; 3]) {
        for k in 0..3 {
            self.0[k] = self.0[k].min(p[k]);
            self.1[k] = self.1[k].max(p[k]);
        }
    }

    fn is_empty(&self) -> bool {
        self.0[0] > self.1[0]
    }

    fn target(self, id: u32) -> uvd::Target {
        uvd::Target { aabb: uvd::Aabb { min: self.0, max: self.1 }, id }
    }
}

/// Positions are matched to 1/20 unit; sources are bucketed by whole units.
const MATCH: f32 = 0.05;

fn bucket(p: [f32; 3]) -> [i32; 3] {
    p.map(|v| v.floor() as i32)
}

/// Targets for the shapes of a cell's combined meshes, numbered across `nifs` in the order given (the cell's
/// XCRI order, which is file name order) and block order within each. A shape's box is its objects' geometry,
/// found among `sources` by instance position, vertex and triangle counts; an instance with no such geometry
/// counts as the box of its bounding sphere.
pub fn combined(nifs: &[&[u8]], sources: &[Source]) -> nifly::NifResult<Vec<uvd::Target>> {
    let mut by_pos: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
    for (i, s) in sources.iter().enumerate() {
        by_pos.entry(bucket(s.placement.pos)).or_default().push(i);
    }
    let near = |t: [f32; 3]| {
        let mut keys: Vec<[i32; 3]> = (0..8)
            .map(|c| std::array::from_fn(|k| (t[k] + if c >> k & 1 == 0 { -MATCH } else { MATCH }).floor() as i32))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        keys.into_iter()
            .flat_map(|k| by_pos.get(&k).into_iter().flatten().copied())
            .filter(move |&i| (0..3).all(|k| (sources[i].placement.pos[k] - t[k]).abs() < MATCH))
            .flat_map(|i| &sources[i].mesh.parts)
    };
    let per_file: Vec<Vec<Bounds>> = nifs
        .par_iter()
        .map(|bytes| {
            let nif = NifFile::load(*bytes, None)?;
            Ok(nif.blocks_of::<BsPackedCombinedSharedGeomDataExtra>().views().map(|extra| shape_bounds(&extra, &near)).collect())
        })
        .collect::<nifly::NifResult<_>>()?;
    Ok(per_file
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, b)| !b.is_empty())
        .map(|(n, b)| b.target(combined_id(n as u32)))
        .collect())
}

fn shape_bounds<'a, I: Iterator<Item = &'a crate::scene::Part>>(
    extra: &BsPackedCombinedSharedGeomDataExtra,
    near: &impl Fn([f32; 3]) -> I,
) -> Bounds {
    let mut b = Bounds::EMPTY;
    for obj in extra.objects() {
        let tris: usize = obj.lods.iter().map(|l| l.count as usize).sum();
        for inst in &obj.instances {
            let tr = inst.transform.translation;
            let t = [tr.x, tr.y, tr.z];
            let rows = inst.transform.rotation.rows.map(|v| [v.x, v.y, v.z]);
            let sc = inst.transform.scale;
            let place =
                |v: &[f32; 3]| -> [f32; 3] { std::array::from_fn(|r| (0..3).map(|c| rows[r][c] * v[c]).sum::<f32>() * sc + t[r]) };
            let c = inst.bounds.center;
            let centre = [c.x, c.y, c.z];
            let placed = |vs: &[[f32; 3]]| {
                let mut pb = Bounds::EMPTY;
                vs.iter().for_each(|v| pb.add(place(v)));
                pb
            };
            let best = near(t)
                .filter(|p| p.vertices.len() == obj.vertex_count as usize && p.triangles == tris)
                .map(|p| {
                    let pb = placed(&p.vertices);
                    let d: f32 = (0..3).map(|k| ((pb.0[k] + pb.1[k]) / 2.0 - centre[k]).powi(2)).sum();
                    (d, pb)
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match best {
                Some((_, pb)) => {
                    b.add(pb.0);
                    b.add(pb.1);
                }
                None => {
                    let r = inst.bounds.radius;
                    b.add(centre.map(|v| v - r));
                    b.add(centre.map(|v| v + r));
                }
            }
        }
    }
    b
}

/// Target for a physics reference.
pub fn physics(r: &PhysicsRef) -> uvd::Target {
    let m = r.placement.matrix();
    let mut b = Bounds::EMPTY;
    match r.mesh.filter(|_| r.furniture) {
        Some(mesh) => mesh.tris.iter().flatten().for_each(|v| b.add(r.placement.apply(&m, *v))),
        None => {
            for c in 0..8 {
                let v = std::array::from_fn(|k| r.obnd[k + if c >> k & 1 == 0 { 0 } else { 3 }]);
                b.add(r.placement.apply(&m, v));
            }
        }
    }
    b.target(r.form_id)
}
