// SPDX-FileCopyrightText: 2026 Asciimov
// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later AND MIT

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use nifly::object3d::Transform;
use nifly::prelude::*;
use rayon::prelude::*;

use crate::asset::{self, AssetSource};
use crate::asset::{PassedOver, Unloaded};
use crate::material::{Skin, data_path};

pub type Tri = [[f32; 3]; 3];

/// What a swap record replaces.
pub type Swap = Arc<[Substitution]>;

/// One entry of a swap record. A `*` in `from` stands for any text, which fills the next `*` of `to`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Substitution {
    from: String,
    to: String,
    /// Bits of the colour remapping index.
    remap: Option<u32>,
}

impl Substitution {
    pub fn new(from: &str, to: &str, remap: Option<f32>) -> Self {
        Self { from: material_key(from), to: material_key(to), remap: remap.map(f32::to_bits) }
    }

    /// What it makes of the material `key`.
    fn apply(&self, key: &str) -> Option<Swapped> {
        let mut found = Vec::new();
        if !captures(&self.from, key, &mut found) {
            return None;
        }
        let mut found = found.into_iter();
        let mut parts = self.to.split('*');
        let mut to = parts.next().unwrap_or_default().to_owned();
        for part in parts {
            to += found.next().unwrap_or_default();
            to += part;
        }
        Some(Swapped { key: to, remap: self.remap.map(f32::from_bits) })
    }
}

/// Whether `text` matches `pattern`, and what its `*`s stand for, the first ones as long as they can be.
fn captures<'a>(pattern: &str, text: &'a str, found: &mut Vec<&'a str>) -> bool {
    let Some((head, rest)) = pattern.split_once('*') else { return pattern == text };
    let Some(text) = text.strip_prefix(head) else { return false };
    let ends = (0..=text.len()).rev().filter(|&n| text.is_char_boundary(n));
    for n in ends {
        found.push(&text[..n]);
        if captures(rest, &text[n..], found) {
            return true;
        }
        found.pop();
    }
    false
}

/// The material a model's own is replaced with.
#[derive(Debug, Clone, PartialEq)]
pub struct Swapped {
    /// [`material_key`] of the file.
    pub key: String,
    pub remap: Option<f32>,
}

impl Swapped {
    pub fn path(&self) -> String {
        format!("Materials\\{}", self.key)
    }
}

/// A model as a reference draws it.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Model {
    /// Below `meshes\`.
    pub path: Arc<str>,
    /// The reference's material swap, else the base's: the two never add up.
    pub swap: Option<Swap>,
    /// Of a static collection: what the file was merged from, empty when not known.
    pub parts: Arc<[Piece]>,
    /// The reference's alpha test reference (XALP), for the shapes whose material lets it set one.
    pub cutoff: Option<u8>,
}

/// A static of a collection.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Piece {
    /// Below `meshes\`.
    pub path: Arc<str>,
    /// Its own material swap. The collection's comes on top.
    pub swap: Option<Swap>,
    /// Bits of its colour remapping index.
    remap: Option<u32>,
    /// Bits of position, rotation and scale of each placement in the collection.
    at: Vec<[u32; 7]>,
}

impl Piece {
    pub fn new(path: Arc<str>, swap: Option<Swap>, remap: Option<f32>, at: &[Placement]) -> Self {
        let bits = |p: &Placement| [p.pos[0], p.pos[1], p.pos[2], p.rot[0], p.rot[1], p.rot[2], p.scale].map(f32::to_bits);
        Self { path, swap, remap: remap.map(f32::to_bits), at: at.iter().map(bits).collect() }
    }

    pub fn placements(&self) -> impl Iterator<Item = Placement> {
        self.at.iter().map(|b| {
            let [x, y, z, rx, ry, rz, scale] = b.map(f32::from_bits);
            Placement { pos: [x, y, z], rot: [rx, ry, rz], scale }
        })
    }

    /// As [`Model::swapped`], by its own swap.
    pub fn swapped(&self, name: &str) -> Option<Swapped> {
        swapped(self.swap.as_ref()?, name)
    }

    pub fn remap(&self) -> Option<f32> {
        self.remap.map(f32::from_bits)
    }
}

fn swapped(swap: &Swap, name: &str) -> Option<Swapped> {
    let key = material_key(name);
    let exact = swap.iter().rev().find(|s| s.from == key);
    exact.map_or_else(|| swap.iter().find_map(|s| s.apply(&key)), |s| s.apply(&key))
}

impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.fmt(f)
    }
}

