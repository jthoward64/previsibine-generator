// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared combined geometry: a plugin's (`<plugin> - geometry.csg`), or a `.psg`, the same not compressed.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Condvar, Mutex, Weak};

use libdeflater::{CompressionLvl, Compressor, Decompressor};
use rayon::prelude::*;

use crate::nifraw::{Geometry, Reader, put_u32};
use crate::precombine::File;

const CHUNK: usize = 0x10000;
/// Chunks of a file kept inflated.
const KEPT: usize = 2048;

#[derive(Clone, Copy)]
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
    /// Where the stream begins in a `.psg`.
    plain: Option<usize>,
    /// Compressed size and file offset of each 64 KiB of the stream.
    chunks: Vec<(u32, u32)>,
    /// Each chunk while something has it.
    inflated: Vec<Mutex<Weak<Vec<u8>>>>,
    /// Those inflated last.
    recent: Mutex<VecDeque<Arc<Vec<u8>>>>,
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
        let plain = match r.bytes(4)? {
            b"bcsg" => false,
            b"bpsg" => true,
            _ => return Err(invalid("not a csg or psg")),
        };
        let (n, k) = (r.u32()? as usize, if plain { 0 } else { r.u32()? as usize });
        let chunks: Vec<(u32, u32)> = (0..k).map(|_| Ok((r.u32()?, r.u32()?))).collect::<io::Result<_>>()?;
        let inflated = chunks.iter().map(|_| Mutex::default()).collect();
        let records = (0..n)
            .map(|_| {
                Ok(Record { offset: r.u32()?, desc: r.u64()?, vertices: r.u32()?, indices: r.u32()? })
            })
            .collect::<io::Result<Vec<_>>>()?;
        if records.windows(2).any(|w| w[0].offset >= w[1].offset) {
            return Err(invalid("records out of order"));
        }
        Ok(Self { file: bs_crc32(stem.to_ascii_lowercase().as_bytes()), data, plain: plain.then_some(r.at), chunks, inflated, recent: Mutex::default(), records })
    }

    fn chunk(&self, c: usize) -> io::Result<Arc<Vec<u8>>> {
        let &(size, at) = self.chunks.get(c).ok_or_else(|| invalid("offset past the last chunk"))?;
        // held while inflating, so that others wait for it instead of doing the same
        let mut held = self.inflated[c].lock().expect("nothing panics with it");
        if let Some(known) = held.upgrade() {
            return Ok(known);
        }
        let src = self.data.get(at as usize..at as usize + size as usize).ok_or_else(|| invalid("damaged chunk"))?;
        let mut out = vec![0; CHUNK];
        let n = Decompressor::new().zlib_decompress(src, &mut out).map_err(|_| invalid("damaged chunk"))?;
        out.truncate(n);
        let out = Arc::new(out);
        *held = Arc::downgrade(&out);
        drop(held);
        let mut recent = self.recent.lock().expect("nothing panics with it");
        recent.push_back(out.clone());
        if recent.len() > KEPT {
            recent.pop_front();
        }
        Ok(out)
    }

    /// Geometry of the record at `offset`.
    pub fn geometry(&self, offset: u32) -> io::Result<Geometry> {
        let (rec, data) = self.record(offset)?;
        Geometry::read(rec.desc, &data, rec.vertices as usize, rec.indices as usize)
    }

    /// The record at `offset` as [`Builder::add_piece`] takes it.
    pub fn piece(&self, offset: u32) -> io::Result<Piece> {
        let (rec, bytes) = self.record(offset)?;
        Ok(Piece::of(rec.desc, stride(rec.desc) * rec.vertices as usize, bytes))
    }

    fn record(&self, offset: u32) -> io::Result<(&Record, Vec<u8>)> {
        let i = self.records.binary_search_by_key(&offset, |r| r.offset).map_err(|_| invalid("no record at offset"))?;
        let rec = &self.records[i];
        let len = stride(rec.desc) * rec.vertices as usize + 2 * rec.indices as usize;
        let start = offset as usize;
        if let Some(at) = self.plain {
            let bytes = self.data.get(at + start..at + start + len).ok_or_else(|| invalid("record past the end"))?;
            return Ok((rec, bytes.to_vec()));
        }
        let mut bytes = Vec::with_capacity(len);
        for c in start / CHUNK..(start + len).div_ceil(CHUNK) {
            let from = start.saturating_sub(c * CHUNK);
            let to = CHUNK.min(start + len - c * CHUNK);
            bytes.extend_from_slice(self.chunk(c)?.get(from..to).ok_or_else(|| invalid("short chunk"))?);
        }
        Ok((rec, bytes))
    }
}

