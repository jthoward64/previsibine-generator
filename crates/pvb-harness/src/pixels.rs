// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-pixel visibility: a cell's drawn geometry rendered into an ID buffer per pose.

use std::collections::{BTreeMap, HashMap};

use nifly::prelude::*;
use previsibine::asset::AssetSource;
use previsibine::material::{self, AlphaMip, Header};
use previsibine::scene::{self, drawn_shapes};
use previsibine::targets;

use crate::Archives;
use crate::previs::query::View as PoseView;

pub mod in_front;

const NONE: u32 = u32::MAX;
/// Drawn geometry that is no tome target.
const OTHER: u32 = u32::MAX - 1;
const TEST: u32 = 1;
const TWO_SIDED: u32 = 2;
const WRAP_U: u32 = 4;
const WRAP_V: u32 = 8;
const DECAL: u32 = 16;
/// Clip depth scale for decals, drawn over coplanar surfaces.
const DECAL_BIAS: f32 = 1.001;
const NEAR: f32 = 1.0;
/// Triangles per cluster in the game's batched draws of combined geometry.
const CLUSTER: usize = 16;

type Frame = (Vec<u32>, Vec<u32>, Vec<u32>);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 3],
    uv: [f32; 2],
    id: u32,
    mat: u32,
    alpha: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuMat {
    uv: [f32; 4],
    /// Byte offset of the first mip in the texel buffer.
    offset: u32,
    width: u32,
    height: u32,
    levels: u32,
    reference: f32,
    flags: u32,
    pad: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Camera {
    eye: [f32; 4],
    forward: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    /// 1 / tan of the half angles, near plane, decal depth scale.
    k: [f32; 4],
    /// Eye distance within which a fragment behind the nearest surface still ties with it.
    tie: [f32; 4],
}

/// How a shape is drawn.
#[derive(Clone)]
enum Alpha {
    Opaque,
    Tested { cutoff: f32, texture: String, uv: [f32; 4], tile: [bool; 2] },
    /// No depth written: blended, effect shader, alpha below one, or z write off.
    Through,
    /// Alpha tested with no texture alpha to test.
    Untestable,
}

struct DrawPart {
    uvs: Vec<[f32; 2]>,
    /// Vertex alpha as the alpha test takes it.
    alphas: Vec<f32>,
    triangles: Vec<[u16; 3]>,
    alpha: Alpha,
    two_sided: bool,
    decal: bool,
    /// Shader name, for listing.
    shader: String,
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
            Alpha::Through => 2,
            Alpha::Untestable => 3,
        };
        self.parts[k] += 1;
        self.tris[k] += tris;
    }
}

/// How the shape is drawn, whether two sided, whether a decal, whether vertex alpha is no opacity.
fn shape_alpha(
    shape: &View<'_, NiShape>,
    model: &scene::Model,
    headers: &HashMap<String, Header>,
) -> (Alpha, bool, bool, bool) {
    let shader = shape.shader();
    let mats = shader.as_ref().map(|s| model.materials(&s.name().to_str_lossy())).unwrap_or_default();
    if let Some(h) = mats.iter().find_map(|m| headers.get(m)) {
        let alpha = if h.see_through || !h.z_write {
            Alpha::Through
        } else if let Some(reference) = h.test {
            match h.diffuse.as_deref().and_then(|d| material::data_path(d, "textures")) {
                Some(texture) => Alpha::Tested { cutoff: material::cutoff(reference), texture, uv: h.uv, tile: h.tile },
                None => Alpha::Untestable,
            }
        } else {
            Alpha::Opaque
        };
        return (alpha, h.two_sided, h.decal, h.tree);
    }
    let bs = shader.as_ref().and_then(|s| s.cast::<nifly::shaders::BsShaderProperty>());
    let two_sided = bs.as_ref().is_some_and(|s| s.get().raw_flags_2() & 0x10 != 0);
    // SLSF1 decal, SLSF1 dynamic decal
    let decal = bs.as_ref().is_some_and(|s| s.get().raw_flags_1() & 0x0C00_0000 != 0);
    if shader.as_ref().is_some_and(|s| s.cast::<nifly::shaders::BsEffectShaderProperty>().is_some()) {
        return (Alpha::Through, two_sided, decal, false);
    }
    let Some(a) = shape.alpha_property() else { return (Alpha::Opaque, two_sided, decal, false) };
    let alpha = if a.flags().blending() {
        Alpha::Through
    } else if a.flags().testing() {
        let diffuse = shape.texture_slot(0).map(|(_, p)| p.to_str_lossy().into_owned());
        match diffuse.as_deref().and_then(|d| material::data_path(d, "textures")) {
            Some(texture) => {
                Alpha::Tested { cutoff: material::cutoff(a.threshold()), texture, uv: [0.0, 0.0, 1.0, 1.0], tile: [true; 2] }
            }
            None => Alpha::Untestable,
        }
    } else {
        Alpha::Opaque
    };
    (alpha, two_sided, decal, false)
}

/// Every drawn shape of each model, in [`drawn_shapes`] order, as [`scene::Mesh::parse`] numbers parts.
fn draw_parts(models: &[&scene::Model], src: &Archives) -> HashMap<scene::Model, Vec<DrawPart>> {
    let paths: Vec<String> = models.iter().map(|m| format!("meshes\\{}", m.path)).collect();
    let bytes = src.read_all(&paths);
    let nifs: Vec<(scene::Model, Option<NifFile>)> = models
        .iter()
        .zip(bytes)
        .map(|(m, b)| ((*m).to_owned(), b.and_then(|b| NifFile::load(&b[..], None).ok())))
        .collect();
    let mut mats: Vec<String> = nifs
        .iter()
        .filter_map(|(m, n)| Some((m, n.as_ref()?)))
        .flat_map(|(m, n)| {
            drawn_shapes(n)
                .filter_map(|d| Some(m.materials(&d.shape.shader()?.name().to_str_lossy())))
                .flatten()
                .collect::<Vec<_>>()
        })
        .collect();
    mats.sort_unstable();
    mats.dedup();
    let headers: HashMap<String, Header> =
        mats.iter().zip(src.read_all(&mats)).filter_map(|(m, b)| Some((m.clone(), material::header(&b?)?))).collect();
    nifs.into_iter()
        .filter_map(|(m, n)| {
            let n = n?;
            let parts = drawn_shapes(&n)
                .map(|d| {
                    let (alpha, two_sided, decal, tree) = shape_alpha(&d.shape, &m, &headers);
                    let uvs = d.shape.uvs().unwrap_or_default();
                    let uvs = if uvs.len() == d.vertices.len() { uvs } else { vec![[0.0; 2]; d.vertices.len()] };
                    let alphas = match d.shape.vertex_colors() {
                        Some(c) if !tree && c.len() == d.vertices.len() => c.iter().map(|c| c[3]).collect(),
                        _ => vec![1.0; d.vertices.len()],
                    };
                    let shader = d.shape.shader().map(|s| s.name().to_str_lossy().into_owned()).unwrap_or_default();
                    DrawPart { uvs, alphas, triangles: d.triangles, alpha, two_sided, decal, shader }
                })
                .collect();
            Some((m, parts))
        })
        .collect()
}

