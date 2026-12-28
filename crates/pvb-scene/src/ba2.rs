// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fallout 4 general (GNRL) and texture (DX10) BA2 archives, memory mapped. Paths are resolved in batches by one pass
//! over the record table, with no index kept; files are inflated on request, textures as DDS files.

use std::collections::HashMap;
use std::fs::File;
use std::hash::{BuildHasherDefault, Hasher};
use std::io::Read;

use memmap2::Mmap;

const CRC: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// CRC-32 without the initial and final inversion, as the archive hashes use it.
fn crc(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |c, &b| (c >> 8) ^ CRC[((c ^ u32::from(b)) & 0xFF) as usize])
}

/// `(stem crc, first 4 extension bytes, parent crc)` of a path, lowercased with backslashes.
pub fn hash(path: &str) -> (u32, u32, u32) {
    let p: Vec<u8> = path.bytes().map(|b| if b == b'/' { b'\\' } else { b.to_ascii_lowercase() }).collect();
    let slash = p.iter().rposition(|&b| b == b'\\');
    let dot = p.iter().rposition(|&b| b == b'.').filter(|&d| slash.is_none_or(|s| d > s));
    let parent = slash.map_or(&p[..0], |s| &p[..s]);
    let stem = &p[slash.map_or(0, |s| s + 1)..dot.unwrap_or(p.len())];
    let ext = dot.map_or(&p[..0], |d| &p[d + 1..]);
    let e = ext.iter().take(4).enumerate().fold(0u32, |e, (i, &b)| e | u32::from(b) << (8 * i));
    (crc(stem), e, crc(parent))
}

/// The keys are CRCs already, so a multiply and rotate per word is enough.
#[derive(Default)]
pub struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u32(u32::from(b));
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(v)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub type Key = (u32, u32, u32);
pub type Wanted = HashMap<Key, usize, BuildHasherDefault<Mix>>;

/// Where a file's record lies in the archive.
#[derive(Clone, Copy)]
pub struct Loc(usize);

pub struct Archive {
    map: Mmap,
    count: usize,
    table: usize,
    names_at: usize,
    textures: bool,
}

impl Archive {
    pub fn open(path: &str) -> Result<Self, String> {
        let err = |e: &dyn std::fmt::Display| format!("{path}: {e}");
        let file = File::open(path).map_err(|e| err(&e))?;
        // SAFETY: the archive is read only and not expected to change while mapped
        let map = unsafe { Mmap::map(&file) }.map_err(|e| err(&e))?;
        let u32_at = |o: usize| map.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let (Some(magic), Some(version), Some(format), Some(count)) = (u32_at(0), u32_at(4), u32_at(8), u32_at(12)) else {
            return Err(err(&"truncated header"));
        };
        let textures = format == u32::from_le_bytes(*b"DX10");
        if magic != u32::from_le_bytes(*b"BTDX") || !textures && format != u32::from_le_bytes(*b"GNRL") {
            return Err(err(&"not a general or texture BA2"));
        }
        if version == 3 {
            return Err(err(&"version 3 (LZ4) archives are not supported"));
        }
        let names_at = map.get(16..24).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
        Ok(Self { map, count: count as usize, table: 24 + if version == 2 { 8 } else { 0 }, names_at, textures })
    }

    /// One pass over the record table: the location of every wanted key present, as `(wanted value, location)`.
    pub fn find(&self, wanted: &Wanted) -> Vec<(usize, Loc)> {
        // general records: 16 bytes and one 20 byte chunk; texture records: 24 bytes and 24 byte chunks
        let (head, chunk) = if self.textures { (24, 24) } else { (16, 20) };
        let mut out = Vec::new();
        let mut at = self.table;
        for _ in 0..self.count {
            let Some(rec) = self.map.get(at..at + head) else { break };
            let w = |i: usize| u32::from_le_bytes(rec[4 * i..4 * i + 4].try_into().unwrap());
            let chunks = usize::from(rec[13]);
            if (self.textures || chunks == 1)
                && let Some(&k) = wanted.get(&(w(0), w(1), w(2)))
            {
                out.push((k, Loc(at)));
            }
            at += head + chunk * chunks;
        }
        out
    }

    /// Whether this is a texture (DX10) archive.
    pub fn textures(&self) -> bool {
        self.textures
    }

