// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Havok 2014 packfiles as Fallout 4 stores them in `bhkPhysicsSystem` blocks: a uniform scale baked into the data.
//! Layouts are the game's own class reflection.

use std::collections::HashMap;

const MAGIC: [u32; 2] = [0x57E0_E057, 0x10C0_C010];

/// A packfile's `__data__` section: where it starts, its pointer fixups and its objects.
struct Packfile {
    start: usize,
    pointers: HashMap<u32, u32>,
    objects: Vec<(u32, String)>,
}

fn u16_at(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| format!("read past the end at {o}"))
}

fn u32_at(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("read past the end at {o}"))
}

impl Packfile {
    fn parse(p: &[u8]) -> Result<Self, String> {
        if [u32_at(p, 0)?, u32_at(p, 4)?] != MAGIC {
            return Err("not a Havok packfile".into());
        }
        if u32_at(p, 0xC)? != 11 || p.get(0x10..0x12) != Some(&[8, 1]) {
            return Err("not a 64-bit little endian version 11 packfile".into());
        }
        let predicates = if i16::from_le_bytes([p[0x3C], p[0x3D]]) != -1 { u16_at(p, 0x3E)? as usize } else { 0 };
        let mut sections = Vec::new();
        for i in 0..u32_at(p, 0x14)? as usize {
            let o = 0x40 + predicates + 0x40 * i;
            let tag = p.get(o..o + 19).ok_or("section header past the end")?;
            let tag = String::from_utf8_lossy(&tag[..tag.iter().position(|&c| c == 0).unwrap_or(19)]).into_owned();
            let f: Vec<usize> = (0..7).map(|k| u32_at(p, o + 0x14 + 4 * k).map(|v| v as usize)).collect::<Result<_, _>>()?;
            sections.push((tag, f));
        }
        let data = sections.iter().position(|(t, _)| t == "__data__").ok_or("no __data__ section")?;
        let f = &sections[data].1;
        let start = f[0];
        let mut pointers = HashMap::new();
        for o in (start + f[1]..start + f[2]).step_by(8) {
            let src = u32_at(p, o)?;
            if src != u32::MAX {
                pointers.insert(src, u32_at(p, o + 4)?);
            }
        }
        for o in (start + f[2]..start + f[3]).step_by(12) {
            let src = u32_at(p, o)?;
            if src == u32::MAX {
                continue;
            }
            if u32_at(p, o + 4)? as usize != data {
                return Err("a pointer into another section".into());
            }
            pointers.insert(src, u32_at(p, o + 8)?);
        }
        let mut objects = Vec::new();
        for o in (start + f[3]..start + f[4]).step_by(12) {
            let src = u32_at(p, o)?;
            if src == u32::MAX {
                continue;
            }
            let sec = sections.get(u32_at(p, o + 4)? as usize).ok_or("class name in no section")?;
            let at = sec.1[0] + u32_at(p, o + 8)? as usize;
            let name = p.get(at..).ok_or("class name past the end")?;
            let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())];
            objects.push((src, String::from_utf8_lossy(name).into_owned()));
        }
        Ok(Self { start, pointers, objects })
    }

    /// The object an `hkArray` at `field` points to, and its length.
    fn array(&self, p: &[u8], field: u32) -> Result<(u32, usize), String> {
        let n = u32_at(p, self.start + field as usize + 8)? as usize;
        match (self.pointers.get(&field), n) {
            (_, 0) => Ok((0, 0)),
            (Some(&at), n) => Ok((at, n)),
            (None, _) => Err(format!("array at {field:#x} has no fixup")),
        }
    }
}

/// Multiplies `n` floats at data offset `at` by `s`, leaving sentinels (empty child boxes) alone.
fn scale_floats(p: &mut [u8], start: usize, at: u32, n: usize, s: f32) -> Result<(), String> {
    for k in 0..n {
        let o = start + at as usize + 4 * k;
        let b = p.get_mut(o..o + 4).ok_or_else(|| format!("float past the end at {o}"))?;
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if v.is_finite() && v.abs() < 1e30 {
            b.copy_from_slice(&(v * s).to_le_bytes());
        }
    }
    Ok(())
}

/// The xyz of the min and max of an `hkAabb` at `at`.
fn scale_aabb(p: &mut [u8], start: usize, at: u32, s: f32) -> Result<(), String> {
    scale_floats(p, start, at, 3, s)?;
    scale_floats(p, start, at + 16, 3, s)
}

/// A copy of a `bhkPhysicsSystem` block body (u32 size, then the packfile) with every shape and body scaled by `s`
/// about the system's origin, or why it cannot be.
pub fn scale(body: &[u8], s: f32) -> Result<Vec<u8>, String> {
    let mut out = body.to_vec();
    let p = out.get_mut(4..).ok_or("empty physics system")?;
    let pf = Packfile::parse(p)?;
    let start = pf.start;
    for (at, class) in &pf.objects {
        let at = *at;
        match class.as_str() {
            "hknpPhysicsSystemData" => {
                if pf.array(p, at + 0x50)?.1 != 0 {
                    return Err("constraints".into());
                }
                let (motions, n) = pf.array(p, at + 0x30)?;
                for i in 0..n as u32 {
                    scale_floats(p, start, motions + 0x70 * i + 0x30, 3, s)?;
                }
                let (bodies, n) = pf.array(p, at + 0x40)?;
                for i in 0..n as u32 {
                    scale_floats(p, start, bodies + 0x60 * i + 0x30, 3, s)?;
                }
            }
            "hknpCompressedMeshShape" => scale_floats(p, start, at + 0x14, 1, s)?,
            "hknpCompressedMeshShapeData" => {
                let tree = at + 0x10;
                scale_aabb(p, start, tree + 0x10, s)?;
                let (sections, n) = pf.array(p, tree + 0x40)?;
                for i in 0..n as u32 {
                    let sec = sections + 0x60 * i;
                    scale_aabb(p, start, sec + 0x10, s)?;
                    scale_floats(p, start, sec + 0x30, 6, s)?;
                }
                let (nodes, n) = pf.array(p, at + 0xb8)?;
                for i in 0..n as u32 {
                    scale_floats(p, start, nodes + 0x70 * i, 24, s)?;
                }
            }
            "hknpConvexPolytopeShape" => {
                scale_floats(p, start, at + 0x14, 1, s)?;
                for (field, lanes) in [(0x30u32, 0..3), (0x40, 3..4)] {
                    let o = start + (at + field) as usize;
                    let (n, rel) = (u16_at(p, o)? as u32, u16_at(p, o + 2)? as u32);
                    for i in 0..n {
                        let v = at + field + rel + 16 * i;
                        scale_floats(p, start, v + 4 * lanes.start, lanes.len(), s)?;
                    }
                }
            }
            // the packed centre of mass and inertia stay as they are: only moving bodies use them
            "hknpShapeMassProperties" => scale_floats(p, start, at + 0x28, 2, s * s * s)?,
            "hkRefCountedProperties" | "hknpBSMaterialProperties" => {}
            other => return Err(other.to_owned()),
        }
    }
    Ok(out)
}
