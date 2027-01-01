// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The drawn geometry of game cells, tagged with the targets of a tome.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use nifly::prelude::*;
use previsibine::asset::AssetSource;
use previsibine::csg::Csg;
use previsibine::generate::Reference;
use previsibine::material::{self, AlphaMip, Header};
use previsibine::scene::{self, DrawnShape, drawn_shapes};
use previsibine::targets;

use crate::cells::{CellLists, Ref, lib_cell};

pub mod casters;
mod combined;

/// A pixel where nothing is drawn.
pub const NONE: u32 = u32::MAX;
/// Drawn geometry that is no tome target.
pub const OTHER: u32 = u32::MAX - 1;
pub const TEST: u32 = 1;
pub const TWO_SIDED: u32 = 2;
pub const WRAP_U: u32 = 4;
pub const WRAP_V: u32 = 8;
pub const DECAL: u32 = 16;
/// A door that opens, left out where the camera has them open.
pub const DOOR: u32 = 32;
/// Triangles per cluster in the game's batched draws of combined geometry.
pub const CLUSTER: usize = 16;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub id: u32,
    pub mat: u32,
    pub alpha: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuMat {
    pub uv: [f32; 4],
    /// Byte offset of the first mip in the texel buffer.
    pub offset: u32,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    pub reference: f32,
    pub flags: u32,
    pub pad: [u32; 2],
}

/// How a shape is drawn.
#[derive(Clone)]
enum Alpha {
    Opaque,
    Tested { cutoff: f32, texture: String, uv: [f32; 4], tile: [bool; 2] },
    /// No depth written: blended, effect shader, alpha below one, or z write off.
    Through { effect: bool },
    /// Alpha tested with no texture alpha to test.
    Untestable,
}

/// What a shape's material says of how it is drawn.
#[derive(Clone)]
struct Drawn {
    alpha: Alpha,
    two_sided: bool,
    decal: bool,
    /// Vertex alpha is no opacity.
    tree: bool,
    /// Shadow passes draw it.
    casts: bool,
}

struct DrawPart {
    uvs: Vec<[f32; 2]>,
    /// Vertex alpha as the alpha test takes it.
    alphas: Vec<f32>,
    triangles: Vec<[u16; 3]>,
    drawn: Drawn,
    /// Only shadow passes draw it.
    hidden: bool,
    /// Its shader reads vertex colours.
    coloured: bool,
    /// Shader name, for listing.
    shader: String,
    /// The bounding sphere its file gives it, in the model's space; none where that is empty, as for a skinned shape.
    bound: Option<([f32; 3], f32)>,
}

#[derive(Default)]
struct Counts {
    parts: [usize; 4],
    tris: [usize; 4],
}

impl Counts {
    fn add(&mut self, a: &Alpha, tris: usize) {
        let k = match a {
            Alpha::Opaque => 0,
            Alpha::Tested { .. } => 1,
            Alpha::Through { .. } => 2,
            Alpha::Untestable => 3,
        };
        self.parts[k] += 1;
        self.tris[k] += tris;
    }
}

fn tested(reference: u8, diffuse: Option<&str>, uv: [f32; 4], tile: [bool; 2]) -> Alpha {
    match diffuse.and_then(|d| material::data_path(d, "textures")) {
        Some(texture) => Alpha::Tested { cutoff: material::cutoff(reference), texture, uv, tile },
        None => Alpha::Untestable,
    }
}

/// As [`shape_alpha`] of a shape with this material, on a reference that has `cutoff`.
fn header_alpha(h: &Header, cutoff: Option<u8>) -> Drawn {
    let alpha = if h.see_through || !h.z_write {
        Alpha::Through { effect: h.effect }
    } else if let Some(reference) = h.test_with(cutoff) {
        tested(reference, h.diffuse.as_deref(), h.uv, h.tile)
    } else {
        Alpha::Opaque
    };
    Drawn { alpha, two_sided: h.two_sided, decal: h.decal, tree: h.tree, casts: h.cast_shadows }
}

fn shape_alpha(
    shape: &View<'_, NiShape>,
    mats: &[String],
    cutoff: Option<u8>,
    headers: &HashMap<String, Header>,
) -> Drawn {
    let shader = shape.shader();
    if let Some(h) = mats.iter().find_map(|m| headers.get(m)) {
        return header_alpha(h, cutoff);
    }
    let bs = shader.as_ref().and_then(|s| s.cast::<nifly::shaders::BsShaderProperty>());
    let two_sided = bs.as_ref().is_some_and(|s| s.get().raw_flags_2() & 0x10 != 0);
    // SLSF1 decal, SLSF1 dynamic decal
    let decal = bs.as_ref().is_some_and(|s| s.get().raw_flags_1() & 0x0C00_0000 != 0);
    if shader.as_ref().is_some_and(|s| s.cast::<nifly::shaders::BsEffectShaderProperty>().is_some()) {
        // SLSF1 environment mapping
        let mapped = bs.as_ref().is_some_and(|s| s.get().raw_flags_1() & 0x80 != 0);
        return Drawn { alpha: Alpha::Through { effect: !mapped && !decal }, two_sided, decal, tree: false, casts: false };
    }
    // SLSF1 cast shadows
    let casts = !decal && bs.as_ref().is_some_and(|s| s.get().raw_flags_1() & 0x200 != 0);
    let alpha = match shape.alpha_property() {
        Some(a) if a.flags().blending() => Alpha::Through { effect: false },
        Some(a) if a.flags().testing() => {
            let diffuse = shape.texture_slot(0).map(|(_, p)| p.to_str_lossy().into_owned());
            tested(a.threshold(), diffuse.as_deref(), [0.0, 0.0, 1.0, 1.0], [true; 2])
        }
        _ => Alpha::Opaque,
    };
    Drawn { alpha, two_sided, decal, tree: false, casts }
}