struct Scene {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    /// See-through shapes of targets, drawn after the rest without writing depth.
    through: Vec<u32>,
    /// Counter slots: tome targets, or clusters when built with clusters.
    targets: usize,
    /// Per cluster: its target, the part instance it is from and its index in it, tab separated.
    labels: Vec<String>,
    /// Per cluster, whether the generator takes its part as an occluder: `yes` or what rules it out.
    occludes: Vec<&'static str>,
    mats: Vec<GpuMat>,
    texels: Vec<u8>,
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
    fn slot(&mut self, a: &Alpha, two_sided: bool, decal: bool) -> Option<u32> {
        match a {
            Alpha::Opaque => Some(two_sided as u32 + 2 * decal as u32),
            Alpha::Tested { cutoff, texture, uv, tile } => {
                let key = format!("{texture}|{cutoff}|{uv:?}|{tile:?}|{two_sided}|{decal}");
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
            Alpha::Through | Alpha::Untestable => None,
        }
    }
}

fn env_or<T: std::str::FromStr>(k: &str, d: T) -> T {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// The cell's drawn geometry, each vertex tagged with its tome target index or [`OTHER`], and the winding that faces
/// the camera (None: every triangle two sided). With `clusters`, every drawn triangle, see-through ones too, is in
/// `indices` instead, tagged with its [`CLUSTER`] triangle cluster.
fn scene(
    refs_tsv: &str,
    tome_path: &str,
    archives: &[String],
    clusters: bool,
) -> Result<(Scene, Option<wgpu::FrontFace>), String> {
    let src = Archives::open(archives)?;
    let cells = crate::read_cells(refs_tsv)?;
    let refs: Vec<Vec<crate::Ref>> = refs_tsv.split(',').map(crate::read_refs).collect::<Result<_, _>>()?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| crate::lib_cell(l, r)).collect();
    let meshes = scene::load_meshes(
        cells.iter().flat_map(|(_, r)| r).map(|r| &r.model),
        &src,
        crate::env_settings().max_cut,
    );
    let maps = crate::env_csg_maps()?;
    let csgs = crate::csgs(&maps)?;
    let region = crate::env_region()?;
    let derived = previsibine::generate::scene_targets(&lib, region, &src, &csgs, &meshes)
        .map_err(|e| e.to_string())?;
    // what a cluster's targets stand for; the rest of their geometry only occludes, unless neighbours are drawn with it
    let m = previsibine::generate::REGION_MARGIN;
    let whole = std::env::var("PVB_PIXEL_WHOLE").is_ok_and(|v| v != "0");
    let clip = region.filter(|_| !whole).map(|(lo, hi)| (lo.map(|v| v - m), hi.map(|v| v + m)));

    // per cell, as generate::targets reads them: sources and the instances of each combined shape
    let mut per_cell = Vec::new();
    let match_tol = env_or("PVB_PIXEL_MATCH", 8f32);
    let (mut match_errors, mut mismatched) = ([0usize; 6], 0usize);
    let mut shared = [0usize; 3];
    for (lists, lib_refs) in &cells {
        let names: Vec<String> =
            lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
        let nif_bytes = src.read_all(&names);
        let nifs: Vec<&[u8]> = nif_bytes.iter().filter_map(Option::as_deref).collect();
        let src_refs: Vec<usize> =
            (0..lib_refs.len()).filter(|&i| meshes.get(&lib_refs[i].model).is_some_and(|m| m.is_ok())).collect();
        let sources: Vec<targets::Source> = src_refs
            .iter()
            .map(|&i| targets::Source {
                placement: lib_refs[i].placement,
                mesh: meshes[&lib_refs[i].model].as_ref().expect("ok"),
            })
            .collect();
        let surface = std::env::var("PVB_PIXEL_SURFACE").is_ok_and(|v| v != "0");
        let mut shapes = targets::instances_of(&nifs, &sources, &csgs, None, surface).map_err(|e| e.to_string())?;
        // a part is the instance's only if it lies where the instance's own geometry does: PVB_PIXEL_MATCH is the most
        // their boxes may differ by, in units; past it the instance counts as without a part
        for inst in shapes.iter_mut().flatten() {
            let (Some((s, j)), (lo, hi)) = (inst.part, inst.bounds) else { continue };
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
            if e > match_tol {
                inst.part = None;
                mismatched += 1;
            }
        }
        let shadow = targets::shadow_only(&nifs).map_err(|e| e.to_string())?;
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
            if std::env::var("PVB_PIXEL_SHARED").is_ok() && shared[0] < 60 {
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
                eprintln!("shared\t{:08x}\t{}#{j}\t{} tris\t{}\t{}", r.form_id, r.model, parts[j].triangles, who.join("; "), all.join("; "));
            }
            shared[0] += n;
            shared[1] += usize::from(twin) * n;
            shared[2] += usize::from(twin && scene::opaque(&parts[j]) && !parts[j].decal);
        }
        per_cell.push((src_refs, shapes));
    }

    eprintln!("instances sharing a part with another: {}, of them with an unused copy of the part in the model: {} ({} such parts solid)", shared[0], shared[1], shared[2]);
    eprintln!("instance against part boxes: differ by <0.5 {}, <2 {}, <8 {}, <32 {}, <128 {}, more {}; {mismatched} over PVB_PIXEL_MATCH taken as without a part", match_errors[0], match_errors[1], match_errors[2], match_errors[3], match_errors[4], match_errors[5]);
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let tboxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let tids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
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
    eprintln!(
        "targets: {} derived, {} in tome; {} mapped ({by_box} by box), {} tome targets unmapped; \
         {far_boxes} mapped by id with box error >= 2 ({box_disagree} of them closer to another tome box)",
        derived.len(),
        tids.len(),
        index.len(),
        claimed.iter().filter(|c| !**c).count(),
    );
    if box_disagree * 20 > index.len() {
        return Err(format!(
            "{box_disagree} of {} mapped targets lie closer to another tome box: the meshes do not match the tome",
            index.len()
        ));
    }

