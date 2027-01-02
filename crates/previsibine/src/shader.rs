// SPDX-FileCopyrightText: 2026 Asciimov
// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later AND MIT

//! The shader, texture set and alpha blocks of a combined shape. Models mostly hold stand-ins that name a material file;
//! the Creation Kit fills combined shapes from the file. Ported from RuntimeBaker's `Baker.cpp`.

use std::collections::{HashMap, HashSet};
use std::io;

use rayon::prelude::*;

use crate::asset::Trouble;
use crate::asset::AssetSource;
use crate::material::Material;
use crate::nifraw::{NONE, Nif, Reader, put_f32, put_u32};
use crate::scene::material_key;

/// Offset of the texture set reference in a lighting shader after its NiObjectNET prefix (bs 130).
pub const TEXTURES: usize = 24;
/// Offset of the wet material's string index there.
pub const WET: usize = 44;
/// Offset of the greyscale to palette scale there.
pub const PALETTE: usize = 92;

const ROOT_MATERIAL: &str = "template\\defaulttemplate_wet.bgsm";

const SKINNED: u32 = 1 << 1;
const VERTEX_ALPHA: u32 = 1 << 3;
const CAST_SHADOWS: u32 = 1 << 9;
/// Temporary refraction, refraction and decals: shadow passes leave them out.
const NO_SHADOW: u32 = 1 << 2 | 1 << 15 | DECALS;
const ENVIRONMENT_MAP: u32 = 1 << 7;
const FACE: u32 = 1 << 10;
const MODEL_SPACE_NORMALS: u32 = 1 << 12;
const LANDSCAPE: u32 = 1 << 14;
const EYE: u32 = 1 << 17;
const HAIR: u32 = 1 << 18;
/// Drawn by no pass but shadows, and by the local map.
const HIDE_SECRET: u32 = 1 << 20;
const SKIN_TINT: u32 = 1 << 21;
pub(crate) const DECALS: u32 = 1 << 26 | 1 << 27;

const LANDSCAPE_LOD: u32 = 1 << 1 | 1 << 14;
const TWO_SIDED: u32 = 1 << 4;
const COLOURS: u32 = 1 << 5;
const GLOW_MAP: u32 = 1 << 6;
/// Set on every combined shape.
const COMBINED: u32 = 1 << 7;
const HIDE_ON_LOCAL_MAP: u32 = 1 << 18;
const MULTI_LAYER: u32 = 1 << 24;
const TREE_ANIMATION: u32 = 1 << 29;

const BLEND: u16 = 0x0001;
const BLEND_FUNCTIONS: u16 = 0x01FE;
const TEST: u16 = 0x0200;
const TEST_FUNCTION: u16 = 0x1C00;
const EDITOR_THRESHOLD: u16 = 0x8000;

/// [`material_key`] of the material its wetness defaults to.
fn root_key(m: &Material) -> String {
    if m.root.is_empty() { ROOT_MATERIAL.to_owned() } else { material_key(&m.root) }
}

/// Material files by [`material_key`].
#[derive(Default)]
pub struct Materials {
    all: HashMap<String, Material>,
    /// Those asked for that are not there or do not parse.
    lost: HashMap<String, Trouble>,
}

impl Materials {
    /// Those of `keys` that `src` has and that parse, with their root materials.
    pub fn load(keys: HashSet<String>, src: &dyn AssetSource) -> Self {
        let mut all = HashMap::new();
        let mut lost = HashMap::new();
        let asked = keys.clone();
        let mut wanted: Vec<String> = keys.into_iter().collect();
        while !wanted.is_empty() {
            wanted.sort_unstable();
            let paths: Vec<String> = wanted.iter().map(|k| format!("materials\\{k}")).collect();
            let files = src.read_all(&paths);
            let parsed: Vec<(String, Result<Material, Trouble>)> = wanted
                .into_par_iter()
                .zip(files)
                .map(|(k, b)| (k, b.ok_or(Trouble::Missing).and_then(|b| Material::parse(&b).map_err(|_| Trouble::Unreadable))))
                .collect();
            let mut read = Vec::with_capacity(parsed.len());
            for (k, m) in parsed {
                match m {
                    Ok(m) => read.push((k, m)),
                    // roots can be missing with nothing amiss
                    Err(why) if asked.contains(&k) => drop(lost.insert(k, why)),
                    Err(_) => {}
                }
            }
            let roots: HashSet<String> = read.iter().filter(|(_, m)| !m.effect).map(|(_, m)| root_key(m)).collect();
            all.extend(read);
            wanted = roots.into_iter().filter(|k| !all.contains_key(k)).collect();
            // a missing root is asked for once
            if wanted.iter().all(|k| paths.contains(&format!("materials\\{k}"))) {
                break;
            }
        }
        Self { all, lost }
    }