impl Model {
    /// What replaces the material `name`, when anything does: the last entry naming it exactly, else the first pattern it
    /// matches.
    pub fn swapped(&self, name: &str) -> Option<Swapped> {
        swapped(self.swap.as_ref()?, name)
    }

    /// As [`Self::swapped`] for a shape of `piece`, one of its parts.
    pub fn swapped_in(&self, piece: &Piece, name: &str) -> Option<Swapped> {
        let own = piece.swapped(name);
        self.swapped(own.as_ref().map_or(name, |s| &s.key)).or(own)
    }

    /// Files a shape naming the material `name` may take: the first that exists, as the game keeps the shape's own where
    /// a swap names a missing one.
    pub fn materials(&self, name: &str) -> Vec<String> {
        Self::either(self.swapped(name), name)
    }

    /// As [`Self::materials`] for a shape of `piece`, one of its parts.
    pub fn materials_in(&self, piece: &Piece, name: &str) -> Vec<String> {
        Self::either(self.swapped_in(piece, name), name)
    }

    fn either(swapped: Option<Swapped>, name: &str) -> Vec<String> {
        let swapped = swapped.map(|s| s.path());
        swapped.as_deref().into_iter().chain([name]).filter_map(|n| data_path(n, "materials")).collect()
    }
}

/// `path` below `materials\`, lower case with backslashes.
pub fn material_key(path: &str) -> String {
    let p = path.to_lowercase().replace('/', "\\");
    match p.rfind("materials\\") {
        Some(i) if i == 0 || p[..i].ends_with('\\') => p[i + "materials\\".len()..].to_owned(),
        _ => p,
    }
}

/// What a model draws by material, to tell whether the parts of a collection still are what its file was merged from.
#[derive(Default)]
pub(crate) struct Drawing(HashMap<String, Extent>);

struct Extent {
    triangles: usize,
    lo: [f32; 3],
    hi: [f32; 3],
    /// Of all corners.
    sum: [f64; 3],
}

impl Drawing {
    pub(crate) fn add(&mut self, material: &str, tris: impl Iterator<Item = Tri>) {
        let none = || Extent { triangles: 0, lo: [f32::MAX; 3], hi: [f32::MIN; 3], sum: [0.0; 3] };
        let e = self.0.entry(material_key(material)).or_insert_with(none);
        for t in tris {
            e.triangles += 1;
            for v in t {
                for k in 0..3 {
                    e.lo[k] = e.lo[k].min(v[k]);
                    e.hi[k] = e.hi[k].max(v[k]);
                    e.sum[k] += f64::from(v[k]);
                }
            }
        }
    }

