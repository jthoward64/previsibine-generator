// SPDX-FileCopyrightText: 2026 Asciimov
// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later AND MIT

//! BGSM and BGEM material files, and what they say about seeing through a shape. The reader is ported from RuntimeBaker's
//! `Material.cpp`.

use std::collections::HashMap;
use std::io;
use std::sync::Arc;


use crate::asset::Trouble;
use crate::asset::{self, AssetSource};
use crate::nifraw::Reader;
use crate::scene::Tri;

/// `name` as a data-relative path below `top` (`materials` or `textures`), or None when empty.
pub fn data_path(name: &str, top: &str) -> Option<String> {
    let mut s = name.trim().replace('/', "\\").to_ascii_lowercase();
    s = s.trim_start_matches('\\').to_owned();
    if s.is_empty() {
        return None;
    }
    if let Some(r) = s.strip_prefix("data\\") {
        s = r.to_owned();
    }
    let dir = format!("{top}\\");
    Some(match s.find(&dir) {
        Some(i) => s[i..].to_owned(),
        None => format!("{dir}{s}"),
    })
}

/// A BGSM or BGEM file of Fallout 4, versions 0 to 2. Fields only one of them has are at their defaults in the other.
#[derive(Debug, Clone, Default)]
pub struct Material {
    pub effect: bool,
    /// U is bit 1, V bit 0.
    pub tile: u32,
    pub uv: [f32; 4],
    pub alpha: f32,
    pub blend: bool,
    pub blend_functions: [u32; 2],
    pub alpha_threshold: u8,
    pub editor_threshold: bool,
    pub alpha_test: bool,
    pub z_write: bool,
    pub z_test: bool,
    pub ssr: bool,
    pub wet_ssr: bool,
    pub decal: bool,
    pub two_sided: bool,
    pub decal_no_fade: bool,
    pub non_occluder: bool,
    pub refraction: bool,
    pub refraction_falloff: bool,
    pub refraction_power: f32,
    pub environment_map: bool,
    pub environment_scale: f32,
    pub palette_colour: bool,

    pub diffuse: Vec<u8>,
    pub normal: Vec<u8>,
    pub smooth_spec: Vec<u8>,
    pub greyscale: Vec<u8>,
    pub glow: Vec<u8>,
    pub wrinkles: Vec<u8>,
    pub environment: Vec<u8>,
    pub environment_mask: Vec<u8>,
    pub inner_layer: Vec<u8>,
    pub displacement: Vec<u8>,

    pub backlight: f32,
    pub subsurface: bool,
    pub subsurface_rolloff: f32,
    pub specular: bool,
    pub specular_colour: [f32; 3],
    pub specular_scale: f32,
    pub smoothness: f32,
    pub fresnel: f32,
    /// -1 takes the root material's.
    pub wetness: [f32; 6],
    pub root: String,
    pub anisotropic: bool,
    pub emit: bool,
    pub emit_colour: [f32; 3],
    pub emit_scale: f32,
    pub model_space_normals: bool,
    pub external_emittance: bool,
    pub hide_secret: bool,
    pub cast_shadows: bool,
    pub dissolve: bool,
    pub glow_map: bool,
    pub hair: bool,
    pub hair_tint: [f32; 3],
    pub tree: bool,
    pub face: bool,
    pub skin_tint: bool,
    pub tessellate: bool,
    pub palette_scale: f32,
    pub skew_specular_alpha: bool,

    pub blood: bool,
    pub effect_lighting: bool,
    pub falloff: bool,
    pub falloff_colour: bool,
    pub palette_alpha: bool,
    pub soft: bool,
    pub base_colour: [f32; 3],
    pub base_colour_scale: f32,
    pub falloff_values: [f32; 4],
    pub lighting_influence: f32,
    pub environment_min_lod: u8,
    pub soft_depth: f32,
}

fn flag(r: &mut Reader) -> io::Result<bool> {
    match r.u8()? {
        v @ 0..=1 => Ok(v != 0),
        v => Err(io::Error::new(io::ErrorKind::InvalidData, format!("bool of {v}"))),
    }
}

fn floats<const N: usize>(r: &mut Reader) -> io::Result<[f32; N]> {
    let mut v = [0.0; N];
    for x in &mut v {
        *x = r.f32()?;
    }
    Ok(v)
}

