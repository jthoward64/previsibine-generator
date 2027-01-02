// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tomes and combined meshes of an earlier run that are what this one would build. Each tome, and the meshes of each cell,
//! were recorded with a digest of what they were built from: cells and settings, and every file the build asked for, found
//! or not.

use std::any::TypeId;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::io;
use std::sync::{Arc, Mutex};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::asset::{AssetSource, FileSink, Thing};
use crate::csg::{Csg, Shared};
use crate::generate::{Cell, CellPrevis, Land, Reference};
use crate::nifraw::{Nif, Reader};
use crate::job::{CellInput, RefInput};
use crate::precombine::{Apart, Join, PS4, oc_path, physics_path};
use crate::previs::{Diagnostics, Settings};
use crate::scene::Placement;

/// What an earlier run left.
pub struct Previous<'a> {
    /// [`crate::job::JobOutput::state`] of the run, or anything else, which is as good as none.
    pub state: &'a [u8],
    /// What runs since that did not end gave to [`FileSink::note`], in order. Any part of it can be missing or damaged.
    pub notes: &'a [u8],
    /// The files they made, by the paths it gave them.
    pub output: &'a dyn AssetSource,
    /// Whether every file those runs read is known to be as it was, so that it is not read again to compare it.
    pub same_sources: bool,
}

/// Files read at once to compare them.
const BATCH: usize = 256;

/// Hex digits of a digest.
const DIGITS: usize = 2 * blake3::OUT_LEN;

/// Digest of anything that can be hashed.
#[derive(Default)]
struct Digest(blake3::Hasher);

impl Hasher for Digest {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(&self) -> u64 {
        unreachable!("read whole, by `text`")
    }
}

impl Digest {
    fn of(v: impl Hash) -> String {
        let mut d = Self::default();
        v.hash(&mut d);
        d.text()
    }

    fn text(&self) -> String {
        self.0.finalize().to_string()
    }
}

/// A file a build asked for: its path, the most width asked for when as a texture, and the digest of what it got, None for
/// nothing. Builds that asked for the same share its texts.
type Read = (Arc<str>, Option<u32>, Option<Arc<str>>);

/// The path and width of a [`Read`].
type Asked = (Arc<str>, Option<u32>);

/// What is known of the tomes a run and those before it left, and of the meshes of the last that combined any.
#[derive(Default)]
pub struct State {
    reads: Vec<Read>,
    /// By path.
    tomes: BTreeMap<String, Known<u32>>,
    /// Digest of the geometry `meshes` share.
    geometry: Option<String>,
    /// In the order their geometry was added.
    meshes: Vec<Meshes<u32>>,
}

/// The combined meshes of a cell; `R` is a [`Read`] or its index in [`State::reads`].
#[derive(Clone, Serialize, Deserialize)]
pub struct Meshes<R = Read> {
    cell: u32,
    plugin: String,
    /// [`mesh_inputs`] of their build.
    inputs: String,
    reads: Vec<R>,
    /// Digest of their files.
    files: String,
    /// Whether they are there for the PS4 too.
    ps4: bool,
    /// Key and references of each.
    pub meshes: Vec<(u32, Vec<u32>)>,
    pub apart: Vec<Apart>,
}

/// What a run has finished, or a step of one, as bytes that begin a line and have no other.
#[derive(Serialize, Deserialize)]
struct Note {
    /// How many reads the notes before it have, which its indices count too, or 0 for none.
    from: u32,
    reads: Vec<Read>,
    tomes: BTreeMap<String, Known<u32>>,
    /// Of all cells of a run, with the geometry they share.
    combined: Option<(Option<String>, Vec<Meshes<u32>>)>,
}

/// The reads of a run's notes so far, by their index.
#[derive(Default)]
struct Reads(HashMap<Read, u32>);

impl Reads {
    fn note(&mut self, tomes: impl Iterator<Item = (String, Known)>, combined: Option<AllMeshes>) -> Vec<u8> {
        let (from, mut reads) = (self.0.len() as u32, Vec::new());
        let mut index = |of: Vec<Read>| -> Vec<u32> {
            of.into_iter()
                .map(|r| {
                    let next = self.0.len() as u32;
                    *self.0.entry(r).or_insert_with_key(|r| {
                        reads.push(r.clone());
                        next
                    })
                })
                .collect()
        };
        let tomes = tomes.map(|(path, mut k)| { let of = index(std::mem::take(&mut k.reads)); (path, k.with(of)) }).collect();
        let combined = combined.map(|(geometry, all)| (geometry, all.into_iter().map(|mut m| { let of = index(std::mem::take(&mut m.reads)); m.with(of) }).collect()));
        let body = serde_json::to_vec(&Note { from, reads, tomes, combined }).expect("plain data");
        [b"\n", seal(&body).as_bytes(), &body].concat()
    }
}

/// Tells a sink of what a run has finished.
pub struct Notes<'a>(&'a dyn FileSink, Mutex<Reads>);

impl<'a> Notes<'a> {
    pub fn new(to: &'a dyn FileSink) -> Self {
        Self(to, Mutex::default())
    }

    pub fn tome(&self, built: &Built) -> io::Result<()> {
        self.add([(built.path.clone(), built.known.clone())].into_iter(), None)
    }

    pub fn meshes(&self, all: &AllMeshes) -> io::Result<()> {
        self.add(std::iter::empty(), Some(all.clone()))
    }

    fn add(&self, tomes: impl Iterator<Item = (String, Known)>, combined: Option<AllMeshes>) -> io::Result<()> {
        // held for the call, so that they are given in the order their indices count
        let mut reads = self.1.lock().expect("nothing panics with it");
        self.0.note(&reads.note(tomes, combined))
    }
}

