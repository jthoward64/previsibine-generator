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
}

impl Mesh {
    pub fn parse(bytes: &[u8]) -> nifly::NifResult<Self> {
        let nif = NifFile::load(bytes, None)?;
        let mut tris = Vec::new();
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
            let at = |i: u16| {
                let p = xf * v[i as usize];
                [p.x, p.y, p.z]
            };
            tris.extend(
                t.iter()
                    .filter(|t| t.iter().all(|&i| (i as usize) < v.len()))
                    .map(|t| [at(t[0]), at(t[1]), at(t[2])]),
            );
        }
        Ok(Self { tris })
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

/// Every distinct model of `models` parsed once, in parallel. Models that are missing or fail to parse map to
/// their error text.
pub fn load_meshes<'a>(
    models: impl IntoIterator<Item = &'a str>,
    src: &dyn AssetSource,
) -> HashMap<String, Result<Mesh, String>> {
    let mut uniq: Vec<&str> = models.into_iter().collect();
    uniq.sort_unstable();
    uniq.dedup();
    uniq.par_iter()
        .map(|&m| {
            let path = format!("meshes\\{m}");
            let mesh = src
                .read(&path)
                .ok_or_else(|| format!("{path}: not found"))
                .and_then(|b| Mesh::parse(&b).map_err(|e| format!("{path}: {e}")));
            (m.to_owned(), mesh)
        })
        .collect()
}
