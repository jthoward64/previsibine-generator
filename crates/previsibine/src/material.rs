// SPDX-FileCopyrightText: 2026 Asciimov
// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later AND MIT

//! BGSM and BGEM material files, and what they say about seeing through a shape. The reader is ported from RuntimeBaker's
//! `Material.cpp`.

use std::collections::HashMap;
use std::io;

use rayon::prelude::*;

use crate::asset::AssetSource;
use crate::nifraw::Reader;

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
    pub non_occluder: bool,
    /// Alpha test reference, when alpha tested.
    pub test: Option<u8>,
    pub diffuse: Option<String>,
    /// U and V offset, then U and V scale.
    pub uv: [f32; 4],
    /// Whether U and V wrap rather than clamp.
    pub tile: [bool; 2],
    pub z_write: bool,
    pub decal: bool,
    pub two_sided: bool,
}

pub fn header(file: &[u8]) -> Option<Header> {
    let m = Material::parse(file).ok()?;
    Some(Header {
        see_through: m.effect || m.alpha < 0.99 || m.blend,
        non_occluder: m.non_occluder,
        test: m.alpha_test.then_some(m.alpha_threshold),
        diffuse: (!m.diffuse.is_empty()).then(|| String::from_utf8_lossy(&m.diffuse).into_owned()),
        uv: m.uv,
        tile: [m.tile & 2 != 0, m.tile & 1 != 0],
        z_write: m.z_write,
        decal: m.decal,
        two_sided: m.two_sided,
    })
}

const PLANE_WIDTH: u32 = 256;

/// The alpha of the first mip of a DDS at most [`PLANE_WIDTH`] wide; None for formats without alpha or that are not
/// read.
fn alpha_plane(b: &[u8]) -> Option<Vec<u8>> {
    alpha_mips(b, PLANE_WIDTH as usize, 1).and_then(|mut m| m.pop()).map(|m| m.alpha)
}

/// One mip level's alpha, row by row.
pub struct AlphaMip {
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<u8>,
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

/// What a material says about sight past its shapes.
#[derive(Debug, Clone, Copy)]
pub struct Sheer {
    /// See-through by its header, or alpha tested with too many of its diffuse texture's texels below the reference or
    /// the texture missing.
    pub see_through: bool,
    pub non_occluder: bool,
    pub two_sided: bool,
}

/// Each material of `paths` that `src` has. An alpha tested one may be seen through with more than `max_cut` of its
/// texels below the reference.
pub fn read(paths: &[String], src: &dyn AssetSource, max_cut: f32) -> HashMap<String, Sheer> {
    let headers: Vec<(String, Header)> = paths
        .iter()
        .zip(src.read_all(paths))
        .filter_map(|(p, b)| Some((p.clone(), header(&b?)?)))
        .collect();
    let textures: Vec<String> = headers
        .iter()
        .filter(|(_, h)| !h.see_through && h.test.is_some())
        .filter_map(|(_, h)| data_path(h.diffuse.as_deref()?, "textures"))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let planes: HashMap<&str, Vec<u8>> = textures
        .par_iter()
        .zip(src.read_textures(&textures, PLANE_WIDTH))
        .filter_map(|(t, b)| Some((t.as_str(), alpha_plane(&b?)?)))
        .collect();
    headers
        .into_iter()
        .map(|(p, h)| {
            let cut = |r: u8| {
                let texture = h.diffuse.as_deref().and_then(|d| data_path(d, "textures"));
                let plane = texture.and_then(|t| planes.get(t.as_str()));
                plane.map_or(1.0, |a| a.iter().filter(|&&x| x < r).count() as f32 / a.len().max(1) as f32)
            };
            let see_through = h.see_through || h.test.is_some_and(|r| cut(r) > max_cut);
            (p, Sheer { see_through, non_occluder: h.non_occluder, two_sided: h.two_sided })
        })
        .collect()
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
}