    /// Whether both draw as many triangles of each material in the same place, as far as half precision tells.
    pub(crate) fn like(&self, o: &Self) -> bool {
        self.0.len() == o.0.len()
            && self.0.iter().all(|(m, a)| {
                let Some(b) = o.0.get(m).filter(|b| b.triangles == a.triangles) else { return false };
                let far = a.lo.iter().chain(&a.hi).fold(0f32, |n, v| n.max(v.abs()));
                let near = |a: f32, b: f32| (a - b).abs() <= 0.5 + far / 512.0;
                let centre = |e: &Extent, k: usize| (e.sum[k] / (3 * e.triangles.max(1)) as f64) as f32;
                (0..3).all(|k| near(a.lo[k], b.lo[k]) && near(a.hi[k], b.hi[k]) && near(centre(a, k), centre(b, k)))
            })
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
    /// Seen through by its holes alone, and solid surfaces of the model are close behind those ([`crate::material::Surface::backed`]).
    pub backed: bool,
    /// Its material is marked as no occluder.
    pub non_occluder: bool,
    /// Drawn over the surface it lies on, by its material or, without one, its shader's flags.
    pub decal: bool,
    /// Drawn from behind too.
    pub two_sided: bool,
    /// The shader's material, as a data-relative path (`materials\...`).
    pub material: Option<String>,
    /// Its triangles in [`Mesh::tris`].
    pub tris: std::ops::Range<usize>,
    /// Where the mesh is that of a collection's parts: which of [`Model::parts`] it is of, and which shape of that file.
    pub piece: Option<(usize, usize)>,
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
    pub transform: Transform,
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
            parent = p.parent();
            let mut up = p.transform();
            if parent.is_none() {
                // a reference's placement takes the place of the root's
                up = Transform { scale: up.scale, ..Transform::IDENTITY };
            }
            xf = up * xf;
            hidden |= p.is_hidden();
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
    /// About how much memory it takes.
    fn bytes(&self) -> usize {
        let part = |p: &Part| size_of::<Part>() + size_of_val(&p.vertices[..]) + size_of_val(&p.skin[..]);
        size_of_val(&self.tris[..]) + self.parts.iter().map(part).sum::<usize>()
    }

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
            let two_sided = bs.as_ref().is_some_and(|s| s.get().raw_flags_2() & 0x10 != 0);
            let decal = bs.is_some_and(|s| s.get().raw_flags_1() & crate::shader::DECALS != 0);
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
            parts.push(Part { vertices, triangles, see_through, backed: false, non_occluder: false, decal, two_sided, material, tris: range, piece: None, skin });
        }
        Ok(Self { tris, parts })
    }

    /// The mesh of a collection by its `parts`, each with its mesh.
    fn assembled<'a>(parts: impl Iterator<Item = (&'a Piece, &'a Self)>) -> Self {
        let mut out = Self::default();
        for (n, (piece, mesh)) in parts.enumerate() {
            for at in piece.placements() {
                let m = at.matrix();
                let first = out.tris.len();
                out.tris.extend(mesh.tris.iter().map(|t| t.map(|v| at.apply(&m, v))));
                out.parts.extend(mesh.parts.iter().enumerate().map(|(shape, p)| {
                    let swapped = p.material.as_ref().and_then(|m| data_path(&piece.swapped(m)?.path(), "materials"));
                    Part {
                        vertices: p.vertices.iter().map(|&v| at.apply(&m, v)).collect(),
                        material: swapped.or_else(|| p.material.clone()),
                        tris: first + p.tris.start..first + p.tris.end,
                        piece: Some((n, shape)),
                        skin: p.skin.clone(),
                        ..*p
                    }
                }));
            }
        }
        out
    }

    fn drawing(&self) -> Drawing {
        let mut d = Drawing::default();
        self.parts.iter().for_each(|p| d.add(p.material.as_deref().unwrap_or_default(), self.tris[p.tris.clone()].iter().copied()));
        d
    }

    /// A mesh of one opaque shape.
    pub fn from_tris(tris: Vec<Tri>) -> Self {
        let part = Part {
            vertices: Vec::new(),
            triangles: tris.len(),
            see_through: false,
            backed: false,
            non_occluder: false,
            decal: false,
            two_sided: false,
            material: None,
            tris: 0..tris.len(),
            piece: None,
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
pub type Meshes = HashMap<Model, Result<Mesh, Unloaded>>;

/// The files passed over for each model that had any.
pub type Noted = HashMap<Model, Vec<PassedOver>>;

fn parsed(file: Option<Vec<u8>>) -> (Result<Mesh, Unloaded>, usize) {
    let mesh = file.ok_or(Unloaded::Missing).and_then(|b| Mesh::parse(&b).map_err(|e| Unloaded::Unreadable(e.to_string())));
    let size = mesh.as_ref().map_or(0, Mesh::bytes);
    (mesh, size)
}

/// Every distinct model of `models` parsed once, in parallel, with each shape's material read when `src` has it
/// ([`crate::material::Surface::see_through`], `max_cut`). A collection's is that of its parts when they are what its file
/// was merged from, as combined meshes have it.
pub fn load_meshes<'a>(models: impl IntoIterator<Item = &'a Model>, src: &dyn AssetSource, max_cut: f32) -> Meshes {
    load_meshes_noting(models, src, max_cut).0
}

/// [`load_meshes`], and the models and materials it passed over.
pub fn load_meshes_noting<'a>(models: impl IntoIterator<Item = &'a Model>, src: &dyn AssetSource, max_cut: f32) -> (Meshes, Noted) {
    let mut uniq: Vec<&Model> = models.into_iter().collect();
    uniq.sort_unstable();
    uniq.dedup();
    let same: Vec<&[&Model]> = uniq.chunk_by(|a, b| a.path == b.path).collect();
    // a few at a time, so that not all files are held at once
    let mut meshes: Meshes = same
        .par_chunks(8)
        .flat_map_iter(|some| {
            let paths: Vec<String> = some.iter().map(|m| format!("meshes\\{}", m[0].path)).collect();
            let meshes = asset::made(src, &paths, None, parsed);
            some.iter().zip(meshes)
        })
        .flat_map_iter(|(&models, mesh)| {
            let mesh = (*mesh).clone();
            models.iter().zip(std::iter::repeat_n(mesh, models.len())).map(|(&model, mesh)| (model.clone(), mesh))
        })
        .collect();
    assemble(&mut meshes, src);
    let named = |model: &Model, p: &Part| p.material.as_ref().map(|m| model.materials(m)).unwrap_or_default();
    let mut mats: Vec<String> =
        meshes.iter().filter_map(|(k, m)| Some((k, m.as_ref().ok()?))).flat_map(|(k, m)| m.parts.iter().flat_map(|p| named(k, p))).collect();
    mats.sort_unstable();
    mats.dedup();
    let (found, lost) = crate::material::read(&mats, src);
    let mut noted = Noted::new();
    for (model, mesh) in meshes.iter().filter(|(model, _)| !model.path.is_empty()) {
        let of: Vec<PassedOver> = match mesh {
            Err(why) => vec![PassedOver { path: format!("meshes\\{}", model.path), why: why.trouble() }],
            // those tried before the one it is drawn with
            Ok(mesh) => (mesh.parts.iter())
                .flat_map(|p| named(model, p).into_iter().take_while(|n| !found.contains_key(n)))
                .filter_map(|path| lost.get(&path).map(|&why| PassedOver { path, why }))
                .collect(),
        };
        if !of.is_empty() {
            noted.insert(model.clone(), of);
        }
    }
    meshes.par_iter_mut().filter_map(|(k, m)| Some((k, m.as_mut().ok()?))).for_each(|(model, mesh)| {
        let mut cut = Vec::new();
        for (i, p) in mesh.parts.iter_mut().enumerate() {
            let skin = std::mem::take(&mut p.skin);
            if let Some((name, m)) = named(model, p).into_iter().find_map(|n| found.get(&n).map(|m| (n, m))) {
                p.material = Some(name);
                p.see_through = m.see_through(&mesh.tris[p.tris.clone()], &skin, model.cutoff, max_cut);
                (p.non_occluder, p.decal, p.two_sided) = (m.header.non_occluder, m.header.decal, m.header.two_sided);
                if p.see_through && !p.decal && !m.header.see_through && !p.two_sided {
                    cut.push((i, m, skin));
                }
            }
        }
        if cut.is_empty() {
            return;
        }
        let solid: Vec<Tri> =
            mesh.parts.iter().filter(|p| !p.see_through && !p.decal && !p.non_occluder).flat_map(|p| &mesh.tris[p.tris.clone()]).copied().collect();
        for (i, m, skin) in cut {
            let p = &mut mesh.parts[i];
            p.backed = m.backed(&mesh.tris[p.tris.clone()], &skin, model.cutoff, max_cut, &solid);
        }
    });
    (meshes, noted)
}

