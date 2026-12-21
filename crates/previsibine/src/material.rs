// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a shape's BGSM or BGEM material says about seeing through it.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;

use crate::asset::AssetSource;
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
    /// Animated as a tree: vertex alpha is no opacity.
    pub tree: bool,
}

impl Header {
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

/// Where a BGSM's tree flag is, from the end.
const TREE: usize = 29;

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
            tree: false,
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
        tree: !effect && b.len() > 63 + TREE && b[b.len() - TREE] != 0,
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
pub struct Material {
    pub header: Header,
    /// The diffuse texture's alpha, when alpha tested; None when missing.
    alpha: Option<Arc<AlphaMip>>,
}

/// Points sampled over a shape to tell how much of it is cut away.
const CUT_SAMPLES: usize = 2048;

impl Material {
    /// Whether the shape made of `tris` is seen through: wherever drawn, or by more than `max_cut` of its surface cut
    /// away by the alpha test.
    pub fn see_through(&self, tris: &[Tri], skin: &[Skin], max_cut: f32) -> bool {
        self.header.see_through || self.header.test.is_some_and(|r| self.cut(cutoff(r), tris, skin) > max_cut)
    }

    /// The share of the surface below `cutoff`, 1 without a texture.
    fn cut(&self, cutoff: f32, tris: &[Tri], skin: &[Skin]) -> f32 {
        let Some(alpha) = &self.alpha else { return 1.0 };
        let area = |t: &Tri| {
            let e = |k: usize| -> [f32; 3] { std::array::from_fn(|i| t[k][i] - t[0][i]) };
            let (a, b) = (e(1), e(2));
            let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            c.iter().map(|v| v * v).sum::<f32>().sqrt()
        };
        let areas: Vec<f32> = tris.iter().map(area).collect();
        let step = areas.iter().sum::<f32>() / CUT_SAMPLES as f32;
        if step <= 0.0 {
            return 0.0;
        }
        let (mut n, mut holes, mut end) = (0usize, 0usize, 0.0);
        for (skin, area) in skin.iter().zip(&areas) {
            end += area;
            while (n as f32 + 0.5) * step < end {
                n += 1;
                // R2 sequence, folded into the triangle
                let (mut u, mut v) = ((n as f32 * 0.754_877_7).fract(), (n as f32 * 0.569_840_3).fract());
                if u + v > 1.0 {
                    (u, v) = (1.0 - u, 1.0 - v);
                }
                let at = |k: usize| skin[0][k] + u * (skin[1][k] - skin[0][k]) + v * (skin[2][k] - skin[0][k]);
                holes += usize::from(self.header.drawn_alpha(alpha.at(self.header.place(at(0), at(1))), at(2)) < cutoff);
            }
        }
        holes as f32 / n.max(1) as f32
    }
}

/// Each material of `paths` that `src` has.
pub fn read(paths: &[String], src: &dyn AssetSource) -> HashMap<String, Material> {
    let headers: Vec<(String, Header)> = paths
        .iter()
        .zip(src.read_all(paths))
        .filter_map(|(p, b)| Some((p.clone(), header(&b?)?)))
        .collect();
    let texture = |h: &Header| data_path(h.diffuse.as_deref()?, "textures").filter(|_| !h.see_through && h.test.is_some());
    let textures: Vec<String> =
        headers.iter().filter_map(|(_, h)| texture(h)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let planes: HashMap<&str, Arc<AlphaMip>> = textures
        .par_iter()
        .zip(src.read_textures(&textures, PLANE_WIDTH))
        .filter_map(|(t, b)| Some((t.as_str(), Arc::new(alpha_mips(&b?, PLANE_WIDTH as usize, 1)?.pop()?))))
        .collect();
    headers
        .into_iter()
        .map(|(p, header)| {
            let alpha = texture(&header).and_then(|t| planes.get(t.as_str()).cloned());
            (p, Material { header, alpha })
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

    /// Left half of the texture at alpha 82, the rest opaque, on a unit square.
    fn window(reference: u8, tree: bool, vertex: f32, u: [f32; 2]) -> f32 {
        let mut b = material(2, 63, &["a_d.dds"]);
        (b[41], b[42]) = (reference, 1);
        b.resize(b.len() + 40, 0);
        let n = b.len();
        b[20..28].copy_from_slice(&[1f32.to_le_bytes(), 1f32.to_le_bytes()].concat());
        b[n - TREE] = tree.into();
        let alpha = AlphaMip { width: 2, height: 1, alpha: vec![82, 255] };
        let m = Material { header: header(&b).unwrap(), alpha: Some(Arc::new(alpha)) };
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
