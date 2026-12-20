// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Precombined meshes: the drawn shapes of a cell's combined references packed into `_oc.nif` files, one per key, with
//! their geometry inline (`BSPackedCombinedGeomDataExtra`).

use std::collections::HashMap;
use std::io;

use nifly::NifFile;
use nifly::object3d::Transform;
use rayon::prelude::*;

use crate::asset::AssetSource;
use crate::nifraw::{NONE, Nif, Reader, Writer, put_f32, put_u32};
use crate::scene::{Placement, drawn_shapes};

/// Vertex attributes a combined object may carry: position, uv, normal, tangent, colour.
const ATTRIBUTES: u64 = 0x03B;
const FULL_PRECISION: u64 = 0x400;
const MAX_VERTICES: usize = 0xFFFF;

/// A reference to combine: where it places which model (below `meshes\`).
pub struct Placed<'a> {
    pub placement: Placement,
    pub model: &'a str,
    /// Material substitutions in the order they apply (the base model's, then the reference's), as material paths
    /// below `materials\`, lower case.
    pub swaps: Vec<&'a [(String, String)]>,
    /// The base model's colour remapping index.
    pub remap: Option<f32>,
}

/// `path` below `materials\`, lower case with backslashes.
pub fn material_key(path: &str) -> String {
    let p = path.to_lowercase().replace('/', "\\");
    match p.rfind("materials\\") {
        Some(i) if i == 0 || p[..i].ends_with('\\') => p[i + "materials\\".len()..].to_owned(),
        _ => p,
    }
}

impl Placed<'_> {
    fn material(&self, name: &str) -> Option<String> {
        let mut key = material_key(name);
        let mut changed = false;
        for subs in &self.swaps {
            if let Some((_, to)) = subs.iter().find(|(from, _)| *from == key) {
                key = to.clone();
                changed = true;
            }
        }
        changed.then(|| format!("Materials\\{key}"))
    }
}

/// Lighting shader flags the CK sets on every combined shape (Fallout4ShaderPropertyFlags2 bit 7).
const COMBINED_FLAGS2: u32 = 0x80;
/// Palette scale of combined objects with no colour remapping index: 128/255.
const DEFAULT_PALETTE: f32 = 128.0 / 255.0;

/// One drawn shape of a model, in the form a combined object stores it.
struct Shape {
    to_model: Transform,
    /// Half precision.
    desc: u64,
    vertices: Vec<u8>,
    positions: Vec<[f32; 3]>,
    indices: Vec<u16>,
    lods: [u32; 3],
    look: Look,
}

/// What a chunk's shapes must share: shader, texture set and alpha blocks after their names, and the names.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Look {
    shader_type: String,
    shader_name: String,
    /// What comes before the shader's NiObjectNET prefix: the lighting shader's type.
    lead: Vec<u8>,
    /// The shader after its NiObjectNET prefix, texture set reference and wet material string zeroed.
    shader: Vec<u8>,
    /// The lighting shader's wet material.
    wet: Option<String>,
    texture_set: Option<Vec<u8>>,
    alpha: Option<(String, Vec<u8>)>,
}

/// Models' combinable shapes, or why a model has none.
type Shapes = HashMap<String, Result<Vec<Shape>, String>>;

/// Name, then the body after the NiObjectNET prefix (name, extra data list, controller).
fn net_body(block: &[u8]) -> io::Result<(u32, &[u8])> {
    let mut r = Reader::new(block);
    let name = r.u32()?;
    let extras = r.u32()? as usize;
    r.bytes(4 * extras + 4)?;
    Ok((name, &block[r.at..]))
}

/// Offset of the wet material string index in a lighting shader after its NiObjectNET prefix (bs 130).
const WET: usize = 44;