/// Replaces the meshes of collections by those of their parts.
fn assemble(meshes: &mut Meshes, src: &dyn AssetSource) {
    let paths: std::collections::BTreeSet<&str> = meshes.keys().flat_map(|m| m.parts.iter()).map(|p| &*p.path).collect();
    let paths: Vec<&str> = paths.into_iter().collect();
    let parts: HashMap<String, Arc<Result<Mesh, Unloaded>>> = paths
        .par_chunks(8)
        .flat_map_iter(|some| {
            let files: Vec<String> = some.iter().map(|p| format!("meshes\\{p}")).collect();
            some.iter().map(|&p| p.to_owned()).zip(asset::made(src, &files, None, parsed))
        })
        .collect();
    meshes.par_iter_mut().filter(|(m, _)| !m.parts.is_empty()).for_each(|(model, mesh)| {
        let Ok(mesh) = mesh else { return };
        let of: Option<Vec<_>> = model.parts.iter().map(|p| Some((p, (**parts.get(&*p.path)?).as_ref().ok()?))).collect();
        let Some(of) = of else { return };
        let made = Mesh::assembled(of.into_iter());
        if made.drawing().like(&mesh.drawing()) {
            *mesh = made;
        }
    });
}

/// Where a reference puts its model: `pos + scale * R * v`, `R = Rx(-rx) Ry(-ry) Rz(-rz)`.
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
    world_of(placed, |p| keep(p).then_some(false))
}

/// [`world_tris`] by the sides they have: those of parts with one, then those of parts with two, each also turned.
pub fn world_sides(placed: &[(Placement, &Mesh)], keep: impl Fn(&Part) -> bool + Sync) -> Vec<Tri> {
    world_of(placed, |p| keep(p).then_some(p.two_sided))
}