/// Bytes of a vertex laid out by `desc`.
fn stride(desc: u64) -> usize {
    (desc & 0xF) as usize * 4
}

/// Vertices laid out by `desc`, their first `vertices` bytes, then the indices of their triangles.
pub struct Piece {
    desc: u64,
    vertices: usize,
    bytes: Vec<u8>,
    /// Of all this.
    hash: blake3::Hash,
}

impl Piece {
    pub fn new(desc: u64, vertices: &[u8], indices: &[u16]) -> Self {
        let mut bytes = Vec::with_capacity(vertices.len() + 2 * indices.len());
        bytes.extend_from_slice(vertices);
        indices.iter().for_each(|i| bytes.extend_from_slice(&i.to_le_bytes()));
        Self::of(desc, vertices.len(), bytes)
    }

    fn of(desc: u64, vertices: usize, bytes: Vec<u8>) -> Self {
        let mut hash = blake3::Hasher::new();
        hash.update(&desc.to_le_bytes()).update(&(vertices as u64).to_le_bytes()).update(&bytes);
        Self { desc, vertices, bytes, hash: hash.finalize() }
    }

    pub fn desc(&self) -> u64 {
        self.desc
    }

    /// The vertices, then the indices.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// The stem of the file of the plugin of that file name.
fn stem_of(plugin: &str) -> String {
    let stem = plugin.rsplit_once('.').map_or(plugin, |(stem, _)| stem);
    format!("{stem} - Geometry")
}

/// The path of that file.
pub fn path_of(plugin: &str) -> String {
    format!("{}.csg", stem_of(plugin))
}

/// A chunk of a file being built, compressed or not yet.
struct Packed {
    bytes: Vec<u8>,
    done: bool,
}

/// Compresses `chunk` unless it is.
fn pack(chunk: &Mutex<Packed>) {
    let mut p = chunk.lock().expect("nothing panics with it");
    if !p.done {
        let mut c = Compressor::new(CompressionLvl::best());
        let mut out = vec![0; c.zlib_compress_bound(p.bytes.len())];
        let n = c.zlib_compress(&p.bytes, &mut out).expect("the bound is enough");
        *p = Packed { bytes: out[..n].to_vec(), done: true };
    }
}

/// A plugin's shared geometry being written, each piece once.
pub struct Builder {
    file: u32,
    path: String,
    records: Vec<Record>,
    /// Offsets by content.
    known: HashMap<blake3::Hash, u32>,
    chunks: Vec<Arc<Mutex<Packed>>>,
    /// Those whose compression nothing has begun.
    fresh: Vec<Arc<Mutex<Packed>>>,
    /// The end of the stream, not compressed yet.
    rest: Vec<u8>,
    /// Bytes of the stream.
    len: u32,
    /// Whether a piece found no place in it.
    full: bool,
}

impl Builder {
    /// `plugin` is the file name of the plugin that ships it.
    pub fn new(plugin: &str) -> Self {
        Self {
            file: bs_crc32(stem_of(plugin).to_ascii_lowercase().as_bytes()),
            path: path_of(plugin),
            records: Vec::new(),
            known: HashMap::new(),
            chunks: Vec::new(),
            fresh: Vec::new(),
            rest: Vec::new(),
            len: 0,
            full: false,
        }
    }

    /// The id of vertices laid out by `desc` and their triangles, as shared objects name it: file, then offset. None when
    /// the file is full.
    pub fn add(&mut self, desc: u64, vertices: &[u8], indices: &[u16]) -> Option<[u32; 2]> {
        self.add_piece(&Piece::new(desc, vertices, indices))
    }

