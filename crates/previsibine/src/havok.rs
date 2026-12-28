// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Havok 2014 packfiles as Fallout 4 stores them in `bhkPhysicsSystem` blocks: a uniform scale baked into the data.
//! Layouts are the game's own class reflection.

use std::collections::HashMap;

const MAGIC: [u32; 2] = [0x57E0_E057, 0x10C0_C010];

/// A packfile's `__data__` section: where it starts, its pointer fixups and its objects.
pub(crate) struct Packfile {
    start: usize,
    pub(crate) pointers: HashMap<u32, u32>,
    pub(crate) objects: Vec<(u32, String)>,
    /// Where the section starts in the file, then from there its three tables of fixups, exports, imports and end.
    pub(crate) bounds: [usize; 7],
    /// Where the file has these.
    pub(crate) bounds_at: usize,
}

pub(crate) fn u16_at(d: &[u8], o: usize) -> Result<u16, String> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(|| format!("read past the end at {o}"))
}

pub(crate) fn u32_at(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("read past the end at {o}"))
}

impl Packfile {
    pub(crate) fn parse(p: &[u8]) -> Result<Self, String> {
        if [u32_at(p, 0)?, u32_at(p, 4)?] != MAGIC {
            return Err("not a Havok packfile".into());
        }
        if u32_at(p, 0xC)? != 11 || p.get(0x10..0x12) != Some(&[8, 1]) {
            return Err("not a 64-bit little endian version 11 packfile".into());
        }
        let predicates = if u16_at(p, 0x3C)? != u16::MAX { u16_at(p, 0x3E)? as usize } else { 0 };
        let mut sections = Vec::new();
        for i in 0..u32_at(p, 0x14)? as usize {
            let o = 0x40 + predicates + 0x40 * i;
            let tag = p.get(o..o + 19).ok_or("section header past the end")?;
            let tag = String::from_utf8_lossy(&tag[..tag.iter().position(|&c| c == 0).unwrap_or(19)]).into_owned();
            let mut f = [0; 7];
            for (k, v) in f.iter_mut().enumerate() {
                *v = u32_at(p, o + 0x14 + 4 * k)? as usize;
            }
            sections.push((tag, f, o + 0x14));
        }
        let data = sections.iter().position(|(t, ..)| t == "__data__").ok_or("no __data__ section")?;
        let (_, f, bounds_at) = &sections[data];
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
        Ok(Self { start, pointers, objects, bounds: *f, bounds_at: *bounds_at })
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

/// Multiplies `n` floats at data offset `at` by `s`, leaving sentinels (empty child boxes) and small integers alone.
fn scale_floats(p: &mut [u8], start: usize, at: u32, n: usize, s: f32) -> Result<(), String> {
    for k in 0..n {
        let o = start + at as usize + 4 * k;
        let b = p.get_mut(o..o + 4).ok_or_else(|| format!("float past the end at {o}"))?;
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if v.is_normal() && v.abs() < 1e30 {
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

/// The given lanes of the vectors in the `hkRelArray` at `field`.
fn scale_vectors(p: &mut [u8], start: usize, field: u32, lanes: std::ops::Range<u32>, s: f32) -> Result<(), String> {
    let o = start + field as usize;
    let (n, rel) = (u16_at(p, o)? as u32, u16_at(p, o + 2)? as u32);
    for i in 0..n {
        scale_floats(p, start, field + rel + 16 * i + 4 * lanes.start, lanes.len(), s)?;
    }
    Ok(())
}

/// The radius and vertices every `hknpConvexShape` starts with.
fn scale_convex(p: &mut [u8], start: usize, at: u32, s: f32) -> Result<(), String> {
    scale_floats(p, start, at + 0x14, 1, s)?;
    scale_vectors(p, start, at + 0x30, 0..3, s)
}

/// A body's motion when it has none.
const NO_MOTION: u32 = 0x7FFF_FFFF;

/// A copy of a `bhkPhysicsSystem` block body with no motions and every body on none, as collision in a combined mesh
/// has it; `None` when it has no motions already.
pub fn still(body: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let p = body.get(4..).ok_or("empty physics system")?;
    let pf = Packfile::parse(p)?;
    let mut out = None;
    for (at, _) in pf.objects.iter().filter(|(_, class)| class == "hknpPhysicsSystemData") {
        if pf.array(p, at + 0x30)?.1 == 0 {
            continue;
        }
        let (bodies, n) = pf.array(p, at + 0x40)?;
        let o = &mut out.get_or_insert_with(|| body.to_vec())[4 + pf.start..];
        let count = (at + 0x38) as usize;
        o.get_mut(count..count + 4).ok_or("motions past the end")?.fill(0);
        for i in 0..n {
            let id = bodies as usize + 0x60 * i + 0xC;
            o.get_mut(id..id + 4).ok_or("body past the end")?.copy_from_slice(&NO_MOTION.to_le_bytes());
        }
    }
    Ok(out)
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
            "hknpConvexShape" | "hknpSphereShape" => scale_convex(p, start, at, s)?,
            "hknpConvexPolytopeShape" | "hknpCapsuleShape" => {
                scale_convex(p, start, at, s)?;
                scale_vectors(p, start, at + 0x40, 3..4, s)?;
                if class == "hknpCapsuleShape" {
                    scale_floats(p, start, at + 0x50, 3, s)?;
                    scale_floats(p, start, at + 0x60, 3, s)?;
                }
            }
            // its core is scaled as an object of its own, so the scale it applies to that stays
            "hknpScaledConvexShape" => {
                scale_floats(p, start, at + 0x14, 1, s)?;
                scale_floats(p, start, at + 0x50, 3, s)?;
            }
            // likewise the scales of the instances
            "hknpStaticCompoundShape" | "hknpDynamicCompoundShape" => {
                scale_floats(p, start, at + 0x14, 1, s)?;
                scale_aabb(p, start, at + 0x80, s)?;
                let (instances, n) = pf.array(p, at + 0x60)?;
                for i in 0..n as u32 {
                    scale_floats(p, start, instances + 0x80 * i + 0x30, 3, s)?;
                }
            }
            "hknpStaticCompoundShapeData" => scale_aabb(p, start, at + 0x20, s)?,
            "hknpDynamicCompoundShapeData" => {
                let (nodes, n) = pf.array(p, at + 0x10)?;
                for i in 0..n as u32 {
                    scale_aabb(p, start, nodes + 0x20 * i, s)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A block body holding `data` as a packfile's `__data__` section, with its pointers and objects by offset.
    fn system(data: &[u8], pointers: &[(u32, u32)], objects: &[(u32, &str)]) -> Vec<u8> {
        let mut names = Vec::new();
        let mut virtuals = Vec::new();
        for (at, class) in objects {
            virtuals.extend([*at, 0, names.len() as u32]);
            names.extend_from_slice(class.as_bytes());
            names.push(0);
        }
        let data_at = 0xC0 + names.len();
        let (local, end) = (data.len() + 8 * pointers.len(), data.len() + 8 * pointers.len() + 12 * objects.len());
        let mut p = vec![0u8; 0xC0];
        let mut put = |o: usize, words: &[u32]| {
            for (k, w) in words.iter().enumerate() {
                p[o + 4 * k..o + 4 * k + 4].copy_from_slice(&w.to_le_bytes());
            }
        };
        put(0, &MAGIC);
        put(0xC, &[11, 0x0108, 2]);
        put(0x3C, &[0xFFFF]);
        put(0x54, &[0xC0]);
        put(0x94, &[data_at as u32, data.len() as u32, local as u32, local as u32, end as u32, end as u32, end as u32]);
        p[0x40..0x4E].copy_from_slice(b"__classnames__");
        p[0x80..0x88].copy_from_slice(b"__data__");
        p.extend(names);
        p.extend_from_slice(data);
        p.extend(pointers.iter().flat_map(|(a, b)| [*a, *b]).chain(virtuals).flat_map(u32::to_le_bytes));
        let mut body = (p.len() as u32).to_le_bytes().to_vec();
        body.extend(p);
        body
    }

    fn floats(at: usize, data: &mut [u8], v: &[f32]) {
        for (k, f) in v.iter().enumerate() {
            data[at + 4 * k..at + 4 * k + 4].copy_from_slice(&f.to_le_bytes());
        }
    }

    #[test]
    fn a_copied_system_has_no_motions() {
        const MOTIONS: usize = 0x80;
        const BODIES: usize = 0xF0;
        let mut d = vec![0u8; BODIES + 2 * 0x60];
        d[0x38] = 1;
        d[0x48] = 2;
        d[BODIES + 0xC..BODIES + 0x10].copy_from_slice(&NO_MOTION.to_le_bytes());
        let pointers = [(0x30, MOTIONS as u32), (0x40, BODIES as u32)];
        let body = system(&d, &pointers, &[(0, "hknpPhysicsSystemData")]);
        let out = still(&body).unwrap().expect("a motion to drop");
        let data = &out[out.len() - 8 * pointers.len() - 12 - d.len()..];
        assert_eq!(data[0x38], 0);
        assert_eq!(data[0x48], 2);
        for b in [BODIES, BODIES + 0x60] {
            assert_eq!(data[b + 0xC..b + 0x10], NO_MOTION.to_le_bytes());
        }
        assert_eq!(still(&out).unwrap(), None);
    }

    #[test]
    fn nested_shapes_are_scaled_once() {
        const COMPOUND: usize = 0;
        const INSTANCE: usize = 0xD0;
        const WRAPPER: usize = 0x150;
        const SPHERE: usize = 0x1C0;
        const TREE: usize = 0x210;
        const NODES: usize = 0x250;
        let mut d = vec![0u8; 0x290];
        floats(COMPOUND + 0x80, &mut d, &[-1.0, -2.0, -3.0, 0.5, 1.0, 2.0, 3.0]);
        d[COMPOUND + 0x68] = 1;
        floats(INSTANCE + 0x30, &mut d, &[4.0, 5.0, 6.0, 0.5, 0.7, 0.7, 0.7, 1.0]);
        floats(WRAPPER + 0x14, &mut d, &[0.25]);
        floats(WRAPPER + 0x40, &mut d, &[0.9, 0.8, 0.7, 0.5, 1.0, 2.0, 3.0, 9.0]);
        floats(SPHERE + 0x14, &mut d, &[0.25]);
        d[SPHERE + 0x30..SPHERE + 0x34].copy_from_slice(&[1, 0, 0x10, 0]);
        floats(SPHERE + 0x40, &mut d, &[1.0, 1.5, 2.0, 0.5]);
        d[TREE + 0x18] = 2;
        floats(NODES, &mut d, &[-1.0, -2.0, -3.0, 0.5, 1.0, 2.0, 3.0]);
        d[NODES + 0x1C] = 7;
        // a free node's link
        d[NODES + 0x20] = 3;

        let at = |o: usize| o as u32;
        let pointers = [
            (at(COMPOUND + 0x60), at(INSTANCE)),
            (at(INSTANCE + 0x50), at(WRAPPER)),
            (at(WRAPPER + 0x30), at(SPHERE)),
            (at(TREE + 0x10), at(NODES)),
        ];
        let objects = [
            (at(COMPOUND), "hknpDynamicCompoundShape"),
            (at(WRAPPER), "hknpScaledConvexShape"),
            (at(SPHERE), "hknpSphereShape"),
            (at(TREE), "hknpDynamicCompoundShapeData"),
        ];
        let mut want = d.clone();
        floats(COMPOUND + 0x80, &mut want, &[-2.0, -4.0, -6.0, 0.5, 2.0, 4.0, 6.0]);
        floats(INSTANCE + 0x30, &mut want, &[8.0, 10.0, 12.0]);
        floats(WRAPPER + 0x14, &mut want, &[0.5]);
        floats(WRAPPER + 0x50, &mut want, &[2.0, 4.0, 6.0]);
        floats(SPHERE + 0x14, &mut want, &[0.5]);
        floats(SPHERE + 0x40, &mut want, &[2.0, 3.0, 4.0]);
        floats(NODES, &mut want, &[-2.0, -4.0, -6.0, 0.5, 2.0, 4.0, 6.0]);
        assert_eq!(scale(&system(&d, &pointers, &objects), 2.0).unwrap(), system(&want, &pointers, &objects));
        assert_eq!(scale(&system(&d, &[], &[(0, "hknpOtherShape")]), 2.0).unwrap_err(), "hknpOtherShape");
    }
}