    // what is drawn: combined shapes, physics references, other occluding statics, terrain; with PVB_PIXEL_PLACED=1 doors that lead
    // elsewhere too, with 2 every door, shut, with 3 all that is not disabled of the other kinds that can hide something,
    // with 4 as with 3 but doors that lead nowhere left out, open
    let placed: u8 = env_or("PVB_PIXEL_PLACED", 0);
    let mut models: Vec<&scene::Model> = Vec::new();
    let mut drawn_refs: Vec<(usize, Vec<usize>, Vec<usize>)> = Vec::new();
    for (c, (lists, lib_refs)) in cells.iter().enumerate() {
        let refs = &refs[c];
        let physics: Vec<usize> = lists.xpri.iter().filter_map(|&id| refs.iter().position(|r| r.form_id == id)).collect();
        let occluders: Vec<usize> = (0..refs.len())
            .filter(|&i| (refs[i].occludes() || stands(&refs[i], placed)) && refs[i].precombined.is_none() && !lists.xpri.contains(&refs[i].form_id))
            .collect();
        models.extend(physics.iter().chain(&occluders).map(|&i| &refs[i].model));
        if std::env::var("PVB_PIXEL_UNMATCHED").is_ok_and(|v| v == "2") {
            models.extend(lib_refs.iter().filter(|r| r.occludes() && r.model.path.to_ascii_lowercase().starts_with("scol\\")).map(|r| &r.model));
        }
        for shape in &per_cell[c].1 {
            models.extend(shape.iter().filter_map(|i| i.part).map(|(s, _)| &lib_refs[per_cell[c].0[s]].model));
        }
        drawn_refs.push((c, physics, occluders));
    }
    models.sort_unstable();
    models.dedup();
    let parts = draw_parts(&models, &src);
    let max_tex: usize = env_or("PVB_PIXEL_TEX", 1024);
    let mut textures: Vec<String> = parts
        .values()
        .flatten()
        .filter_map(|p| match &p.alpha {
            Alpha::Tested { texture, .. } => Some(texture.clone()),
            _ => None,
        })
        .collect();
    textures.sort_unstable();
    textures.dedup();
    let mips: HashMap<String, Option<Vec<AlphaMip>>> = textures
        .iter()
        .zip(src.read_textures(&textures, max_tex as u32))
        .map(|(t, b)| (t.clone(), b.and_then(|b| material::alpha_mips(&b, max_tex, 16)).filter(|m| !m.is_empty())))
        .collect();
    // which winding faces the camera; none draws every triangle two sided
    let front = match std::env::var("PVB_PIXEL_FRONT").as_deref() {
        Ok("cw") => Some(wgpu::FrontFace::Cw),
        Ok("none") => None,
        _ => Some(wgpu::FrontFace::Ccw),
    };
    let mut mats = Materials { slots: Vec::new(), by_key: HashMap::new(), mips, texels: Vec::new() };
    for k in 0..4 {
        mats.slots.push(GpuMat {
            uv: [0.0, 0.0, 1.0, 1.0],
            offset: 0,
            width: 0,
            height: 0,
            levels: 0,
            reference: 0.0,
            flags: if k & 1 != 0 { TWO_SIDED } else { 0 } | if k & 2 != 0 { DECAL } else { 0 },
            pad: [0; 2],
        });
    }
    let mut sc = Scene {
        vertices: Vec::new(),
        indices: Vec::new(),
        through: Vec::new(),
        targets: tids.len(),
        labels: Vec::new(),
        occludes: Vec::new(),
        mats: Vec::new(),
        texels: Vec::new(),
    };
    let through = std::env::var("PVB_PIXEL_THROUGH").map_or(true, |v| v != "0");
    let mut counts = Counts::default();
    let mut untestable_textures: BTreeMap<String, usize> = BTreeMap::new();
    let tested_opaque = std::env::var("PVB_PIXEL_ALPHA").is_ok_and(|v| v == "opaque");
    let listed: Vec<u32> =
        std::env::var("PVB_PIXEL_SHAPES").unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect();
    let mut add = |sc: &mut Scene,
                   part: &DrawPart,
                   vertices: &[[f32; 3]],
                   place: &dyn Fn([f32; 3]) -> [f32; 3],
                   id: u32,
                   label: &dyn Fn() -> (String, &'static str)| {
        let alpha = match &part.alpha {
            Alpha::Tested { .. } if tested_opaque => Alpha::Opaque,
            Alpha::Tested { texture, .. } if mats.mips.get(texture).is_none_or(Option::is_none) => {
                *untestable_textures.entry(texture.clone()).or_default() += 1;
                Alpha::Untestable
            }
            a => a.clone(),
        };
        counts.add(&alpha, part.triangles.len());
        if listed.contains(&id) {
            let kind = match &alpha {
                Alpha::Opaque => "opaque".to_owned(),
                Alpha::Tested { cutoff, texture, .. } => format!("tested {cutoff} {texture}"),
                Alpha::Through => "see-through".to_owned(),
                Alpha::Untestable => "untestable".to_owned(),
            };
            eprintln!(
                "target {id}: {} tris, {kind}, two sided {}, decal {}, shader {:?}",
                part.triangles.len(),
                part.two_sided,
                part.decal,
                part.shader
            );
        }
        let two_sided = part.two_sided || front.is_none();
        let (mat, list, through_list) = match mats.slot(&alpha, two_sided, part.decal) {
            Some(m) => (m, &mut sc.indices, false),
            None if clusters && through && matches!(alpha, Alpha::Through) => {
                (two_sided as u32 + 2 * part.decal as u32, &mut sc.indices, false)
            }
            None if through && matches!(alpha, Alpha::Through) && id < OTHER => {
                (two_sided as u32 + 2 * part.decal as u32, &mut sc.through, true)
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
        let Some(clip) = clip.filter(|_| id < OTHER) else {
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
    let settings = crate::env_settings();
    let mut missing_parts = 0;
    let mut unmapped_physics = 0;
    let unmatched = std::env::var("PVB_PIXEL_UNMATCHED").is_ok_and(|v| v != "0");
    let mut n_unmatched = 0;
    let missing = std::env::var_os("PVB_PIXEL_MISSING").is_some();
    let overlap = std::env::var("PVB_PIXEL_UNMATCHED").is_ok_and(|v| v == "2");
    let (mut n_shapes, mut n_physics, mut n_occluders) = (0, 0, 0);
    for (c, physics, occluders) in &drawn_refs {
        let (lists, lib_refs) = &cells[*c];
        let (src_refs, shapes) = &per_cell[*c];
        n_shapes += shapes.len();
        for (n, shape) in shapes.iter().enumerate() {
            let combined = lib[*c].combined_id(n as u32);
            let id = index.get(&combined).copied().unwrap_or(OTHER);
            for inst in shape {
                let Some((s, j)) = inst.part else {
                    missing_parts += 1;
                    if missing {
                        eprintln!("missing\t{combined:08x}\t{:?}\t{:?}", inst.pos, inst.bounds);
                    }
                    if listed.contains(&id) {
                        eprintln!("target {id}: instance at {:?} matches no source part", inst.pos);
                    }
                    continue;
                };
                let r = &lib_refs[src_refs[s]];
                let Some(part) = parts.get(&r.model).and_then(|p| p.get(j)) else {
                    missing_parts += 1;
                    if listed.contains(&id) {
                        eprintln!("target {id}: {} part {j} not drawn", r.model);
                    }
                    continue;
                };
                let verts = &meshes[&r.model].as_ref().expect("source mesh").parts[j].vertices;
                let [x, y, z] = inst.pos;
                let label = || {
                    let mesh = meshes[&r.model].as_ref().expect("source mesh");
                    (format!("{combined:08x} {x} {y} {z}\t{}#{j}", r.model), occludes(&settings, r.occludes(), &r.placement, mesh, j))
                };
                let m = r.placement.matrix();
                add(&mut sc, part, verts, &|v| r.placement.apply(&m, v), id, &label);
            }
        }
        if unmatched {
            // parts no instance is known to place, where the meshes hold something that is not known either
            let known: std::collections::HashSet<(usize, usize)> = shapes.iter().flatten().filter_map(|i| i.part).collect();
            let boxes: Vec<_> = shapes.iter().flatten().filter(|i| i.part.is_none()).map(|i| i.bounds).collect();
            for (s, r) in src_refs.iter().map(|&i| &lib_refs[i]).enumerate().filter(|(_, r)| r.occludes()) {
                let (Some(dp), Some(Ok(mesh))) = (parts.get(&r.model), meshes.get(&r.model)) else { continue };
                let m = r.placement.matrix();
                for (j, (part, mp)) in dp.iter().zip(&mesh.parts).enumerate().filter(|(j, _)| !known.contains(&(s, *j))) {
                    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                    for v in mp.vertices.iter().map(|v| r.placement.apply(&m, *v)) {
                        (lo, hi) = (std::array::from_fn(|k| lo[k].min(v[k] - 1.0)), std::array::from_fn(|k| hi[k].max(v[k] + 1.0)));
                    }
                    // a collection's own mesh is cut by material, the combined ones by the statics it is made of: no part of it matches
                    let loose = overlap && r.model.path.to_ascii_lowercase().starts_with("scol\\") && !known.iter().any(|k| k.0 == s);
                    if boxes.iter().any(|b| (0..3).all(|k| b.0[k] <= b.1[k] && if loose { lo[k] < b.1[k] && b.0[k] < hi[k] } else { lo[k] <= b.0[k] && b.1[k] <= hi[k] })) {
                        n_unmatched += 1;
                        let label = || (format!("ref\t{}#{j}", r.model), occludes(&settings, r.occludes(), &r.placement, mesh, j));
                        add(&mut sc, part, &mp.vertices, &|v| r.placement.apply(&m, v), OTHER, &label);
                    }
                }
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
            let m = pl.matrix();
            for (j, (part, mp)) in dp.iter().zip(&mesh.parts).enumerate() {
                let label =
                    || (format!("ref {:08x}\t{}#{j}", r.form_id, r.model), occludes(&settings, r.occludes(), &pl, mesh, j));
                add(&mut sc, part, &mp.vertices, &|v| pl.apply(&m, v), id, &label);
            }
        }
        if let (Some((vertices, triangles)), Some(land)) = (lib[*c].land_grid(), &lib[*c].land) {
            let part = DrawPart {
                uvs: vec![[0.0; 2]; vertices.len()],
                alphas: vec![1.0; vertices.len()],
                triangles,
                alpha: Alpha::Opaque,
                two_sided: false,
                decal: false,
                shader: "terrain".into(),
            };
            let id = index.get(&land.form_id).copied().unwrap_or(OTHER);
            let label = || (format!("land {:08x}\tterrain", land.form_id), "yes");
            add(&mut sc, &part, &vertices, &|v| v, id, &label);
        }
    }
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
    eprintln!(
        "drawn: {n_shapes} combined shapes, {n_physics} physics refs ({unmapped_physics} not in tome), {n_occluders} \
         other occluders; {missing_parts} instances without geometry, {n_unmatched} parts drawn for those"
    );
    eprintln!("parts: {}", summary.join(", "));
    eprintln!(
        "untestable textures: {}",
        untestable_textures.iter().map(|(t, n)| format!("{t} x{n}")).collect::<Vec<_>>().join(", ")
    );
    eprintln!(
        "{} vertices, {} triangles, {} see-through target triangles, {} materials, {} texel bytes",
        sc.vertices.len(),
        sc.indices.len() / 3,
        sc.through.len() / 3,
        sc.mats.len(),
        sc.texels.len()
    );
    Ok((sc, front))
}

/// Whether a reference no tome target stands for is drawn as placed at `level`, see `PVB_PIXEL_PLACED`.
fn stands(r: &crate::Ref, level: u8) -> bool {
    r.facts.ref_flags & (0x20 | 0x800) == 0
        && match r.base_type.as_str() {
            "DOOR" => matches!(level, 2 | 3) || level > 0 && r.facts.load_door,
            "STAT" | "SCOL" | "FURN" | "CONT" | "ACTI" | "MSTT" | "TERM" => level > 2 && !r.model.path.to_ascii_lowercase().starts_with("marker"),
            _ => false,
        }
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

/// The render size, `PVB_PIXEL_RES` as WxH.
pub fn resolution() -> Result<(u32, u32), String> {
    let res = std::env::var("PVB_PIXEL_RES").unwrap_or_else(|_| "1920x1080".into());
    res.split_once('x')
        .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        .ok_or_else(|| format!("PVB_PIXEL_RES {res}: not WxH"))
}

/// The camera of a pose `x,y,z,heading[,pitch]` (degrees, as [`PoseView::new`]) with an 80 degree horizontal field of view.
fn camera(pose: &str, w: u32, h: u32) -> Result<Camera, String> {
    let v: Vec<f32> =
        pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
    let (x, y, z, heading, pitch) = match v[..] {
        [x, y, z, h] => (x, y, z, h, 0.0),
        [x, y, z, h, p] => (x, y, z, h, p),
        _ => return Err(format!("{pose}: not x,y,z,heading[,pitch]")),
    };
    let v = PoseView::new([x, y, z], heading, pitch, env_or("PVB_HFOV", 80f32), f32::MAX);
    let ty = v.tx * h as f32 / w as f32;
    let w4 = |a: [f32; 3]| [a[0], a[1], a[2], 0.0];
    Ok(Camera {
        eye: w4(v.eye),
        forward: w4(v.fwd),
        right: w4(v.right),
        up: w4(v.up),
        k: [1.0 / v.tx, 1.0 / ty, NEAR, DECAL_BIAS],
        tie: [env_or("PVB_PIXEL_TIE", 0.1), 0.0, 0.0, 0.0],
    })
}

/// Fragments of each [`CLUSTER`] triangle cluster of each drawn part instance at `pose`, none occluding another: per
/// cluster, its target (tome index or `other`), part instance (position or reference, model and part),
/// index in the part and fragments, tab separated. `PVB_PIXEL_DUMP` gets the image of the nearest ones, as line numbers.
pub fn clusters(refs_tsv: &str, tome_path: &str, pose: &str, archives: &[String]) -> Result<(), String> {
    let (sc, front) = scene(refs_tsv, tome_path, archives, true)?;
    let (w, h) = resolution()?;
    let gpu = Gpu::new(&sc, w, h, front)?;
    let area = gpu.area(&camera(pose, w, h)?)?;
    if let Ok(d) = std::env::var("PVB_PIXEL_DUMP") {
        let (ids, ..) = gpu.render(&camera(pose, w, h)?)?;
        write_dump(&format!("{d}/{}.pgm", pose.replace(',', "_")), &ids, w, h)?;
    }
    for (label, n) in sc.labels.iter().zip(area) {
        println!("{label}\t{n}");
    }
    Ok(())
}

/// Each pose's ID buffer, row 0 at the top: tome target indices, or larger where something else is drawn.
pub fn id_buffers(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<Vec<Vec<u32>>, String> {
    let (sc, front) = scene(refs_tsv, tome_path, archives, false)?;
    let (w, h) = resolution()?;
    let gpu = Gpu::new(&sc, w, h, front)?;
    poses.iter().map(|p| Ok(gpu.render(&camera(p, w, h)?)?.0)).collect()
}

/// Per pose the pixels of each target seen, see-through fragments too, by tome index; then every drawn triangle with its
/// tome target index, one past every target's for what is none, and how it is drawn: 0 opaque from the front, 1 opaque from both
/// sides, 2 see-through, alpha tested or a decal.
pub(crate) fn seen_and_triangles(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(Vec<HashMap<u32, u32>>, Vec<(u32, [[f32; 3]; 3], u8)>), String> {
    let (sc, front) = scene(refs_tsv, tome_path, archives, false)?;
    let mut seen = Vec::new();
    if !poses.is_empty() {
        let (w, h) = resolution()?;
        let gpu = Gpu::new(&sc, w, h, front)?;
        for pose in poses {
            let (ids, hits, _) = gpu.render(&camera(pose, w, h)?)?;
            let mut px: HashMap<u32, u32> = HashMap::new();
            ids.iter().filter(|&&i| i < OTHER).for_each(|&i| *px.entry(i).or_default() += 1);
            hits.iter().enumerate().filter(|(_, n)| **n > 0).for_each(|(i, &n)| *px.entry(i as u32).or_default() += n);
            seen.push(px);
        }
    }
    let tri = |t: &[u32; 3], through: bool| {
        let v = sc.vertices[t[0] as usize];
        let f = sc.mats[v.mat as usize].flags;
        (v.id, t.map(|i| sc.vertices[i as usize].pos), if through || f & (TEST | DECAL) != 0 { 2 } else { u8::from(f & TWO_SIDED != 0) })
    };
    let tris = sc.indices.as_chunks::<3>().0.iter().map(|t| tri(t, false)).chain(sc.through.as_chunks::<3>().0.iter().map(|t| tri(t, true))).collect();
    Ok((seen, tris))
}

/// Targets with at least one pixel of their own geometry in the ID buffer of each pose, as tome target indices, then
/// `[target, fragments]` of each target's fragments that tie with another surface within `PVB_PIXEL_TIE` (eye distance)
/// on pixels the ID buffer gave to something else.
pub fn pixels(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let (sc, front) = scene(refs_tsv, tome_path, archives, false)?;
    let t1 = std::time::Instant::now();
    let (w, h) = resolution()?;
    let gpu = Gpu::new(&sc, w, h, front)?;
    let t2 = std::time::Instant::now();
    let per_pixel = std::env::var("PVB_PIXEL_COUNTS").is_ok_and(|v| v != "0");
    let dump = std::env::var("PVB_PIXEL_DUMP").ok();
    type Counts = Vec<(usize, u32)>;
    let mut out: BTreeMap<String, (Counts, Counts)> = BTreeMap::new();
    let mut through_only = 0;
    for pose in poses {
        let (ids, hits, ties) = gpu.render(&camera(pose, w, h)?)?;
        if let Some(d) = &dump {
            write_dump(&format!("{d}/{}.pgm", pose.replace(',', "_")), &ids, w, h)?;
        }
        let mut px: HashMap<u32, u32> = HashMap::new();
        for &i in &ids {
            if i < OTHER {
                *px.entry(i).or_default() += 1;
            }
        }
        for (i, &n) in hits.iter().enumerate().filter(|(_, n)| **n > 0) {
            let e = px.entry(i as u32).or_default();
            through_only += (*e == 0) as usize;
            *e += n;
        }
        let mut seen: Vec<(usize, u32)> = px.into_iter().map(|(i, n)| (i as usize, n)).collect();
        seen.sort_unstable();
        let ties: Counts = ties.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, &n)| (i, n)).collect();
        out.insert(pose.clone(), (seen, ties));
    }
    let t3 = std::time::Instant::now();
    let pairs = |c: &Counts| c.iter().map(|(i, n)| format!("[{i}, {n}]")).collect::<Vec<_>>().join(", ");
    for (pose, (seen, ties)) in &out {
        if per_pixel {
            println!("{pose}\t{}\t[{}]\t[{}]", seen.len(), pairs(seen), pairs(ties));
        } else {
            let s: Vec<usize> = seen.iter().map(|(i, _)| *i).collect();
            println!("{pose}\t{}\t{s:?}\t[{}]", seen.len(), pairs(ties));
        }
    }
    eprintln!("target-poses seen only through see-through shapes: {through_only}");
    eprintln!(
        "load {:?}, upload {:?}, {} poses at {w}x{h} in {:?} ({:?} each)",
        t1 - t0,
        t2 - t1,
        poses.len(),
        t3 - t2,
        (t3 - t2) / poses.len().max(1) as u32
    );
    Ok(())
}

/// For each line of `points_tsv` (key, tab, world points `x y z` joined by `;`, the sampled vertices of one draw):
/// every tome target whose triangles lie within [`WHOSE_TOLERANCE`] of every point, as `index:distance` with the largest
/// point distance, nearest first and joined by `,`; `other` stands for geometry that is no target.
pub fn whose(refs_tsv: &str, tome_path: &str, points_tsv: &str, archives: &[String]) -> Result<(), String> {
    use rayon::prelude::*;
    let (sc, _) = scene(refs_tsv, tome_path, archives, false)?;
    let tris: Vec<([[f32; 3]; 3], u32)> = sc
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .chain(sc.through.as_chunks::<3>().0)
        .map(|t| (std::array::from_fn(|k| sc.vertices[t[k] as usize].pos), sc.vertices[t[0] as usize].id))
        .collect();
    let cell = 32.0f32;
    let key = |p: [f32; 3]| p.map(|v| (v / cell).floor() as i32);
    let mut grid: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for (n, (t, _)) in tris.iter().enumerate() {
        let lo = key(std::array::from_fn(|k| t.iter().map(|v| v[k]).fold(f32::INFINITY, f32::min) - WHOSE_TOLERANCE));
        let hi =
            key(std::array::from_fn(|k| t.iter().map(|v| v[k]).fold(f32::NEG_INFINITY, f32::max) + WHOSE_TOLERANCE));
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    grid.entry([x, y, z]).or_default().push(n as u32);
                }
            }
        }
    }
    // id -> distance to that id's nearest triangle, for the ids within tolerance of p
    let near = |p: [f32; 3]| {
        let mut d: HashMap<u32, f32> = HashMap::new();
        for &n in grid.get(&key(p)).into_iter().flatten() {
            let (t, id) = &tris[n as usize];
            let e = point_triangle(p, t);
            if e <= WHOSE_TOLERANCE {
                let v = d.entry(*id).or_insert(f32::INFINITY);
                *v = v.min(e);
            }
        }
        d
    };
    let text = std::fs::read_to_string(points_tsv).map_err(|e| format!("{points_tsv}: {e}"))?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let out: Vec<String> = lines
        .par_iter()
        .map(|l| {
            let (k, pts) = l.split_once('\t').unwrap_or((l, ""));
            let pts: Vec<[f32; 3]> = pts
                .split(';')
                .filter_map(|p| {
                    let v: Vec<f32> = p.split(' ').filter_map(|x| x.parse().ok()).collect();
                    <[f32; 3]>::try_from(v).ok()
                })
                .collect();
            let mut fit: Option<HashMap<u32, f32>> = None;
            for p in &pts {
                let d = near(*p);
                fit = Some(match fit {
                    None => d,
                    Some(f) => f.into_iter().filter_map(|(id, e)| d.get(&id).map(|&e2| (id, e.max(e2)))).collect(),
                });
            }
            let mut fit: Vec<(u32, f32)> = fit.unwrap_or_default().into_iter().collect();
            fit.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let fit: Vec<String> = fit
                .iter()
                .map(|&(id, e)| if id < OTHER { format!("{id}:{e}") } else { format!("other:{e}") })
                .collect();
            format!("{k}\t{}", fit.join(","))
        })
        .collect();
    for l in out {
        println!("{l}");
    }
    Ok(())
}

/// How far a draw's sampled vertex may lie from a target's triangles in [`whose`].
const WHOSE_TOLERANCE: f32 = 0.5;

/// Distance from `p` to triangle `t`.
fn point_triangle(p: [f32; 3], t: &[[f32; 3]; 3]) -> f32 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let closest = if d1 <= 0.0 && d2 <= 0.0 {
        a
    } else {
        let bp = sub(p, b);
        let (d3, d4) = (dot(ab, bp), dot(ac, bp));
        let cp = sub(p, c);
        let (d5, d6) = (dot(ab, cp), dot(ac, cp));
        let (vc, vb, va) = (d1 * d4 - d3 * d2, d5 * d2 - d1 * d6, d3 * d6 - d5 * d4);
        let lerp = |o: [f32; 3], e: [f32; 3], t: f32| [o[0] + e[0] * t, o[1] + e[1] * t, o[2] + e[2] * t];
        if d3 >= 0.0 && d4 <= d3 {
            b
        } else if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            lerp(a, ab, d1 / (d1 - d3))
        } else if d6 >= 0.0 && d5 <= d6 {
            c
        } else if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            lerp(a, ac, d2 / (d2 - d6))
        } else if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
            lerp(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)))
        } else {
            let den = va + vb + vc;
            if den.abs() < 1e-12 {
                return [a, b, c].iter().map(|v| dot(sub(p, *v), sub(p, *v)).sqrt()).fold(f32::INFINITY, f32::min);
            }
            let (v, w) = (vb / den, vc / den);
            [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
        }
    };
    let d = sub(p, closest);
    dot(d, d).sqrt()
}