    /// What is wrong with the one named `key`, if it was asked for and passed over.
    pub fn lost(&self, key: &str) -> Option<Trouble> {
        self.lost.get(key).copied()
    }

    pub fn get(&self, name: &str) -> Option<&Material> {
        self.all.get(&material_key(name))
    }
}

/// Shader, texture set and alpha blocks after their names, and the names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Look {
    pub shader_type: String,
    pub shader_name: String,
    /// What comes before the shader's NiObjectNET prefix: the lighting shader's type.
    pub lead: Vec<u8>,
    /// The shader after its NiObjectNET prefix, texture set reference and wet material string zeroed.
    pub shader: Vec<u8>,
    /// The lighting shader's wet material.
    pub wet: Option<String>,
    pub texture_set: Option<Vec<u8>>,
    pub alpha: Option<(String, Vec<u8>)>,
}

/// An alpha test: its reference and the texture it reads.
pub struct Test {
    pub reference: u8,
    pub diffuse: String,
    /// U and V offset, then U and V scale.
    pub uv: [f32; 4],
    /// Whether U and V wrap rather than clamp.
    pub tile: [bool; 2],
}

/// Name, then the body after the NiObjectNET prefix (name, extra data list, controller).
fn net_body(block: &[u8]) -> io::Result<(u32, &[u8])> {
    let mut r = Reader::new(block);
    let name = r.u32()?;
    let extras = r.u32()? as usize;
    r.bytes(4 * extras + 4)?;
    Ok((name, &block[r.at..]))
}

impl Look {
    /// As the model has it.
    pub fn read(nif: &Nif, shader: u32, alpha: u32) -> Result<Self, String> {
        let block = |i: u32| nif.blocks.get(i as usize).map(|(_, b)| b.as_slice()).ok_or(format!("block {i} of {}", nif.blocks.len()));
        let shader_type = nif.type_name(shader as usize).to_owned();
        let lead = if shader_type == "BSLightingShaderProperty" { 4 } else { 0 };
        let sb = block(shader)?;
        let (name, body) = net_body(sb.get(lead..).ok_or("short shader")?).map_err(|e| e.to_string())?;
        let mut body = body.to_vec();
        let mut take = |at: usize| -> Result<u32, String> {
            let field = body.get_mut(at..at + 4).ok_or("short shader")?;
            let i = u32::from_le_bytes((&*field).try_into().unwrap());
            field.fill(0);
            Ok(i)
        };
        let (texture_set, wet) = match shader_type.as_str() {
            "BSLightingShaderProperty" => {
                let (set, wet) = (take(TEXTURES)?, take(WET)?);
                (
                    (set != NONE).then(|| block(set).map(<[u8]>::to_vec)).transpose()?,
                    (wet != NONE).then(|| nif.string(wet).unwrap_or_default().to_owned()),
                )
            }
            "BSEffectShaderProperty" => (None, None),
            t => return Err(format!("shader {t}")),
        };
        if body.len() < 8 {
            return Err("short shader".into());
        }
        let alpha = if alpha == NONE {
            None
        } else {
            let (n, b) = net_body(block(alpha)?).map_err(|e| e.to_string())?;
            Some((nif.string(n).unwrap_or_default().to_owned(), b.to_vec()))
        };
        let shader_name = nif.string(name).unwrap_or_default().to_owned();
        Ok(Self { shader_type, shader_name, lead: sb[..lead].to_vec(), shader: body, wet, texture_set, alpha })
    }