/// How each part of the models' meshes is drawn, in the order of [`scene::Mesh::parts`]. Models without a mesh are left out.
fn draw_parts(models: &[&scene::Model], meshes: &scene::Meshes, src: &dyn AssetSource) -> HashMap<scene::Model, Vec<DrawPart>> {
    let meshes: Vec<(&scene::Model, &scene::Mesh)> = models.iter().filter_map(|&m| Some((m, meshes.get(m)?.as_ref().ok()?))).collect();
    let file = |m: &scene::Model, p: &scene::Part| p.piece.map_or_else(|| m.path.clone(), |(n, _)| m.parts[n].path.clone());
    let mut files: Vec<_> = meshes.iter().flat_map(|(m, mesh)| mesh.parts.iter().map(|p| file(m, p))).collect();
    files.sort_unstable();
    files.dedup();
    let paths: Vec<String> = files.iter().map(|f| format!("meshes\\{f}")).collect();
    let nifs: HashMap<_, NifFile> = files.into_iter().zip(src.read_all(&paths)).filter_map(|(f, b)| Some((f, NifFile::load(&b?[..], None).ok()?))).collect();
    let shapes: HashMap<_, Vec<_>> = nifs.iter().map(|(f, n)| (f.clone(), drawn_shapes(n).collect())).collect();
    // what each part is drawn from, and the materials it may have
    type From<'a> = (&'a DrawnShape<'a>, Vec<String>, bool);
    let of: Vec<(&scene::Model, Vec<From>)> = meshes
        .iter()
        .filter_map(|&(m, mesh)| {
            let parts = mesh.parts.iter().enumerate().map(|(i, p)| {
                let shape = shapes.get(&file(m, p))?.get(p.piece.map_or(i, |(_, shape)| shape))?;
                let name = shape.shape.shader().map(|s| s.name().to_str_lossy().into_owned());
                let named = |n: String| p.piece.map_or_else(|| m.materials(&n), |(piece, _)| m.materials_in(&m.parts[piece], &n));
                Some((shape, name.map(named).unwrap_or_default(), p.piece.is_some()))
            });
            Some((m, parts.collect::<Option<_>>()?))
        })
        .collect();
    let mut mats: Vec<String> = of.iter().flat_map(|(_, parts)| parts).flat_map(|(_, m, _)| m).cloned().collect();
    mats.sort_unstable();
    mats.dedup();
    let headers: HashMap<String, Header> =
        mats.iter().zip(src.read_all(&mats)).filter_map(|(m, b)| Some((m.clone(), material::header(&b?)?))).collect();
    of.into_iter()
        .map(|(m, parts)| {
            let parts = parts
                .into_iter()
                .map(|(d, mats, pieced)| {
                    let drawn = shape_alpha(&d.shape, &mats, m.cutoff, &headers);
                    let uvs = d.shape.uvs().unwrap_or_default();
                    let uvs = if uvs.len() == d.vertices.len() { uvs } else { vec![[0.0; 2]; d.vertices.len()] };
                    let alphas = match d.shape.vertex_colors() {
                        Some(c) if !drawn.tree && c.len() == d.vertices.len() => c.iter().map(|c| c[3]).collect(),
                        _ => vec![1.0; d.vertices.len()],
                    };
                    let shader = d.shape.shader().map(|s| s.name().to_str_lossy().into_owned()).unwrap_or_default();
                    // that of a piece is not in the model's space
                    let bound = d.shape.cast::<nifly::geometry::BsTriShape>().filter(|_| !pieced).map(|t| t.get().bounds()).filter(|b| b.radius > 0.0).map(|b| {
                        let c = d.transform * b.center;
                        ([c.x, c.y, c.z], b.radius * d.transform.scale)
                    });
                    DrawPart { uvs, alphas, triangles: d.triangles.clone(), drawn, hidden: false, coloured: false, shader, bound }
                })
                .collect();
            (m.clone(), parts)
        })
        .collect()
}

#[derive(Default)]
pub struct Scene {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// See-through shapes of targets, drawn after the rest without writing depth.
    pub through: Vec<u32>,
    /// How many of [`Self::through`], the last ones, are of fog, beams and glows.
    pub effects: usize,
    /// Counter slots: tome targets, or clusters when built with clusters.
    pub targets: usize,
    /// How many of these, the last ones, are of [`Options::loose`].
    pub loose: usize,
    /// Of each target of the tome, or of those it would have where there is none: its id, its box, and the hash of the combined mesh
    /// and the shape in it that it stands for.
    pub ids: Vec<u32>,
    pub boxes: Vec<uvd::Aabb>,
    pub meshes: Vec<Option<(u32, usize)>>,
    /// Per cluster: its target, the part instance it is from and its index in it, tab separated.
    pub labels: Vec<String>,
    /// The winding that faces the camera; none: every triangle two sided.
    pub front: Option<wgpu::FrontFace>,
    /// What the scene is made of and what is missing, for a person to read.
    pub notes: Vec<String>,
    /// Set when the meshes do not belong to the tome.
    pub misfit: Option<String>,
    /// Per cluster, whether the generator takes its part as an occluder: `yes` or what rules it out.
    pub occludes: Vec<&'static str>,
    pub mats: Vec<GpuMat>,
    pub texels: Vec<u8>,
}

/// Material slots: the four opaque ones (two sided adds 1, decal 2), then one per alpha tested texture, transform,
/// sidedness and decal flag.
struct Materials {
    slots: Vec<GpuMat>,
    by_key: HashMap<String, u32>,
    mips: HashMap<String, Option<Vec<AlphaMip>>>,
    texels: Vec<u8>,
}

