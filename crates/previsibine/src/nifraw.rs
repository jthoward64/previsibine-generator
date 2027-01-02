// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! NIF 20.2.0.7 files as raw blocks: split a file into its blocks and string table, and write one from blocks.

use std::collections::HashMap;
use std::io;

use crate::shader::Look;

const HEADER: &[u8] = b"Gamebryo File Format, Version 20.2.0.7\n";
const VERSION: u32 = 0x1402_0007;
pub const NONE: u32 = u32::MAX;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("nif: {what}"))
}

/// Little-endian reads over a byte slice.
pub struct Reader<'a> {
    pub data: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    pub fn bytes(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let b = self.data.get(self.at..self.at + n).ok_or_else(|| bad("truncated"))?;
        self.at += n;
        Ok(b)
    }

    pub fn u8(&mut self) -> io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    pub fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap()))
    }

    pub fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    pub fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }

    pub fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    fn sized_string(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        Ok(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }

    fn short_string(&mut self) -> io::Result<()> {
        let n = self.u8()? as usize;
        self.bytes(n).map(|_| ())
    }
}

/// A parsed file: block type names, each block's type and bytes, and the string table.
pub struct Nif {
    pub bs_version: u32,
    pub types: Vec<String>,
    pub blocks: Vec<(u16, Vec<u8>)>,
    pub strings: Vec<String>,
}

impl Nif {
    pub fn parse(data: &[u8]) -> io::Result<Self> {
        let mut r = Reader::new(data);
        if r.bytes(HEADER.len())? != HEADER || r.u32()? != VERSION || r.u8()? != 1 {
            return Err(bad("not a 20.2.0.7 little-endian file"));
        }
        let _user = r.u32()?;
        let n = r.u32()? as usize;
        let bs_version = r.u32()?;
        for _ in 0..3 {
            r.short_string()?;
        }
        if bs_version >= 103 {
            r.short_string()?;
        }
        let types = (0..r.u16()?).map(|_| r.sized_string()).collect::<io::Result<Vec<_>>>()?;
        let index = (0..n).map(|_| r.u16()).collect::<io::Result<Vec<_>>>()?;
        let sizes = (0..n).map(|_| r.u32()).collect::<io::Result<Vec<_>>>()?;
        let count = r.u32()?;
        let _max = r.u32()?;
        let strings = (0..count).map(|_| r.sized_string()).collect::<io::Result<Vec<_>>>()?;
        for _ in 0..r.u32()? {
            r.u32()?;
        }
        let mut blocks = Vec::with_capacity(n);
        for (t, s) in index.into_iter().zip(sizes) {
            let t = t & 0x7FFF;
            if t as usize >= types.len() {
                return Err(bad("block type out of range"));
            }
            blocks.push((t, r.bytes(s as usize)?.to_vec()));
        }
        Ok(Self { bs_version, types, blocks, strings })
    }

    pub fn type_name(&self, block: usize) -> &str {
        &self.types[self.blocks[block].0 as usize]
    }

    pub fn string(&self, index: u32) -> Option<&str> {
        self.strings.get(index as usize).map(String::as_str)
    }
}

/// A file being written: blocks in order, an interned string table.
#[derive(Default)]
pub struct Writer {
    types: Vec<String>,
    blocks: Vec<(u16, Vec<u8>)>,
    strings: Vec<String>,
    interned: HashMap<String, u32>,
}

impl Writer {
    pub fn string(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.interned.get(s) {
            return i;
        }
        let i = self.strings.len() as u32;
        self.strings.push(s.to_owned());
        self.interned.insert(s.to_owned(), i);
        i
    }

    /// The index the next block will get.
    pub fn next(&self) -> u32 {
        self.blocks.len() as u32
    }

    pub fn push(&mut self, type_name: &str, bytes: Vec<u8>) -> u32 {
        let t = match self.types.iter().position(|t| t == type_name) {
            Some(t) => t,
            None => {
                self.types.push(type_name.to_owned());
                self.types.len() - 1
            }
        };
        self.blocks.push((t as u16, bytes));
        self.blocks.len() as u32 - 1
    }