    pub fn is_effect(&self) -> bool {
        self.shader_type == "BSEffectShaderProperty"
    }

    /// Both words of shader flags.
    pub fn flags(&self) -> [u32; 2] {
        [0, 4].map(|o| u32::from_le_bytes(self.shader[o..o + 4].try_into().unwrap()))
    }

    /// Whether it shows what is behind it, with the material `swapped` in when there is one.
    pub fn blends(&self, swapped: Option<&str>, materials: &Materials) -> bool {
        let property = self.alpha.as_ref().is_some_and(|(_, b)| b.first().is_some_and(|b| u16::from(*b) & BLEND != 0));
        let names = [Some(self.shader_name.as_str()), swapped];
        self.is_effect() || property || names.into_iter().flatten().any(|n| materials.get(n).is_some_and(|m| m.effect || m.blend))
    }

    /// Whether what it is drawn after shows: it blends or is a decal.
    pub fn layered(&self) -> bool {
        const DECALS: u32 = 1 << 26 | 1 << 27;
        let blends = self.alpha.as_ref().is_some_and(|(_, b)| b.first().is_some_and(|b| u16::from(*b) & BLEND != 0));
        blends || self.is_effect() || self.flags()[0] & DECALS != 0
    }

    /// Whether leaf values move its vertices.
    pub fn tree(&self) -> bool {
        self.flags()[1] & TREE_ANIMATION != 0
    }

    fn set_flags(&mut self, flags: [u32; 2]) {
        for (at, f) in [0, 4].into_iter().zip(flags) {
            self.shader[at..at + 4].copy_from_slice(&f.to_le_bytes());
        }
    }

    /// Whether it is alpha tested.
    pub fn tested(&self) -> bool {
        self.alpha.as_ref().is_some_and(|(_, b)| b.first_chunk().is_some_and(|&b| u16::from_le_bytes(b) & TEST != 0))
    }

    /// Its alpha test, by its own blocks and not those of its material.
    pub fn test(&self) -> Option<Test> {
        const TILE: usize = 48;
        let (_, alpha) = self.alpha.as_ref().filter(|_| self.tested() && !self.is_effect())?;
        let word = |at: usize| Some(u32::from_le_bytes(*self.shader.get(at..)?.first_chunk()?));
        let set = self.texture_set.as_ref()?;
        let n = u32::from_le_bytes(*set.get(4..)?.first_chunk()?) as usize;
        let tile = word(TILE)?;
        Some(Test {
            reference: *alpha.get(2)?,
            diffuse: String::from_utf8_lossy(set.get(8..8 + n)?).into_owned(),
            uv: [word(8)?, word(12)?, word(16)?, word(20)?].map(f32::from_bits),
            tile: [tile & 2 != 0, tile & 1 != 0],
        })
    }

    /// Whether shadow passes draw it, by its own flags: not what is an effect, refracts or is a decal.
    pub fn casts(&self) -> bool {
        !self.is_effect() && self.flags()[0] & (CAST_SHADOWS | NO_SHADOW) == CAST_SHADOWS
    }

    /// Whether it has vertex colours, as its flags have it.
    pub fn coloured_flag(&self) -> bool {
        !self.is_effect() && self.flags()[1] & COLOURS != 0
    }

    /// Whether both sides are drawn.
    pub fn two_sided(&self) -> bool {
        self.flags()[1] & TWO_SIDED != 0
    }