fn look(nif: &Nif, shader: u32, alpha: u32) -> Result<Look, String> {
    let block = |i: u32| nif.blocks.get(i as usize).map(|(_, b)| b.as_slice()).ok_or(format!("block {i} of {}", nif.blocks.len()));
    let shader_type = nif.type_name(shader as usize).to_owned();
    let lead = if shader_type == "BSLightingShaderProperty" { 4 } else { 0 };
    let sb = block(shader)?;
    let (name, body) = net_body(sb.get(lead..).ok_or("short shader")?).map_err(|e| e.to_string())?;
    let mut body = body.to_vec();
    let texture_set = match shader_type.as_str() {
        "BSLightingShaderProperty" => {
            let at = 24;
            let set = u32::from_le_bytes(body.get(at..at + 4).ok_or("short shader")?.try_into().unwrap());
            body[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
            (set != NONE).then(|| block(set).map(<[u8]>::to_vec)).transpose()?
        }
        "BSEffectShaderProperty" => None,
        t => return Err(format!("shader {t}")),
    };
    let alpha = if alpha == NONE {
        None
    } else {
        let (n, b) = net_body(block(alpha)?).map_err(|e| e.to_string())?;
        Some((nif.string(n).unwrap_or_default().to_owned(), b.to_vec()))
    };
    let shader_name = nif.string(name).unwrap_or_default().to_owned();
    let wet = if shader_type == "BSLightingShaderProperty" {
        let w = body.get(WET..WET + 4).ok_or("short shader")?;
        let i = u32::from_le_bytes(w.try_into().unwrap());
        body[WET..WET + 4].copy_from_slice(&0u32.to_le_bytes());
        (i != NONE).then(|| nif.string(i).unwrap_or_default().to_owned())
    } else {
        None
    };
    Ok(Look { shader_type, shader_name, lead: sb[..lead].to_vec(), shader: body, wet, texture_set, alpha })
}

fn half(v: f32) -> u16 {
    let h = half_bits(v);
    // largest finite half instead of infinity
    if h & 0x7FFF >= 0x7C00 && !v.is_nan() { (h & 0x8000) | 0x7BFF } else { h }
}

/// IEEE binary16, round to nearest even.
fn half_bits(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xFF) as i32;
    let man = x & 0x7F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1F {
        return sign | 0x7C00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let mut h = m >> shift;
        let rem = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        if rem > mid || (rem == mid && h & 1 == 1) {
            h += 1;
        }
        return sign | h as u16;
    }
    let mut h = ((e as u32) << 10) | (man >> 13);
    let rem = man & 0x1FFF;
    if rem > 0x1000 || (rem == 0x1000 && h & 1 == 1) {
        h += 1;
    }
    sign | h as u16
}

