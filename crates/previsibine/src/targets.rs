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
        let small = (0..3).all(|k| self.1[k] - self.0[k] < SMALL_EXTENT);
        uvd::Target {
            aabb: uvd::Aabb { min: self.0, max: self.1 },
            id,
            cull_distance: small.then_some(SMALL_CULL_DISTANCE),
        }
    }
}

/// Targets narrower than this on every axis get [`SMALL_CULL_DISTANCE`], as the Creation Kit's tomes do.
const SMALL_EXTENT: f32 = 100.0;
const SMALL_CULL_DISTANCE: f32 = 4096.0;

/// Positions are matched to 1/20 unit; sources are bucketed by whole units.
const MATCH: f32 = 0.05;

fn bucket(p: [f32; 3]) -> [i32; 3] {
    p.map(|v| v.floor() as i32)
}

/// A placement of a combined mesh object.
pub struct Instance {
    /// World position of `v` is `rows * v * scale + pos`.
    pub rows: [[f32; 3]; 3],
    pub scale: f32,
    pub pos: [f32; 3],
    /// The source and its part whose geometry is placed, when found.
    pub part: Option<(usize, usize)>,
    /// The placed part's box, or else the box of the instance's bounding sphere.
    pub bounds: ([f32; 3], [f32; 3]),
}

impl Instance {
    pub fn place(&self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| (0..3).map(|c| self.rows[r][c] * v[c]).sum::<f32>() * self.scale + self.pos[r])
    }
}

/// Targets for the shapes of a cell's combined meshes, numbered across `nifs` in the order given (the cell's
/// XCRI order, which is file name order) and block order within each. A shape's box is its objects' geometry,
/// found among `sources` by instance position, vertex and triangle counts; an instance with no such geometry
/// counts as the box of its bounding sphere.
pub fn combined(nifs: &[&[u8]], sources: &[Source]) -> nifly::NifResult<Vec<uvd::Target>> {
    Ok(instances(nifs, sources)?
        .into_iter()
        .enumerate()
        .map(|(n, shape)| {
            let mut b = Bounds::EMPTY;
            for i in &shape {
                b.add(i.bounds.0);
                b.add(i.bounds.1);
            }
            (n, b)
        })
        .filter(|(_, b)| !b.is_empty())
        .map(|(n, b)| b.target(combined_id(n as u32)))
        .collect())
}

/// The instances of every shape of `nifs`, numbered as [`combined`] numbers targets, each matched to the part of
/// `sources` it places.
pub fn instances(nifs: &[&[u8]], sources: &[Source]) -> nifly::NifResult<Vec<Vec<Instance>>> {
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
            .flat_map(|i| sources[i].mesh.parts.iter().enumerate().map(move |(j, p)| (i, j, p)))
    };
    let per_file: Vec<Vec<Vec<Instance>>> = nifs
        .par_iter()
        .map(|bytes| {
            let nif = NifFile::load(*bytes, None)?;
            let extras = nif.blocks_of::<BsPackedCombinedSharedGeomDataExtra>();
            Ok(extras.views().map(|extra| shape_instances(&extra, &near)).collect())
        })
        .collect::<nifly::NifResult<_>>()?;
    Ok(per_file.into_iter().flatten().collect())
}

fn shape_instances<'a, I: Iterator<Item = (usize, usize, &'a crate::scene::Part)>>(
    extra: &BsPackedCombinedSharedGeomDataExtra,
    near: &impl Fn([f32; 3]) -> I,
) -> Vec<Instance> {
    let mut out = Vec::new();
    for obj in extra.objects() {
        let tris: usize = obj.lods.iter().map(|l| l.count as usize).sum();
        for inst in &obj.instances {
            let tr = inst.transform.translation;
            let mut i = Instance {
                rows: inst.transform.rotation.rows.map(|v| [v.x, v.y, v.z]),
                scale: inst.transform.scale,
                pos: [tr.x, tr.y, tr.z],
                part: None,
                bounds: (Bounds::EMPTY.0, Bounds::EMPTY.1),
            };
            let c = inst.bounds.center;
            let centre = [c.x, c.y, c.z];
            let placed = |vs: &[[f32; 3]]| {
                let mut pb = Bounds::EMPTY;
                vs.iter().for_each(|v| pb.add(i.place(*v)));
                pb
            };
            let best = near(i.pos)
                .filter(|(_, _, p)| p.vertices.len() == obj.vertex_count as usize && p.triangles == tris)
                .map(|(s, j, p)| {
                    let pb = placed(&p.vertices);
                    let d: f32 = (0..3).map(|k| ((pb.0[k] + pb.1[k]) / 2.0 - centre[k]).powi(2)).sum();
                    (d, pb, (s, j))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match best {
                Some((_, pb, part)) => {
                    i.part = Some(part);
                    i.bounds = (pb.0, pb.1);
                }
                None => {
                    let r = inst.bounds.radius;
                    i.bounds = (centre.map(|v| v - r), centre.map(|v| v + r));
                }
            }
            out.push(i);
        }
    }
    out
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