    /// The [`Look::shadow`] that casts the shadow of one that casts and is solid or, with `tested`, alpha tested. Vertex
    /// alpha is not looked at.
    pub fn caster(&self, tested: bool) -> Option<Self> {
        const TILE: usize = 48;
        const ALPHA: usize = 52;
        let [first, second] = self.flags();
        let opaque = self.shader.get(ALPHA..ALPHA + 4).is_some_and(|a| f32::from_le_bytes(a.try_into().unwrap()) >= 1.0);
        let blended = self.alpha.as_ref().is_some_and(|(_, b)| b.first_chunk().is_none_or(|&b| u16::from_le_bytes(b) & BLEND != 0));
        let plain = first & (NO_SHADOW | SKINNED | LANDSCAPE | HIDE_SECRET) == 0 && second & (LANDSCAPE_LOD | TREE_ANIMATION) == 0;
        if self.is_effect() || first & CAST_SHADOWS == 0 || !plain || !opaque || blended || self.tested() && !tested {
            return None;
        }
        let mut look = Self::shadow(second & TWO_SIDED != 0);
        if self.tested() {
            // its diffuse texture alone
            let set = self.texture_set.as_ref()?;
            let n = u32::from_le_bytes(*set.get(4..)?.first_chunk()?) as usize;
            let mut diffuse = set.get(..8 + n)?.to_vec();
            let slots = u32::from_le_bytes(*set.first_chunk()?) as usize;
            diffuse.resize(8 + n + 4 * slots.saturating_sub(1), 0);
            look.texture_set = Some(diffuse);
            look.shader[8..24].copy_from_slice(&self.shader[8..24]);
            look.shader[TILE..TILE + 4].copy_from_slice(&self.shader[TILE..TILE + 4]);
            look.alpha.clone_from(&self.alpha);
        }
        Some(look)
    }

    /// Of a shape that only shadow passes draw.
    pub fn shadow(two_sided: bool) -> Self {
        let first = CAST_SHADOWS | HIDE_SECRET | 1 << 22 | 1 << 31;
        let second = 1 | COMBINED | HIDE_ON_LOCAL_MAP | if two_sided { TWO_SIDED } else { 0 };
        let m = Material { uv: [0.0, 0.0, 1.0, 1.0], alpha: 1.0, ..Default::default() };
        Self {
            shader_type: "BSLightingShaderProperty".into(),
            shader_name: String::new(),
            lead: vec![0; 4],
            shader: lighting_body([first, second], 0, &m, None),
            wet: Some(String::new()),
            texture_set: None,
            alpha: None,
        }
    }

    /// Whether it is [`Look::shadow`]'s.
    pub fn shadow_only(&self) -> bool {
        !self.is_effect() && shadow_only(self.flags())
    }

    #[cfg(test)]
    pub fn unhide(&mut self) {
        let [first, second] = self.flags();
        self.set_flags([first & !HIDE_SECRET, second & !HIDE_ON_LOCAL_MAP]);
    }

    /// Stops it from casting shadows. Its material file would have a say, so it goes by its own values.
    pub fn uncast(&mut self) {
        let [first, second] = self.flags();
        if self.texture_set.is_some() {
            self.shader_name.clear();
        }
        self.set_flags([first & !CAST_SHADOWS, second]);
    }

    /// Says that its normals are in a texture, for passes that read none.
    pub fn without_normals(&mut self) {
        let [first, second] = self.flags();
        self.set_flags([first | MODEL_SPACE_NORMALS, second]);
    }

    pub fn vertex_alpha(&self) -> bool {
        self.flags()[0] & VERTEX_ALPHA != 0
    }

    /// Ignores vertex alpha.
    pub fn no_vertex_alpha(&mut self) {
        let [first, second] = self.flags();
        self.set_flags([first & !VERTEX_ALPHA, second]);
    }

    /// With vertex colours, and vertex alpha when `alpha`.
    pub fn coloured(&self, alpha: bool) -> Self {
        let mut look = self.clone();
        let [first, second] = self.flags();
        look.set_flags([if alpha { first | VERTEX_ALPHA } else { first }, second | COLOURS]);
        look
    }

    /// What of it shows: equal for shapes one chunk can hold. The palette scale is left out, as each placement has its own.
    pub fn drawn(&self) -> Self {
        let mut look = Self { shader_name: String::new(), ..self.clone() };
        if !self.is_effect()
            && let Some(palette) = look.shader.get_mut(PALETTE..PALETTE + 4)
        {
            palette.fill(0);
        }
        if let Some(set) = &mut look.texture_set {
            set.make_ascii_lowercase();
        }
        look.alpha = look.alpha.map(|(_, mut b)| {
            if let [a, b, threshold, ..] = &mut b[..] {
                let mut flags = u16::from_le_bytes([*a, *b]) & !EDITOR_THRESHOLD;
                if flags & BLEND == 0 {
                    flags &= !BLEND_FUNCTIONS;
                }
                if flags & TEST == 0 {
                    flags &= !TEST_FUNCTION;
                    *threshold = 0;
                }
                [*a, *b] = flags.to_le_bytes();
            }
            (String::new(), b)
        });
        look
    }