/// The ID buffer as a greyscale image (each target a hashed shade, other geometry dark grey, nothing black) and as
/// raw little endian IDs beside it.
fn write_dump(path: &str, ids: &[u32], w: u32, h: u32) -> Result<(), String> {
    let mut b = format!("P5\n{w} {h}\n255\n").into_bytes();
    b.extend(ids.iter().map(|&i| match i {
        NONE => 0,
        OTHER => 24,
        _ => (i.wrapping_mul(2_654_435_761) >> 24).max(56) as u8,
    }));
    std::fs::write(path, b).map_err(|e| format!("{path}: {e}"))?;
    let raw = path.replace(".pgm", ".ids");
    std::fs::write(&raw, bytemuck::cast_slice::<u32, u8>(ids)).map_err(|e| format!("{raw}: {e}"))
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    through_pipeline: wgpu::RenderPipeline,
    through: wgpu::Buffer,
    through_count: u32,
    hits: wgpu::Buffer,
    hits_readback: wgpu::Buffer,
    bind: wgpu::BindGroup,
    tie_pipeline: wgpu::RenderPipeline,
    tie_bind: wgpu::BindGroup,
    ties: wgpu::Buffer,
    ties_readback: wgpu::Buffer,
    /// Never written: the tie pass needs an attachment.
    tie_target: wgpu::TextureView,
    camera: wgpu::Buffer,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
    color: wgpu::Texture,
    depth: wgpu::TextureView,
    readback: wgpu::Buffer,
    size: (u32, u32),
    row: u32,
}