/// Up to its NUL.
fn text(r: &mut Reader) -> io::Result<Vec<u8>> {
    let n = r.u32()? as usize;
    let s = r.bytes(n)?;
    Ok(s[..s.iter().position(|&c| c == 0).unwrap_or(n)].to_vec())
}

impl Material {
    /// Reads all of `file` or fails.
    pub fn parse(file: &[u8]) -> io::Result<Self> {
        let mut r = Reader::new(file);
        let mut m = Self { effect: r.bytes(4)? == b"BGEM", ..Default::default() };
        if !m.effect && !file.starts_with(b"BGSM") {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "no material"));
        }
        let version = r.u32()?;
        if version > 2 {
            return Err(io::Error::new(io::ErrorKind::Unsupported, format!("material version {version}")));
        }
        m.read_base(&mut r)?;
        if m.effect { m.read_effect(&mut r)? } else { m.read_lighting(&mut r, version)? }
        if r.at != file.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("version {version}: {} of {} bytes read", r.at, file.len())));
        }
        Ok(m)
    }

    fn read_base(&mut self, r: &mut Reader) -> io::Result<()> {
        self.tile = r.u32()? & 3;
        self.uv = floats(r)?;
        self.alpha = r.f32()?;
        self.blend = r.u8()? != 0;
        self.blend_functions = [r.u32()?, r.u32()?];
        self.alpha_threshold = r.u8()?;
        self.alpha_test = flag(r)?;
        self.z_write = flag(r)?;
        self.z_test = flag(r)?;
        self.ssr = flag(r)?;
        self.wet_ssr = flag(r)?;
        self.decal = flag(r)?;
        self.two_sided = flag(r)?;
        self.decal_no_fade = flag(r)?;
        self.non_occluder = flag(r)?;
        self.refraction = flag(r)?;
        self.refraction_falloff = flag(r)?;
        self.refraction_power = r.f32()?;
        self.environment_map = flag(r)?;
        self.environment_scale = r.f32()?;
        self.palette_colour = flag(r)?;
        Ok(())
    }

    fn read_lighting(&mut self, r: &mut Reader, version: u32) -> io::Result<()> {
        self.diffuse = text(r)?;
        self.normal = text(r)?;
        self.smooth_spec = text(r)?;
        self.greyscale = text(r)?;
        self.environment = text(r)?;
        self.glow = text(r)?;
        self.inner_layer = text(r)?;
        self.wrinkles = text(r)?;
        self.displacement = text(r)?;
        self.editor_threshold = flag(r)?;
        let _rim = (flag(r)?, r.f32()?);
        self.backlight = r.f32()?;
        self.subsurface = flag(r)?;
        self.subsurface_rolloff = r.f32()?;
        self.specular = flag(r)?;
        self.specular_colour = floats(r)?;
        self.specular_scale = r.f32()?;
        self.smoothness = r.f32()?;
        self.fresnel = r.f32()?;
        self.wetness = floats(r)?;
        self.root = String::from_utf8_lossy(&text(r)?).into_owned();
        self.anisotropic = flag(r)?;
        self.emit = flag(r)?;
        if self.emit {
            self.emit_colour = floats(r)?;
        }
        self.emit_scale = r.f32()?;
        self.model_space_normals = flag(r)?;
        self.external_emittance = flag(r)?;
        let _back_lighting = flag(r)?;
        let _receive_shadows = flag(r)?;
        self.hide_secret = flag(r)?;
        self.cast_shadows = flag(r)?;
        self.dissolve = flag(r)?;
        let _assume_shadow_mask = flag(r)?;
        self.glow_map = flag(r)?;
        let _environment_window_eye = (flag(r)?, flag(r)?);
        self.hair = flag(r)?;
        self.hair_tint = floats(r)?;
        self.tree = flag(r)?;
        self.face = flag(r)?;
        self.skin_tint = flag(r)?;
        self.tessellate = flag(r)?;
        let _displacement_and_tessellation = floats::<5>(r)?;
        self.palette_scale = r.f32()?;
        if version >= 1 {
            self.skew_specular_alpha = flag(r)?;
        }
        Ok(())
    }

    fn read_effect(&mut self, r: &mut Reader) -> io::Result<()> {
        self.diffuse = text(r)?;
        self.greyscale = text(r)?;
        self.environment = text(r)?;
        self.normal = text(r)?;
        self.environment_mask = text(r)?;
        self.blood = flag(r)?;
        self.effect_lighting = flag(r)?;
        self.falloff = flag(r)?;
        self.falloff_colour = flag(r)?;
        self.palette_alpha = flag(r)?;
        self.soft = flag(r)?;
        self.base_colour = floats(r)?;
        self.base_colour_scale = r.f32()?;
        self.falloff_values = floats(r)?;
        self.lighting_influence = r.f32()?;
        self.environment_min_lod = r.u8()?;
        self.soft_depth = r.f32()?;
        Ok(())
    }
}