impl<R> Meshes<R> {
    /// Its files: a mesh each, then its physics, then the same for the PS4.
    pub fn paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.meshes.iter().map(|(key, _)| oc_path(&self.plugin, self.cell, *key)).chain([physics_path(&self.plugin, self.cell)]).collect();
        if self.ps4 {
            paths.extend_from_within(..);
            let pc = self.for_pc();
            paths[pc..].iter_mut().for_each(|p| p.insert_str(0, PS4));
        }
        paths
    }

    /// How many of its files are for the PC, which come first.
    pub fn for_pc(&self) -> usize {
        self.meshes.len() + 1
    }

    /// Its files in `output`, None when they are not as they were.
    pub fn read(&self, output: &dyn AssetSource) -> Option<Vec<Vec<u8>>> {
        let files = output.read_all(&self.paths()).into_iter().collect::<Option<Vec<_>>>()?;
        (Digest::of(&files) == self.files).then_some(files)
    }

    fn with<S>(self, reads: Vec<S>) -> Meshes<S> {
        let Self { cell, plugin, inputs, files, ps4, meshes, apart, .. } = self;
        Meshes { cell, plugin, inputs, reads, files, ps4, meshes, apart }
    }
}

impl Meshes {
    /// Those just built of `cell` by [`mesh_inputs`] `inputs`; `files` as [`Self::paths`] has them.
    pub fn new(cell: &CellInput, inputs: String, from: Recorder, files: &[&[u8]], meshes: Vec<(u32, Vec<u32>)>, apart: Vec<Apart>) -> Self {
        let ps4 = files.len() > meshes.len() + 1;
        Self { cell: cell.form_id, plugin: cell.plugin.clone(), inputs, reads: from.reads(), files: Digest::of(files), ps4, meshes, apart }
    }

    /// The same with `files` in place of what they were.
    pub fn moved(self, files: &[Vec<u8>]) -> Self {
        Self { files: Digest::of(files), ..self }
    }
}

/// What the meshes of a run share, and those of each cell in the order it was added.
pub type AllMeshes = (Option<String>, Vec<Meshes>);

/// Digests of the files a run read, by path and width, each worked out once. One that changes meanwhile keeps its first, so
/// what is built from it after is built again by the next run.
#[derive(Default)]
pub struct Digests(Mutex<HashMap<Asked, Option<Arc<str>>>>, Mutex<Kept>);

/// Bytes of what was made of files that a run keeps for others to use.
const KEPT: usize = 512 << 20;

/// What was made of files, those last asked for.
#[derive(Default)]
struct Kept {
    things: HashMap<(TypeId, Asked), (Thing, u64)>,
    bytes: usize,
    asked: u64,
}

impl Kept {
    fn get(&mut self, key: &(TypeId, Asked)) -> Option<Thing> {
        self.asked += 1;
        let (thing, last) = self.things.get_mut(key)?;
        *last = self.asked;
        Some(thing.clone())
    }

    fn keep(&mut self, key: (TypeId, Asked), thing: Thing) {
        self.asked += 1;
        self.bytes += thing.1;
        if let Some(((_, size), _)) = self.things.insert(key, (thing, self.asked)) {
            self.bytes -= size;
        }
        if self.bytes > KEPT {
            let mut last: Vec<(u64, usize)> = self.things.values().map(|((_, size), last)| (*last, *size)).collect();
            last.sort_unstable();
            // a quarter at once, as finding the oldest looks at all
            let mut over = self.bytes - KEPT / 4 * 3;
            let since = last.iter().find(|(_, size)| { over = over.saturating_sub(*size); over == 0 }).map_or(u64::MAX, |l| l.0);
            self.things.retain(|_, (_, last)| *last > since);
            self.bytes = self.things.values().map(|((_, size), _)| size).sum();
        }
    }
}

impl Digests {
    /// Of `files`, what `paths` and `width` got.
    fn of(&self, paths: &[String], width: Option<u32>, files: &[Option<Vec<u8>>], csgs: &[Csg]) -> Vec<Read> {
        let keys: Vec<Asked> = paths.iter().map(|p| (p.as_str().into(), width)).collect();
        let known: Vec<Option<Read>> = {
            let all = self.0.lock().expect("no thread panics with it");
            keys.iter().map(|k| all.get_key_value(k).map(|((path, _), digest)| (path.clone(), width, digest.clone()))).collect()
        };
        let reads: Vec<Read> = known
            .into_par_iter()
            .zip(keys)
            .zip(files)
            .map(|((known, (path, _)), b)| known.unwrap_or_else(|| { let digest = b.as_deref().map(|b| content(&path, b, csgs).into()); (path, width, digest) }))
            .collect();
        let mut all = self.0.lock().expect("no thread panics with it");
        reads.iter().for_each(|(path, _, digest)| _ = all.entry((path.clone(), width)).or_insert_with(|| digest.clone()));
        reads
    }
}

/// A tome; `R` as for [`Meshes`].
#[derive(Clone, Serialize, Deserialize)]
struct Known<R = Read> {
    /// [`inputs`] of its build.
    inputs: String,
    reads: Vec<R>,
    tome: String,
    /// What its records say: each cell and the references culled one by one.
    cells: Vec<(u32, Vec<u32>)>,
}

impl<R> Known<R> {
    fn with<S>(self, reads: Vec<S>) -> Known<S> {
        let Self { inputs, tome, cells, .. } = self;
        Known { inputs, reads, tome, cells }
    }
}

/// A tome just built, to be known by the next run.
pub struct Built {
    path: String,
    known: Known,
}

impl Built {
    pub fn new(path: String, inputs: String, from: Recorder, tome: &[u8], cells: &[CellPrevis]) -> Self {
        let cells = cells.iter().map(|c| (c.cell, c.refs.clone())).collect();
        Self { path, known: Known { inputs, reads: from.reads(), tome: Digest::of(tome), cells } }
    }
}

impl State {
    /// Of the bytes [`Self::next`] gave, and those given to [`FileSink::note`] since. What is not whole, or of another build of the
    /// generator, is passed over, and what counts its reads too.
    pub fn read(state: &[u8], notes: &[u8]) -> Self {
        let mut all = Self::default();
        let mut index: HashMap<Read, u32> = HashMap::new();
        for bytes in [state, notes] {
            // of the reads of a run's notes, their indices in all
            let mut of: Vec<u32> = Vec::new();
            for Note { from, reads, tomes, combined } in bytes.split(|&b| b == b'\n').filter_map(Note::read) {
                if from == 0 {
                    of.clear();
                } else if from as usize != of.len() {
                    continue;
                }
                of.extend(reads.into_iter().map(|r| {
                    *index.entry(r).or_insert_with_key(|r| {
                        all.reads.push(r.clone());
                        all.reads.len() as u32 - 1
                    })
                }));
                let here = |reads: &mut Vec<u32>| -> Vec<u32> { std::mem::take(reads).into_iter().filter_map(|i| of.get(i as usize).copied()).collect() };
                all.tomes.extend(tomes.into_iter().map(|(path, mut k)| { let of = here(&mut k.reads); (path, k.with(of)) }));
                if let Some((geometry, meshes)) = combined {
                    all.geometry = geometry;
                    all.meshes = meshes.into_iter().map(|mut m| { let of = here(&mut m.reads); m.with(of) }).collect();
                }
            }
        }
        all
    }