    /// As a combined shape has it, and the palette scale of its placements, with the material `swapped` in when there is
    /// one. `remap`: a colour remapping index. `cutoff`: the reference's alpha test reference. `colours`: its vertices have
    /// them. `hidden`: from the local map.
    pub fn combined(
        &self,
        swapped: Option<&str>,
        materials: &Materials,
        remap: Option<f32>,
        cutoff: Option<u8>,
        colours: bool,
        hidden: bool,
    ) -> (Self, f32) {
        let own = material_key(&self.shader_name);
        // the CK keeps the shape's own material when the other file is missing
        let swapped = swapped.filter(|&to| material_key(to) != own && materials.get(to).is_some());
        let shader_name = swapped.unwrap_or(&self.shader_name).to_owned();
        let material = materials.get(&shader_name).filter(|m| m.effect == self.is_effect());
        let source = self.flags();
        let mut flags = [source[0], (source[1] | COMBINED) & !HIDE_ON_LOCAL_MAP | if hidden { HIDE_ON_LOCAL_MAP } else { 0 }];
        let Some(m) = material else {
            let mut look = self.clone();
            look.shader_name = shader_name;
            look.shader[..4].copy_from_slice(&flags[0].to_le_bytes());
            look.shader[4..8].copy_from_slice(&flags[1].to_le_bytes());
            look.cut(cutoff);
            let own = look.shader.get(PALETTE..PALETTE + 4).filter(|_| !self.is_effect());
            let own = own.map_or(0.0, |b| f32::from_le_bytes(b.try_into().unwrap()));
            return (look, remap.unwrap_or(own));
        };
        flags = if m.effect { effect_flags(m, colours, hidden) } else { lighting_flags(flags, m, colours) };
        let mut alpha = self.alpha_of(m);
        if swapped.is_some() && !m.effect {
            // a swap leaves the decal flags alone, and a decal's alpha property
            let own = materials.get(&self.shader_name).filter(|m| !m.effect);
            let decals = match own {
                Some(m) if m.decal => DECALS,
                Some(_) => 0,
                None => source[0] & DECALS,
            };
            flags[0] = flags[0] & !DECALS | decals;
            if let Some(own) = own.filter(|m| m.decal) {
                alpha = self.alpha_of(own);
            }
            if m.blend && !m.decal {
                alpha = alpha.map(|(f, t)| (f & !BLEND, t)).filter(|(f, _)| f & TEST != 0);
            }
        }
        let kind = lighting_type(flags);
        let root = materials.get(&root_key(m));
        let mut look = Self {
            shader_type: self.shader_type.clone(),
            shader_name,
            lead: if m.effect { Vec::new() } else { kind.to_le_bytes().to_vec() },
            shader: if m.effect { effect_body(flags, m) } else { lighting_body(flags, kind, m, root) },
            wet: (!m.effect).then(String::new),
            texture_set: (!m.effect).then(|| texture_set(m)),
            alpha: alpha.map(|(flags, threshold)| {
                let [a, b] = flags.to_le_bytes();
                (String::new(), vec![a, b, threshold])
            }),
        };
        look.cut(cutoff);
        (look, remap.filter(|_| m.effect || m.palette_colour).unwrap_or(m.palette_scale))
    }