/// What a material says about how it covers what is behind it.
pub struct Header {
    /// Seen through wherever drawn.
    pub see_through: bool,
    /// Fog, a beam or a glow: an effect that reflects nothing, as glass does, and is no decal.
    pub effect: bool,
    pub non_occluder: bool,
    /// Alpha test reference, when alpha tested.
    pub test: Option<u8>,
    /// Whether a reference can set that.
    pub cutoff_by_reference: bool,
    pub diffuse: Option<String>,
    /// U and V offset, then U and V scale.
    pub uv: [f32; 4],
    /// Whether U and V wrap rather than clamp.
    pub tile: [bool; 2],
    pub z_write: bool,
    pub decal: bool,
    pub two_sided: bool,
    /// Animated as a tree: vertex alpha is no opacity.
    pub tree: bool,
    pub cast_shadows: bool,
}

impl From<Material> for Header {
    fn from(m: Material) -> Self {
        Self {
            see_through: m.effect || m.alpha < 0.99 || m.blend,
            effect: m.effect && !m.environment_map && !m.decal,
            non_occluder: m.non_occluder,
            test: m.alpha_test.then_some(m.alpha_threshold),
            cutoff_by_reference: m.editor_threshold,
            diffuse: (!m.diffuse.is_empty()).then(|| String::from_utf8_lossy(&m.diffuse).into_owned()),
            uv: m.uv,
            tile: [m.tile & 2 != 0, m.tile & 1 != 0],
            z_write: m.z_write,
            decal: m.decal,
            two_sided: m.two_sided,
            tree: m.tree,
            cast_shadows: m.cast_shadows && !m.effect && !m.decal && !m.refraction,
        }
    }
}

impl Header {
    /// Alpha test reference on a reference that has `cutoff`.
    pub fn test_with(&self, cutoff: Option<u8>) -> Option<u8> {
        self.test.map(|own| cutoff.filter(|_| self.cutoff_by_reference).unwrap_or(own))
    }

    /// What the alpha test compares.
    fn drawn_alpha(&self, texture: f32, vertex: f32) -> f32 {
        if self.tree { texture } else { texture * vertex }
    }

    /// Where a shape's `u`, `v` falls on the texture, 0 to 1.
    fn place(&self, u: f32, v: f32) -> [f32; 2] {
        let one = |c: f32, k: usize| {
            let c = c * self.uv[k + 2] + self.uv[k];
            if self.tile[k] { c.rem_euclid(1.0) } else { c.clamp(0.0, 1.0) }
        };
        [one(u, 0), one(v, 1)]
    }
}

/// Whether `b` is a material as JSON text, which some mods ship.
fn is_json(b: &[u8]) -> bool {
    b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b).trim_ascii_start().starts_with(b"{")
}

/// None when `file` is no material; one that cannot be read is seen through.
pub fn header(file: &[u8]) -> Option<Header> {
    if let Ok(m) = Material::parse(file) {
        return Some(m.into());
    }
    // TODO: test in game whether these are drawn (docs/Precombine.md); until then they must not hide anything
    (is_json(file) || file.starts_with(b"BGSM") || file.starts_with(b"BGEM"))
        .then(|| Material { blend: true, non_occluder: true, two_sided: true, ..Default::default() }.into())
}

const PLANE_WIDTH: u32 = 256;

/// One mip level's alpha, row by row.
pub struct AlphaMip {
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<u8>,
}