const SHADER: &str = r"
struct Camera { eye: vec4<f32>, forward: vec4<f32>, right: vec4<f32>, up: vec4<f32>, k: vec4<f32>, tie: vec4<f32> };
struct Mat {
    uv: vec4<f32>, offset: u32, width: u32, height: u32, levels: u32, reference: f32, flags: u32, pad0: u32, pad1: u32,
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var<storage, read> mats: array<Mat>;
@group(0) @binding(2) var<storage, read> texels: array<u32>;
@group(0) @binding(3) var<storage, read_write> hits: array<atomic<u32>>;
@group(1) @binding(0) var owner: texture_2d<u32>;
@group(1) @binding(1) var nearest: texture_depth_2d;
@group(1) @binding(2) var<storage, read_write> ties: array<atomic<u32>>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) id: u32,
    @location(2) @interpolate(flat) mat: u32,
    @location(3) alpha: f32,
};

@vertex
fn vs(
    @location(0) p: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) id: u32, @location(3) mat: u32,
    @location(4) alpha: f32,
) -> VOut {
    let d = p - cam.eye.xyz;
    var o: VOut;
    // depth near / w: reversed, compared greater
    var z = cam.k.z;
    if (mats[mat].flags & 16u) != 0u { z *= cam.k.w; }
    o.pos = vec4<f32>(dot(d, cam.right.xyz) * cam.k.x, dot(d, cam.up.xyz) * cam.k.y, z, dot(d, cam.forward.xyz));
    o.uv = uv;
    o.id = id;
    o.mat = mat;
    o.alpha = alpha;
    return o;
}

