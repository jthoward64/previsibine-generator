// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use nifly::prelude::*;
use rayon::prelude::*;

use crate::asset::AssetSource;
use crate::material::Skin;

pub type Tri = [[f32; 3]; 3];

/// The materials a swap record replaces and with what, as [`material_key`]s.
pub type Swap = Arc<[(String, String)]>;

/// A model as a reference draws it.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Model {
    /// Below `meshes\`.
    pub path: String,
    /// In the order they apply: the base's, then the reference's.
    pub swaps: Vec<Swap>,
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.fmt(f)
    }
}

impl Model {
    /// What replaces the material `name`, when anything does. `there` holds the [`swap_targets`] that exist; the game
    /// keeps the material where a swap names a missing one.
    pub fn swapped(&self, name: &str, there: &HashSet<String>) -> Option<String> {
        let mut key = material_key(name);
        let mut changed = false;
        for subs in &self.swaps {
            if let Some((_, to)) = subs.iter().find(|(from, to)| *from == key && there.contains(to)) {
                key = to.clone();
                changed = true;
            }
        }
        changed.then(|| format!("Materials\\{key}"))
    }
}

/// The materials the swaps of `models` put in place of others that `src` has, as [`material_key`]s.
pub fn swap_targets<'a>(models: impl IntoIterator<Item = &'a Model>, src: &dyn AssetSource) -> HashSet<String> {
    let mut to: Vec<&String> = models.into_iter().flat_map(|m| m.swaps.iter().flat_map(|s| s.iter().map(|(_, to)| to))).collect();
    to.sort_unstable();
    to.dedup();
    let paths: Vec<String> = to.iter().map(|k| format!("materials\\{k}")).collect();
    to.into_iter().zip(src.read_all(&paths)).filter(|(_, b)| b.is_some()).map(|(k, _)| k.clone()).collect()
}

/// `path` below `materials\`, lower case with backslashes.
pub fn material_key(path: &str) -> String {
    let p = path.to_lowercase().replace('/', "\\");
    match p.rfind("materials\\") {
        Some(i) if i == 0 || p[..i].ends_with('\\') => p[i + "materials\\".len()..].to_owned(),
        _ => p,
    }
}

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
    /// Possibly seen through where drawn: by its material when [`load_meshes`] found it, else alpha tested or blended
    /// by the shape's `NiAlphaProperty`.
    pub see_through: bool,
    /// Its material is marked as no occluder.
    pub non_occluder: bool,
    /// Drawn from behind too.
    pub two_sided: bool,
    /// The shader's material, as a data-relative path (`materials\...`).
    pub material: Option<String>,
    /// Its triangles in [`Mesh::tris`].
    pub tris: std::ops::Range<usize>,
    /// Per triangle; [`load_meshes`] leaves it empty.
    pub(crate) skin: Vec<Skin>,
}

/// A shape of a model that is drawn, with its vertices in the model's space.
pub struct DrawnShape<'a> {
    pub shape: View<'a, NiShape>,
    pub vertices: Vec<[f32; 3]>,
    /// Only those whose indices are all in range.
    pub triangles: Vec<[u16; 3]>,
    /// Triangles as stored, out of range ones included.
    pub stored_triangles: usize,
    /// From the shape's space to the model's.
    pub transform: nifly::object3d::Transform,
}

/// The shapes of `nif` that are drawn, in block order: editor markers, shapes without geometry and hidden shapes or
/// shapes under a hidden node left out.
pub fn drawn_shapes(nif: &NifFile) -> impl Iterator<Item = DrawnShape<'_>> {
    nif.blocks_of::<NiShape>().views().filter_map(|shape| {
        let name = shape.name().to_str_lossy();
        if name.starts_with("EditorMarker") || name.starts_with("VisibilityEditorMarker") {
            return None;
        }
        let (v, t) = (shape.vertices()?, shape.triangles()?);
        let mut xf = shape.transform();
        let mut hidden = shape.is_hidden();
        let mut parent = shape.parent();
        while let Some(p) = parent {
            xf = p.transform() * xf;
            hidden |= p.is_hidden();
            parent = p.parent();
        }
        if hidden {
            return None;
        }
        let vertices = v
            .iter()
            .map(|&p| {
                let p = xf * p;
                [p.x, p.y, p.z]
            })
            .collect();
        let stored_triangles = t.len();
        let triangles = t.into_iter().filter(|t| t.iter().all(|&i| (i as usize) < v.len())).collect();
        Some(DrawnShape { shape, vertices, triangles, stored_triangles, transform: xf })
    })
}

