// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the files of combined meshes hold, drawn as they are.

use std::io;

use previsibine::nifraw::{self, Nif, PackedGeometry, PackedInstance};
use rayon::prelude::*;

use super::*;

pub(super) struct Object {
    pub part: DrawPart,
    pub vertices: Vec<[f32; 3]>,
    /// Where its first instance is among those of its shape.
    pub first: usize,
    pub instances: Vec<PackedInstance>,
}

pub(super) fn place(i: &PackedInstance, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|k| (0..3).map(|c| i.rows[k][c] * v[c]).sum::<f32>() * i.scale + i.t[k])
}

/// The objects of each shape of `nifs`, numbered as [`targets::combined`] numbers targets, empty for one only shadow passes
/// draw; and what is missing.
pub(super) fn shapes(nifs: &[&[u8]], csgs: &[Csg], src: &dyn AssetSource) -> io::Result<(Vec<Vec<Object>>, Vec<String>)> {
    let parsed: Vec<_> = nifs
        .par_iter()
        .map(|b| {
            let nif = Nif::parse(b)?;
            Ok((nif.packed()?, nif.packed_shaders()?, nif))
        })
        .collect::<io::Result<_>>()?;
    let model = scene::Model::default();
    let mut files: Vec<String> = parsed.iter().flat_map(|p| &p.1).flatten().flat_map(|s| model.materials(&s.name)).collect();
    files.sort_unstable();
    files.dedup();
    let headers: HashMap<&String, Header> =
        files.iter().zip(src.read_all(&files)).filter_map(|(f, b)| Some((f, material::header(&b?)?))).collect();
    let mut missing = Vec::new();
    let mut out = Vec::new();
    for (packed, shaders, nif) in parsed {
        for (objects, shaders) in packed.into_iter().zip(shaders) {
            let mut shape = Vec::new();
            if shaders.iter().any(|s| s.shadow_only()) {
                out.push(shape);
                continue;
            }
            let shader = shaders.into_iter().next();
            let header = shader.as_ref().and_then(|s| model.materials(&s.name).iter().find_map(|m| headers.get(m)));
            let (alpha, two_sided, decal, tree) = match (&shader, header) {
                (_, Some(h)) => header_alpha(h),
                (Some(s), None) => {
                    if !s.name.is_empty() {
                        missing.push(format!("material {}", s.name));
                    }
                    (Alpha::Opaque, s.flags[1] & 0x10 != 0, s.flags[0] & 0x0C00_0000 != 0, false)
                }
                (None, None) => (Alpha::Through { effect: false }, true, false, false),
            };
            let mut next = 0;
            for o in objects {
                let first = next;
                next += o.instances.len();
                let piece;
                let (desc, data) = match &o.geometry {
                    PackedGeometry::Inline(_) => (o.desc, &nif.blocks[o.at.0].1[o.at.1.clone()]),
                    PackedGeometry::Shared { file, offset } => match csgs.iter().find(|c| c.file == *file).map(|c| c.piece(*offset)) {
                        Some(Ok(p)) => {
                            piece = p;
                            (piece.desc(), piece.bytes())
                        }
                        Some(Err(e)) => {
                            missing.push(format!("shared geometry at {offset:#x}: {e}"));
                            continue;
                        }
                        None => {
                            missing.push(format!("the .csg file with shared geometry {file:08x}"));
                            continue;
                        }
                    },
                };
                let n = o.vertex_count as usize;
                let g = nifraw::Geometry::read(desc, data, n, 3 * o.triangles as usize)?;
                let (uvs, mut alphas) = nifraw::uvs_and_alphas(desc, data, n);
                if tree {
                    alphas.fill(1.0);
                }
                let triangles = g.indices.as_chunks::<3>().0.iter().copied().filter(|t| t.iter().all(|&i| usize::from(i) < n)).collect();
                let part = DrawPart {
                    uvs,
                    alphas,
                    triangles,
                    alpha: alpha.clone(),
                    two_sided,
                    decal,
                    shader: shader.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
                };
                shape.push(Object { part, vertices: g.positions, first, instances: o.instances });
            }
            out.push(shape);
        }
    }
    missing.sort_unstable();
    missing.dedup();
    Ok((out, missing))
}