    /// Replaces the bytes of a block pushed earlier.
    pub fn set(&mut self, block: u32, bytes: Vec<u8>) {
        self.blocks[block as usize].1 = bytes;
    }

    /// The file, with block 0 as its one root.
    pub fn finish(self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend_from_slice(HEADER);
        put_u32(&mut o, VERSION);
        o.push(1);
        put_u32(&mut o, 12);
        put_u32(&mut o, self.blocks.len() as u32);
        put_u32(&mut o, 130);
        for _ in 0..4 {
            o.extend_from_slice(&[1, 0]);
        }
        o.extend_from_slice(&(self.types.len() as u16).to_le_bytes());
        for t in &self.types {
            put_u32(&mut o, t.len() as u32);
            o.extend_from_slice(t.as_bytes());
        }
        for (t, _) in &self.blocks {
            o.extend_from_slice(&t.to_le_bytes());
        }
        for (_, b) in &self.blocks {
            put_u32(&mut o, b.len() as u32);
        }
        put_u32(&mut o, self.strings.len() as u32);
        put_u32(&mut o, self.strings.iter().map(String::len).max().unwrap_or(0) as u32);
        for s in &self.strings {
            put_u32(&mut o, s.len() as u32);
            o.extend_from_slice(s.as_bytes());
        }
        put_u32(&mut o, 0);
        for (_, b) in &self.blocks {
            o.extend_from_slice(b);
        }
        put_u32(&mut o, 1);
        put_u32(&mut o, 0);
        o
    }
}

pub fn put_u32(o: &mut Vec<u8>, v: u32) {
    o.extend_from_slice(&v.to_le_bytes());
}

pub fn put_f32(o: &mut Vec<u8>, v: f32) {
    o.extend_from_slice(&v.to_le_bytes());
}

pub fn from_half(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let e = ((h >> 10) & 0x1F) as i32;
    let m = (h & 0x3FF) as f32;
    sign * match e {
        0 => m * 2f32.powi(-24),
        0x1F => f32::INFINITY,
        _ => (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Positions of the `n` vertices at the start of `data`, laid out by vertex descriptor `desc`.
pub fn positions(desc: u64, data: &[u8], n: usize) -> io::Result<Vec<[f32; 3]>> {
    let stride = (desc & 0xF) as usize * 4;
    let data = data.get(..stride * n).ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "nif: truncated vertices"))?;
    Ok(data
        .chunks_exact(stride)
        .map(|v| {
            // full precision flag
            if desc >> 44 & 0x400 != 0 {
                std::array::from_fn(|k| f32::from_le_bytes(v[4 * k..4 * k + 4].try_into().unwrap()))
            } else {
                std::array::from_fn(|k| from_half(u16::from_le_bytes([v[2 * k], v[2 * k + 1]])))
            }
        })
        .collect())
}

/// Texture coordinates and vertex alpha of the `n` vertices at the start of `data`, laid out by `desc`: 0 and 1 where they have none.
pub fn uvs_and_alphas(desc: u64, data: &[u8], n: usize) -> (Vec<[f32; 2]>, Vec<f32>) {
    let stride = (desc & 0xF) as usize * 4;
    let at = |flag: u64, shift: u32| (desc >> 44 & flag != 0).then_some((desc >> shift & 0xF) as usize * 4);
    let (uv, colour) = (at(2, 8), at(0x20, 24));
    data.chunks_exact(stride.max(1))
        .take(n)
        .map(|v| {
            let half = |k: usize| v.get(k..k + 2).map_or(0.0, |b| from_half(u16::from_le_bytes([b[0], b[1]])));
            (uv.map_or([0.0; 2], |o| [half(o), half(o + 2)]), colour.and_then(|o| v.get(o + 3)).map_or(1.0, |&a| f32::from(a) / 255.0))
        })
        .unzip()
}

/// Vertex positions and triangle indices.
pub struct Geometry {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u16>,
}

impl Geometry {
    /// `vertices` vertices laid out by `desc`, then `indices` u16 indices.
    pub fn read(desc: u64, data: &[u8], vertices: usize, indices: usize) -> io::Result<Self> {
        let at = (desc & 0xF) as usize * 4 * vertices;
        let ix = data
            .get(at..at + 2 * indices)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "nif: truncated indices"))?;
        Ok(Self {
            positions: positions(desc, data, vertices)?,
            indices: ix.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect(),
        })
    }

    pub fn triangles(&self) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
        self.indices
            .chunks_exact(3)
            .filter_map(|t| Some([*self.positions.get(t[0] as usize)?, *self.positions.get(t[1] as usize)?, *self.positions.get(t[2] as usize)?]))
    }
}