    /// What this run would build again, by its [`inputs`] and path, that `output` still has: what the records say of
    /// each such tome. `src` and `csgs` as for [`Recorder`]; what `digests` has is not read again.
    pub fn unchanged(&self, wanted: &[(String, Option<String>)], output: &dyn AssetSource, same_sources: bool, src: &dyn AssetSource, csgs: &[Csg], digests: &Digests) -> Vec<Option<Vec<CellPrevis>>> {
        let likely: Vec<Option<&Known<u32>>> =
            wanted.iter().map(|(path, inputs)| self.tomes.get(path).filter(|k| Some(&k.inputs) == inputs.as_ref())).collect();
        let same = if same_sources { vec![true; self.reads.len()] } else { self.same(likely.iter().flatten().flat_map(|k| &k.reads).copied().collect(), src, csgs, digests) };
        likely
            .into_par_iter()
            .zip(wanted)
            .map(|(known, (path, _))| {
                let known = known.filter(|k| k.reads.iter().all(|&i| same.get(i as usize) == Some(&true)))?;
                let tome = output.read(path)?;
                (Digest::of(&tome[..]) == known.tome).then(|| known.cells.iter().map(|(cell, refs)| CellPrevis { cell: *cell, refs: refs.clone() }).collect())
            })
            .collect()
    }

    /// The meshes of cells this run would combine again, by their [`mesh_inputs`] and form ids. Their files may have changed.
    pub fn unchanged_meshes(&self, wanted: &[(u32, String)], same_sources: bool, src: &dyn AssetSource, digests: &Digests) -> Vec<Option<Meshes>> {
        let of: HashMap<u32, &Meshes<u32>> = self.meshes.iter().map(|m| (m.cell, m)).collect();
        let likely: Vec<Option<&Meshes<u32>>> = wanted.iter().map(|(cell, inputs)| of.get(cell).copied().filter(|m| m.inputs == *inputs)).collect();
        let same = if same_sources { vec![true; self.reads.len()] } else { self.same(likely.iter().flatten().flat_map(|m| &m.reads).copied().collect(), src, &[], digests) };
        likely
            .into_iter()
            .map(|m| {
                let m = m.filter(|m| m.reads.iter().all(|&i| same.get(i as usize) == Some(&true)))?;
                Some(m.clone().with(m.reads.iter().map(|&i| self.reads[i as usize].clone()).collect()))
            })
            .collect()
    }

    /// Whether `cells` are those whose meshes are known, in their order, so that they share what those did.
    pub fn all_meshes(&self, cells: impl Iterator<Item = u32>) -> bool {
        self.meshes.iter().map(|m| m.cell).eq(cells)
    }

    /// Whether `file` is what the known meshes share.
    pub fn is_geometry(&self, file: Option<&[u8]>) -> bool {
        self.geometry == file.map(geometry)
    }

    /// Whether each of [`Self::reads`] is as it was; false for one not among `asked`.
    fn same(&self, mut asked: Vec<u32>, src: &dyn AssetSource, csgs: &[Csg], digests: &Digests) -> Vec<bool> {
        asked.sort_unstable();
        asked.dedup();
        let mut same = vec![false; self.reads.len()];
        {
            let known = digests.0.lock().expect("no thread panics with it");
            asked.retain(|&i| {
                let Some((path, width, was)) = self.reads.get(i as usize) else { return false };
                let now = known.get(&(path.clone(), *width));
                same[i as usize] = now == Some(was);
                now.is_none()
            });
        }
        let mut by_width: BTreeMap<Option<u32>, Vec<u32>> = BTreeMap::new();
        for i in asked {
            by_width.entry(self.reads[i as usize].1).or_default().push(i);
        }
        for (width, all) in by_width {
            for some in all.chunks(BATCH) {
                let paths: Vec<String> = some.iter().map(|&i| self.reads[i as usize].0.to_string()).collect();
                let files = match width {
                    Some(w) => src.read_textures(&paths, w),
                    None => src.read_all(&paths),
                };
                for (&i, now) in some.iter().zip(digests.of(&paths, width, &files, csgs)) {
                    same[i as usize] = self.reads[i as usize].2 == now.2;
                }
            }
        }
        same
    }

    /// The state to give the next run: this one with `built` in place of what it had at their paths, and `combined`, if any
    /// were, in place of all its meshes: theirs is the geometry there is now.
    pub fn next(self, built: Vec<Built>, combined: Option<AllMeshes>) -> Vec<u8> {
        let of = |reads: &[u32]| -> Vec<Read> { reads.iter().filter_map(|&i| self.reads.get(i as usize)).cloned().collect() };
        let mut tomes: BTreeMap<String, Known> = built.into_iter().map(|b| (b.path, b.known)).collect();
        for (path, k) in self.tomes {
            let reads = of(&k.reads);
            tomes.entry(path).or_insert_with(|| k.with(reads));
        }
        let combined = combined.unwrap_or_else(|| (self.geometry, self.meshes.into_iter().map(|m| { let reads = of(&m.reads); m.with(reads) }).collect()));
        Reads::default().note(tomes.into_iter(), Some(combined))
    }
}

impl Note {
    fn read(line: &[u8]) -> Option<Self> {
        let (_, body) = line.split_at_checked(DIGITS).filter(|(sum, body)| *sum == seal(body).as_bytes())?;
        serde_json::from_slice(body).ok()
    }
}

/// Ties a note's bytes to the build of the generator that wrote them.
fn seal(body: &[u8]) -> String {
    Digest::of((env!("PVB_BUILD"), body))
}