fn texel(off: u32, w: u32, h: u32, flags: u32, x: i32, y: i32) -> f32 {
    let wi = i32(w);
    let hi = i32(h);
    var xi = clamp(x, 0, wi - 1);
    var yi = clamp(y, 0, hi - 1);
    if (flags & 4u) != 0u { xi = ((x % wi) + wi) % wi; }
    if (flags & 8u) != 0u { yi = ((y % hi) + hi) % hi; }
    let i = off + u32(yi) * w + u32(xi);
    return f32((texels[i >> 2u] >> ((i & 3u) * 8u)) & 255u) / 255.0;
}

// whether the fragment survives back face culling and the alpha test
fn keep(v: VOut, front: bool) -> bool {
    let m = mats[v.mat];
    let uv = v.uv * m.uv.zw + m.uv.xy;
    let size = vec2<f32>(f32(max(m.width, 1u)), f32(max(m.height, 1u)));
    let rho = max(length(dpdx(uv * size)), length(dpdy(uv * size)));
    if (m.flags & 2u) == 0u && !front { return false; }
    if (m.flags & 1u) != 0u {
        let lod = u32(clamp(round(log2(max(rho, 1e-6))), 0.0, f32(m.levels - 1u)));
        var off = m.offset;
        var w = m.width;
        var h = m.height;
        for (var l = 0u; l < lod; l++) {
            off += w * h;
            w = max(w / 2u, 1u);
            h = max(h / 2u, 1u);
        }
        let t = uv * vec2<f32>(f32(w), f32(h)) - 0.5;
        let f = fract(t);
        let x = i32(floor(t.x));
        let y = i32(floor(t.y));
        let a = mix(
            mix(texel(off, w, h, m.flags, x, y), texel(off, w, h, m.flags, x + 1, y), f.x),
            mix(texel(off, w, h, m.flags, x, y + 1), texel(off, w, h, m.flags, x + 1, y + 1), f.x),
            f.y,
        );
        // rounding must not cut what is exactly at the reference
        if a * v.alpha < m.reference - 1e-5 { return false; }
    }
    return true;
}