impl Mesh {
    pub fn parse(bytes: &[u8]) -> nifly::NifResult<Self> {
        let nif = NifFile::load(bytes, None)?;
        let (mut tris, mut parts) = (Vec::new(), Vec::new());
        for DrawnShape { shape, vertices, triangles, stored_triangles, .. } in drawn_shapes(&nif) {
            let at = |i: u16| vertices[i as usize];
            let first = tris.len();
            tris.extend(triangles.iter().map(|t| [at(t[0]), at(t[1]), at(t[2])]));
            let see_through = shape.alpha_property().is_some_and(|a| a.flags().testing() || a.flags().blending());
            let shader = shape.shader();
            let bs = shader.as_ref().and_then(|s| s.cast::<nifly::shaders::BsShaderProperty>());
            let two_sided = bs.is_some_and(|s| s.get().raw_flags_2() & 0x10 != 0);
            let material = shader.and_then(|s| crate::material::data_path(&s.name().to_str_lossy(), "materials"));
            let range = first..tris.len();
            let uvs = shape.uvs().unwrap_or_default();
            let colors = shape.vertex_colors().unwrap_or_default();
            let on = |i: u16| {
                let [u, v] = uvs.get(i as usize).copied().unwrap_or_default();
                [u, v, colors.get(i as usize).map_or(1.0, |c| c[3])]
            };
            let skin = triangles.iter().map(|t| t.map(on)).collect();
            let triangles = stored_triangles;
            parts.push(Part { vertices, triangles, see_through, non_occluder: false, two_sided, material, tris: range, skin });
        }
        Ok(Self { tris, parts })
    }

    /// A mesh of one opaque shape.
    pub fn from_tris(tris: Vec<Tri>) -> Self {
        let part = Part {
            vertices: Vec::new(),
            triangles: tris.len(),
            see_through: false,
            non_occluder: false,
            two_sided: false,
            material: None,
            tris: 0..tris.len(),
            skin: Vec::new(),
        };
        Self { tris, parts: vec![part] }
    }

    /// The share of the convex hull of the model, projected along its smallest extent onto a grid of 64 cells along
    /// the longer side, whose cell centres no triangle covers.
    pub fn open_share(&self) -> f32 {
        const N: f32 = 64.0;
        let Some((lo, hi)) = self.bounds() else { return 1.0 };
        let mut ax = [0usize, 1, 2];
        ax.sort_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])));
        let (u, v) = (ax[2], ax[1]);
        let cell = (hi[u] - lo[u]) / N;
        if cell <= 0.0 {
            return 1.0;
        }
        let n = [N as usize, (((hi[v] - lo[v]) / cell).ceil() as usize).max(1)];
        let flat = |q: [f32; 3]| [(q[u] - lo[u]) / cell, (q[v] - lo[v]) / cell];
        let mut covered = vec![false; n[0] * n[1]];
        for t in &self.tris {
            fill_tri(&mut covered, n, t.map(flat));
        }
        let hull = convex_hull(self.tris.iter().flatten().map(|&q| flat(q)).collect());
        let mut inside = vec![false; n[0] * n[1]];
        for i in 1..hull.len().saturating_sub(1) {
            fill_tri(&mut inside, n, [hull[0], hull[i], hull[i + 1]]);
        }
        let total = inside.iter().filter(|&&x| x).count();
        let open = inside.iter().zip(&covered).filter(|&(&h, &c)| h && !c).count();
        if total == 0 { 1.0 } else { open as f32 / total as f32 }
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

/// Marks the cells of an `n[0]` by `n[1]` grid (unit cells, x fastest) whose centres lie in the 2D triangle `t`.
fn fill_tri(mask: &mut [bool], n: [usize; 2], t: [[f32; 2]; 3]) {
    let area = (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]);
    if area.abs() < 1e-6 {
        return;
    }
    let range = |k: usize, n: usize| {
        let (a, b) = (t[0][k].min(t[1][k]).min(t[2][k]), t[0][k].max(t[1][k]).max(t[2][k]));
        ((a - 0.5).ceil().max(0.0) as usize)..(((b - 0.5).floor() + 1.0).clamp(0.0, n as f32) as usize)
    };
    for y in range(1, n[1]) {
        for x in range(0, n[0]) {
            let c = [x as f32 + 0.5, y as f32 + 0.5];
            let inside = (0..3).all(|i| {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) * area >= 0.0
            });
            if inside {
                mask[x + n[0] * y] = true;
            }
        }
    }
}