/// Digest of what a tome is built from besides files: `cells` and `region` as [`crate::generate::tome`] takes them, and its
/// settings. None when the build also tells of itself, which a tome that is kept would not.
pub fn inputs(cells: &[Cell], region: Option<([f32; 2], [f32; 2])>, s: &Settings) -> Option<String> {
    let text = |v: &Diagnostics| serde_json::to_string(v).expect("plain data");
    if text(&s.told) != text(&Diagnostics::default()) || s.fine.is_some_and(|f| f.sealed_why) {
        return None;
    }
    let mut d = Digest::default();
    serde_json::to_string(s).expect("plain data").hash(&mut d);
    region.map(|(lo, hi)| [lo, hi].map(|v| v.map(f32::to_bits))).hash(&mut d);
    cells.len().hash(&mut d);
    // taken apart whole, so nothing added to them is left out
    for Cell { form_id, plugin, grid, land, refs, physics, combined } in cells {
        (form_id, plugin, grid, physics, combined, refs.len()).hash(&mut d);
        let land = land.as_ref().map(|Land { form_id, heights }| (form_id, bits(heights)));
        land.hash(&mut d);
        for Reference { form_id, kind, model, placement, obnd, permanent, non_occluder, shuts } in *refs {
            let Placement { pos, rot, scale } = placement;
            (form_id, *kind as u8, model, permanent, non_occluder, shuts).hash(&mut d);
            (pos.map(f32::to_bits), rot.map(f32::to_bits), scale.to_bits(), obnd.map(|b| b.map(f32::to_bits))).hash(&mut d);
        }
    }
    Some(d.text())
}

/// Digest of what the meshes of `cell` are combined from besides files, for a run of `plugin`; `floor` is an exterior's.
pub fn mesh_inputs(plugin: &str, cell: &CellInput, floor: Option<f32>, join: &Join) -> String {
    let mut d = Digest::default();
    (plugin, serde_json::to_string(join).expect("plain data"), floor.map(f32::to_bits)).hash(&mut d);
    // taken apart whole, so nothing added to them is left out
    let CellInput { form_id, plugin, exterior, rooms, whole, refs, physics: _, combined: _, precombine: _, previs: _ } = cell;
    (form_id, plugin, exterior.as_ref().map(|e| e.grid), format!("{rooms:?}"), refs.len()).hash(&mut d);
    if *whole {
        "whole".hash(&mut d);
    }
    for RefInput { form_id, kind: _, model, remap, leaf, placement, obnd: _, facts } in refs {
        let Placement { pos, rot, scale } = placement;
        (form_id, model, remap.map(f32::to_bits), leaf.map(|l| l.map(f32::to_bits)), format!("{facts:?}")).hash(&mut d);
        (pos.map(f32::to_bits), rot.map(f32::to_bits), scale.to_bits()).hash(&mut d);
    }
    d.text()
}

/// Digest of a file of shared geometry.
pub fn geometry(file: &[u8]) -> String {
    Digest::of(file)
}

/// Adds the geometry `files` share in `from`, if any, to `to`, in the order it was added there, and has them name where it is
/// now. None when that is not all there is to them.
pub fn share_again(files: &mut [Vec<u8>], from: Option<&Csg>, to: &mut dyn Shared) -> Option<()> {
    let mut at = Vec::new();
    for (n, f) in files.iter().enumerate() {
        at.extend(shared_ids(f)?.into_iter().map(|i| (n, i)));
    }
    let word = |f: &[u8], i: usize| f[i..i + 4].try_into().map(u32::from_le_bytes).expect("four");
    let pieces = at
        .iter()
        .map(|&(n, i)| from.filter(|from| word(&files[n], i) == from.file)?.piece(word(&files[n], i + 4)).ok())
        .collect::<Option<Vec<_>>>()?;
    let mut now = None;
    to.with(&mut |b| now = pieces.iter().map(|p| b.add_piece(p)).collect::<Option<Vec<_>>>());
    for ((n, i), [file, offset]) in at.into_iter().zip(now?) {
        files[n][i..i + 4].copy_from_slice(&file.to_le_bytes());
        files[n][i + 4..i + 8].copy_from_slice(&offset.to_le_bytes());
    }
    Some(())
}

/// Where a file names shared geometry, a file and an offset each. None when some of its geometry is its own.
fn shared_ids(file: &[u8]) -> Option<Vec<usize>> {
    let nif = Nif::parse(file).ok()?;
    let mut start = file.len().checked_sub(8 + nif.blocks.iter().map(|(_, b)| b.len()).sum::<usize>())?;
    let mut at = Vec::new();
    for (i, (_, block)) in nif.blocks.iter().enumerate() {
        match nif.type_name(i) {
            "BSPackedCombinedGeomDataExtra" => return None,
            SHARED => {
                let (first, n) = ids(&nif, block)?;
                at.extend((0..n).map(|k| start + first + 8 * k));
            }
            _ => (),
        }
        start += block.len();
    }
    Some(at)
}

const SHARED: &str = "BSPackedCombinedSharedGeomDataExtra";

/// Where the ids of a [`SHARED`] block start, and how many it has.
fn ids(nif: &Nif, block: &[u8]) -> Option<(usize, usize)> {
    let mut r = Reader::new(block);
    // name, descriptor, counts, leaf
    r.bytes(4 + 8 + 8 + if nif.bs_version >= 0x80 { 8 } else { 0 }).ok()?;
    let n = r.u32().ok()? as usize;
    (r.at + 8 * n <= block.len()).then_some((r.at, n))
}

fn bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|v| v.to_bits()).collect()
}

/// Digest of a file as a tome's build takes it.
fn content(path: &str, bytes: &[u8], csgs: &[Csg]) -> String {
    let combined = path.ends_with("_oc.nif").then(|| combined(bytes, csgs)).flatten();
    combined.unwrap_or_else(|| Digest::of(bytes))
}

/// Digest of a combined mesh with the shared geometry it names in place of where that is, which moves with whatever else
/// shares the file. None when it cannot be read.
fn combined(bytes: &[u8], csgs: &[Csg]) -> Option<String> {
    let nif = Nif::parse(bytes).ok()?;
    let mut d = Digest::default();
    ("combined", nif.bs_version, &nif.types, &nif.strings, nif.blocks.len()).hash(&mut d);
    for (kind, block) in &nif.blocks {
        kind.hash(&mut d);
        if nif.types[usize::from(*kind)] != SHARED {
            block.hash(&mut d);
            continue;
        }
        let (first, n) = ids(&nif, block)?;
        block[..first].hash(&mut d);
        let mut r = Reader::new(&block[first..]);
        for _ in 0..n {
            let (file, offset) = (r.u32().ok()?, r.u32().ok()?);
            let geometry = csgs.iter().find(|c| c.file == file).map(|c| c.geometry(offset).ok());
            geometry.map(|g| g.map(|g| (bits(g.positions.as_flattened()), g.indices))).hash(&mut d);
        }
        block[first + r.at..].hash(&mut d);
    }
    Some(d.text())
}