    /// [`Self::add`] of a piece made before, or of another file.
    pub fn add_piece(&mut self, &Piece { desc, vertices, ref bytes, hash }: &Piece) -> Option<[u32; 2]> {
        if let Some(&offset) = self.known.get(&hash) {
            return Some([self.file, offset]);
        }
        let offset = self.len;
        let Some(len) = bytes.len().try_into().ok().and_then(|n| offset.checked_add(n)) else {
            self.full = true;
            return None;
        };
        self.len = len;
        self.records.push(Record { offset, desc, vertices: (vertices / stride(desc)) as u32, indices: ((bytes.len() - vertices) / 2) as u32 });
        self.known.insert(hash, offset);
        self.rest.extend_from_slice(bytes);
        self.part(self.rest.len() - self.rest.len() % CHUNK);
        Some([self.file, offset])
    }

    /// Makes chunks of the first `len` bytes of the rest.
    fn part(&mut self, len: usize) {
        self.fresh.extend(self.rest.drain(..len).as_slice().chunks(CHUNK).map(|c| Arc::new(Mutex::new(Packed { bytes: c.to_vec(), done: false }))));
        self.chunks.extend_from_slice(&self.fresh[self.fresh.len() - len.div_ceil(CHUNK)..]);
    }

    /// The file, None when nothing was added.
    pub fn finish(mut self) -> io::Result<Option<File>> {
        if self.full {
            return Err(invalid(&format!("{} would hold over 4 GB of geometry: build fewer cells at once", self.path)));
        }
        if self.records.is_empty() {
            return Ok(None);
        }
        self.part(self.rest.len());
        let chunks: Vec<Vec<u8>> = self.chunks.par_iter().map(|c| { pack(c); std::mem::take(&mut c.lock().expect("nothing panics with it").bytes) }).collect();
        let size = 12 + 28 * self.records.len().max(chunks.len()) + chunks.iter().map(Vec::len).sum::<usize>();
        let mut o = Vec::with_capacity(size);
        o.extend_from_slice(b"bcsg");
        put_u32(&mut o, self.records.len() as u32);
        put_u32(&mut o, chunks.len() as u32);
        let mut at = o.len() + 8 * chunks.len() + 20 * self.records.len();
        for c in &chunks {
            put_u32(&mut o, c.len() as u32);
            put_u32(&mut o, u32::try_from(at).map_err(|_| invalid("over 4 GB"))?);
            at += c.len();
        }
        for r in &self.records {
            put_u32(&mut o, r.offset);
            o.extend_from_slice(&r.desc.to_le_bytes());
            put_u32(&mut o, r.vertices);
            put_u32(&mut o, r.indices);
        }
        chunks.into_iter().for_each(|c| o.extend_from_slice(&c));
        Ok(Some(File { path: self.path, bytes: o }))
    }
}

/// Where shapes are given to a [`Builder`].
pub trait Shared {
    /// Runs `add` once on the builder.
    fn with(&mut self, add: &mut dyn FnMut(&mut Builder));
}

impl Shared for Builder {
    fn with(&mut self, add: &mut dyn FnMut(&mut Builder)) {
        add(self);
        std::mem::take(&mut self.fresh).par_iter().for_each(|c| pack(c));
    }
}

/// A [`Builder`] that jobs under way at once add to in their order, so its offsets do not go by which is faster.
pub struct Queue {
    state: Mutex<Queued>,
    moved: Condvar,
}

struct Queued {
    next: usize,
    /// Jobs with nothing more to add.
    done: Vec<bool>,
    builder: Builder,
}

/// The turn of one job, over once it has added or is dropped.
pub struct Turn<'a> {
    of: &'a Queue,
    n: usize,
}

impl Queue {
    pub fn new(builder: Builder, jobs: usize) -> Self {
        Self { state: Mutex::new(Queued { next: 0, done: vec![false; jobs], builder }), moved: Condvar::new() }
    }

    /// The turn of job `n`, which every job before it has to take and drop.
    pub fn turn(&self, n: usize) -> Turn<'_> {
        Turn { of: self, n }
    }

    pub fn finish(self) -> io::Result<Option<File>> {
        self.state.into_inner().map_err(|_| invalid("a job failed while adding"))?.builder.finish()
    }
}

impl Shared for Turn<'_> {
    fn with(&mut self, add: &mut dyn FnMut(&mut Builder)) {
        let s = self.of.state.lock().expect("no job fails while adding");
        let mut s = self.of.moved.wait_while(s, |s| s.next < self.n).expect("no job fails while adding");
        add(&mut s.builder);
        let fresh = std::mem::take(&mut s.builder.fresh);
        s.over(self.n);
        drop(s);
        self.of.moved.notify_all();
        // by who added them, so that no more wait for it than are under way
        fresh.par_iter().for_each(|c| pack(c));
    }
}