impl Materials {
    /// With the first `solid` slots of [`solid_slot`] and the textures that alpha tests of `parts` read.
    fn new<'a>(parts: impl Iterator<Item = &'a DrawPart>, solid: u32, src: &dyn AssetSource, max_texture: usize) -> Self {
        let mut textures: Vec<String> = parts
            .filter_map(|p| match &p.drawn.alpha {
                Alpha::Tested { texture, .. } => Some(texture.clone()),
                _ => None,
            })
            .collect();
        textures.sort_unstable();
        textures.dedup();
        let mips = textures
            .iter()
            .zip(src.read_textures(&textures, max_texture as u32))
            .map(|(t, b)| (t.clone(), b.and_then(|b| material::alpha_mips(&b, max_texture, 16)).filter(|m| !m.is_empty())))
            .collect();
        let slot = |k| GpuMat {
            uv: [0.0, 0.0, 1.0, 1.0],
            offset: 0,
            width: 0,
            height: 0,
            levels: 0,
            reference: 0.0,
            flags: if k & 1 != 0 { TWO_SIDED } else { 0 } | if k & 2 != 0 { DECAL } else { 0 } | if k & 4 != 0 { DOOR } else { 0 },
            pad: [0; 2],
        };
        Self { slots: (0..solid).map(slot).collect(), by_key: HashMap::new(), mips, texels: Vec::new() }
    }

    fn slot(&mut self, a: &Alpha, two_sided: bool, decal: bool, door: bool) -> Option<u32> {
        match a {
            Alpha::Opaque => Some(solid_slot(two_sided, decal, door)),
            Alpha::Tested { cutoff, texture, uv, tile } => {
                let key = format!("{texture}|{cutoff}|{uv:?}|{tile:?}|{two_sided}|{decal}|{door}");
                if let Some(&s) = self.by_key.get(&key) {
                    return Some(s);
                }
                let mips = self.mips.get(texture)?.as_ref()?;
                let offset = self.texels.len() as u32;
                for m in mips {
                    self.texels.extend_from_slice(&m.alpha);
                }
                let flags = TEST
                    | if two_sided { TWO_SIDED } else { 0 }
                    | if decal { DECAL } else { 0 }
                    | if door { DOOR } else { 0 }
                    | if tile[0] { WRAP_U } else { 0 }
                    | if tile[1] { WRAP_V } else { 0 };
                self.slots.push(GpuMat {
                    uv: *uv,
                    offset,
                    width: mips[0].width as u32,
                    height: mips[0].height as u32,
                    levels: mips.len() as u32,
                    reference: *cutoff,
                    flags,
                    pad: [0; 2],
                });
                let s = self.slots.len() as u32 - 1;
                self.by_key.insert(key, s);
                Some(s)
            }
            Alpha::Through { .. } | Alpha::Untestable => None,
        }
    }
}

fn terrain(vertices: usize, triangles: Vec<[u16; 3]>) -> DrawPart {
    let drawn = Drawn { alpha: Alpha::Opaque, two_sided: false, decal: false, tree: false, casts: true };
    DrawPart { uvs: vec![[0.0; 2]; vertices], alphas: vec![1.0; vertices], triangles, drawn, hidden: false, coloured: false, shader: "terrain".into(), bound: None }
}

fn solid_slot(two_sided: bool, decal: bool, door: bool) -> u32 {
    two_sided as u32 + 2 * decal as u32 + 4 * door as u32
}

/// A box on the map: least and greatest x and y.
pub type Region = ([f32; 2], [f32; 2]);

pub struct Options {
    /// The exterior cluster the tome is for; none for an interior.
    pub region: Option<Region>,
    pub settings: previsibine::previs::Settings,
    /// Every drawn triangle, see-through ones too, goes to [`Scene::indices`], tagged with its [`CLUSTER`] triangle cluster.
    pub clusters: bool,
    /// Geometry of targets past the region stays theirs.
    pub whole: bool,
    /// Units the box of a source shape may differ by from that of the combined instance it is taken for; one with none so near, or
    /// none at all, is drawn as its file holds it.
    pub match_by: f32,
    /// Matches shapes by their surface too, see [`targets::instances_of`].
    pub surface: bool,
    /// Units within which two parts of a model are copies of each other, 0 for none but exact ones.
    pub twins: f32,
    /// Combined meshes are drawn as their files hold them, not as the source parts they match.
    pub own: bool,
    /// Doors that open are marked [`DOOR`].
    pub doors: bool,
    /// Placed references drawn that are no targets: 0 none, 1 doors that lead elsewhere, 2 every door, 3 also the other kinds
    /// that can hide something, 4 as 3 without doors that lead nowhere.
    pub placed: u8,
    /// Each shape of a reference no tome has a say in is counted like a target, after the tomes' own, by its reference's form id and the
    /// cube around its bounding sphere, which the game holds against the depth the query leaves.
    pub loose: bool,
    /// Widest texture level used for alpha tests.
    pub max_texture: usize,
    pub front: Option<wgpu::FrontFace>,
    /// See-through shapes of targets are kept.
    pub through: bool,
    /// Form ids of targets whose see-through shapes are drawn solid.
    pub solid: Vec<u32>,
    pub tested_opaque: bool,
    /// Targets whose shapes are noted.
    pub listed: Vec<u32>,
    pub note_shared: bool,
    pub note_missing: bool,
}

impl Options {
    pub fn new(region: Option<Region>, settings: previsibine::previs::Settings) -> Self {
        Self {
            region,
            settings,
            clusters: false,
            whole: false,
            match_by: 8.0,
            surface: false,
            twins: 0.0,
            own: false,
            doors: false,
            placed: 0,
            loose: false,
            max_texture: 1024,
            front: Some(wgpu::FrontFace::Ccw),
            through: true,
            solid: Vec::new(),
            tested_opaque: false,
            listed: Vec::new(),
            note_shared: false,
            note_missing: false,
        }
    }
}

/// The targets of all tomes, each id once, with the box the first tome that has it gives it.
fn together(tomes: Vec<(Vec<uvd::Aabb>, Vec<u32>)>) -> (Vec<uvd::Aabb>, Vec<u32>) {
    let mut known = HashSet::new();
    tomes.into_iter().flat_map(|(boxes, ids)| boxes.into_iter().zip(ids).collect::<Vec<_>>()).filter(|(_, id)| known.insert(*id)).unzip()
}