    /// Alpha tested by `cutoff`, where the shape lets references set that, as the game does with a reference it draws alone.
    /// The material file would set its own again, so the shape goes by its own values.
    fn cut(&mut self, cutoff: Option<u8>) {
        let (Some(cutoff), Some([a, b, threshold, ..])) = (cutoff, self.alpha.as_mut().map(|(_, b)| &mut b[..])) else { return };
        let flags = u16::from_le_bytes([*a, *b]);
        if flags & EDITOR_THRESHOLD == 0 || flags & TEST != 0 && *threshold == cutoff {
            return;
        }
        [*a, *b] = (flags | TEST).to_le_bytes();
        *threshold = cutoff;
        if self.texture_set.is_some() {
            self.shader_name.clear();
        }
    }

    /// Flags and threshold of the alpha property `m` gives the shape.
    fn alpha_of(&self, m: &Material) -> Option<(u16, u8)> {
        if !m.alpha_test && !m.blend {
            return None;
        }
        let own = self.alpha.as_ref().and_then(|(_, b)| Some(u16::from_le_bytes([*b.first()?, *b.get(1)?])));
        let functions = ((m.blend_functions[0] & 0xF) << 1 | (m.blend_functions[1] & 0xF) << 5) as u16;
        let mut flags = match own {
            Some(f) if m.effect => f & !BLEND_FUNCTIONS | functions,
            Some(f) => f,
            None => functions,
        } & !(BLEND | TEST | EDITOR_THRESHOLD);
        for (on, bit) in [(m.blend, BLEND), (m.alpha_test, TEST), (m.editor_threshold, EDITOR_THRESHOLD)] {
            if on {
                flags |= bit;
            }
        }
        Some((flags, m.alpha_threshold))
    }
}

/// Whether a lighting shader with these flags is drawn by shadow passes alone.
pub fn shadow_only([first, second]: [u32; 2]) -> bool {
    first & HIDE_SECRET != 0 && second & HIDE_ON_LOCAL_MAP != 0
}

/// `flags` with bits set or cleared by position.
fn with(flags: u32, bits: &[(u32, bool)]) -> u32 {
    bits.iter().fold(flags, |f, &(bit, on)| if on { f | 1 << bit } else { f & !(1 << bit) })
}

fn lighting_flags(source: [u32; 2], m: &Material, colours: bool) -> [u32; 2] {
    let first = with(
        source[0],
        &[
            (0, m.specular && m.specular_scale != 0.0 && m.specular_colour != [0.0; 3]),
            (4, m.palette_colour),
            (5, false),
            (6, false),
            (7, m.environment_map),
            (8, false),
            (9, m.cast_shadows),
            (10, m.face),
            (12, m.model_space_normals),
            (15, m.refraction),
            (16, m.refraction_falloff),
            (18, m.hair),
            (19, m.dissolve),
            (20, m.hide_secret),
            (21, m.skin_tint),
            (22, true),
            (25, m.tessellate),
            (26, m.decal),
            (27, m.decal),
            (29, m.external_emittance),
            (30, false),
            (31, m.z_test),
        ],
    );
    let second = with(
        source[1],
        &[
            (0, m.z_write),
            (3, m.decal_no_fade),
            (4, m.two_sided),
            (5, colours),
            (6, m.glow_map && !m.environment_map),
            (15, false),
            (17, false),
            (21, m.anisotropic),
            (22, m.skew_specular_alpha),
            (29, m.tree && colours),
            (30, false),
        ],
    );
    [first & !(SKINNED | LANDSCAPE | EYE), second & !(LANDSCAPE_LOD | MULTI_LAYER)]
}

fn effect_flags(m: &Material, colours: bool, hidden: bool) -> [u32; 2] {
    let first = [
        (4, m.palette_colour),
        (5, m.palette_alpha),
        (6, m.falloff),
        (7, m.environment_map),
        (8, m.falloff_colour),
        (26, m.decal),
        (27, m.decal),
        (29, m.effect_lighting),
        (30, m.soft),
        (31, m.z_test),
    ];
    let second = [
        (0, m.z_write),
        (3, m.decal_no_fade),
        (4, m.two_sided),
        (5, colours),
        (6, m.glow_map),
        (7, true),
        (17, m.blood),
        (18, hidden),
        (30, m.effect_lighting),
    ];
    [with(0, &first), with(0, &second)]
}