impl Queued {
    fn over(&mut self, n: usize) {
        self.done[n] = true;
        while self.done.get(self.next) == Some(&true) {
            self.next += 1;
        }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // a poisoned queue has failed for everyone waiting too
        if let Ok(mut s) = self.of.state.lock() {
            s.over(self.n);
        }
        self.of.moved.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_the_base_game_geometry() {
        assert_eq!(bs_crc32(b"fallout4 - geometry"), 0xddf1_9a67);
    }

    #[test]
    fn jobs_add_in_order_however_long_they_take() {
        let desc = 1 << 44 | 5;
        // of several chunks between them
        let shape = |i: usize| (vec![i as u8; 40_000], vec![0u16, 1, 2]);
        let mut alone = Builder::new("a.esp");
        (0..8).filter(|i| i % 3 != 1).for_each(|i| assert!(alone.add(desc, &shape(i).0, &shape(i).1).is_some()));
        let queue = Queue::new(Builder::new("a.esp"), 8);
        std::thread::scope(|s| {
            for i in 0..8 {
                let mut turn = queue.turn(i);
                s.spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(3 * (8 - i as u64)));
                    // some add nothing
                    if i % 3 != 1 {
                        turn.with(&mut |b| assert!(b.add(desc, &shape(i).0, &shape(i).1).is_some()));
                    }
                });
            }
        });
        assert_eq!(queue.finish().unwrap().unwrap().bytes, alone.finish().unwrap().unwrap().bytes);
    }

    #[test]
    fn built_files_read_back() {
        // 5 dwords: half positions and nothing else read here
        let desc = 1 << 44 | 5;
        let shape = |i: u32| {
            let vertices: Vec<u8> = (0..20 * 3000u32).map(|b| (b * i % 251) as u8 & 0x3F).collect();
            (vertices, vec![0u16, 1, 2, 2, 1, i as u16])
        };
        let mut b = Builder::new("My Patch.esp");
        let ids: Vec<[u32; 2]> = (1..100).map(shape).map(|(v, t)| b.add(desc, &v, &t).unwrap()).collect();
        let (v, t) = shape(7);
        assert_eq!(b.add(desc, &v, &t), Some(ids[6]));
        let file = b.finish().unwrap().unwrap();
        assert_eq!(file.path, "My Patch - Geometry.csg");
        let csg = Csg::parse("my patch - geometry", &file.bytes).unwrap();
        for (i, [of, offset]) in (1..).zip(ids) {
            let (v, t) = shape(i);
            let g = csg.geometry(offset).unwrap();
            assert_eq!((of, g.indices, g.positions), (csg.file, t, crate::nifraw::positions(desc, &v, 3000).unwrap()));
        }
        assert!(Builder::new("a.esp").finish().unwrap().is_none());
    }

    #[test]
    fn plain_files_read_as_compressed_ones() {
        let desc = 1 << 44 | 5;
        let shape = |i: u8| ((0..60).map(|b| b * i & 0x3F).collect::<Vec<u8>>(), [0u16, 1, 2]);
        let (mut table, mut stream) = (b"bpsg\x02\0\0\0".to_vec(), Vec::new());
        for i in 1..3 {
            let (v, t) = shape(i);
            put_u32(&mut table, stream.len() as u32);
            table.extend_from_slice(&u64::to_le_bytes(desc));
            [3, 3].iter().for_each(|&n| put_u32(&mut table, n));
            stream.extend_from_slice(&v);
            t.iter().for_each(|i| stream.extend_from_slice(&i.to_le_bytes()));
        }
        let file = [table, stream].concat();
        let psg = Csg::parse("RBGeo-1", &file).unwrap();
        assert_eq!(psg.file, bs_crc32(b"rbgeo-1"));
        for (i, offset) in [(1, 0), (2, 66)] {
            let (g, (v, t)) = (psg.geometry(offset).unwrap(), shape(i));
            assert_eq!((g.indices.as_slice(), g.positions), (t.as_slice(), crate::nifraw::positions(desc, &v, 3).unwrap()));
        }
        assert!(Csg::parse("a", &file[..file.len() - 1]).unwrap().geometry(66).is_err());
    }
}