/// The drawn geometry of `cells`, each vertex tagged with its target's index in what `tomes` hold together or [`OTHER`]. Without a tome the targets
/// are those one would have. `refs` are the cells' references as dumped.
pub fn load(
    cells: &[(CellLists, Vec<Reference>)],
    refs: &[Vec<Ref>],
    tomes: &[uvd::Tome],
    src: &dyn AssetSource,
    csgs: &[Csg],
    opt: &Options,
) -> Result<Scene, String> {
    let notes = RefCell::new(Vec::new());
    let note = |s: String| notes.borrow_mut().push(s);
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let meshes = scene::load_meshes(cells.iter().flat_map(|(_, r)| r).map(|r| &r.model), src, opt.settings.max_cut);
    let region = opt.region;
    let derived = previsibine::generate::scene_targets(&lib, region, src, csgs, &meshes).map_err(|e| e.to_string())?;
    // what a cluster's targets stand for; the rest of their geometry only occludes, unless neighbours are drawn with it
    let m = previsibine::generate::REGION_MARGIN;
    let clip = region.filter(|_| !opt.whole).map(|(lo, hi)| (lo.map(|v| v - m), hi.map(|v| v + m)));

    // per cell, as generate::targets reads them: sources and the instances of each combined shape
    let mut per_cell = Vec::new();
    // and what is drawn of the combined shapes as their files hold it
    let mut own: Vec<Vec<Vec<combined::Object>>> = Vec::new();
    // of each combined shape of a cell, its mesh and its place there
    let mut shape_of: Vec<Vec<(u32, usize)>> = Vec::new();
    let (mut match_errors, mut mismatched, mut lost) = ([0usize; 6], 0usize, 0usize);
    let mut shared = [0usize; 3];
    for (lists, lib_refs) in cells {
        let names: Vec<String> =
            lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
        let nif_bytes = src.read_all(&names);
        let nifs: Vec<&[u8]> = nif_bytes.iter().filter_map(Option::as_deref).collect();
        let mut of = Vec::new();
        for (&hash, bytes) in lists.xcri.iter().zip(&nif_bytes) {
            match bytes {
                Some(b) => {
                    let n = previsibine::nifraw::Nif::parse(b).and_then(|n| n.packed_shaders()).map_err(|e| format!("combined mesh {hash:08x}: {e}"))?.len();
                    of.extend((0..n).map(|i| (hash, i)));
                }
                None if opt.own => note(format!("missing: combined mesh {hash:08x} of cell {:06X}:{}", lists.cell, lists.plugin)),
                None => {}
            }
        }
        shape_of.push(of);
        if opt.own {
            let (shapes, missing) = combined::shapes(&nifs, csgs, src, false).map_err(|e| e.to_string())?;
            missing.iter().for_each(|m| note(format!("missing: {m}, in cell {:06X}:{}", lists.cell, lists.plugin)));
            own.push(shapes);
            per_cell.push((Vec::new(), Vec::new()));
            continue;
        }
        let src_refs: Vec<usize> =
            (0..lib_refs.len()).filter(|&i| meshes.get(&lib_refs[i].model).is_some_and(|m| m.is_ok())).collect();
        let sources: Vec<targets::Source> = src_refs
            .iter()
            .map(|&i| targets::Source {
                placement: lib_refs[i].placement,
                mesh: meshes[&lib_refs[i].model].as_ref().expect("ok"),
            })
            .collect();
        let mut shapes = targets::instances_of(&nifs, &sources, csgs, None, opt.surface, opt.twins).map_err(|e| e.to_string())?;
        // a part is the instance's only if it lies where the instance's own geometry does
        let mut strays = HashSet::new();
        let mut gone = HashSet::new();
        for (n, k, inst) in shapes.iter_mut().enumerate().flat_map(|(n, s)| s.iter_mut().enumerate().map(move |(k, i)| (n, k, i))) {
            // nothing to draw it from but the combined mesh itself
            let Some((s, j)) = inst.part else {
                gone.insert((n, k));
                strays.insert((n, k));
                continue;
            };
            let (lo, hi) = inst.bounds;
            if (0..3).any(|k| lo[k] > hi[k]) {
                continue;
            }
            let m = sources[s].placement.matrix();
            let (mut plo, mut phi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for v in sources[s].mesh.parts[j].vertices.iter().map(|v| sources[s].placement.apply(&m, *v)) {
                (plo, phi) = (std::array::from_fn(|k| plo[k].min(v[k])), std::array::from_fn(|k| phi[k].max(v[k])));
            }
            let e = (0..3).map(|k| (plo[k] - lo[k]).abs().max((phi[k] - hi[k]).abs())).fold(0f32, f32::max);
            match_errors[[0.5, 2.0, 8.0, 32.0, 128.0].partition_point(|&t| t <= e)] += 1;
            if e > opt.match_by {
                inst.part = None;
                strays.insert((n, k));
                if opt.note_missing {
                    let r = &lib_refs[src_refs[s]];
                    note(format!("stray\t{:08x}\t{:?}\t{:?}\t{e}\t{:08x}\t{}", lib[per_cell.len()].combined_id(n as u32), inst.pos, inst.bounds, r.form_id, r.model));
                }
            }
        }
        mismatched += strays.len() - gone.len();
        lost += gone.len();
        let shadow = targets::shadow_only(&nifs).map_err(|e| e.to_string())?;
        own.push(if strays.is_empty() { Vec::new() } else { combined::shapes(&nifs, csgs, src, false).map_err(|e| e.to_string())?.0 });
        if opt.note_missing {
            for &(n, k) in &gone {
                note(format!("gone\t{:08x}\t{:?}", lib[per_cell.len()].combined_id(n as u32), shapes[n][k].pos));
            }
        }
        for (n, shape) in own[per_cell.len()].iter_mut().enumerate() {
            shape.iter_mut().for_each(|o| {
                let mut k = o.first..;
                o.instances.retain(|_| strays.contains(&(n, k.next().expect("endless"))));
            });
        }
        for (n, shape) in shapes.iter_mut().enumerate() {
            let mut k = 0..;
            shape.retain(|_| !strays.contains(&(n, k.next().expect("endless"))));
        }
        shapes.iter_mut().zip(shadow).filter(|(_, s)| *s).for_each(|(s, _)| s.clear());
        // instances that share a part with another, and those of them whose model holds an unused copy of the part
        let mut users: HashMap<(usize, usize), usize> = HashMap::new();
        shapes.iter().flatten().filter_map(|i| i.part).for_each(|p| *users.entry(p).or_default() += 1);
        let corners = |s: usize, j: usize| {
            let mesh = sources[s].mesh;
            let mut all: Vec<[u32; 3]> = mesh.tris[mesh.parts[j].tris.clone()].iter().flatten().map(|v| v.map(f32::to_bits)).collect();
            all.sort_unstable();
            all
        };
        for (&(s, j), &n) in users.iter().filter(|(_, n)| **n > 1) {
            let parts = &sources[s].mesh.parts;
            let twin = (0..parts.len()).any(|t| t != j && parts[t].triangles == parts[j].triangles && !users.contains_key(&(s, t)) && corners(s, t) == corners(s, j));
            if opt.note_shared && shared[0] < 60 {
                let r = &lib_refs[src_refs[s]];
                let who: Vec<String> = shapes
                    .iter()
                    .enumerate()
                    .flat_map(|(k, v)| v.iter().map(move |i| (k, i)))
                    .filter(|(_, i)| i.part == Some((s, j)))
                    .map(|(k, i)| format!("shape {k} {:.1?}..{:.1?}", i.bounds.0, i.bounds.1))
                    .collect();
                let all: Vec<String> = (0..parts.len())
                    .map(|t| {
                        let same = corners(s, t).iter().zip(&corners(s, j)).filter(|(a, b)| a == b).count();
                        format!("#{t} {} tris {} users decal {} opaque {}, same corners {same}", parts[t].triangles, users.get(&(s, t)).copied().unwrap_or(0), parts[t].decal, scene::opaque(&parts[t]))
                    })
                    .collect();
                note(format!("shared\t{:08x}\t{}#{j}\t{} tris\t{}\t{}", r.form_id, r.model, parts[j].triangles, who.join("; "), all.join("; ")));
            }
            shared[0] += n;
            shared[1] += usize::from(twin) * n;
            shared[2] += usize::from(twin && scene::opaque(&parts[j]) && !parts[j].decal);
        }
        per_cell.push((src_refs, shapes));
    }

    if !opt.own {
    note(format!("instances sharing a part with another: {}, of them with an unused copy of the part in the model: {} ({} such parts solid)", shared[0], shared[1], shared[2]));
    note(format!("instance against part boxes: differ by <0.5 {}, <2 {}, <8 {}, <32 {}, <128 {}, more {}; {mismatched} over PVB_PIXEL_MATCH and {lost} matching none drawn from the combined mesh", match_errors[0], match_errors[1], match_errors[2], match_errors[3], match_errors[4], match_errors[5]));
    }
    let targets_of = |t: &uvd::Tome| Ok((t.target_boxes()?, t.target_ids()?.iter().map(|i| i.get()).collect()));
    let (tboxes, tids) = if tomes.is_empty() {
        derived.iter().map(|t| (t.aabb, t.id)).unzip()
    } else {
        together(tomes.iter().map(targets_of).collect::<Result<_, std::io::Error>>().map_err(|e| e.to_string())?)
    };
    let by_id: HashMap<u32, usize> = tids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    // derived target id -> tome index: by id, else the closest unclaimed box within 2 units
    let mut index: HashMap<u32, u32> = HashMap::new();
    let mut claimed = vec![false; tids.len()];
    let (mut by_box, mut box_disagree) = (0, 0);
    let err = |a: &uvd::Aabb, b: &uvd::Aabb| {
        (0..3).map(|k| (a.min[k] - b.min[k]).abs().max((a.max[k] - b.max[k]).abs())).fold(0.0f32, f32::max)
    };
    for t in &derived {
        if let Some(&i) = by_id.get(&t.id) {
            index.insert(t.id, i as u32);
            claimed[i] = true;
        }
    }
    for t in &derived {
        let best = (0..tids.len())
            .filter(|&j| err(&t.aabb, &tboxes[j]) < 2.0)
            .min_by(|&a, &b| err(&t.aabb, &tboxes[a]).total_cmp(&err(&t.aabb, &tboxes[b])));
        match (index.get(&t.id), best) {
            (Some(&i), Some(j)) if i as usize != j && err(&t.aabb, &tboxes[i as usize]) >= 2.0 => box_disagree += 1,
            (None, Some(j)) if !claimed[j] => {
                index.insert(t.id, j as u32);
                claimed[j] = true;
                by_box += 1;
            }
            _ => {}
        }
    }
    let far_boxes =
        derived.iter().filter(|t| index.get(&t.id).is_some_and(|&i| err(&t.aabb, &tboxes[i as usize]) >= 2.0)).count();
    note(format!(
        "targets: {} derived, {} in tome; {} mapped ({by_box} by box), {} tome targets unmapped; \
         {far_boxes} mapped by id with box error >= 2 ({box_disagree} of them closer to another tome box)",
        derived.len(),
        tids.len(),
        index.len(),
        claimed.iter().filter(|c| !**c).count(),
    ));
    let misfit = (box_disagree * 20 > index.len()).then(|| {
        format!("{box_disagree} of {} mapped targets lie closer to another tome box: the meshes do not match the tome", index.len())
    });

    // what is drawn: combined shapes, physics references, other occluding statics, terrain and what the options add
    let mut models: Vec<&scene::Model> = Vec::new();
    let mut drawn_refs: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new();
    for (c, (lists, lib_refs)) in cells.iter().enumerate() {
        let refs = &refs[c];
        let physics: Vec<usize> = lists.xpri.iter().filter_map(|&id| refs.iter().position(|r| r.form_id == id)).collect();
        let occluders: Vec<usize> = (0..refs.len())
            .filter(|&i| (refs[i].occludes() || stands(&refs[i], opt.placed) || opt.loose && apart(&refs[i])) && refs[i].precombined.is_none() && !lists.xpri.contains(&refs[i].form_id))
            .collect();
        models.extend(physics.iter().chain(&occluders).map(|&i| &refs[i].model));
        for shape in &per_cell[c].1 {
            models.extend(shape.iter().filter_map(|i| i.part).map(|(s, _)| &lib_refs[per_cell[c].0[s]].model));
        }
        drawn_refs.push((c, physics, occluders));
    }
    models.sort_unstable();
    models.dedup();
    let parts = draw_parts(&models, &meshes, src);
    let front = opt.front;
    let drawn = parts.values().flatten().chain(own.iter().flatten().flatten().map(|o| &o.part));
    let mut mats = Materials::new(drawn, if opt.doors { 8 } else { 4 }, src, opt.max_texture);
    let mut sc = Scene {
        vertices: Vec::new(),
        indices: Vec::new(),
        through: Vec::new(),
        effects: 0,
        targets: tids.len(),
        loose: 0,
        meshes: vec![None; tids.len()],
        ids: tids,
        boxes: tboxes,
        labels: Vec::new(),
        front,
        notes: Vec::new(),
        misfit,
        occludes: Vec::new(),
        mats: Vec::new(),
        texels: Vec::new(),
    };
    let (through, clusters) = (opt.through, opt.clusters);
    let listed = sc.targets as u32;
    let mut counts = Counts::default();
    let mut effects = Vec::new();
    let mut untestable_textures: BTreeMap<String, usize> = BTreeMap::new();
    let mut add = |sc: &mut Scene,
                   part: &DrawPart,
                   door: bool,
                   vertices: &[[f32; 3]],
                   place: &dyn Fn([f32; 3]) -> [f32; 3],
                   id: u32,
                   label: &dyn Fn() -> (String, &'static str)| {
        let alpha = match &part.drawn.alpha {
            Alpha::Tested { .. } if opt.tested_opaque => Alpha::Opaque,
            Alpha::Through { .. } if sc.ids.get(id as usize).is_some_and(|i| opt.solid.contains(i)) => Alpha::Opaque,
            Alpha::Tested { texture, .. } if mats.mips.get(texture).is_none_or(Option::is_none) => {
                *untestable_textures.entry(texture.clone()).or_default() += 1;
                Alpha::Untestable
            }
            a => a.clone(),
        };
        counts.add(&alpha, part.triangles.len());
        if opt.listed.contains(&id) {
            let kind = match &alpha {
                Alpha::Opaque => "opaque".to_owned(),
                Alpha::Tested { cutoff, texture, .. } => format!("tested {cutoff} {texture}"),
                Alpha::Through { .. } => "see-through".to_owned(),
                Alpha::Untestable => "untestable".to_owned(),
            };
            note(format!(
                "target {id}: {} tris, {kind}, two sided {}, decal {}, shader {:?}",
                part.triangles.len(),
                part.drawn.two_sided,
                part.drawn.decal,
                part.shader
            ));
        }
        let two_sided = part.drawn.two_sided || front.is_none();
        let decal = part.drawn.decal;
        let (mat, list, through_list) = match mats.slot(&alpha, two_sided, decal, door) {
            Some(m) => (m, &mut sc.indices, false),
            None if clusters && through && matches!(alpha, Alpha::Through { .. }) => {
                (solid_slot(two_sided, decal, door), &mut sc.indices, false)
            }
            None if through && matches!(alpha, Alpha::Through { .. }) && id < OTHER => {
                let list = if matches!(alpha, Alpha::Through { effect: true }) { &mut effects } else { &mut sc.through };
                (solid_slot(two_sided, decal, door), list, true)
            }
            None => return,
        };
        if clusters {
            let target = if id < OTHER { id.to_string() } else { "other".to_owned() };
            let (label, occludes) = label();
            for (c, chunk) in part.triangles.chunks(CLUSTER).enumerate() {
                let cluster = sc.labels.len() as u32;
                sc.labels.push(format!("{target}\t{label}\t{c}"));
                sc.occludes.push(occludes);
                for i in chunk.iter().flatten().map(|&i| usize::from(i)) {
                    list.push(sc.vertices.len() as u32);
                    sc.vertices.push(Vertex { pos: place(vertices[i]), uv: part.uvs[i], id: cluster, mat, alpha: part.alphas[i] });
                }
            }
            return;
        }
        let base = sc.vertices.len() as u32;
        sc.vertices.extend(vertices.iter().zip(&part.uvs).zip(&part.alphas).map(|((v, uv), &alpha)| Vertex {
            pos: place(*v),
            uv: *uv,
            id,
            mat,
            alpha,
        }));
        let Some(clip) = clip.filter(|_| id < listed) else {
            list.extend(part.triangles.iter().flat_map(|t| t.map(|i| base + u32::from(i))));
            return;
        };
        let mut outside = Vec::new();
        for t in &part.triangles {
            let tri = t.map(|i| sc.vertices[(base + u32::from(i)) as usize].pos);
            if targets::touches(tri, clip) {
                list.extend(t.map(|i| base + u32::from(i)));
            } else if !through_list {
                outside.push(*t);
            }
        }
        if !outside.is_empty() {
            let other = sc.vertices.len() as u32;
            let copies: Vec<Vertex> =
                sc.vertices[base as usize..other as usize].iter().map(|v| Vertex { id: OTHER, ..*v }).collect();
            sc.vertices.extend(copies);
            list.extend(outside.iter().flat_map(|t| t.map(|i| other + u32::from(i))));
        }
    };
    let settings = &opt.settings;
    let mut missing_parts = 0;
    let mut unmapped_physics = 0;
    let (mut n_shapes, mut n_physics, mut n_occluders) = (0, 0, 0);
    for (c, physics, occluders) in &drawn_refs {
        let (lists, lib_refs) = &cells[*c];
        let (src_refs, shapes) = &per_cell[*c];
        n_shapes += shapes.len().max(own[*c].len());
        for (n, &of) in shape_of[*c].iter().enumerate() {
            if let Some(&i) = index.get(&lib[*c].combined_id(n as u32)) {
                sc.meshes[i as usize] = Some(of);
            }
        }
        for (n, shape) in own[*c].iter().enumerate() {
            let combined = lib[*c].combined_id(n as u32);
            let id = index.get(&combined).copied().unwrap_or(OTHER);
            for o in shape {
                for i in &o.instances {
                    add(&mut sc, &o.part, false, &o.vertices, &|v| combined::place(i, v), id, &|| (format!("{combined:08x} {:?}\t{}", i.t, o.part.shader), if opt.own { "yes" } else { "elsewhere" }));
                }
            }
        }
        for (n, shape) in shapes.iter().enumerate() {
            let combined = lib[*c].combined_id(n as u32);
            let id = index.get(&combined).copied().unwrap_or(OTHER);
            for inst in shape {
                let (s, j) = inst.part.expect("the others are drawn from the combined mesh");
                let r = &lib_refs[src_refs[s]];
                let Some(part) = parts.get(&r.model).and_then(|p| p.get(j)) else {
                    missing_parts += 1;
                    if opt.listed.contains(&id) {
                        note(format!("target {id}: {} part {j} not drawn", r.model));
                    }
                    continue;
                };
                let verts = &meshes[&r.model].as_ref().expect("source mesh").parts[j].vertices;
                let [x, y, z] = inst.pos;
                let label = || {
                    let mesh = meshes[&r.model].as_ref().expect("source mesh");
                    (format!("{combined:08x} {x} {y} {z}\t{}#{j}", r.model), occludes(settings, r.occludes(), &r.placement, mesh, j))
                };
                let m = r.placement.matrix();
                add(&mut sc, part, false, verts, &|v| r.placement.apply(&m, v), id, &label);
            }
        }
        let refs = &refs[*c];
        n_physics += physics.len();
        n_occluders += occluders.len();
        for &i in physics.iter().chain(occluders) {
            let r = &refs[i];
            let id = if r.precombined.is_some() || !lists.xpri.contains(&r.form_id) {
                OTHER
            } else {
                index.get(&r.form_id).copied().unwrap_or_else(|| {
                    unmapped_physics += 1;
                    OTHER
                })
            };
            let (Some(dp), Some(Ok(mesh))) = (parts.get(&r.model), meshes.get(&r.model)) else { continue };
            let pl = r.placement();
            let door = opt.doors && r.opens();
            let m = pl.matrix();
            for (j, (part, mp)) in dp.iter().zip(&mesh.parts).enumerate() {
                let id = if opt.loose && r.precombined.is_none() && !lists.xpri.contains(&r.form_id) && apart(r) {
                    let (centre, radius) = part.bound.unwrap_or_else(|| around(&mp.vertices));
                    let (c, reach) = (pl.apply(&m, centre), radius * pl.scale);
                    sc.ids.push(r.form_id);
                    sc.boxes.push(uvd::Aabb { min: c.map(|v| v - reach), max: c.map(|v| v + reach) });
                    sc.targets += 1;
                    sc.loose += 1;
                    sc.targets as u32 - 1
                } else {
                    id
                };
                let label =
                    || (format!("ref {:08x}\t{}#{j}", r.form_id, r.model), occludes(settings, r.occludes(), &pl, mesh, j));
                add(&mut sc, part, door, &mp.vertices, &|v| pl.apply(&m, v), id, &label);
            }
        }
        if let (Some((vertices, triangles)), Some(land)) = (lib[*c].land_grid(), &lib[*c].land) {
            let part = terrain(vertices.len(), triangles);
            let id = index.get(&land.form_id).copied().unwrap_or(OTHER);
            let label = || (format!("land {:08x}\tterrain", land.form_id), "yes");
            add(&mut sc, &part, false, &vertices, &|v| v, id, &label);
        }
    }
    sc.effects = effects.len();
    sc.through.append(&mut effects);
    if clusters {
        sc.targets = sc.labels.len();
    }
    sc.mats = std::mem::take(&mut mats.slots);
    sc.texels = std::mem::take(&mut mats.texels);
    let kinds = ["opaque", "alpha tested", "see-through", "untestable (dropped)"];
    let summary: Vec<String> =
        kinds
            .iter()
            .enumerate()
            .map(|(k, n)| format!("{n} {} parts / {} tris", counts.parts[k], counts.tris[k]))
            .collect();
    note(format!(
        "drawn: {n_shapes} combined shapes, {n_physics} physics refs ({unmapped_physics} not in tome), {n_occluders} \
         other occluders; {missing_parts} instances of parts their models do not have"
    ));
    note(format!("parts: {}", summary.join(", ")));
    note(format!(
        "untestable textures: {}",
        untestable_textures.iter().map(|(t, n)| format!("{t} x{n}")).collect::<Vec<_>>().join(", ")
    ));
    note(format!(
        "{} vertices, {} triangles, {} see-through target triangles, {} materials, {} texel bytes",
        sc.vertices.len(),
        sc.indices.len() / 3,
        sc.through.len() / 3,
        sc.mats.len(),
        sc.texels.len()
    ));
    sc.notes = notes.into_inner();
    Ok(sc)
}

/// Whether a reference no tome target stands for is drawn as placed at `level`, see [`Options::placed`].
pub fn stands(r: &Ref, level: u8) -> bool {
    r.facts.ref_flags & (0x20 | 0x800) == 0
        && match r.base_type.as_str() {
            "DOOR" => matches!(level, 2 | 3) || level > 0 && r.facts.load_door,
            "STAT" | "SCOL" | "FURN" | "CONT" | "ACTI" | "MSTT" | "TERM" => level > 2 && !r.model.path.to_ascii_lowercase().starts_with("marker"),
            _ => false,
        }
}

/// Whether a reference that is neither combined nor listed is one the game draws from its own file.
fn apart(r: &Ref) -> bool {
    // deleted or switched off; a base that is a marker
    let path = r.model.path.to_ascii_lowercase();
    r.facts.ref_flags & (0x20 | 0x800) == 0 && r.facts.base_flags & 0x80_0000 == 0 && !path.starts_with("marker") && !path.contains("editormarkers")
}

/// The sphere around the box of `vertices`.
fn around(vertices: &[[f32; 3]]) -> ([f32; 3], f32) {
    let (lo, hi) = vertices.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), v| (std::array::from_fn(|k| lo[k].min(v[k])), std::array::from_fn(|k| hi[k].max(v[k]))));
    let c: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    (c, vertices.iter().map(|v| (0..3).map(|k| (v[k] - c[k]).powi(2)).sum::<f32>()).fold(0.0, f32::max).sqrt())
}