/// The lighting shader type its flags call for.
fn lighting_type([first, second]: [u32; 2]) -> u32 {
    [(first & ENVIRONMENT_MAP, 1), (second & GLOW_MAP, 2), (first & FACE, 4), (first & SKIN_TINT, 5), (first & HAIR, 6)]
        .into_iter()
        .find(|(bit, _)| *bit != 0)
        .map_or(0, |(_, kind)| kind)
}

fn lighting_body(flags: [u32; 2], kind: u32, m: &Material, root: Option<&Material>) -> Vec<u8> {
    let mut o = Vec::new();
    flags.iter().for_each(|&f| put_u32(&mut o, f));
    let mut put = |v: &[f32]| v.iter().for_each(|&v| put_f32(&mut o, v));
    put(&m.uv);
    put(&[0.0]);
    put(&if m.emit { m.emit_colour } else { [0.0; 3] });
    put(&[m.emit_scale, 0.0, f32::from_bits(m.tile), m.alpha, m.refraction_power, m.smoothness]);
    put(&m.specular_colour);
    put(&[m.specular_scale, if m.subsurface { m.subsurface_rolloff } else { 0.0 }]);
    // the rim light's power marks that a backlight's follows
    put(&[f32::MAX, m.backlight, m.palette_scale, m.fresnel]);
    let wet: [f32; 6] = std::array::from_fn(|i| match root {
        Some(r) if (m.wetness[i] + 1.0).abs() < 0.001 => r.wetness[i],
        _ => m.wetness[i],
    });
    put(&wet);
    match kind {
        1 => {
            put(&[m.environment_scale]);
            o.extend([m.ssr, m.wet_ssr || root.is_some_and(|r| r.wet_ssr)].map(u8::from));
        }
        5 => put(&[0.0; 4]),
        6 => put(&m.hair_tint),
        _ => {}
    }
    o
}

fn put_text(o: &mut Vec<u8>, s: &[u8]) {
    put_u32(o, s.len() as u32);
    o.extend_from_slice(s);
}

fn effect_body(flags: [u32; 2], m: &Material) -> Vec<u8> {
    let mut o = Vec::new();
    flags.iter().for_each(|&f| put_u32(&mut o, f));
    m.uv.iter().for_each(|&v| put_f32(&mut o, v));
    put_text(&mut o, &m.diffuse);
    o.extend([m.tile as u8, (m.lighting_influence * 255.0) as u8, m.environment_min_lod, 0]);
    let values = m.falloff_values.iter().chain(&m.base_colour).chain([&m.alpha, &m.base_colour_scale, &m.soft_depth]);
    values.for_each(|&v| put_f32(&mut o, v));
    for s in [&m.greyscale, &m.environment, &m.normal, &m.environment_mask] {
        put_text(&mut o, s);
    }
    put_f32(&mut o, m.environment_scale);
    o
}