fn from_half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1F) as i32;
    let m = (h & 0x3FF) as f32;
    sign * match e {
        0 => m * 2f32.powi(-24),
        0x1F => f32::INFINITY,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// `desc` with its position fields widened (`by` = 2) or narrowed (`by` = -2) by two dwords.
fn shift_desc(desc: u64, by: i64) -> u64 {
    let mut d = desc;
    for n in (0..=10).filter(|&n| n != 1) {
        let v = (d >> (4 * n)) & 0xF;
        if n == 0 || v != 0 {
            d = (d & !(0xF << (4 * n))) | (((v as i64 + by) as u64 & 0xF) << (4 * n));
        }
    }
    if by > 0 { d | (FULL_PRECISION << 44) } else { d & !(FULL_PRECISION << 44) }
}

/// The combinable form of a BSTriShape-family block.
fn shape(nif: &Nif, index: usize, to_model: Transform) -> Result<Shape, String> {
    let ty = nif.type_name(index).to_owned();
    if !matches!(ty.as_str(), "BSTriShape" | "BSMeshLODTriShape" | "BSSubIndexTriShape") {
        return Err(ty);
    }
    let e = |e: io::Error| e.to_string();
    let mut r = Reader::new(&nif.blocks[index].1);
    let _name = r.u32().map_err(e)?;
    let extras = r.u32().map_err(e)? as usize;
    // extras, controller, flags, transform, collision, bound sphere, skin
    r.bytes(4 * extras + 4 + 4 + 52 + 4 + 16 + 4).map_err(e)?;
    let shader = r.u32().map_err(e)?;
    let alpha = r.u32().map_err(e)?;
    let desc = r.u64().map_err(e)?;
    let ntris = r.u32().map_err(e)? as usize;
    let nverts = r.u16().map_err(e)? as usize;
    let size = r.u32().map_err(e)? as usize;
    let flags = desc >> 44;
    if flags & !(ATTRIBUTES | FULL_PRECISION) != 0 || flags & 1 == 0 {
        return Err(format!("vertex attributes {flags:#x}"));
    }
    if size == 0 || nverts == 0 || ntris == 0 {
        return Err("no inline geometry".into());
    }
    if shader == NONE {
        return Err("no shader".into());
    }
    let stride = (desc & 0xF) as usize * 4;
    let full = flags & FULL_PRECISION != 0;
    let data = r.bytes(stride * nverts).map_err(e)?;
    let mut vertices = Vec::with_capacity(nverts * (stride - if full { 8 } else { 0 }));
    let mut positions = Vec::with_capacity(nverts);
    for v in data.chunks_exact(stride) {
        if full {
            let f = |k: usize| f32::from_le_bytes(v[4 * k..4 * k + 4].try_into().unwrap());
            positions.push([f(0), f(1), f(2)]);
            for k in 0..4 {
                vertices.extend_from_slice(&half(f(k)).to_le_bytes());
            }
            vertices.extend_from_slice(&v[16..]);
        } else {
            let h = |k: usize| from_half(u16::from_le_bytes(v[2 * k..2 * k + 2].try_into().unwrap()));
            positions.push([h(0), h(1), h(2)]);
            vertices.extend_from_slice(v);
        }
    }
    let indices: Vec<u16> =
        r.bytes(6 * ntris).map_err(e)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    if indices.iter().any(|&i| i as usize >= nverts) {
        return Err("triangle index out of range".into());
    }
    let lods = if ty == "BSMeshLODTriShape" {
        let l = [r.u32().map_err(e)?, r.u32().map_err(e)?, r.u32().map_err(e)?];
        if l.iter().sum::<u32>() as usize != ntris {
            return Err("lod sizes do not add up".into());
        }
        l
    } else {
        [ntris as u32, 0, 0]
    };
    Ok(Shape {
        to_model,
        desc: if full { shift_desc(desc, -2) } else { desc },
        vertices,
        positions,
        indices,
        lods,
        look: look(nif, shader, alpha)?,
    })
}

fn model_shapes(bytes: &[u8]) -> Result<Vec<Shape>, String> {
    let raw = Nif::parse(bytes).map_err(|e| e.to_string())?;
    let nif = NifFile::load(bytes, None).map_err(|e| e.to_string())?;
    drawn_shapes(&nif).map(|d| shape(&raw, d.shape.index(), d.transform)).collect()
}

fn load(models: &[&str], src: &dyn AssetSource) -> Shapes {
    let paths: Vec<String> = models.iter().map(|m| format!("meshes\\{m}")).collect();
    let bytes = src.read_all(&paths);
    models
        .par_iter()
        .zip(bytes.into_par_iter())
        .map(|(&m, b)| (m.to_owned(), b.ok_or_else(|| "not found".to_owned()).and_then(|b| model_shapes(&b))))
        .collect()
}

type M3 = [[f32; 3]; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

fn apply(m: &M3, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| (0..3).map(|k| m[r][k] * v[k]).sum())
}

/// A shape placed in the cell: `t + s * rot * v`.
struct Instance {
    palette: f32,
    rot: M3,
    t: [f32; 3],
    s: f32,
    centre: [f32; 3],
    radius: f32,
}

fn instance(p: &Placement, sh: &Shape, palette: f32) -> Instance {
    let r = p.matrix();
    let x = &sh.to_model;
    let local: M3 = x.rotation.rows.map(|row| [row.x, row.y, row.z]);
    let rot = mul(&r, &local);
    let tm = apply(&r, [x.translation.x, x.translation.y, x.translation.z]);
    let t = std::array::from_fn(|k| p.pos[k] + p.scale * tm[k]);
    let s = p.scale * x.scale;
    let world: Vec<[f32; 3]> = sh
        .positions
        .iter()
        .map(|&v| {
            let w = apply(&rot, v);
            std::array::from_fn(|k| t[k] + s * w[k])
        })
        .collect();
    let (centre, radius) = sphere(&world);
    Instance { palette, rot, t, s, centre, radius }
}

/// Centre of the bounding box and the largest distance from it.
fn sphere(points: &[[f32; 3]]) -> ([f32; 3], f32) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let c: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let r = points.iter().map(|p| (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>().sqrt()).fold(0.0, f32::max);
    (c, r)
}

/// One object of a chunk: a source shape and its placements.
struct Object<'a> {
    shape: &'a Shape,
    instances: Vec<Instance>,
}