fn occludes(s: &previsibine::previs::Settings, kind: bool, at: &scene::Placement, mesh: &scene::Mesh, part: usize) -> &'static str {
    if !kind {
        "kind"
    } else if !s.solid(&mesh.parts[part]) {
        "see-through"
    } else if !s.occludes(at, mesh) {
        "small"
    } else {
        "yes"
    }
}

#[cfg(test)]
mod tests {
    use previsibine::generate::BaseKind;
    use previsibine::keys::{Place, Rooms};
    use previsibine::precombine::{self, Join, Placed, RefFacts};

    use super::*;

    struct Files(HashMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    /// The places along y of what is drawn for the one target of a wall combined at `built` and since at `now`, and of the rest.
    fn drawn(built: f32, now: Option<f32>) -> (Vec<f32>, Vec<f32>) {
        let mut nif = NifFile::create(NifVersion::FALLOUT_4);
        let corners = [[-200.0, 0.0], [200.0, 0.0], [200.0, 400.0], [-200.0, 400.0]].map(|[x, z]| vec3(x, 0.0, z));
        nif.create_shape("wall", &corners, &[[0, 1, 2], [0, 2, 3]], Some(&[[0.0; 2]; 4]), None).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        nif.save(&mut bytes, None).unwrap();
        let mut src = Files(HashMap::from([("meshes\\wall.nif".to_owned(), bytes.into_inner())]));

        let model = scene::Model { path: "wall.nif".into(), ..Default::default() };
        let at = |y: f32| scene::Placement { pos: [0.0, y, 0.0], rot: [0.0; 3], scale: 1.0 };
        let facts = RefFacts { static_base: true, ..Default::default() };
        let placed = [Placed { form_id: 5, facts, placement: at(built), model: &model, remap: None, leaf: None, listed: false }];
        let (made, apart) = precombine::combine(1, "A.esm", &Place::Interior(&Rooms::default()), &placed, &src, None, &Join::default());
        assert_eq!((made.meshes.len(), apart.len()), (1, 0));
        let xcri = made.meshes.iter().map(|m| m.key).collect();
        src.0.extend(made.meshes.into_iter().map(|m| (m.file.path, m.file.bytes)));

        let lists = CellLists { cell: 1, plugin: "A.esm".into(), xpri: Vec::new(), xcri, grid: None, land: None, default_land: None, rooms: Vec::new(), around: Vec::new(), threshold: None };
        let r = now.map(|y| Reference { form_id: 5, kind: BaseKind::Static, model, placement: at(y), obnd: None, permanent: true, non_occluder: false, shuts: false });
        let sc = load(&[(lists, r.into_iter().collect())], &[Vec::new()], &[], &src, &[], &Options::new(None, Default::default())).unwrap();
        assert_eq!(sc.ids, [0xFD00_0000]);
        let (own, rest): (Vec<Vertex>, Vec<Vertex>) = sc.indices.iter().map(|&i| sc.vertices[i as usize]).partition(|v| v.id == 0);
        (own.iter().map(|v| v.pos[1]).collect(), rest.iter().map(|v| v.pos[1]).collect())
    }

    #[test]
    fn the_parts_of_a_collection_are_drawn_as_its_mesh_has_them() {
        let file = |ys: &[f32]| {
            let corners: Vec<_> = ys.iter().flat_map(|&y| [[-200.0, 0.0], [200.0, 0.0], [200.0, 400.0], [-200.0, 400.0]].map(|[x, z]| vec3(x, y, z))).collect();
            let triangles: Vec<[u16; 3]> = (0..ys.len() as u16).flat_map(|n| [[0, 1, 2], [0, 2, 3]].map(|t| t.map(|i| 4 * n + i))).collect();
            let mut nif = NifFile::create(NifVersion::FALLOUT_4);
            nif.create_shape("wall", &corners, &triangles, Some(&vec![[0.0; 2]; corners.len()]), None).unwrap();
            let mut bytes = std::io::Cursor::new(Vec::new());
            nif.save(&mut bytes, None).unwrap();
            bytes.into_inner()
        };
        let src = Files(HashMap::from([("meshes\\wall.nif".to_owned(), file(&[0.0])), ("meshes\\scol.nif".to_owned(), file(&[0.0, 300.0]))]));
        let at = [0.0, 300.0].map(|y| scene::Placement { pos: [0.0, y, 0.0], rot: [0.0; 3], scale: 1.0 });
        let whole = scene::Model { path: "scol.nif".into(), ..Default::default() };
        let pieced = scene::Model { parts: [scene::Piece::new("wall.nif".into(), None, None, &at)].into(), ..whole.clone() };
        let models = [&whole, &pieced];
        let meshes = scene::load_meshes(models, &src, 1.0);
        let parts = draw_parts(&models, &meshes, &src);
        for (model, sizes) in [(&whole, &[8][..]), (&pieced, &[4, 4])] {
            assert_eq!(meshes[model].as_ref().unwrap().parts.iter().map(|p| p.vertices.len()).collect::<Vec<_>>(), sizes);
            assert_eq!(parts[model].iter().map(|p| p.uvs.len()).collect::<Vec<_>>(), sizes);
        }
    }

    #[test]
    fn a_target_of_two_tomes_is_one() {
        let at = |x: f32| uvd::Aabb { min: [x; 3], max: [x + 1.0; 3] };
        let (boxes, ids) = together(vec![(vec![at(0.0), at(1.0)], vec![7, 9]), (vec![at(5.0), at(6.0)], vec![9, 8])]);
        assert_eq!(ids, [7, 9, 8]);
        assert_eq!(boxes.iter().map(|b| b.min[0]).collect::<Vec<_>>(), [0.0, 1.0, 6.0]);
    }

    #[test]
    fn what_moved_since_it_was_combined_is_drawn_where_the_mesh_has_it() {
        assert_eq!(drawn(0.0, Some(0.0)), (vec![0.0; 6], vec![]));
        assert_eq!(drawn(0.0, Some(119.0)), (vec![0.0; 6], vec![]));
    }

    #[test]
    fn what_no_reference_accounts_for_is_drawn_as_the_mesh_has_it() {
        assert_eq!(drawn(0.0, None), (vec![0.0; 6], vec![]));
    }
}