impl AlphaMip {
    /// The texel at `u`, `v` of 0 to 1.
    fn at(&self, [u, v]: [f32; 2]) -> f32 {
        let i = |c: f32, n: usize| ((c * n as f32) as usize).min(n - 1);
        f32::from(self.alpha[i(v, self.height) * self.width + i(u, self.width)]) / 255.0
    }
}

/// The alpha of up to `levels` mips of a DDS, from the first at most `max_width` wide down; None for formats without
/// alpha or that are not read.
pub fn alpha_mips(b: &[u8], max_width: usize, levels: usize) -> Option<Vec<AlphaMip>> {
    if b.len() < 128 || &b[..4] != b"DDS " {
        return None;
    }
    let u = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
    let (mut h, mut w, mips) = (u(12) as usize, u(16) as usize, (u(28) as usize).max(1));
    let mut off = 128;
    // bytes per 4x4 block (0: 4 bytes per pixel) and decoder
    let (bb, kind) = match &b[84..88] {
        b"DXT1" => (8, 1),
        b"DXT3" => (16, 2),
        b"DXT5" => (16, 3),
        b"DX10" => {
            off = 148;
            match u(128) {
                70..=72 => (8, 1),
                73..=75 => (16, 2),
                76..=78 => (16, 3),
                97..=99 => (16, 7),
                27..=29 | 87 | 88 | 90..=93 => (0, 0),
                _ => return None,
            }
        }
        _ if u(80) & 0x41 == 0x41 => (0, 0),
        _ => return None,
    };
    let size = |w: usize, h: usize| if bb == 0 { w * h * 4 } else { w.div_ceil(4) * h.div_ceil(4) * bb };
    let mut level = 0;
    while level + 1 < mips && w > max_width {
        off += size(w, h);
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        level += 1;
    }
    let mut out = Vec::new();
    while out.len() < levels && level < mips {
        let data = b.get(off..off + size(w, h))?;
        out.push(AlphaMip { width: w, height: h, alpha: decode_alpha(data, w, h, bb, kind) });
        off += size(w, h);
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        level += 1;
    }
    Some(out)
}

fn decode_alpha(data: &[u8], w: usize, h: usize, bb: usize, kind: u8) -> Vec<u8> {
    if bb == 0 {
        return data.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    }
    let mut a = vec![255u8; w * h];
    let mut px = [0u8; 64];
    let bw = w.div_ceil(4);
    for (i, blk) in data.chunks_exact(bb).enumerate() {
        match kind {
            1 => bcdec_rs::bc1(blk, &mut px, 16),
            2 => bcdec_rs::bc2(blk, &mut px, 16),
            3 => bcdec_rs::bc3(blk, &mut px, 16),
            _ => bcdec_rs::bc7(blk, &mut px, 16),
        }
        let (bx, by) = (i % bw * 4, i / bw * 4);
        for y in 0..4 {
            for x in 0..4 {
                if bx + x < w && by + y < h {
                    a[(by + y) * w + bx + x] = px[y * 16 + x * 4 + 3];
                }
            }
        }
    }
    a
}

/// The least texture times vertex alpha an alpha test with reference `r` draws; the rest is holes.
pub fn cutoff(r: u8) -> f32 {
    f32::from(if r == 4 { 6 } else { u16::from(r) + 1 }) / 255.0
}

/// A triangle's corners on its texture: U, V and vertex alpha.
pub type Skin = [[f32; 3]; 3];

/// A material with what seeing through it takes.
pub struct Surface {
    pub header: Header,
    /// The diffuse texture's alpha, when alpha tested; None when missing.
    alpha: Option<Arc<AlphaMip>>,
}

/// Points sampled over a shape to tell how much of it is cut away.
const CUT_SAMPLES: usize = 2048;
/// A point cut away, by its triangle and how far along that one's first and last side it is.
type Hole = (usize, f32, f32);
/// Units behind a hole within which a surface closes it: a voxel, too little for anything to stand between.
const BACKING: f32 = 16.0;

impl Surface {
    /// Whether the shape made of `tris` is seen through: wherever drawn, or by more than `max_cut` of its surface cut
    /// away by the alpha test, on a reference that has `reference` as its own.
    pub fn see_through(&self, tris: &[Tri], skin: &[Skin], reference: Option<u8>, max_cut: f32) -> bool {
        self.header.see_through || self.header.test_with(reference).is_some_and(|r| self.cut(cutoff(r), tris, skin) > max_cut)
    }