fn texture_set(m: &Material) -> Vec<u8> {
    let mut o = Vec::new();
    let slots: [&[u8]; 10] = [
        &m.diffuse,
        &m.normal,
        &m.glow,
        &m.greyscale,
        &m.environment,
        &m.wrinkles,
        &m.inner_layer,
        &m.smooth_spec,
        &m.displacement,
        &[],
    ];
    put_u32(&mut o, slots.len() as u32);
    slots.iter().for_each(|s| put_text(&mut o, s));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(name: &str, flags: [u32; 2], alpha: Option<(u16, u8)>) -> Look {
        let mut shader = lighting_body(flags, 0, &Material { palette_scale: 0.25, ..Default::default() }, None);
        shader[TEXTURES..TEXTURES + 4].fill(0);
        Look {
            shader_type: "BSLightingShaderProperty".into(),
            shader_name: name.into(),
            lead: vec![0; 4],
            shader,
            wet: Some(String::new()),
            texture_set: Some(b"A.dds".to_vec()),
            alpha: alpha.map(|(f, t)| (String::new(), [f.to_le_bytes().as_slice(), &[t]].concat())),
        }
    }

    fn materials(all: [(&str, Material); 2]) -> Materials {
        Materials { all: all.map(|(k, m)| (k.to_owned(), m)).into(), ..Default::default() }
    }

    #[test]
    fn shaders_come_from_the_material() {
        let decal = Material { decal: true, blend: true, z_test: true, ..Default::default() };
        let blended = Material { blend: true, environment_map: true, palette_colour: true, palette_scale: 0.5, ..Default::default() };
        let all = materials([("a.bgsm", decal), ("b.bgsm", blended)]);
        let own = look("Materials\\A.bgsm", [SKINNED, 0], None);
        let (a, _) = own.combined(None, &all, None, None, false, true);
        assert_eq!(a.flags(), [DECALS | 1 << 22 | 1 << 31, COMBINED | HIDE_ON_LOCAL_MAP]);
        assert!(a.alpha.is_some());

        let (b, palette) = own.combined(Some("Materials\\b.bgsm"), &all, None, None, true, false);
        assert_eq!(b.flags(), [DECALS | 1 << 22 | 1 << 4 | ENVIRONMENT_MAP, COMBINED | 1 << 5]);
        assert_eq!((b.lead.as_slice(), &b.alpha, palette), ([1, 0, 0, 0].as_slice(), &None, 0.5));
        assert_eq!(own.combined(Some("Materials\\b.bgsm"), &all, Some(0.75), None, true, false).1, 0.75);

        let (kept, palette) = own.combined(Some("Materials\\missing.bgsm"), &all, Some(0.75), None, false, true);
        assert_eq!((kept, palette), (a, 0.0));
    }

    #[test]
    fn a_swapped_decal_keeps_its_blending() {
        let decal = Material { decal: true, blend: true, alpha_threshold: 123, ..Default::default() };
        let all = materials([("a.bgsm", decal), ("b.bgsm", Material::default())]);
        let (b, _) = look("Materials\\A.bgsm", [0; 2], None).combined(Some("Materials\\b.bgsm"), &all, None, None, false, false);
        assert_eq!(b.flags()[0] & DECALS, DECALS);
        assert!(b.alpha.is_some_and(|(_, a)| u16::from(a[0]) & BLEND != 0 && a[2] == 123));
    }

    #[test]
    fn a_reference_sets_the_cutoff_where_its_material_lets_it() {
        let tested = Material { alpha_test: true, alpha_threshold: 128, ..Default::default() };
        let all = materials([("a.bgsm", tested.clone()), ("b.bgsm", Material { editor_threshold: true, ..tested })]);
        let cut = |name: &str, cutoff| {
            let l = look(name, [0; 2], None).combined(None, &all, None, cutoff, false, false).0;
            (l.alpha.unwrap().1[2], l.shader_name)
        };
        assert_eq!(cut("a.bgsm", Some(80)), (128, "a.bgsm".into()));
        assert_eq!(cut("b.bgsm", None), (128, "b.bgsm".into()));
        assert_eq!(cut("b.bgsm", Some(80)), (80, String::new()));
    }

    #[test]
    fn a_shader_without_a_file_stays() {
        let own = look("", [SKINNED, HIDE_ON_LOCAL_MAP], None);
        let (kept, palette) = own.combined(None, &Materials::default(), None, None, false, false);
        assert_eq!((kept.flags(), palette), ([SKINNED, COMBINED], 0.25));
        assert_eq!(kept.shader[8..], own.shader[8..]);
    }

    #[test]
    fn names_and_palettes_do_not_split_chunks() {
        let a = look("a.bgsm", [0; 2], Some((BLEND, 10)));
        let mut b = Look { texture_set: Some(b"a.DDS".to_vec()), ..look("b.bgsm", [0; 2], Some((BLEND | EDITOR_THRESHOLD, 20))) };
        b.shader[PALETTE] ^= 1;
        assert_eq!(a.drawn(), b.drawn());
        assert_ne!(a.drawn(), look("a.bgsm", [1, 0], Some((BLEND, 10))).drawn());
        assert_ne!(a.drawn(), look("a.bgsm", [0; 2], Some((BLEND | TEST, 10))).drawn());
        assert_ne!(a.drawn(), look("a.bgsm", [0; 2], None).drawn());
    }
}
