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

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 3],
    uv: [f32; 2],
    id: u32,
    mat: u32,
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
    /// 1 / tan of the half angles, near plane, decal depth scale.
    k: [f32; 4],
}

/// How a shape is drawn.
#[derive(Clone)]
enum Alpha {
    Opaque,
    Tested { reference: u8, texture: String, uv: [f32; 4], tile: [bool; 2] },
    /// No depth written: blended, effect shader, alpha below one, or z write off.
    Through,
    /// Alpha tested with no texture alpha to test.
    Untestable,
}

struct DrawPart {
    uvs: Vec<[f32; 2]>,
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

/// How the shape is drawn, whether two sided, whether a decal.
fn shape_alpha(shape: &View<'_, NiShape>, headers: &HashMap<String, Header>) -> (Alpha, bool, bool) {
    let shader = shape.shader();
    let mat = shader.as_ref().and_then(|s| material::data_path(&s.name().to_str_lossy(), "materials"));
    if let Some(h) = mat.as_ref().and_then(|m| headers.get(m)) {
        let alpha = if h.see_through || !h.z_write {
            Alpha::Through
        } else if let Some(reference) = h.test {
            match h.diffuse.as_deref().and_then(|d| material::data_path(d, "textures")) {
                Some(texture) => Alpha::Tested { reference, texture, uv: h.uv, tile: h.tile },
                None => Alpha::Untestable,
            }
        } else {
            Alpha::Opaque
        };
        return (alpha, h.two_sided, h.decal);
    }
    let bs = shader.as_ref().and_then(|s| s.cast::<nifly::shaders::BsShaderProperty>());
    let two_sided = bs.as_ref().is_some_and(|s| s.get().raw_flags_2() & 0x10 != 0);
    // SLSF1 decal, SLSF1 dynamic decal
    let decal = bs.as_ref().is_some_and(|s| s.get().raw_flags_1() & 0x0C00_0000 != 0);
    if shader.as_ref().is_some_and(|s| s.cast::<nifly::shaders::BsEffectShaderProperty>().is_some()) {
        return (Alpha::Through, two_sided, decal);
    }
    let Some(a) = shape.alpha_property() else { return (Alpha::Opaque, two_sided, decal) };
    let alpha = if a.flags().blending() {
        Alpha::Through
    } else if a.flags().testing() {
        let diffuse = shape.texture_slot(0).map(|(_, p)| p.to_str_lossy().into_owned());
        match diffuse.as_deref().and_then(|d| material::data_path(d, "textures")) {
            Some(texture) => {
                Alpha::Tested { reference: a.threshold(), texture, uv: [0.0, 0.0, 1.0, 1.0], tile: [true; 2] }
            }
            None => Alpha::Untestable,
        }
    } else {
        Alpha::Opaque
    };
    (alpha, two_sided, decal)
}

/// Every drawn shape of each model, in [`drawn_shapes`] order, as [`scene::Mesh::parse`] numbers parts.
fn draw_parts(models: &[&str], src: &Archives) -> HashMap<String, Vec<DrawPart>> {
    let paths: Vec<String> = models.iter().map(|m| format!("meshes\\{m}")).collect();
    let bytes = src.read_all(&paths);
    let nifs: Vec<(String, Option<NifFile>)> = models
        .iter()
        .zip(bytes)
        .map(|(m, b)| ((*m).to_owned(), b.and_then(|b| NifFile::load(&b[..], None).ok())))
        .collect();
    let mut mats: Vec<String> = nifs
        .iter()
        .filter_map(|(_, n)| n.as_ref())
        .flat_map(|n| {
            drawn_shapes(n)
                .filter_map(|d| material::data_path(&d.shape.shader()?.name().to_str_lossy(), "materials"))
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
                    let (alpha, two_sided, decal) = shape_alpha(&d.shape, &headers);
                    let uvs = d.shape.uvs().unwrap_or_default();
                    let uvs = if uvs.len() == d.vertices.len() { uvs } else { vec![[0.0; 2]; d.vertices.len()] };
                    let shader = d.shape.shader().map(|s| s.name().to_str_lossy().into_owned()).unwrap_or_default();
                    DrawPart { uvs, triangles: d.triangles, alpha, two_sided, decal, shader }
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
    targets: usize,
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
            Alpha::Tested { reference, texture, uv, tile } => {
                let key = format!("{texture}|{reference}|{uv:?}|{tile:?}|{two_sided}|{decal}");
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
                    reference: f32::from(*reference) / 255.0,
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

/// Targets with at least one pixel of their own geometry in the ID buffer of each pose, as tome target indices.
pub fn pixels(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let src = Archives::open(archives)?;
    let refs = crate::read_refs(refs_tsv)?;
    let (lists, lib_refs) = crate::read_cell(refs_tsv)?;
    let cell = crate::lib_cell(&lists, &lib_refs);
    let meshes = scene::load_meshes(lib_refs.iter().map(|r| r.model.as_str()), &src, crate::env_settings().max_cut);
    let derived = previsibine::generate::targets(&cell, &src, &meshes).map_err(|e| e.to_string())?;

    // as generate::targets reads them
    let mut names: Vec<String> =
        lists.xcri.iter().map(|h| format!("meshes\\precombined\\{:08x}_{h:08x}_oc.nif", lists.cell)).collect();
    names.sort();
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
    let shapes = targets::instances(&nifs, &sources).map_err(|e| e.to_string())?;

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

    // what is drawn: combined shapes, physics references, other occluding statics
    let physics: Vec<usize> = lists.xpri.iter().filter_map(|&id| refs.iter().position(|r| r.form_id == id)).collect();
    let occluders: Vec<usize> = (0..refs.len())
        .filter(|&i| refs[i].occludes() && !refs[i].precombined && !lists.xpri.contains(&refs[i].form_id))
        .collect();
    let mut models: Vec<&str> = physics.iter().chain(&occluders).map(|&i| refs[i].model.as_str()).collect();
    for shape in &shapes {
        models.extend(shape.iter().filter_map(|i| i.part).map(|(s, _)| lib_refs[src_refs[s]].model.as_str()));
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
    let t1 = std::time::Instant::now();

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
                   id: u32| {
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
                Alpha::Tested { reference, texture, .. } => format!("tested {reference} {texture}"),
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
        let (mat, list) = match mats.slot(&alpha, two_sided, part.decal) {
            Some(m) => (m, &mut sc.indices),
            None if through && matches!(alpha, Alpha::Through) && id < OTHER => {
                (two_sided as u32 + 2 * part.decal as u32, &mut sc.through)
            }
            None => return,
        };
        let base = sc.vertices.len() as u32;
        sc.vertices.extend(vertices.iter().zip(&part.uvs).map(|(v, uv)| Vertex { pos: place(*v), uv: *uv, id, mat }));
        list.extend(part.triangles.iter().flat_map(|t| t.map(|i| base + u32::from(i))));
    };
    let mut missing_parts = 0;
    for (n, shape) in shapes.iter().enumerate() {
        let id = index.get(&targets::combined_id(n as u32)).copied().unwrap_or(OTHER);
        for inst in shape {
            let Some((s, j)) = inst.part else {
                missing_parts += 1;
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
            add(&mut sc, part, verts, &|v| inst.place(v), id);
        }
    }
    let mut unmapped_physics = 0;
    for &i in physics.iter().chain(&occluders) {
        let r = &refs[i];
        let id = if r.precombined || !lists.xpri.contains(&r.form_id) {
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
        for (part, mp) in dp.iter().zip(&mesh.parts) {
            add(&mut sc, part, &mp.vertices, &|v| pl.apply(&m, v), id);
        }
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
        "drawn: {} combined shapes, {} physics refs ({unmapped_physics} not in tome), {} other occluders; \
         {missing_parts} instances without geometry",
        shapes.len(),
        physics.len(),
        occluders.len()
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

    let res = std::env::var("PVB_PIXEL_RES").unwrap_or_else(|_| "1920x1080".into());
    let (w, h) = res
        .split_once('x')
        .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        .ok_or_else(|| format!("PVB_PIXEL_RES {res}: not WxH"))?;
    let gpu = Gpu::new(&sc, w, h, front)?;
    let t2 = std::time::Instant::now();
    let per_pixel = std::env::var("PVB_PIXEL_COUNTS").is_ok_and(|v| v != "0");
    let dump = std::env::var("PVB_PIXEL_DUMP").ok();
    let mut out: BTreeMap<String, Vec<(usize, u32)>> = BTreeMap::new();
    let mut through_only = 0;
    for pose in poses {
        let v: Vec<f32> =
            pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
        let hd = v[3].to_radians();
        let tx = 40f32.to_radians().tan();
        let ty = tx * h as f32 / w as f32;
        let cam = Camera {
            eye: [v[0], v[1], v[2], 0.0],
            forward: [hd.sin(), hd.cos(), 0.0, 0.0],
            right: [hd.cos(), -hd.sin(), 0.0, 0.0],
            k: [1.0 / tx, 1.0 / ty, NEAR, DECAL_BIAS],
        };
        let (ids, hits) = gpu.render(&cam)?;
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
        out.insert(pose.clone(), seen);
    }
    let t3 = std::time::Instant::now();
    for (pose, seen) in &out {
        if per_pixel {
            let s: Vec<String> = seen.iter().map(|(i, n)| format!("[{i}, {n}]")).collect();
            println!("{pose}\t{}\t[{}]", seen.len(), s.join(", "));
        } else {
            let s: Vec<usize> = seen.iter().map(|(i, _)| *i).collect();
            println!("{pose}\t{}\t{s:?}", seen.len());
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
struct Camera { eye: vec4<f32>, forward: vec4<f32>, right: vec4<f32>, k: vec4<f32> };
struct Mat {
    uv: vec4<f32>, offset: u32, width: u32, height: u32, levels: u32, reference: f32, flags: u32, pad0: u32, pad1: u32,
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var<storage, read> mats: array<Mat>;
@group(0) @binding(2) var<storage, read> texels: array<u32>;
@group(0) @binding(3) var<storage, read_write> hits: array<atomic<u32>>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) id: u32,
    @location(2) @interpolate(flat) mat: u32,
};

@vertex
fn vs(@location(0) p: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) id: u32, @location(3) mat: u32) -> VOut {
    let d = p - cam.eye.xyz;
    var o: VOut;
    // depth near / w: reversed, compared greater
    var z = cam.k.z;
    if (mats[mat].flags & 16u) != 0u { z *= cam.k.w; }
    o.pos = vec4<f32>(dot(d, cam.right.xyz) * cam.k.x, d.z * cam.k.y, z, dot(d, cam.forward.xyz));
    o.uv = uv;
    o.id = id;
    o.mat = mat;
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

// storage writes would otherwise happen for fragments the depth test then rejects
@fragment @early_depth_test(force)
fn fs_through(v: VOut, @builtin(front_facing) front: bool) {
    if (mats[v.mat].flags & 2u) == 0u && !front { discard; }
    atomicAdd(&hits[v.id], 1u);
}

@fragment
fn fs(v: VOut, @builtin(front_facing) front: bool) -> @location(0) u32 {
    let m = mats[v.mat];
    let uv = v.uv * m.uv.zw + m.uv.xy;
    let size = vec2<f32>(f32(max(m.width, 1u)), f32(max(m.height, 1u)));
    let rho = max(length(dpdx(uv * size)), length(dpdy(uv * size)));
    if (m.flags & 2u) == 0u && !front { discard; }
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
        if a < m.reference { discard; }
    }
    return v.id;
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
        let hits = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let hits_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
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
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Uint32];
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
            vertex,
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
        let color = tex(wgpu::TextureFormat::R32Uint, U::RENDER_ATTACHMENT | U::COPY_SRC);
        let depth = tex(wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT).create_view(&Default::default());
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

    /// The ID buffer, and fragments of see-through shapes per target.
    fn render(&self, cam: &Camera) -> Result<(Vec<u32>, Vec<u32>), String> {
        let (w, h) = self.size;
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let view = self.color.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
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
            pass.draw_indexed(0..self.count, 0, 0..1);
        }
        if self.through_count > 0 {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.through_pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.through.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.through_count, 0, 0..1);
        }
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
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
        let (tx, rx) = std::sync::mpsc::channel();
        for s in [&slice, &hslice] {
            let tx = tx.clone();
            s.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        }
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        for _ in 0..2 {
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
        Ok((ids, hits))
    }
}