    /// Whether solid surfaces of its model, `solid`, close the holes of a shape drawn from its front only, so that from no side more
    /// than `max_cut` of it is open. Such a surface faces the same way and is at most [`BACKING`] behind.
    pub fn backed(&self, tris: &[Tri], skin: &[Skin], reference: Option<u8>, max_cut: f32, solid: &[Tri]) -> bool {
        if self.header.see_through || self.header.two_sided {
            return false;
        }
        let Some((holes, points)) = self.header.test_with(reference).and_then(|r| self.holes(cutoff(r), tris, skin)) else { return false };
        // straight in and 45 degrees to each side
        const WAYS: [[f32; 2]; 5] = [[0.0, 0.0], [1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
        let most = max_cut * points as f32;
        let mut open = [0usize; WAYS.len()];
        for same in holes.chunk_by(|a, b| a.0 == b.0) {
            let tri = &tris[same[0].0];
            let reach: [[f32; 2]; 3] = std::array::from_fn(|k| {
                let (lo, hi) = tri.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p[k]), hi.max(p[k])));
                [lo - 2.0 * BACKING, hi + 2.0 * BACKING]
            });
            let near: Vec<&Tri> =
                solid.iter().filter(|t| (0..3).all(|k| t.iter().any(|p| p[k] >= reach[k][0]) && t.iter().any(|p| p[k] <= reach[k][1]))).collect();
            let (a, b) = (sub(tri[1], tri[0]), sub(tri[2], tri[0]));
            let (into, side) = (unit(cross(b, a)), unit(a));
            let up = cross(into, side);
            for &(_, u, v) in same {
                let from: [f32; 3] = std::array::from_fn(|k| tri[0][k] + u * a[k] + v * b[k]);
                // as long as it goes BACKING in
                let closed = |[x, y]: [f32; 2]| near.iter().any(|t| meets(from, std::array::from_fn(|k| BACKING * (into[k] + x * side[k] + y * up[k])), t));
                for (open, &way) in open.iter_mut().zip(&WAYS) {
                    *open += usize::from(!closed(way));
                    if *open as f32 > most {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// The share of the surface below `cutoff`, 1 without a texture.
    fn cut(&self, cutoff: f32, tris: &[Tri], skin: &[Skin]) -> f32 {
        self.holes(cutoff, tris, skin).map_or(1.0, |(holes, points)| holes.len() as f32 / points.max(1) as f32)
    }

    /// The points below `cutoff` of [`CUT_SAMPLES`] spread over `tris`, and how many were looked at. None without a texture.
    fn holes(&self, cutoff: f32, tris: &[Tri], skin: &[Skin]) -> Option<(Vec<Hole>, usize)> {
        let alpha = self.alpha.as_ref()?;
        let areas: Vec<f32> = tris.iter().map(|t| length(cross(sub(t[1], t[0]), sub(t[2], t[0])))).collect();
        let step = areas.iter().sum::<f32>() / CUT_SAMPLES as f32;
        let (mut n, mut holes, mut end) = (0usize, Vec::new(), 0.0);
        if step <= 0.0 {
            return Some((holes, n));
        }
        for (i, (skin, area)) in skin.iter().zip(&areas).enumerate() {
            end += area;
            while (n as f32 + 0.5) * step < end {
                n += 1;
                // R2 sequence, folded into the triangle
                let (mut u, mut v) = ((n as f32 * 0.754_877_7).fract(), (n as f32 * 0.569_840_3).fract());
                if u + v > 1.0 {
                    (u, v) = (1.0 - u, 1.0 - v);
                }
                let at = |k: usize| skin[0][k] + u * (skin[1][k] - skin[0][k]) + v * (skin[2][k] - skin[0][k]);
                if self.header.drawn_alpha(alpha.at(self.header.place(at(0), at(1))), at(2)) < cutoff {
                    holes.push((i, u, v));
                }
            }
        }
        Some((holes, n))
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|k| a[k] - b[k])
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| a[k] * b[k]).sum()
}

fn length(a: [f32; 3]) -> f32 {
    a.iter().map(|v| v * v).sum::<f32>().sqrt()
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = length(a).max(f32::MIN_POSITIVE);
    a.map(|v| v / l)
}

/// Whether the way `along` from `from` ends on the front of `tri` or passes through it.
fn meets(from: [f32; 3], along: [f32; 3], tri: &Tri) -> bool {
    let (a, b) = (sub(tri[1], tri[0]), sub(tri[2], tri[0]));
    let p = cross(along, b);
    let det = dot(a, p);
    if det <= 0.0 {
        return false;
    }
    let s = sub(from, tri[0]);
    let q = cross(s, a);
    let (u, v, w) = (dot(s, p) / det, dot(along, q) / det, dot(b, q) / det);
    u >= 0.0 && v >= 0.0 && u + v <= 1.0 && (0.0..=1.0).contains(&w)
}

/// Each material of `paths` that `src` has.
pub fn read(paths: &[String], src: &dyn AssetSource) -> (HashMap<String, Surface>, HashMap<String, Trouble>) {
    let mut lost = HashMap::new();
    let mut headers: Vec<(String, Header)> = Vec::with_capacity(paths.len());
    for (p, b) in paths.iter().zip(src.read_all(paths)) {
        match b.map(|b| header(&b)) {
            Some(Some(h)) => headers.push((p.clone(), h)),
            Some(None) => drop(lost.insert(p.clone(), Trouble::Unreadable)),
            None => drop(lost.insert(p.clone(), Trouble::Missing)),
        }
    }
    let texture = |h: &Header| data_path(h.diffuse.as_deref()?, "textures").filter(|_| !h.see_through && h.test.is_some());
    let textures: Vec<String> =
        headers.iter().filter_map(|(_, h)| texture(h)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let plane = |b: Option<Vec<u8>>| {
        let plane = b.and_then(|b| alpha_mips(&b, PLANE_WIDTH as usize, 1)?.pop()).map(Arc::new);
        let size = plane.as_ref().map_or(0, |p| p.alpha.len());
        (plane, size)
    };
    let planes: HashMap<&str, Arc<AlphaMip>> = textures
        .iter()
        .zip(asset::made(src, &textures, Some(PLANE_WIDTH), plane))
        .filter_map(|(t, plane)| Some((t.as_str(), (*plane).clone()?)))
        .collect();
    let found = headers
        .into_iter()
        .map(|(p, header)| {
            let alpha = texture(&header).and_then(|t| planes.get(t.as_str()).cloned());
            (p, Surface { header, alpha })
        })
        .collect();
    (found, lost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nifraw::{put_f32, put_u32};

    fn put_text(o: &mut Vec<u8>, s: &[u8]) {
        put_u32(o, s.len() as u32);
        o.extend_from_slice(s);
    }

    /// The smallest file of version 2 with an environment map and a palette scale of 0.5.
    fn bgsm() -> Vec<u8> {
        let mut o = b"BGSM".to_vec();
        put_u32(&mut o, 2);
        put_u32(&mut o, 3);
        [0.0, 0.0, 1.0, 1.0, 1.0].iter().for_each(|&v| put_f32(&mut o, v));
        o.push(0);
        o.extend([0; 8]);
        o.extend([128, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        put_f32(&mut o, 0.0);
        o.push(1);
        put_f32(&mut o, 2.0);
        o.push(1);
        put_text(&mut o, b"d.dds\0");
        (0..8).for_each(|_| put_text(&mut o, b"\0"));
        o.extend([0; 1 + 5 + 4 + 5]);
        o.push(1);
        (0..6).for_each(|_| put_f32(&mut o, 1.0));
        (0..6).for_each(|_| put_f32(&mut o, -1.0));
        put_text(&mut o, b"\0");
        o.extend([0; 2 + 4 + 2 + 1 + 5 + 1 + 2 + 1 + 12 + 4 + 20]);
        put_f32(&mut o, 0.5);
        o.push(0);
        o
    }

    #[test]
    fn material_files_are_read_whole() {
        let mut file = bgsm();
        let m = Material::parse(&file).unwrap();
        assert_eq!((m.diffuse.as_slice(), m.palette_scale, m.environment_scale), (b"d.dds".as_slice(), 0.5, 2.0));
        assert!(m.environment_map && m.palette_colour && m.specular && !m.blend);
        file.push(0);
        assert!(Material::parse(&file).is_err());
        assert!(Material::parse(&file[..40]).is_err());
    }

    /// Left half of the texture at alpha 82, the rest opaque, on a unit square.
    fn window(reference: u8, tree: bool, vertex: f32, u: [f32; 2]) -> f32 {
        let header = Material { uv: [0.0, 0.0, 1.0, 1.0], tree, ..Default::default() }.into();
        let alpha = AlphaMip { width: 2, height: 1, alpha: vec![82, 255] };
        let m = Surface { header, alpha: Some(Arc::new(alpha)) };
        let (p, q, r, s) = ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]);
        let on = |p: [f32; 3]| [u[0] + p[0] * (u[1] - u[0]), p[1], vertex];
        m.cut(cutoff(reference), &[[p, q, r], [q, s, r]], &[[on(p), on(q), on(r)], [on(q), on(s), on(r)]])
    }

    #[test]
    fn vertex_alpha_cuts_the_pane_only() {
        let dim = 25.0 / 255.0;
        assert_eq!(window(10, false, 1.0, [0.0, 1.0]), 0.0);
        assert!((window(10, false, dim, [0.0, 1.0]) - 0.5).abs() < 0.01);
        assert_eq!(window(10, false, dim, [0.0, 0.5]), 1.0);
        assert_eq!(window(10, false, dim, [0.51, 1.0]), 0.0);
        assert_eq!(window(10, true, dim, [0.0, 1.0]), 0.0);
        assert!((window(82, false, 1.0, [0.0, 1.0]) - 0.5).abs() < 0.01);
    }

    #[test]
    fn a_wall_close_behind_closes_the_holes() {
        let square = |x: f32, size: f32, away: bool| {
            let [p, q, r, s] = [[x, 0.0, 0.0], [x, size, 0.0], [x, 0.0, size], [x, size, size]];
            if away { [[p, r, q], [q, r, s]] } else { [[p, q, r], [q, s, r]] }
        };
        let of = |two_sided: bool| {
            let header = Material { uv: [0.0, 0.0, 1.0, 1.0], alpha: 1.0, alpha_test: true, two_sided, ..Default::default() }.into();
            Surface { header, alpha: Some(Arc::new(AlphaMip { width: 2, height: 1, alpha: vec![0, 255] })) }
        };
        let on = |t: [Tri; 2]| t.map(|t| t.map(|p| [p[1] / 100.0, p[2] / 100.0, 1.0]));
        let sheet = square(0.0, 100.0, false);
        let backed = |two_sided, wall: &[Tri]| of(two_sided).backed(&sheet, &on(sheet), Some(128), 0.05, wall);
        assert!(of(false).see_through(&sheet, &on(sheet), Some(128), 0.05));
        assert!(!backed(false, &[]));
        assert!(backed(false, &square(-1.0, 100.0, false)));
        assert!(!backed(true, &square(-1.0, 100.0, false)));
        assert!(!backed(false, &square(-1.0, 100.0, true)));
        assert!(!backed(false, &square(1.0, 100.0, false)));
        assert!(!backed(false, &square(-17.0, 100.0, false)));
        assert!(!backed(false, &square(-1.0, 50.0, false)));
        // the sides of an opening, 8 units apart
        let sides: Vec<Tri> = (0..13)
            .map(|k| 8.0 * k as f32)
            .flat_map(|y| [[[0.0, y, 0.0], [-16.0, y, 0.0], [0.0, y, 100.0]], [[-16.0, y, 0.0], [-16.0, y, 100.0], [0.0, y, 100.0]]])
            .flat_map(|[p, q, r]| [[p, q, r], [p, r, q]])
            .collect();
        assert!(!backed(false, &sides));
    }

    #[test]
    fn unreadable_materials_are_seen_through() {
        for b in ["{ \"bAlphaTest\": false }", "\u{feff}\r\n{}"] {
            assert!(header(b.as_bytes()).unwrap().see_through, "{b:?}");
        }
        assert!(header(&bgsm()[..40]).unwrap().see_through);
        assert!(!header(&bgsm()).unwrap().see_through);
        assert!(header(b"not a material").is_none());
    }
}