/// Of the parts `sides` gives any, first those of one side, then those of two, whose triangles are there both ways round.
fn world_of(placed: &[(Placement, &Mesh)], sides: impl Fn(&Part) -> Option<bool> + Sync) -> Vec<Tri> {
    let count = |m: &Mesh, two: bool| m.parts.iter().filter(|p| sides(p) == Some(two)).map(|p| p.tris.len()).sum::<usize>() * if two { 2 } else { 1 };
    let sizes: Vec<[usize; 2]> = placed.par_iter().map(|(_, m)| [count(m, false), count(m, true)]).collect();
    let mut out = vec![[[0.0; 3]; 3]; sizes.iter().flatten().sum()];
    // each placement writes its own slices, so the triangles are copied once
    let mut parts = Vec::with_capacity(2 * placed.len());
    let mut rest = out.as_mut_slice();
    for two in [false, true] {
        for ((p, mesh), n) in placed.iter().zip(&sizes) {
            let (part, tail) = rest.split_at_mut(n[usize::from(two)]);
            parts.push((p, mesh, two, part));
            rest = tail;
        }
    }
    parts.into_par_iter().filter(|p| !p.3.is_empty()).for_each(|(p, mesh, two, part)| {
        let m = p.matrix();
        let src = mesh.parts.iter().filter(|q| sides(q) == Some(two)).flat_map(|q| &mesh.tris[q.tris.clone()]);
        for (o, t) in part.chunks_exact_mut(if two { 2 } else { 1 }).zip(src) {
            let t = t.map(|v| p.apply(&m, v));
            o[0] = t;
            if let Some(back) = o.get_mut(1) {
                *back = [t[0], t[2], t[1]];
            }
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
    fn triangles_by_their_sides_are_those_of_each_kind_in_turn() {
        let tris: Vec<Tri> = (0..12).map(|i| [[i as f32, 0.0, 0.0], [0.0, 1.0 + i as f32, 0.0], [0.0, 0.0, 2.0]]).collect();
        let part = |tris, two_sided, decal| Part { tris, two_sided, decal, ..Default::default() };
        let a = Mesh { tris: tris[..7].to_vec(), parts: vec![part(0..2, true, false), part(2..5, false, false), part(5..7, true, true)] };
        let b = Mesh { tris: tris[7..].to_vec(), parts: vec![part(0..1, false, false), part(1..5, true, false)] };
        let at = |x: f32| Placement { pos: [x, 5.0, -3.0], rot: [0.3, x, 1.2], scale: 1.5 };
        let placed = [(at(1.0), &a), (at(2.0), &b), (at(3.0), &Mesh::default()), (at(4.0), &a)];
        let mut want = world_tris(&placed, |p| !p.decal && !p.two_sided);
        want.extend(world_tris(&placed, |p| !p.decal && p.two_sided).into_iter().flat_map(|t| [t, [t[0], t[2], t[1]]]));
        assert_eq!(want.len(), 3 + 1 + 3 + 2 * (2 + 4 + 2));
        assert_eq!(world_sides(&placed, |p| !p.decal), want);
    }

    #[test]
    fn swaps_match_names_and_patterns() {
        let swap = [
            ("A.bgsm", "Materials/B.bgsm", Some(0.5)),
            ("grass01*.bgsm", "floor*.bgsm", None),
            ("dirt*decal*.bgsm", "rock*x*.bgsm", None),
            ("debris*.bgsm", "trash.bgsm", None),
            ("debris02.bgsm", "exact.bgsm", None),
        ];
        let swap = swap.map(|(from, to, remap)| Substitution::new(from, to, remap)).into();
        let model = Model { swap: Some(swap), ..Default::default() };
        assert_eq!(model.materials("a.bgsm"), ["materials\\b.bgsm", "materials\\a.bgsm"]);
        assert_eq!(model.materials("grass02.bgsm"), ["materials\\grass02.bgsm"]);
        assert_eq!(model.swapped("Data\\Materials\\a.BGSM"), Some(Swapped { key: "b.bgsm".into(), remap: Some(0.5) }));
        for (from, want) in [
            ("grass01_alpha.bgsm", Some("floor_alpha.bgsm")),
            ("grass01.bgsm", Some("floor.bgsm")),
            ("dirt1decal_8bit.bgsm", Some("rock1x_8bit.bgsm")),
            ("debris01.bgsm", Some("trash.bgsm")),
            ("debris02.bgsm", Some("exact.bgsm")),
            ("grass02.bgsm", None),
        ] {
            assert_eq!(model.swapped(from).map(|s| s.key).as_deref(), want, "{from}");
        }
    }
}