/// Where a packed object's geometry is.
pub enum PackedGeometry {
    Inline(Geometry),
    /// A `.csg` record: the CRC of its file stem and its offset in the uncompressed stream.
    Shared { file: u32, offset: u32 },
}

/// A placement of a packed object: `rows * v * scale + t`, inside a sphere.
pub struct PackedInstance {
    pub rows: [[f32; 3]; 3],
    pub t: [f32; 3],
    pub scale: f32,
    pub centre: [f32; 3],
    pub radius: f32,
}

/// An object of a packed combined geometry extra, shared (geometry in a `.csg`) or not.
pub struct PackedObject {
    pub vertex_count: u32,
    pub triangles: u32,
    pub instances: Vec<PackedInstance>,
    pub geometry: PackedGeometry,
    /// How the vertices of inline geometry are laid out, and the block and its bytes they and the indices are in.
    pub desc: u64,
    pub at: (usize, std::ops::Range<usize>),
}

/// The lighting shader of a shape.
pub struct Shader {
    /// Its material file, empty for none.
    pub name: String,
    pub flags: [u32; 2],
}

impl Shader {
    pub fn shadow_only(&self) -> bool {
        self.name.is_empty() && crate::shader::shadow_only(self.flags)
    }
}

impl Nif {
    /// Whether only shadow passes draw the shape of each packed extra, in block order.
    pub fn shadow_only(&self) -> io::Result<Vec<bool>> {
        Ok(self.packed_shaders()?.iter().map(|s| s.iter().any(Shader::shadow_only)).collect())
    }

    /// The lighting shaders of the shapes that draw each packed extra, in block order.
    pub fn packed_shaders(&self) -> io::Result<Vec<Vec<Shader>>> {
        self.packed_drawn(|shader, _| {
            let Some((_, b)) = self.blocks.get(shader as usize).filter(|_| self.type_name(shader as usize) == "BSLightingShaderProperty") else { return Ok(None) };
            let mut r = Reader::new(b);
            r.u32()?;
            let (name, n) = (r.u32()?, r.u32()?);
            r.bytes(4 * n as usize + 4)?;
            Ok(Some(Shader { name: self.string(name).unwrap_or_default().to_owned(), flags: [r.u32()?, r.u32()?] }))
        })
    }