struct Chunk<'a> {
    look: Look,
    desc: u64,
    objects: Vec<Object<'a>>,
}

impl Chunk<'_> {
    fn vertices(&self) -> usize {
        self.objects.iter().map(|o| o.shape.positions.len() * o.instances.len()).sum()
    }

    fn lods(&self) -> [u32; 3] {
        std::array::from_fn(|k| self.objects.iter().map(|o| o.shape.lods[k] * o.instances.len() as u32).sum())
    }

    fn lod(&self) -> bool {
        self.objects.iter().any(|o| o.shape.lods[1] + o.shape.lods[2] > 0)
    }
}

/// Chunks of a key's references, in order of first appearance of their look.
fn chunks<'a>(refs: &[&Placed], shapes: &'a Shapes) -> Vec<Chunk<'a>> {
    let mut out: Vec<Chunk<'a>> = Vec::new();
    let mut open: HashMap<(Look, u64), usize> = HashMap::new();
    for r in refs {
        let Some(Ok(list)) = shapes.get(r.model) else { continue };
        for sh in list {
            let n = sh.positions.len();
            let mut look = sh.look.clone();
            if let Some(m) = r.material(&look.shader_name) {
                look.shader_name = m;
            }
            let effect = look.shader_type == "BSEffectShaderProperty";
            let k = (look, sh.desc);
            let ci = match open.get(&k) {
                Some(&ci) if out[ci].vertices() + n <= MAX_VERTICES => ci,
                _ => {
                    out.push(Chunk { look: k.0.clone(), desc: sh.desc, objects: Vec::new() });
                    open.insert(k, out.len() - 1);
                    out.len() - 1
                }
            };
            let palette = if effect { 0.0 } else { r.remap.unwrap_or(DEFAULT_PALETTE) };
            let inst = instance(&r.placement, sh, palette);
            let c = &mut out[ci];
            match c.objects.iter_mut().find(|o| std::ptr::eq(o.shape, sh)) {
                Some(o) => o.instances.push(inst),
                None => c.objects.push(Object { shape: sh, instances: vec![inst] }),
            }
        }
    }
    out
}

fn put_node(o: &mut Vec<u8>, name: u32, extras: &[u32], flags: u32, t: [f32; 3], children: &[u32]) {
    put_u32(o, name);
    put_u32(o, extras.len() as u32);
    extras.iter().for_each(|&e| put_u32(o, e));
    put_u32(o, NONE);
    put_u32(o, flags);
    t.iter().for_each(|&v| put_f32(o, v));
    for r in 0..3 {
        for c in 0..3 {
            put_f32(o, if r == c { 1.0 } else { 0.0 });
        }
    }
    put_f32(o, 1.0);
    put_u32(o, NONE);
    put_u32(o, children.len() as u32);
    children.iter().for_each(|&c| put_u32(o, c));
}

fn put_net(o: &mut Vec<u8>, name: u32, body: &[u8]) {
    put_u32(o, name);
    put_u32(o, 0);
    put_u32(o, NONE);
    o.extend_from_slice(body);
}