/// The files of `src`, with a record of which were asked for. `csgs` hold the geometry its combined meshes share.
pub struct Recorder<'a> {
    src: &'a dyn AssetSource,
    csgs: &'a [Csg<'a>],
    digests: &'a Digests,
    reads: Mutex<BTreeMap<Asked, Option<Arc<str>>>>,
}

impl<'a> Recorder<'a> {
    pub fn new(src: &'a dyn AssetSource, csgs: &'a [Csg<'a>], digests: &'a Digests) -> Self {
        Self { src, csgs, digests, reads: Mutex::default() }
    }

    fn reads(self) -> Vec<Read> {
        let reads = self.reads.into_inner().expect("no thread panics with it");
        reads.into_iter().map(|((path, width), digest)| (path, width, digest)).collect()
    }

    fn note(&self, paths: &[String], width: Option<u32>, files: &[Option<Vec<u8>>]) {
        let reads = self.digests.of(paths, width, files, self.csgs);
        self.reads.lock().expect("no thread panics with it").extend(reads.into_iter().map(|(path, width, digest)| ((path, width), digest)));
    }
}

impl AssetSource for Recorder<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_all(&[path.to_owned()]).pop().flatten()
    }

    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        let files = self.src.read_all(paths);
        self.note(paths, None, &files);
        files
    }

    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        let files = self.src.read_textures(paths, max_width);
        self.note(paths, Some(max_width), &files);
        files
    }

    fn things(&self, paths: &[String], max_width: Option<u32>, of: TypeId, make: &(dyn Fn(Option<Vec<u8>>) -> Thing + Sync)) -> Vec<Thing> {
        let keys: Vec<(TypeId, Asked)> = paths.iter().map(|p| (of, (p.as_str().into(), max_width))).collect();
        let mut things: Vec<Option<Thing>> = {
            let mut kept = self.digests.1.lock().expect("no thread panics with it");
            keys.iter().map(|k| kept.get(k)).collect()
        };
        let (have, lack): (Vec<usize>, Vec<usize>) = (0..paths.len()).partition(|&i| things[i].is_some());
        // read before by whoever made them, so their digests are known
        let had: Vec<String> = have.into_iter().map(|i| paths[i].clone()).collect();
        self.note(&had, max_width, &vec![None; had.len()]);
        let lacking: Vec<String> = lack.iter().map(|&i| paths[i].clone()).collect();
        let files = match max_width {
            Some(w) => self.read_textures(&lacking, w),
            None => self.read_all(&lacking),
        };
        let made: Vec<Thing> = files.into_par_iter().map(make).collect();
        let mut kept = self.digests.1.lock().expect("no thread panics with it");
        for (i, thing) in lack.into_iter().zip(made) {
            kept.keep(keys[i].clone(), thing.clone());
            things[i] = Some(thing);
        }
        things.into_iter().map(|t| t.expect("kept or made")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::FileSink;
    use crate::cdx::FormKey;
    use crate::csg::Builder;
    use crate::generate::{BaseKind, LAND_GRID};
    use crate::job::{self, CellInput, Exterior, JobOutput, Patch, RefInput};
    use crate::nifraw::{Writer, put_u32};
    use crate::options::Options;
    use crate::precombine::RefFacts;
    use crate::scene::Model;

    #[derive(Default, Clone)]
    struct Files(BTreeMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    impl Files {
        fn put(&mut self, path: &str, bytes: &[u8]) {
            self.0.insert(path.to_owned(), bytes.to_vec());
        }
    }

    /// The files a run makes, and those it says are kept.
    #[derive(Default)]
    struct Taken(Mutex<Vec<(String, Vec<u8>)>>, Mutex<Vec<String>>);

    impl FileSink for Taken {
        fn write(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().push((path.to_owned(), bytes.to_vec()));
            Ok(())
        }

        fn kept(&self, path: &str) {
            self.1.lock().unwrap().push(path.to_owned());
        }

        fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
            Ok(self.0.lock().unwrap().iter().find(|(p, _)| p == path).unwrap().1.clone())
        }
    }

    #[test]
    fn what_was_made_before_is_read_all_the_same() {
        let mut files = Files::default();
        files.put("a", b"12");
        let (digests, times) = (Digests::default(), std::sync::atomic::AtomicUsize::new(0));
        let paths = ["a".to_owned(), "none".to_owned()];
        let reads = || {
            let r = Recorder::new(&files, &[], &digests);
            let made = crate::asset::made(&r, &paths, None, |b| {
                times.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                (b.map(|b| b.len()), 1)
            });
            assert_eq!(made.iter().map(|m| **m).collect::<Vec<_>>(), [Some(2), None]);
            r.reads()
        };
        let first = reads();
        assert!(first.iter().any(|r| r.2.is_some()) && first.iter().any(|r| r.2.is_none()));
        assert_eq!(first, reads());
        assert_eq!(times.into_inner(), 2);
    }

    #[test]
    fn what_was_asked_for_last_is_kept() {
        let mut kept = Kept::default();
        let key = |i: usize| (TypeId::of::<usize>(), (i.to_string().as_str().into(), None));
        for i in 0..5 {
            kept.keep(key(i), (Arc::new(i), KEPT / 5));
        }
        assert!(kept.get(&key(0)).is_some());
        kept.keep(key(5), (Arc::new(5usize), KEPT / 5));
        assert!(kept.bytes <= KEPT);
        let left: Vec<usize> = (0..6).filter(|&i| kept.get(&key(i)).is_some()).collect();
        assert_eq!(left, [0, 4, 5]);
    }

    /// Two interiors, 1 and 2, with a reference each, and an exterior cluster around 3.
    fn cells() -> Vec<CellInput> {
        let cell = |form_id: u32, model: &str| {
            let r = RefInput {
                form_id: form_id + 0x100,
                kind: BaseKind::Static,
                model: Model { path: model.into(), ..Default::default() },
                remap: None,
                leaf: None,
                placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 },
                obnd: Some([-64.0, -64.0, 0.0, 64.0, 64.0, 128.0]),
                facts: RefFacts { static_base: true, ..Default::default() },
            };
            CellInput { form_id, plugin: "A.esm".into(), exterior: None, rooms: Vec::new(), whole: false, physics: vec![r.form_id], refs: vec![r], combined: Vec::new(), precombine: false, previs: true }
        };
        let land = Land { form_id: 0x200, heights: vec![0.0; LAND_GRID * LAND_GRID] };
        let exterior = Exterior { worldspace: FormKey { id: 0x3C, plugin: "A.esm".into() }, worldspace_form_id: 0x3C, grid: (0, 0), land: Some(land), default_land: 0.0, threshold: Some(768.0) };
        vec![cell(1, "one.nif"), cell(2, "two.nif"), CellInput { exterior: Some(exterior), ..cell(3, "three.nif") }]
    }

    fn options() -> Options {
        let mut o = Options::default();
        for (name, value) in [("exterior.tome.eyes", "0"), ("interior.tome.eyes", "0"), ("exterior.tome.fine.voxel", "64")] {
            o.set(name, value).unwrap();
        }
        o
    }

    /// An output folder and what a run is given.
    struct Place {
        cells: Vec<CellInput>,
        game: Files,
        options: Options,
        output: Files,
        state: Vec<u8>,
    }

    impl Place {
        /// With one run done.
        fn new() -> Self {
            let mut p = Self { cells: cells(), game: Files::default(), options: options(), output: Files::default(), state: Vec::new() };
            assert_eq!(p.run(), ["1", "2", "3"]);
            p
        }

        fn build(&self, cells: &[CellInput], to: &Taken, previous: &Previous) -> JobOutput {
            let patch = Patch { plugin: "Patch.esp", cells, to, previous: Some(previous), first: &[] };
            job::run(&[patch], &self.game, &self.options, &job::Host::default()).unwrap().remove(0)
        }

        /// The cells whose tomes a run builds.
        fn run(&mut self) -> Vec<String> {
            let (previous, taken) = (Previous { state: &self.state, notes: &[], output: &self.output, same_sources: false }, Taken::default());
            let out: JobOutput = self.build(&self.cells, &taken, &previous);
            let files = taken.0.into_inner().unwrap();
            for (c, id) in out.cells.iter().zip([1, 2, 3]) {
                assert_eq!((c.physics.as_deref(), c.in_tome_of), (Some(&[id + 0x100][..]), (id == 3).then_some(3)));
            }
            let name = |p: &str| p.strip_prefix("vis\\a.esm\\0000000").and_then(|p| p.strip_suffix(".uvd")).map(str::to_owned);
            let mut made: Vec<String> = files.iter().filter_map(|(path, _)| name(path)).collect();
            made.sort();
            assert_eq!(made.len() + out.kept.len(), 3);
            assert!(out.kept.iter().all(|k| !made.contains(&name(k).unwrap())));
            for (path, bytes) in files {
                self.output.put(&path, &bytes);
            }
            self.state = out.state;
            made
        }
    }

    #[test]
    fn what_did_not_change_is_kept() {
        let mut p = Place::new();
        let before = p.output.clone();
        assert!(p.run().is_empty());
        assert!(p.run().is_empty());
        assert_eq!(before.0, p.output.0);
    }

    #[test]
    fn a_change_builds_what_it_reaches() {
        let mut p = Place::new();
        p.cells[0].refs[0].placement.pos[0] = 32.0;
        assert_eq!(p.run(), ["1"]);
        p.cells[1].refs[0].obnd.as_mut().unwrap()[5] = 256.0;
        assert_eq!(p.run(), ["2"]);
        p.cells[1].refs[0].facts.base_flags = 0x80_0000;
        assert_eq!(p.run(), ["2"]);
        p.cells[2].exterior.as_mut().unwrap().land.as_mut().unwrap().heights[7] = 8.0;
        assert_eq!(p.run(), ["3"]);
        p.cells[2].combined.push(0x1234);
        assert_eq!(p.run(), ["3"]);
        p.options.set("interior.tome.fine.cap", "70").unwrap();
        assert_eq!(p.run(), ["1", "2"]);
        // a file that was not there, then another in its place
        p.game.put("meshes\\two.nif", b"not a model");
        assert_eq!(p.run(), ["2"]);
        p.game.put("meshes\\two.nif", b"not one either");
        assert_eq!(p.run(), ["2"]);
        p.game.put("meshes\\nobody asks.nif", b"");
        assert!(p.run().is_empty());
        p.game.0.remove("meshes\\two.nif");
        assert_eq!(p.run(), ["2"]);
    }

    #[test]
    fn a_threshold_builds_the_tome_it_is_in() {
        let mut p = Place::new();
        p.cells[2].exterior.as_mut().unwrap().threshold = Some(2048.0);
        assert_eq!(p.run(), ["3"]);
        assert!(p.run().is_empty());
    }

    #[test]
    fn a_tome_that_is_not_as_it_was_is_built_again() {
        let mut p = Place::new();
        p.output.0.remove("vis\\a.esm\\00000001.uvd").unwrap();
        *p.output.0.get_mut("vis\\a.esm\\00000002.uvd").unwrap().last_mut().unwrap() ^= 1;
        assert_eq!(p.run(), ["1", "2"]);
        assert!(p.run().is_empty());
    }

    #[test]
    fn a_damaged_state_is_none() {
        let mut p = Place::new();
        let whole = p.state.clone();
        let mut turned = whole.clone();
        turned[whole.len() / 2] ^= 1;
        for state in [Vec::new(), b"{}".to_vec(), whole[..whole.len() - 1].to_vec(), whole[..DIGITS].to_vec(), turned] {
            p.state = state;
            assert_eq!(p.run().len(), 3);
        }
        assert!(p.run().is_empty());
    }

    #[test]
    fn tomes_not_asked_for_stay_known() {
        let mut p = Place::new();
        let previous = Previous { state: &p.state, notes: &[], output: &p.output, same_sources: false };
        let part = p.build(&p.cells[..1], &Taken::default(), &previous);
        assert_eq!(part.kept.len(), 1);
        p.state = part.state;
        assert!(p.run().is_empty());
    }

    /// Takes files until it has `most`, and notes.
    struct Stops {
        most: usize,
        files: Mutex<Vec<(String, Vec<u8>)>>,
        notes: Mutex<Vec<u8>>,
    }

    impl FileSink for Stops {
        fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
            let mut files = self.files.lock().unwrap();
            if files.len() == self.most {
                return Err(io::Error::other("stopped"));
            }
            files.push((path.to_owned(), bytes.to_vec()));
            Ok(())
        }

        fn note(&self, bytes: &[u8]) -> io::Result<()> {
            self.notes.lock().unwrap().extend(bytes);
            Ok(())
        }

        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            Ok(self.files.lock().unwrap().iter().find(|(p, _)| p == path).unwrap().1.clone())
        }
    }

    #[test]
    fn a_run_goes_on_from_one_that_did_not_end() {
        let whole = Place::new();
        let mut p = Place { cells: cells(), game: Files::default(), options: options(), output: Files::default(), state: Vec::new() };
        p.options.at_once = 1;
        let mut notes = Vec::new();
        // two that stop, each after one more tome, the second with an end of the first's notes that is cut off
        for left in [3, 2] {
            let to = Stops { most: 1, files: Mutex::default(), notes: Mutex::default() };
            let previous = Previous { state: &[], notes: &notes, output: &p.output, same_sources: false };
            assert_eq!(State::read(&[], &notes).tomes.len(), 3 - left);
            let patch = Patch { plugin: "Patch.esp", cells: &p.cells, to: &to, previous: Some(&previous), first: &[] };
            assert_eq!(job::run(&[patch], &p.game, &p.options, &job::Host::default()).unwrap_err().to_string(), "stopped");
            let (files, new) = (to.files.into_inner().unwrap(), to.notes.into_inner().unwrap());
            files.iter().for_each(|(path, bytes)| p.output.put(path, bytes));
            notes.extend(&new);
            notes.extend(&new[..new.len() / 2]);
        }
        let taken = Taken::default();
        let out = p.build(&p.cells, &taken, &Previous { state: &[], notes: &notes, output: &p.output, same_sources: false });
        assert_eq!((out.kept.len(), &out.kept), (2, &taken.1.into_inner().unwrap()));
        for (path, bytes) in taken.0.into_inner().unwrap() {
            p.output.put(&path, &bytes);
        }
        assert_eq!(p.output.0, whole.output.0);
        p.state = out.state;
        assert!(p.run().is_empty());
    }

    #[test]
    fn notes_after_one_that_is_lost_are_passed_over() {
        let to = Stops { most: 0, files: Mutex::default(), notes: Mutex::default() };
        let run = |paths: [&str; 3]| {
            let notes = Notes::new(&to);
            for path in paths {
                let read = |p: &str| -> Read { (p.into(), None, None) };
                let known = Known { inputs: String::new(), reads: vec![read("all"), read(path)], tome: String::new(), cells: Vec::new() };
                notes.tome(&Built { path: path.into(), known }).unwrap();
            }
        };
        run(["a", "b", "c"]);
        run(["d", "e", "b"]);
        let bytes = to.notes.into_inner().unwrap();
        let tomes = |bytes: &[u8]| {
            let s = State::read(&[], bytes);
            s.tomes.iter().map(|(path, k)| (path.clone(), k.reads.iter().map(|&i| s.reads[i as usize].0.to_string()).collect::<Vec<_>>())).collect::<Vec<_>>()
        };
        let known = |paths: &[&str]| paths.iter().map(|p| (p.to_string(), vec!["all".to_owned(), p.to_string()])).collect::<Vec<_>>();
        assert_eq!(tomes(&bytes), known(&["a", "b", "c", "d", "e"]));
        let second = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').nth(1).unwrap().0;
        let mut damaged = bytes;
        damaged[second + 5] ^= 1;
        assert_eq!(tomes(&damaged), known(&["a", "b", "d", "e"]));
    }

    #[test]
    fn a_build_that_tells_of_itself_is_not_kept() {
        let mut p = Place::new();
        p.options.set("interior.tome.told.limits", "true").unwrap();
        assert_eq!(p.run(), ["1", "2"]);
        assert_eq!(p.run(), ["1", "2"]);
    }

    #[test]
    fn materials_and_their_textures_are_noted() {
        let mut files = Files::default();
        let state = |files: &Files| {
            let digests = Digests::default();
            let r = Recorder::new(files, &[], &digests);
            crate::material::read(&["materials\\a.bgsm".to_owned()], &r);
            r.read_textures(&["textures\\a.dds".to_owned()], 256);
            State::read(&State::default().next(vec![Built::new("a.uvd".into(), "in".into(), r, b"tome", &[])], None), &[])
        };
        let output = Files([("a.uvd".to_owned(), b"tome".to_vec())].into());
        let kept = |s: &State, files: &Files| s.unchanged(&[("a.uvd".into(), Some("in".into()))], &output, false, files, &[], &Digests::default())[0].is_some();
        for (path, bytes) in [("materials\\a.bgsm", b"BGSM"), ("materials\\a.bgsm", b"BGEM"), ("textures\\a.dds", b"DDS ")] {
            let before = state(&files);
            assert!(kept(&before, &files));
            files.put(path, bytes);
            assert!(!kept(&before, &files), "{path}");
        }
    }

    #[test]
    fn geometry_shared_again_is_as_if_built() {
        let desc = 1 << 44 | 5;
        let shape = |v: u8| (vec![v; 20 * 3], [0u16, 1, 2]);
        // files of a cell that share `geometry`, two pieces each, after a block that shares none
        let make = |b: &mut Builder, geometry: &[u8]| -> Vec<Vec<u8>> {
            let file = |two: &[u8]| {
                let mut w = Writer::default();
                w.push("NiNode", vec![7; 5]);
                let mut o = vec![0; 4 + 8 + 8 + 8];
                put_u32(&mut o, two.len() as u32);
                two.iter().for_each(|&v| b.add(desc, &shape(v).0, &shape(v).1).unwrap().iter().for_each(|&v| put_u32(&mut o, v)));
                put_u32(&mut o, 3);
                w.push(SHARED, o);
                w.finish()
            };
            geometry.chunks(2).map(file).collect()
        };
        let (mut first, mut fresh, mut again) = (Builder::new("Patch.esp"), Builder::new("Patch.esp"), Builder::new("Patch.esp"));
        make(&mut first, &[1, 2, 3]);
        let mut files = make(&mut first, &[4, 2, 5, 6]);
        let first = first.finish().unwrap().unwrap().bytes;
        make(&mut fresh, &[9, 5]);
        make(&mut again, &[9, 5]);
        let wanted = make(&mut fresh, &[4, 2, 5, 6]);
        assert_ne!(files, wanted);
        share_again(&mut files, Some(&Csg::parse("Patch - Geometry", &first).unwrap()), &mut again).unwrap();
        assert_eq!(files, wanted);
        assert_eq!(again.finish().unwrap().unwrap().bytes, fresh.finish().unwrap().unwrap().bytes);

        let mut own = Writer::default();
        own.push("BSPackedCombinedGeomDataExtra", Vec::new());
        assert!(share_again(&mut [own.finish()], None, &mut Builder::new("Patch.esp")).is_none());
        assert!(share_again(&mut files, Some(&Csg::parse("Other - Geometry", &first).unwrap()), &mut Builder::new("Patch.esp")).is_none());
    }

    #[test]
    fn meshes_that_did_not_change_are_kept() {
        let mut p = Place::new();
        p.cells.iter_mut().for_each(|c| c.precombine = true);
        let run = |p: &mut Place| {
            let (previous, taken) = (Previous { state: &p.state, notes: &[], output: &p.output, same_sources: false }, Taken::default());
            let out = p.build(&p.cells, &taken, &previous);
            let mut made: Vec<String> = Vec::new();
            for (path, bytes) in taken.0.into_inner().unwrap() {
                p.output.put(&path, &bytes);
                made.extend(path.strip_suffix("_physics.nif").map(|p| p[p.len() - 1..].to_owned()));
            }
            assert!(out.cells.iter().all(|c| c.combined.is_some() && c.apart.len() == 1));
            let (mut kept, mut heard) = (out.kept, taken.1.into_inner().unwrap());
            kept.sort();
            heard.sort();
            assert_eq!(kept, heard);
            p.state = out.state;
            made.sort();
            made
        };
        assert_eq!(run(&mut p), ["1", "2", "3"]);
        assert!(run(&mut p).is_empty());
        p.cells[0].refs[0].facts.scripted = true;
        assert_eq!(run(&mut p), ["1"]);
        p.options.set("interior.join.side", "77").unwrap();
        assert_eq!(run(&mut p), ["1", "2"]);
        p.cells[2].exterior.as_mut().unwrap().land.as_mut().unwrap().heights[7] = -8.0;
        assert_eq!(run(&mut p), ["3"]);
        p.game.put("meshes\\two.nif", b"not a model");
        assert_eq!(run(&mut p), ["2"]);
        p.output.0.iter_mut().find(|(path, _)| path.ends_with("1_physics.nif")).unwrap().1.push(0);
        assert_eq!(run(&mut p), ["1"]);
        // what a run leaves is what one without a previous does
        let kept = p.output.clone();
        p.state.clear();
        assert_eq!(run(&mut p), ["1", "2", "3"]);
        assert_eq!(kept.0, p.output.0);
        p.cells.remove(1);
        assert!(run(&mut p).is_empty());
    }

    #[test]
    fn meshes_for_the_ps4_are_kept_and_change_no_tome() {
        let mut p = Place::new();
        p.cells.iter_mut().for_each(|c| c.precombine = true);
        // the ends of what a run writes
        let run = |p: &mut Place| {
            let (previous, taken) = (Previous { state: &p.state, notes: &[], output: &p.output, same_sources: false }, Taken::default());
            let out = p.build(&p.cells, &taken, &previous);
            p.state = out.state;
            let files = taken.0.into_inner().unwrap();
            files.iter().for_each(|(path, bytes)| p.output.put(path, bytes));
            let mut made: Vec<String> = files.into_iter().map(|f| f.0).filter(|f| !f.ends_with(".cdx")).collect();
            made.sort();
            made
        };
        run(&mut p);
        p.options.set("interior.join.ps4", "true").unwrap();
        let pc = |id: u32| physics_path("A.esm", id);
        let ps4 = |id: u32| format!("{PS4}{}", pc(id));
        assert_eq!(run(&mut p), [pc(1), pc(2), ps4(1), ps4(2)]);
        assert!(run(&mut p).is_empty());
        p.output.0.get_mut(&ps4(2)).unwrap().push(0);
        assert_eq!(run(&mut p), [pc(2), ps4(2)]);
        p.options.set("interior.join.ps4", "false").unwrap();
        assert_eq!(run(&mut p), [pc(1), pc(2)]);
    }

    #[test]
    fn shared_geometry_counts_by_what_it_is_and_not_by_where() {
        let desc = 1 << 44 | 5;
        let shape = |v: u8| vec![v; 20 * 3];
        // a file that shares `geometry`, after `others` in the .csg
        let make = |others: &[u8], geometry: u8| {
            let mut b = Builder::new("Patch.esp");
            others.iter().for_each(|&o| assert!(b.add(desc, &shape(o), &[0, 1, 2]).is_some()));
            let [file, offset] = b.add(desc, &shape(geometry), &[0, 1, 2]).unwrap();
            let mut w = Writer::default();
            let mut o = vec![0; 4 + 8 + 8 + 8];
            [1, file, offset, 3].iter().for_each(|&v| put_u32(&mut o, v));
            w.push("BSPackedCombinedSharedGeomDataExtra", o);
            (w.finish(), b.finish().unwrap().unwrap().bytes)
        };
        let digest = |(nif, csg): &(Vec<u8>, Vec<u8>)| content("a_oc.nif", nif, &[Csg::parse("Patch - Geometry", csg).unwrap()]);
        let (first, moved, other) = (make(&[], 1), make(&[2, 3], 1), make(&[], 4));
        assert_ne!(first.0, moved.0);
        assert_eq!(digest(&first), digest(&moved));
        assert_ne!(digest(&first), digest(&other));
        assert_ne!(digest(&first), content("a_oc.nif", &first.0, &[]));
    }
}
