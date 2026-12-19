// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fallout 4 general (GNRL) BA2 archives, memory mapped. Paths are resolved in batches by one pass over the record
//! table, with no index kept; files are inflated on request.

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

/// Where a file's single chunk lies: data offset, packed size (0 if stored), size.
#[derive(Clone, Copy)]
pub struct Loc(u64, u32, u32);

pub struct Archive {
    map: Mmap,
    count: usize,
    table: usize,
    names_at: usize,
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
        if magic != u32::from_le_bytes(*b"BTDX") || format != u32::from_le_bytes(*b"GNRL") {
            return Err(err(&"not a general BA2"));
        }
        if version == 3 {
            return Err(err(&"version 3 (LZ4) archives are not supported"));
        }
        let names_at = map.get(16..24).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
        Ok(Self { map, count: count as usize, table: 24 + if version == 2 { 8 } else { 0 }, names_at })
    }

    /// One pass over the record table: the location of every wanted key present, as `(wanted value, location)`.
    pub fn find(&self, wanted: &Wanted) -> Vec<(usize, Loc)> {
        let mut out = Vec::new();
        let mut at = self.table;
        for _ in 0..self.count {
            let Some(rec) = self.map.get(at..at + 16) else { break };
            let w = |i: usize| u32::from_le_bytes(rec[4 * i..4 * i + 4].try_into().unwrap());
            let chunks = usize::from(rec[13]);
            if chunks == 1
                && let Some(&k) = wanted.get(&(w(0), w(1), w(2)))
                && let Some(c) = self.map.get(at + 16..at + 36)
            {
                let offset = u64::from_le_bytes(c[0..8].try_into().unwrap());
                let packed = u32::from_le_bytes(c[8..12].try_into().unwrap());
                let size = u32::from_le_bytes(c[12..16].try_into().unwrap());
                out.push((k, Loc(offset, packed, size)));
            }
            at += 16 + 20 * chunks;
        }
        out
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

    pub fn extract(&self, Loc(offset, packed, size): Loc) -> Option<Vec<u8>> {
        let start = usize::try_from(offset).ok()?;
        if packed == 0 {
            return self.map.get(start..start + size as usize).map(<[u8]>::to_vec);
        }
        let src = self.map.get(start..start + packed as usize)?;
        let mut out = Vec::with_capacity(size as usize);
        flate2::read::ZlibDecoder::new(src).read_to_end(&mut out).ok()?;
        (out.len() == size as usize).then_some(out)
    }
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
