// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a shape's BGSM or BGEM material says about seeing through it.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::asset::AssetSource;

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

/// The base header every BGSM and BGEM starts with: magic, version, tile flags (8), uv offset (12) and scale (20),
/// alpha (f32 at 28), blend mode (u8 at 32) and factors, alpha test reference (41), alpha test (42), z write (43) and
/// test, SSR, wet SSR, decal (47), two sided (48), decal no fade, non occluder (50).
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

/// Whether `b` is a material as JSON text, which some mods ship.
fn is_json(b: &[u8]) -> bool {
    b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b).trim_ascii_start().starts_with(b"{")
}

pub fn header(b: &[u8]) -> Option<Header> {
    if is_json(b) {
        // TODO: test in game whether these are drawn (docs/game-side.md); until then they must not hide anything
        return Some(Header {
            see_through: true,
            non_occluder: true,
            test: None,
            diffuse: None,
            uv: [0.0, 0.0, 1.0, 1.0],
            tile: [true; 2],
            z_write: false,
            decal: false,
            two_sided: true,
        });
    }
    if b.len() < 51 {
        return None;
    }
    let effect = match &b[..4] {
        b"BGSM" => false,
        b"BGEM" => true,
        _ => return None,
    };
    let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
    let tile = u32::from_le_bytes(b[8..12].try_into().ok()?);
    Some(Header {
        see_through: effect || f(28) < 0.99 || b[32] != 0,
        non_occluder: b[50] != 0,
        test: (b[42] != 0).then_some(b[41]),
        diffuse: diffuse(b),
        uv: [f(12), f(16), f(20), f(24)],
        tile: [tile & 2 != 0, tile & 1 != 0],
        z_write: b[43] != 0,
        decal: b[47] != 0,
        two_sided: b[48] != 0,
    })
}

/// The diffuse (BGSM) or base (BGEM) texture, the first string after the fields both share; None when empty.
fn diffuse(b: &[u8]) -> Option<String> {
    let u = |o: usize| Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?));
    // version 6 adds a mask byte, version 10 has a depth bias byte for the 5 of environment mapping
    let at = match u(4)? {
        0..=5 => 63,
        6..=9 => 64,
        _ => 60,
    };
    let s = b.get(at + 4..)?.get(..u(at)? as usize)?;
    let text = s.split(|&c| c == 0).next().filter(|t| !t.is_empty())?;
    Some(String::from_utf8_lossy(text).into_owned())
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

    fn material(version: u32, shared: usize, textures: &[&str]) -> Vec<u8> {
        let mut b = b"BGSM".to_vec();
        b.extend(version.to_le_bytes());
        b.resize(shared, 0);
        for t in textures {
            b.extend((t.len() as u32 + 1).to_le_bytes());
            b.extend(t.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn diffuse_is_the_first_texture() {
        for (version, shared) in [(1, 63), (2, 63), (6, 64), (9, 64), (10, 60), (22, 60)] {
            let b = material(version, shared, &["a_d.dds", "a_n.dds"]);
            assert_eq!(header(&b).unwrap().diffuse.as_deref(), Some("a_d.dds"), "version {version}");
        }
    }

    #[test]
    fn empty_diffuse_is_not_the_normal_map() {
        assert_eq!(header(&material(2, 63, &["", "a_n.dds"])).unwrap().diffuse, None);
    }

    #[test]
    fn json_is_seen_through() {
        for b in ["{ \"bAlphaTest\": false }", "\u{feff}\r\n{}"] {
            assert!(header(b.as_bytes()).unwrap().see_through, "{b:?}");
        }
        assert!(header(b"not a material").is_none());
    }

    #[test]
    fn truncated_diffuse_is_none() {
        let b = material(2, 63, &["a_d.dds"]);
        for n in 51..b.len() {
            assert_eq!(header(&b[..n]).unwrap().diffuse, None, "{n} bytes");
        }
    }
}