    /// Every file path in the archive's name table, as stored.
    pub fn names(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.count);
        let mut at = self.names_at;
        while at != 0 && out.len() < self.count {
            let Some(len) = self.map.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]]))) else { break };
            let Some(name) = self.map.get(at + 2..at + 2 + len) else { break };
            out.push(String::from_utf8_lossy(name).into_owned());
            at += 2 + len;
        }
        out
    }

    /// A file, or for a texture a DDS of the mips from the chunk holding the first no wider than `max_width` down.
    pub fn extract(&self, Loc(at): Loc, max_width: u32) -> Option<Vec<u8>> {
        if !self.textures {
            return self.chunk(at + 16);
        }
        let rec = self.map.get(at..at + 24)?;
        let u16_at = |o: usize| u32::from(u16::from_le_bytes([rec[o], rec[o + 1]]));
        let (chunks, height, width, mips, format, cube) =
            (usize::from(rec[13]), u16_at(16), u16_at(18), u32::from(rec[20]), u32::from(rec[21]), rec[22] != 0);
        let wanted = (0..mips).find(|&m| width >> m <= max_width).unwrap_or(mips.saturating_sub(1));
        // chunk entries end with their first and last mip
        let mip_range = |c: usize| self.map.get(at + 24 + 24 * c + 16..at + 24 + 24 * c + 20).map(|b| {
            (u32::from(u16::from_le_bytes([b[0], b[1]])), u32::from(u16::from_le_bytes([b[2], b[3]])))
        });
        let first = (0..chunks).find(|&c| mip_range(c).is_some_and(|(_, last)| last >= wanted)).unwrap_or(0);
        let skip = mip_range(first)?.0.min(mips.saturating_sub(1));
        let (w, h) = ((width >> skip).max(1), (height >> skip).max(1));
        let mut out = dds_header(w, h, mips - skip, format, cube);
        for c in first..chunks {
            out.extend(self.chunk(at + 24 + 24 * c)?);
        }
        Some(out)
    }

    /// The data of the chunk entry at `at`: offset, packed size (0 if stored), size.
    fn chunk(&self, at: usize) -> Option<Vec<u8>> {
        let c = self.map.get(at..at + 16)?;
        let offset = usize::try_from(u64::from_le_bytes(c[0..8].try_into().unwrap())).ok()?;
        let packed = u32::from_le_bytes(c[8..12].try_into().unwrap()) as usize;
        let size = u32::from_le_bytes(c[12..16].try_into().unwrap()) as usize;
        if packed == 0 {
            return self.map.get(offset..offset + size).map(<[u8]>::to_vec);
        }
        let src = self.map.get(offset..offset + packed)?;
        let mut out = Vec::with_capacity(size);
        flate2::read::ZlibDecoder::new(src).read_to_end(&mut out).ok()?;
        (out.len() == size).then_some(out)
    }
}

/// A DDS header with the DX10 extension for a texture of DXGI `format`.
fn dds_header(width: u32, height: u32, mips: u32, format: u32, cube: bool) -> Vec<u8> {
    let mut h = Vec::with_capacity(148);
    let mut put = |v: u32| h.extend_from_slice(&v.to_le_bytes());
    // magic, header size, flags (caps, height, width, pixel format, mip count), height, width, pitch, depth, mips
    for v in [u32::from_le_bytes(*b"DDS "), 124, 0x2_1007, height, width, 0, 0, mips] {
        put(v);
    }
    for _ in 0..11 {
        put(0);
    }
    // pixel format: size, flags (four CC), four CC, then unused masks
    for v in [32, 4, u32::from_le_bytes(*b"DX10"), 0, 0, 0, 0, 0] {
        put(v);
    }
    // caps (texture, mip map, complex), caps 2 (cube map, all faces), unused
    for v in [0x40_1008, if cube { 0xFE00 } else { 0 }, 0, 0, 0] {
        put(v);
    }
    // DX10: format, dimension (2D), misc flags (cube), array size, misc flags 2
    for v in [format, 3, if cube { 4 } else { 0 }, 1, 0] {
        put(v);
    }
    h
}

#[cfg(test)]
mod tests {
    #[test]
    fn hashes_match_the_ba2_crate() {
        for p in ["Meshes\\Interiors\\Jail\\JailSmMid01.nif", "meshes/SetDressing/Rubble/TrashDecal03.NIF", "noext", "a\\b.c.d", "x.toolongext"] {
            let (h, _) = ::ba2::fo4::hash_file(p.replace('/', "\\").as_bytes().into());
            assert_eq!(super::hash(p), (h.file, h.extension, h.directory), "{p}");
        }
    }
}
