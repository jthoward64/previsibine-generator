// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A plugin's shared combined geometry (`<plugin> - geometry.csg`).

use std::io::{self, Read};
use std::sync::OnceLock;

use crate::nifraw::{Geometry, Reader};

const CHUNK: usize = 0x10000;

struct Record {
    offset: u32,
    desc: u64,
    vertices: u32,
    indices: u32,
}

pub struct Csg<'a> {
    /// CRC of the lowercase file stem, as shared object ids name it.
    pub file: u32,
    data: &'a [u8],
    /// Compressed size and file offset of each 64 KiB of the stream.
    chunks: Vec<(u32, u32)>,
    /// Each chunk once something in it was read, None when it is damaged.
    inflated: Vec<OnceLock<Option<Vec<u8>>>>,
    records: Vec<Record>,
}

fn invalid(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("csg: {m}"))
}

/// The CRC the engine names files by: reflected CRC-32 with no initial or final inversion.
pub fn bs_crc32(s: &[u8]) -> u32 {
    let mut c = 0u32;
    for &b in s {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    c
}

impl<'a> Csg<'a> {
    /// `stem` is the file name without its extension, as `Fallout4 - Geometry`.
    pub fn parse(stem: &str, data: &'a [u8]) -> io::Result<Self> {
        let mut r = Reader::new(data);
        if r.bytes(4)? != b"bcsg" {
            return Err(invalid("not a csg"));
        }
        let (n, k) = (r.u32()? as usize, r.u32()? as usize);
        let chunks: Vec<(u32, u32)> = (0..k).map(|_| Ok((r.u32()?, r.u32()?))).collect::<io::Result<_>>()?;
        let inflated = chunks.iter().map(|_| OnceLock::new()).collect();
        let records = (0..n)
            .map(|_| {
                Ok(Record { offset: r.u32()?, desc: r.u64()?, vertices: r.u32()?, indices: r.u32()? })
            })
            .collect::<io::Result<Vec<_>>>()?;
        if records.windows(2).any(|w| w[0].offset >= w[1].offset) {
            return Err(invalid("records out of order"));
        }
        Ok(Self { file: bs_crc32(stem.to_ascii_lowercase().as_bytes()), data, chunks, inflated, records })
    }

    fn chunk(&self, c: usize) -> io::Result<&[u8]> {
        let &(size, at) = self.chunks.get(c).ok_or_else(|| invalid("offset past the last chunk"))?;
        let inflate = || {
            let src = self.data.get(at as usize..at as usize + size as usize)?;
            let mut out = Vec::with_capacity(CHUNK);
            flate2::read::ZlibDecoder::new(src).read_to_end(&mut out).ok()?;
            Some(out)
        };
        self.inflated[c].get_or_init(inflate).as_deref().ok_or_else(|| invalid("damaged chunk"))
    }

    /// Geometry of the record at `offset`.
    pub fn geometry(&self, offset: u32) -> io::Result<Geometry> {
        let i = self.records.binary_search_by_key(&offset, |r| r.offset).map_err(|_| invalid("no record at offset"))?;
        let rec = &self.records[i];
        let len = (rec.desc & 0xF) as usize * 4 * rec.vertices as usize + 2 * rec.indices as usize;
        let start = offset as usize;
        let mut bytes = Vec::with_capacity(len + CHUNK);
        for c in start / CHUNK..(start + len).div_ceil(CHUNK) {
            bytes.extend_from_slice(self.chunk(c)?);
        }
        let skip = start % CHUNK;
        let data = bytes.get(skip..).ok_or_else(|| invalid("short chunk"))?;
        Geometry::read(rec.desc, data, rec.vertices as usize, rec.indices as usize)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc_of_the_base_game_geometry() {
        assert_eq!(super::bs_crc32(b"fallout4 - geometry"), 0xddf1_9a67);
    }
}
