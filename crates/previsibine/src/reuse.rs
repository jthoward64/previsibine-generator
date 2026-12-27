// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tomes of an earlier run that are what this one would build. Each was recorded with a digest of what it was built from:
//! its cells and settings, and every file its build asked for, found or not.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::asset::AssetSource;
use crate::csg::Csg;
use crate::generate::{Cell, CellPrevis, Land, Reference};
use crate::nifraw::{Nif, Reader};
use crate::previs::{Diagnostics, Settings};
use crate::scene::Placement;

/// What an earlier run left.
pub struct Previous<'a> {
    /// [`crate::job::JobOutput::state`] of the run, or anything else, which is as good as none.
    pub state: &'a [u8],
    /// The files it made, by the paths it gave them.
    pub output: &'a dyn AssetSource,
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
/// nothing.
type Read = (String, Option<u32>, Option<String>);

/// What is known of the tomes a run and those before it left.
#[derive(Default, Serialize, Deserialize)]
pub struct State {
    reads: Vec<Read>,
    /// By path.
    tomes: BTreeMap<String, Known>,
}

#[derive(Serialize, Deserialize)]
struct Known {
    /// [`inputs`] of its build.
    inputs: String,
    /// Indices into [`State::reads`].
    reads: Vec<u32>,
    tome: String,
    /// What its records say: each cell and the references culled one by one.
    cells: Vec<(u32, Vec<u32>)>,
}

/// A tome just built, to be known by the next run.
pub struct Built {
    pub path: String,
    pub inputs: String,
    reads: Vec<Read>,
    tome: String,
    cells: Vec<(u32, Vec<u32>)>,
}

impl Built {
    pub fn new(path: String, inputs: String, from: Recorder, tome: &[u8], cells: &[CellPrevis]) -> Self {
        let reads = from.reads.into_inner().expect("no thread panics with it");
        Self {
            path,
            inputs,
            reads: reads.into_iter().map(|((path, width), digest)| (path, width, digest)).collect(),
            tome: Digest::of(tome),
            cells: cells.iter().map(|c| (c.cell, c.refs.clone())).collect(),
        }
    }
}

impl State {
    /// Of the bytes [`Self::next`] gave; nothing when they are not whole or another build of the generator made them.
    pub fn read(bytes: &[u8]) -> Self {
        bytes
            .split_at_checked(DIGITS)
            .filter(|(sum, body)| *sum == seal(body).as_bytes())
            .and_then(|(_, body)| serde_json::from_slice(body).ok())
            .unwrap_or_default()
    }

    /// What this run would build again, by its [`inputs`] and path, that `output` still has: what the records say of
    /// each such tome. `src` and `csgs` as for [`Recorder`].
    pub fn unchanged(&self, wanted: &[(String, Option<String>)], output: &dyn AssetSource, src: &dyn AssetSource, csgs: &[Csg]) -> Vec<Option<Vec<CellPrevis>>> {
        let likely: Vec<Option<&Known>> =
            wanted.iter().map(|(path, inputs)| self.tomes.get(path).filter(|k| Some(&k.inputs) == inputs.as_ref())).collect();
        let mut asked: Vec<u32> = likely.iter().flatten().flat_map(|k| &k.reads).copied().collect();
        asked.sort_unstable();
        asked.dedup();
        let mut by_width: BTreeMap<Option<u32>, Vec<u32>> = BTreeMap::new();
        for i in asked {
            if let Some((_, width, _)) = self.reads.get(i as usize) {
                by_width.entry(*width).or_default().push(i);
            }
        }
        let mut same = vec![false; self.reads.len()];
        for (width, all) in by_width {
            for some in all.chunks(BATCH) {
                let paths: Vec<String> = some.iter().map(|&i| self.reads[i as usize].0.clone()).collect();
                let files = match width {
                    Some(w) => src.read_textures(&paths, w),
                    None => src.read_all(&paths),
                };
                let now: Vec<Option<String>> = paths.par_iter().zip(&files).map(|(p, b)| Some(content(p, b.as_deref()?, csgs))).collect();
                for (&i, now) in some.iter().zip(now) {
                    same[i as usize] = self.reads[i as usize].2 == now;
                }
            }
        }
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

    /// The state to give the next run: this one with `built` in place of what it had at their paths.
    pub fn next(self, built: Vec<Built>) -> Vec<u8> {
        let (mut reads, mut at): (Vec<Read>, HashMap<Read, u32>) = Default::default();
        let mut index = |r: Read| {
            *at.entry(r).or_insert_with_key(|r| {
                reads.push(r.clone());
                reads.len() as u32 - 1
            })
        };
        let mut tomes = BTreeMap::new();
        for (path, k) in self.tomes {
            if built.iter().all(|b| b.path != path) {
                let of = k.reads.iter().filter_map(|&i| self.reads.get(i as usize)).cloned().map(&mut index).collect();
                tomes.insert(path, Known { reads: of, ..k });
            }
        }
        for b in built {
            tomes.insert(b.path, Known { inputs: b.inputs, reads: b.reads.into_iter().map(&mut index).collect(), tome: b.tome, cells: b.cells });
        }
        let body = serde_json::to_vec(&State { reads, tomes }).expect("plain data");
        [seal(&body).into_bytes(), body].concat()
    }
}

/// Ties a state's bytes to the build of the generator that wrote them.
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
        if nif.types[usize::from(*kind)] != "BSPackedCombinedSharedGeomDataExtra" {
            block.hash(&mut d);
            continue;
        }
        let mut r = Reader::new(block);
        // name, descriptor, counts, leaf
        r.bytes(4 + 8 + 8 + if nif.bs_version >= 0x80 { 8 } else { 0 }).ok()?;
        let n = r.u32().ok()?;
        block[..r.at].hash(&mut d);
        for _ in 0..n {
            let (file, offset) = (r.u32().ok()?, r.u32().ok()?);
            let geometry = csgs.iter().find(|c| c.file == file).map(|c| c.geometry(offset).ok());
            geometry.map(|g| g.map(|g| (bits(g.positions.as_flattened()), g.indices))).hash(&mut d);
        }
        block[r.at..].hash(&mut d);
    }
    Some(d.text())
}