// storage writes would otherwise happen for fragments the depth test then rejects
@fragment @early_depth_test(force)
fn fs_through(v: VOut, @builtin(front_facing) front: bool) {
    if !keep(v, front) { discard; }
    atomicAdd(&hits[v.id], 1u);
}

@fragment
fn fs(v: VOut, @builtin(front_facing) front: bool) -> @location(0) u32 {
    if !keep(v, front) { discard; }
    return v.id;
}

// fragments within the tie distance of the nearest surface at a pixel the ID buffer gave to another id, as the game's
// depth prepass and LESS_EQUAL colour pass let coplanar surfaces through
@fragment
fn fs_tie(v: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let kept = keep(v, front);
    if v.id >= arrayLength(&ties) || !kept { discard; }
    let px = vec2<i32>(v.pos.xy);
    if textureLoad(owner, px, 0).x == v.id { discard; }
    if cam.k.z / v.pos.z > cam.k.z / textureLoad(nearest, px, 0) + cam.tie.x { discard; }
    atomicAdd(&ties[v.id], 1u);
    return vec4<f32>(0.0);
}
";

impl Gpu {
    fn new(sc: &Scene, w: u32, h: u32, front: Option<wgpu::FrontFace>) -> Result<Self, String> {
        use wgpu::util::DeviceExt;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let al = adapter.limits();
        let need = (sc.vertices.len() * size_of::<Vertex>()).max(sc.indices.len() * 4).max(sc.texels.len()) as u64;
        if need > al.max_buffer_size || sc.texels.len() as u64 > al.max_storage_buffer_binding_size {
            return Err(format!("scene needs {need} byte buffers, adapter allows {}", al.max_buffer_size));
        }
        let limits = wgpu::Limits {
            max_buffer_size: al.max_buffer_size,
            max_storage_buffer_binding_size: al.max_storage_buffer_binding_size,
            ..wgpu::Limits::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::SHADER_EARLY_DEPTH_TEST,
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;
        eprintln!("gpu: {}", adapter.get_info().name);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let init = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
        };
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Camera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut texels = sc.texels.clone();
        texels.resize(texels.len().next_multiple_of(4).max(4), 0);
        let mats = init(bytemuck::cast_slice(&sc.mats), wgpu::BufferUsages::STORAGE);
        let texels = init(&texels, wgpu::BufferUsages::STORAGE);
        let vertices = init(bytemuck::cast_slice(&sc.vertices), wgpu::BufferUsages::VERTEX);
        let indices = init(bytemuck::cast_slice(&sc.indices), wgpu::BufferUsages::INDEX);
        let mut through = sc.through.clone();
        through.resize(through.len().max(3), 0);
        let through = init(bytemuck::cast_slice(&through), wgpu::BufferUsages::INDEX);
        let hits_size = (sc.targets.max(1) * 4) as u64;
        let hits_desc = wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let readback_desc = wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let hits = device.create_buffer(&hits_desc);
        let hits_readback = device.create_buffer(&readback_desc);
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ..entry(3, wgpu::BufferBindingType::Storage { read_only: false })
                },
            ],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: camera.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: mats.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: texels.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: hits.as_entire_binding() },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Uint32, 4 => Float32];
        let vertex = wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attrs,
            })],
        };
        let through_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_through"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Uint,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let extent = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let tex = |format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        use wgpu::TextureUsages as U;
        let color = tex(wgpu::TextureFormat::R32Uint, U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING);
        let depth = tex(wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING)
            .create_view(&Default::default());
        let tie_target = tex(wgpu::TextureFormat::R8Unorm, U::RENDER_ATTACHMENT).create_view(&Default::default());
        let ties = device.create_buffer(&hits_desc);
        let ties_readback = device.create_buffer(&readback_desc);
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tie_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                texture(0, wgpu::TextureSampleType::Uint),
                texture(1, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ..entry(2, wgpu::BufferBindingType::Storage { read_only: false })
                },
            ],
        });
        let tie_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &tie_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&depth) },
                wgpu::BindGroupEntry { binding: 2, resource: ties.as_entire_binding() },
            ],
        });
        let tie_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout), Some(&tie_layout)],
                immediate_size: 0,
            })),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_tie"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            device,
            queue,
            pipeline,
            through_pipeline,
            through,
            through_count: sc.through.len() as u32,
            hits,
            hits_readback,
            bind,
            tie_pipeline,
            tie_bind,
            ties,
            ties_readback,
            tie_target,
            camera,
            vertices,
            indices,
            count: sc.indices.len() as u32,
            color,
            depth,
            readback,
            size: (w, h),
            row,
        })
    }

    /// The ID buffer, fragments of see-through shapes per target, and tie fragments per target.
    fn render(&self, cam: &Camera) -> Result<Frame, String> {
        self.render_some(cam, std::slice::from_ref(&(0..self.count)))
    }

    /// [`Gpu::render`] of only the opaque and tested geometry in `ranges` of the indices.
    fn render_some(&self, cam: &Camera, ranges: &[std::ops::Range<u32>]) -> Result<Frame, String> {
        let (w, h) = self.size;
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let view = self.color.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
        enc.clear_buffer(&self.ties, 0, None);
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: f64::from(NONE), g: 0.0, b: 0.0, a: 0.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            for r in ranges {
                pass.draw_indexed(r.clone(), 0, 0..1);
            }
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.tie_target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.tie_pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_bind_group(1, &self.tie_bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            for r in ranges {
                pass.draw_indexed(r.clone(), 0, 0..1);
            }
        }
        if self.through_count > 0 {
            self.count_pass(&mut enc, &self.through, self.through_count, wgpu::LoadOp::Load);
        }
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
        enc.copy_buffer_to_buffer(&self.ties, 0, &self.ties_readback, 0, None);
        enc.copy_texture_to_buffer(
            self.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = self.readback.slice(..);
        let hslice = self.hits_readback.slice(..);
        let tslice = self.ties_readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        for s in [&slice, &hslice, &tslice] {
            let tx = tx.clone();
            s.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        }
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        for _ in 0..3 {
            rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        }
        let mut ids = Vec::with_capacity((w * h) as usize);
        {
            let data = slice.get_mapped_range().map_err(|e| e.to_string())?;
            for y in 0..h as usize {
                let r = &data[y * self.row as usize..y * self.row as usize + w as usize * 4];
                ids.extend(r.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)));
            }
        }
        self.readback.unmap();
        let hits = bytemuck::cast_slice::<u8, u32>(&hslice.get_mapped_range().map_err(|e| e.to_string())?).to_vec();
        self.hits_readback.unmap();
        let ties = bytemuck::cast_slice::<u8, u32>(&tslice.get_mapped_range().map_err(|e| e.to_string())?).to_vec();
        self.ties_readback.unmap();
        Ok((ids, hits, ties))
    }

    /// Fragments per ID of `indices` passing the depth test against the depth buffer, which is kept, or cleared to far.
    fn count_pass(&self, enc: &mut wgpu::CommandEncoder, indices: &wgpu::Buffer, count: u32, load: wgpu::LoadOp<f32>) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.through_pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, 0..1);
    }

    /// Fragments per ID of the opaque and tested geometry, none occluding another.
    fn area(&self, cam: &Camera) -> Result<Vec<u32>, String> {
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
        self.count_pass(&mut enc, &self.indices, self.count, wgpu::LoadOp::Clear(0.0));
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
        self.queue.submit([enc.finish()]);
        let slice = self.hits_readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let hits = bytemuck::cast_slice::<u8, u32>(&slice.get_mapped_range().map_err(|e| e.to_string())?).to_vec();
        self.hits_readback.unmap();
        Ok(hits)
    }
}