fn pcd(w: &mut Writer, c: &Chunk) -> Vec<u8> {
    let mut o = Vec::new();
    put_u32(&mut o, w.string("PCD"));
    o.extend_from_slice(&shift_desc(c.desc, 2).to_le_bytes());
    put_u32(&mut o, c.vertices() as u32);
    put_u32(&mut o, c.lods().iter().sum());
    put_f32(&mut o, 0.0);
    put_f32(&mut o, 0.0);
    put_u32(&mut o, c.objects.len() as u32);
    for ob in &c.objects {
        let sh = ob.shape;
        put_u32(&mut o, sh.positions.len() as u32);
        put_u32(&mut o, 3);
        let [t0, t1, t2] = sh.lods;
        let offsets = if t1 + t2 > 0 { [0, t0 * 3, (t0 + t1) * 3] } else { [0; 3] };
        for (n, off) in [t0, t1, t2].into_iter().zip(offsets) {
            put_u32(&mut o, n);
            put_u32(&mut o, off);
        }
        put_u32(&mut o, ob.instances.len() as u32);
        for i in &ob.instances {
            put_f32(&mut o, i.palette);
            i.rot.iter().flatten().for_each(|&v| put_f32(&mut o, v));
            i.t.iter().for_each(|&v| put_f32(&mut o, v));
            put_f32(&mut o, i.s);
            i.centre.iter().for_each(|&v| put_f32(&mut o, v));
            put_f32(&mut o, i.radius);
        }
        o.extend_from_slice(&sh.desc.to_le_bytes());
        o.extend_from_slice(&sh.vertices);
        sh.indices.iter().for_each(|&i| o.extend_from_slice(&i.to_le_bytes()));
    }
    o
}

/// The `_oc.nif` of one key, and its shape count.
fn oc_file(stem: &str, chunks: &[Chunk]) -> (Vec<u8>, usize) {
    let mut w = Writer::default();
    let lod = chunks.iter().any(Chunk::lod);
    let root = w.push("NiNode", Vec::new());
    let node = w.push("NiNode", Vec::new());
    let empty = w.string("");
    let mut shapes = Vec::new();
    for c in chunks {
        let lodded = c.lod();
        let world: Vec<[f32; 3]> = c
            .objects
            .iter()
            .flat_map(|o| {
                o.instances.iter().flat_map(move |i| {
                    o.shape.positions.iter().map(move |&v| {
                        let r = apply(&i.rot, v);
                        std::array::from_fn(|k| i.t[k] + i.s * r[k])
                    })
                })
            })
            .collect();
        let (centre, radius) = sphere(&world);
        let shape = w.push(if lodded { "BSMeshLODTriShape" } else { "BSTriShape" }, Vec::new());
        let extra = w.next();
        let body = pcd(&mut w, c);
        w.push("BSPackedCombinedGeomDataExtra", body);
        let lk = &c.look;
        let shader_name = w.string(&lk.shader_name);
        let shader = w.push(&lk.shader_type, Vec::new());
        let mut sbody = lk.shader.clone();
        if lk.shader_type == "BSLightingShaderProperty" {
            let f2 = u32::from_le_bytes(sbody[4..8].try_into().unwrap()) | COMBINED_FLAGS2;
            sbody[4..8].copy_from_slice(&f2.to_le_bytes());
            let wet = lk.wet.as_deref().map_or(NONE, |m| w.string(m));
            sbody[WET..WET + 4].copy_from_slice(&wet.to_le_bytes());
        }
        if let Some(set) = &lk.texture_set {
            let s = w.push("BSShaderTextureSet", set.clone());
            sbody[24..28].copy_from_slice(&s.to_le_bytes());
        } else if lk.shader_type == "BSLightingShaderProperty" {
            sbody[24..28].copy_from_slice(&NONE.to_le_bytes());
        }
        let mut sb = lk.lead.clone();
        put_net(&mut sb, shader_name, &sbody);
        w.set(shader, sb);
        let alpha = match &lk.alpha {
            Some((name, body)) => {
                let n = w.string(name);
                let mut ab = Vec::new();
                put_net(&mut ab, n, body);
                w.push("NiAlphaProperty", ab)
            }
            None => NONE,
        };
        let mut o = Vec::new();
        put_u32(&mut o, empty);
        put_u32(&mut o, 1);
        put_u32(&mut o, extra);
        put_u32(&mut o, NONE);
        put_u32(&mut o, if lodded { 0x120E } else { 0x020E });
        centre.iter().for_each(|&v| put_f32(&mut o, v));
        for r in 0..3 {
            for k in 0..3 {
                put_f32(&mut o, if r == k { 1.0 } else { 0.0 });
            }
        }
        put_f32(&mut o, 1.0);
        put_u32(&mut o, NONE);
        [0.0, 0.0, 0.0, radius].iter().for_each(|&v| put_f32(&mut o, v));
        put_u32(&mut o, NONE);
        put_u32(&mut o, shader);
        put_u32(&mut o, alpha);
        o.extend_from_slice(&shift_desc(c.desc, 2).to_le_bytes());
        let lods = c.lods();
        put_u32(&mut o, lods.iter().sum());
        o.extend_from_slice(&(c.vertices() as u16).to_le_bytes());
        put_u32(&mut o, 0);
        if lodded {
            lods.iter().for_each(|&n| put_u32(&mut o, n));
        }
        w.set(shape, o);
        shapes.push(shape);
    }
    let mut nb = Vec::new();
    put_node(&mut nb, empty, &[], if lod { 0x100E } else { 0x000E }, [0.0; 3], &shapes);
    w.set(node, nb);
    let name = w.string(stem);
    let mut rb = Vec::new();
    put_node(&mut rb, name, &[], if lod { 0x500E } else { 0x400E }, [0.0; 3], &[node]);
    w.set(root, rb);
    (w.finish(), shapes.len())
}