/// The convex hull of `p`, counter-clockwise (Andrew's monotone chain).
fn convex_hull(mut p: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut h: Vec<[f32; 2]> = Vec::with_capacity(2 * p.len());
    for pass in [&p[..], &p.iter().rev().copied().collect::<Vec<_>>()[..]] {
        let start = h.len();
        for &q in pass {
            while h.len() >= start + 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
    }
    h
}

/// Parsed models; missing or unparsable ones map to their error text.
pub type Meshes = HashMap<Model, Result<Mesh, String>>;

/// Every distinct model of `models` parsed once, in parallel, with each shape's material read when `src` has it
/// ([`crate::material::Material::see_through`], `max_cut`).
pub fn load_meshes<'a>(models: impl IntoIterator<Item = &'a Model>, src: &dyn AssetSource, max_cut: f32) -> Meshes {
    let mut uniq: Vec<&Model> = models.into_iter().collect();
    uniq.sort_unstable();
    uniq.dedup();
    let there = swap_targets(uniq.iter().copied(), src);
    let same: Vec<&[&Model]> = uniq.chunk_by(|a, b| a.path == b.path).collect();
    let paths: Vec<String> = same.iter().map(|m| format!("meshes\\{}", m[0].path)).collect();
    let bytes = src.read_all(&paths);
    let mut meshes: Meshes = same
        .par_iter()
        .zip(paths.par_iter())
        .zip(bytes.into_par_iter())
        .flat_map_iter(|((&models, path), b)| {
            let mesh = b
                .ok_or_else(|| format!("{path}: not found"))
                .and_then(|b| Mesh::parse(&b).map_err(|e| format!("{path}: {e}")));
            models.iter().zip(std::iter::repeat_n(mesh, models.len())).map(|(&model, mut mesh)| {
                for p in mesh.iter_mut().flat_map(|m| &mut m.parts) {
                    if let Some(to) = p.material.as_ref().and_then(|m| model.swapped(m, &there)) {
                        p.material = crate::material::data_path(&to, "materials");
                    }
                }
                (model.clone(), mesh)
            })
        })
        .collect();
    let mut mats: Vec<String> =
        meshes.values().flatten().flat_map(|m| m.parts.iter().filter_map(|p| p.material.clone())).collect();
    mats.sort_unstable();
    mats.dedup();
    let found = crate::material::read(&mats, src);
    meshes.par_iter_mut().filter_map(|(_, m)| m.as_mut().ok()).for_each(|mesh| {
        for p in &mut mesh.parts {
            let skin = std::mem::take(&mut p.skin);
            if let Some(m) = p.material.as_ref().and_then(|m| found.get(m)) {
                p.see_through = m.see_through(&mesh.tris[p.tris.clone()], &skin, max_cut);
                (p.non_occluder, p.two_sided) = (m.header.non_occluder, m.header.two_sided);
            }
        }
    });
    meshes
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

/// Triangles of every placed mesh in world space, in reference order, of the parts `keep` accepts.
pub fn world_tris(placed: &[(Placement, &Mesh)], keep: impl Fn(&Part) -> bool + Sync) -> Vec<Tri> {
    let opaque = |m: &Mesh| m.parts.iter().filter(|p| keep(p)).map(|p| p.tris.len()).sum::<usize>();
    let mut out = vec![[[0.0; 3]; 3]; placed.iter().map(|(_, m)| opaque(m)).sum()];
    // each placement writes its own slice, so the triangles are copied once
    let mut parts = Vec::with_capacity(placed.len());
    let mut rest = out.as_mut_slice();
    for (p, mesh) in placed {
        let (part, tail) = rest.split_at_mut(opaque(mesh));
        parts.push((p, mesh, part));
        rest = tail;
    }
    parts.into_par_iter().for_each(|(p, mesh, part)| {
        let m = p.matrix();
        let src = mesh.parts.iter().filter(|q| keep(q)).flat_map(|q| &mesh.tris[q.tris.clone()]);
        for (o, t) in part.iter_mut().zip(src) {
            *o = t.map(|v| p.apply(&m, v));
        }
    });
    out
}

/// Whether a part blocks sight: anything not seen through.
pub fn opaque(p: &Part) -> bool {
    !p.see_through
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_chain_in_order() {
        let swap = |a: &str, b: &str| -> Swap { [(material_key(a), material_key(b))].into() };
        let model = Model { path: String::new(), swaps: vec![swap("A.bgsm", "Materials/B.bgsm"), swap("b.bgsm", "C.bgsm")] };
        let there = |k: &[&str]| k.iter().map(|k| (*k).to_owned()).collect();
        let swapped = |name, have: &[&str]| model.swapped(name, &there(have));
        assert_eq!(swapped("Data\\Materials\\a.BGSM", &["b.bgsm", "c.bgsm"]).as_deref(), Some("Materials\\c.bgsm"));
        assert_eq!(swapped("a.bgsm", &["b.bgsm"]).as_deref(), Some("Materials\\b.bgsm"));
        assert_eq!(swapped("a.bgsm", &["c.bgsm"]), None);
        assert_eq!(swapped("d.bgsm", &["b.bgsm", "c.bgsm"]), None);
    }
}