/// The files of `src`, with a record of which were asked for. `csgs` hold the geometry its combined meshes share.
pub struct Recorder<'a> {
    src: &'a dyn AssetSource,
    csgs: &'a [Csg<'a>],
    reads: Mutex<BTreeMap<(String, Option<u32>), Option<String>>>,
}

impl<'a> Recorder<'a> {
    pub fn new(src: &'a dyn AssetSource, csgs: &'a [Csg<'a>]) -> Self {
        Self { src, csgs, reads: Mutex::default() }
    }

    fn note(&self, paths: &[String], width: Option<u32>, files: &[Option<Vec<u8>>]) {
        let digests: Vec<Option<String>> = paths.par_iter().zip(files).map(|(p, b)| Some(content(p, b.as_deref()?, self.csgs))).collect();
        let mut reads = self.reads.lock().expect("no thread panics with it");
        for (p, digest) in paths.iter().zip(digests) {
            let was = reads.entry((p.clone(), width)).or_insert_with(|| digest.clone());
            if *was != digest {
                // it changed under the build: no digest at all, so the tome is not kept
                *was = Some(String::new());
            }
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset::FileSink;
    use crate::cdx::FormKey;
    use crate::csg::Builder;
    use crate::generate::{BaseKind, LAND_GRID};
    use crate::job::{self, CellInput, Exterior, JobOutput, RefInput};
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

    /// The files a run makes.
    #[derive(Default)]
    struct Taken(Mutex<Vec<(String, Vec<u8>)>>);

    impl FileSink for Taken {
        fn write(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
            self.0.lock().unwrap().push((path.to_owned(), bytes.to_vec()));
            Ok(())
        }

        fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
            Ok(self.0.lock().unwrap().iter().find(|(p, _)| p == path).unwrap().1.clone())
        }
    }

    /// Two interiors, 1 and 2, with a reference each, and an exterior cluster around 3.
    fn cells() -> Vec<CellInput> {
        let cell = |form_id: u32, model: &str| {
            let r = RefInput {
                form_id: form_id + 0x100,
                kind: BaseKind::Static,
                model: Model { path: model.to_owned(), swap: None },
                remap: None,
                leaf: None,
                placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 },
                obnd: Some([-64.0, -64.0, 0.0, 64.0, 64.0, 128.0]),
                facts: RefFacts { static_base: true, ..Default::default() },
            };
            CellInput { form_id, plugin: "A.esm".into(), exterior: None, rooms: Vec::new(), physics: vec![r.form_id], refs: vec![r], combined: Vec::new(), precombine: false, previs: true }
        };
        let land = Land { form_id: 0x200, heights: vec![0.0; LAND_GRID * LAND_GRID] };
        let exterior = Exterior { worldspace: FormKey { id: 0x3C, plugin: "A.esm".into() }, grid: (0, 0), land: Some(land), default_land: 0.0 };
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

        /// The cells whose tomes a run builds.
        fn run(&mut self) -> Vec<String> {
            let (previous, taken) = (Previous { state: &self.state, output: &self.output }, Taken::default());
            let out: JobOutput = job::run("Patch.esp", &self.cells, &self.game, &taken, &self.options, Some(&previous)).unwrap();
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
        let previous = Previous { state: &p.state, output: &p.output };
        let part = job::run("Patch.esp", &p.cells[..1], &p.game, &Taken::default(), &p.options, Some(&previous)).unwrap();
        assert_eq!(part.kept.len(), 1);
        p.state = part.state;
        assert!(p.run().is_empty());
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
            let r = Recorder::new(files, &[]);
            crate::material::read(&["materials\\a.bgsm".to_owned()], &r);
            r.read_textures(&["textures\\a.dds".to_owned()], 256);
            State::read(&State::default().next(vec![Built::new("a.uvd".into(), "in".into(), r, b"tome", &[])]))
        };
        let output = Files([("a.uvd".to_owned(), b"tome".to_vec())].into());
        let kept = |s: &State, files: &Files| s.unchanged(&[("a.uvd".into(), Some("in".into()))], &output, files, &[])[0].is_some();
        for (path, bytes) in [("materials\\a.bgsm", b"BGSM"), ("materials\\a.bgsm", b"BGEM"), ("textures\\a.dds", b"DDS ")] {
            let before = state(&files);
            assert!(kept(&before, &files));
            files.put(path, bytes);
            assert!(!kept(&before, &files), "{path}");
        }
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