/// What a build wrote and left out.
#[derive(Default)]
pub struct Report {
    pub files: usize,
    pub shapes: usize,
    pub chunk_objects: usize,
    /// Models with shapes that cannot be combined, and why.
    pub skipped: Vec<(String, String)>,
}

/// The `_oc.nif` files of a cell, by archive path: `keys` in order, each with its references.
pub fn build(cell: u32, keys: &[(u32, Vec<Placed>)], src: &dyn AssetSource) -> (Vec<(String, Vec<u8>)>, Report) {
    let mut models: Vec<&str> = keys.iter().flat_map(|(_, r)| r.iter().map(|p| p.model)).collect();
    models.sort_unstable();
    models.dedup();
    let shapes = load(&models, src);
    let mut report = Report::default();
    let mut skipped: Vec<(String, String)> =
        shapes.iter().filter_map(|(m, s)| s.as_ref().err().map(|e| (m.clone(), e.clone()))).collect();
    skipped.sort();
    report.skipped = skipped;
    let files: Vec<(String, Vec<u8>, usize, usize)> = keys
        .par_iter()
        .map(|(key, refs)| {
            let refs: Vec<&Placed> = refs.iter().collect();
            let cs = chunks(&refs, &shapes);
            let objects = cs.iter().map(|c| c.objects.len()).sum();
            let stem = format!("{:08X}_{key:08X}_OC", cell & 0xFF_FFFF);
            let (bytes, n) = oc_file(&stem, &cs);
            (format!("meshes\\precombined\\{}.nif", stem.to_lowercase()), bytes, n, objects)
        })
        .collect();
    let mut out = Vec::with_capacity(files.len());
    for (path, bytes, n, objects) in files {
        report.files += 1;
        report.shapes += n;
        report.chunk_objects += objects;
        out.push((path, bytes));
    }
    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_keys() {
        assert_eq!(material_key("Materials\\Interiors\\A.BGSM"), "interiors\\a.bgsm");
        assert_eq!(material_key("C:/Projects/Fallout4/Build/PC/Data/materials/x/y.bgsm"), "x\\y.bgsm");
        assert_eq!(material_key("interiors\\b.bgsm"), "interiors\\b.bgsm");
    }

    #[test]
    fn halves_round_trip() {
        for v in [0.0f32, 1.0, -2.5, 0.333, 1000.0, 65504.0, 1e-5] {
            let back = from_half(half(v));
            assert!((back - v).abs() <= v.abs() / 1000.0 + 1e-7, "{v} -> {back}");
        }
        assert_eq!(half(1e9), 0x7BFF);
    }

    #[test]
    fn descriptors_widen_and_narrow() {
        assert_eq!(shift_desc(0x0003_b000_0543_0206, 2), 0x0043_b000_0765_0408);
        assert_eq!(shift_desc(0x0043_b000_0765_0408, -2), 0x0003_b000_0543_0206);
        assert_eq!(shift_desc(0x0001_b000_0043_0205, 2), 0x0041_b000_0065_0407);
    }
}