    /// How the shapes that draw each packed extra look, in block order; those without a shader left out.
    pub fn packed_looks(&self) -> io::Result<Vec<Vec<Look>>> {
        self.packed_drawn(|shader, alpha| {
            let known = self.blocks.get(shader as usize).is_some_and(|_| matches!(self.type_name(shader as usize), "BSLightingShaderProperty" | "BSEffectShaderProperty"));
            known.then(|| Look::read(self, shader, alpha).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))).transpose()
        })
    }

    /// What `of` makes of the shader and alpha blocks of the shapes that draw each packed extra, in block order.
    fn packed_drawn<T>(&self, of: impl Fn(u32, u32) -> io::Result<Option<T>>) -> io::Result<Vec<Vec<T>>> {
        let mut by_extra: HashMap<u32, Vec<T>> = HashMap::new();
        for (t, b) in &self.blocks {
            if !matches!(self.types[*t as usize].as_str(), "BSTriShape" | "BSMeshLODTriShape") {
                continue;
            }
            let mut r = Reader::new(b);
            let (_name, n) = (r.u32()?, r.u32()?);
            let extras: Vec<u32> = (0..n).map(|_| r.u32()).collect::<io::Result<_>>()?;
            // controller, flags, transform, collision, sphere, skin
            r.bytes(4 + 4 + 52 + 4 + 16 + 4)?;
            let (shader, alpha) = (r.u32()?, r.u32()?);
            for extra in extras {
                if let Some(d) = of(shader, alpha)? {
                    by_extra.entry(extra).or_default().push(d);
                }
            }
        }
        let packed = |b: usize| matches!(self.type_name(b), "BSPackedCombinedSharedGeomDataExtra" | "BSPackedCombinedGeomDataExtra");
        Ok((0..self.blocks.len()).filter(|&b| packed(b)).map(|b| by_extra.remove(&(b as u32)).unwrap_or_default()).collect())
    }

    /// How many shapes [`Self::packed`] has.
    pub fn packed_count(&self) -> usize {
        self.blocks.iter().filter(|(t, _)| matches!(self.types[*t as usize].as_str(), "BSPackedCombinedSharedGeomDataExtra" | "BSPackedCombinedGeomDataExtra")).count()
    }

    /// The objects of every `BSPackedCombined[Shared]GeomDataExtra`, in block order.
    pub fn shared_files(&self) -> io::Result<Vec<u32>> {
        let mut out = Vec::new();
        for (t, b) in &self.blocks {
            if self.types[*t as usize] != "BSPackedCombinedSharedGeomDataExtra" {
                continue;
            }
            let mut r = Reader::new(b);
            // name and vertex description
            r.bytes(4 + 8 + 8)?;
            if self.bs_version >= 0x80 {
                r.bytes(8)?;
            }
            for _ in 0..r.u32()? {
                out.push(r.u32()?);
                r.u32()?;
            }
        }
        Ok(out)
    }

    pub fn packed(&self) -> io::Result<Vec<Vec<PackedObject>>> {
        let mut out = Vec::new();
        for (block, (t, b)) in self.blocks.iter().enumerate() {
            let shared = match self.types[*t as usize].as_str() {
                "BSPackedCombinedSharedGeomDataExtra" => true,
                "BSPackedCombinedGeomDataExtra" => false,
                _ => continue,
            };
            let mut r = Reader::new(b);
            let _name = r.u32()?;
            let _desc = r.u64()?;
            r.bytes(8)?;
            if self.bs_version >= 0x80 {
                r.bytes(8)?;
            }
            let n = r.u32()? as usize;
            let mut ids = Vec::with_capacity(if shared { n } else { 0 });
            if shared {
                for _ in 0..n {
                    ids.push((r.u32()?, r.u32()?));
                }
            }
            let mut objects = Vec::with_capacity(n);
            for o in 0..n {
                let vertex_count = r.u32()?;
                let _lods = r.u32()?;
                let mut triangles = 0;
                for _ in 0..3 {
                    triangles += r.u32()?;
                    r.u32()?;
                }
                let k = r.u32()? as usize;
                let mut instances = Vec::with_capacity(k);
                for _ in 0..k {
                    if self.bs_version >= 0x7B {
                        r.f32()?;
                    }
                    let mut f = [0f32; 13];
                    for v in &mut f {
                        *v = r.f32()?;
                    }
                    let (centre, radius) = if self.bs_version > 0x7D {
                        ([r.f32()?, r.f32()?, r.f32()?], r.f32()?)
                    } else {
                        ([f[9], f[10], f[11]], 0.0)
                    };
                    instances.push(PackedInstance {
                        rows: [[f[0], f[1], f[2]], [f[3], f[4], f[5]], [f[6], f[7], f[8]]],
                        t: [f[9], f[10], f[11]],
                        scale: f[12],
                        centre,
                        radius,
                    });
                }
                let desc = r.u64()?;
                let start = r.at;
                let geometry = if shared {
                    PackedGeometry::Shared { file: ids[o].0, offset: ids[o].1 }
                } else {
                    let data = r.bytes((desc & 0xF) as usize * 4 * vertex_count as usize + 6 * triangles as usize)?;
                    PackedGeometry::Inline(Geometry::read(desc, data, vertex_count as usize, 3 * triangles as usize)?)
                };
                objects.push(PackedObject { vertex_count, triangles, instances, geometry, desc, at: (block, start..r.at) });
            }
            out.push(objects);
        }
        Ok(out)
    }
}
