// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

use nifly::prelude::*;
use rayon::prelude::*;

use crate::asset::AssetSource;

pub type Tri = [[f32; 3]; 3];

/// Triangles of a model in its own space, editor-only shapes left out.
#[derive(Debug, Default, Clone)]
pub struct Mesh {
    pub tris: Vec<Tri>,
    /// One per shape, in block order.
    pub parts: Vec<Part>,
}

/// A shape of a model, in the model's space.
#[derive(Debug, Default, Clone)]
pub struct Part {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: usize,
}

impl Mesh {
    pub fn parse(bytes: &[u8]) -> nifly::NifResult<Self> {
        let nif = NifFile::load(bytes, None)?;
        let (mut tris, mut parts) = (Vec::new(), Vec::new());
        for shape in nif.blocks_of::<NiShape>().views() {
            if shape.name().to_str_lossy().starts_with("EditorMarker") {
                continue;
            }
            let (Some(v), Some(t)) = (shape.vertices(), shape.triangles()) else {
                continue;
            };
            let mut xf = shape.transform();
            let mut parent = shape.parent();
            while let Some(p) = parent {
                xf = p.transform() * xf;
                parent = p.parent();
            }
            let vertices: Vec<[f32; 3]> = v
                .iter()
                .map(|&p| {
                    let p = xf * p;
                    [p.x, p.y, p.z]
                })
                .collect();
            let at = |i: u16| vertices[i as usize];
            tris.extend(
                t.iter()
                    .filter(|t| t.iter().all(|&i| (i as usize) < v.len()))
                    .map(|t| [at(t[0]), at(t[1]), at(t[2])]),
            );
            parts.push(Part { vertices, triangles: t.len() });
        }
        Ok(Self { tris, parts })
    }

    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut it = self.tris.iter().flatten();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| {
            (
                std::array::from_fn(|k| lo[k].min(p[k])),
                std::array::from_fn(|k| hi[k].max(p[k])),
            )
        }))
    }
}

/// Parsed models by path below `meshes\`; missing or unparsable ones map to their error text.
pub type Meshes = HashMap<String, Result<Mesh, String>>;

/// Every distinct model of `models` parsed once, in parallel.
pub fn load_meshes<'a>(models: impl IntoIterator<Item = &'a str>, src: &dyn AssetSource) -> Meshes {
    let mut uniq: Vec<&str> = models.into_iter().collect();
    uniq.sort_unstable();
    uniq.dedup();
    let paths: Vec<String> = uniq.iter().map(|m| format!("meshes\\{m}")).collect();
    let bytes = src.read_all(&paths);
    uniq.par_iter()
        .zip(paths.par_iter())
        .zip(bytes.into_par_iter())
        .map(|((&m, path), b)| {
            let mesh = b
                .ok_or_else(|| format!("{path}: not found"))
                .and_then(|b| Mesh::parse(&b).map_err(|e| format!("{path}: {e}")));
            (m.to_owned(), mesh)
        })
        .collect()
}

/// Where a reference puts its model: `pos + scale * R * v`, `R = Rx(-rx) Ry(-ry) Rz(-rz)` (docs/game-side.md).
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
}

impl Placement {
    pub fn matrix(&self) -> [[f32; 3]; 3] {
        let [(sx, cx), (sy, cy), (sz, cz)] = self.rot.map(|a| (-a).sin_cos());
        let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
        let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
        let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
        let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| -> [[f32; 3]; 3] {
            std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
        };
        mul(mul(rx, ry), rz)
    }

    pub fn apply(&self, m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|k| self.pos[k] + self.scale * (m[k][0] * v[0] + m[k][1] * v[1] + m[k][2] * v[2]))
    }
}

/// Triangles of every placed mesh in world space, in reference order.
pub fn world_tris(placed: &[(Placement, &Mesh)]) -> Vec<Tri> {
    let mut out = vec![[[0.0; 3]; 3]; placed.iter().map(|(_, m)| m.tris.len()).sum()];
    // each placement writes its own slice, so the triangles are copied once
    let mut parts = Vec::with_capacity(placed.len());
    let mut rest = out.as_mut_slice();
    for (p, mesh) in placed {
        let (part, tail) = rest.split_at_mut(mesh.tris.len());
        parts.push((p, mesh, part));
        rest = tail;
    }
    parts.into_par_iter().for_each(|(p, mesh, part)| {
        let m = p.matrix();
        for (o, t) in part.iter_mut().zip(&mesh.tris) {
            *o = t.map(|v| p.apply(&m, v));
        }
    });
    out
}
