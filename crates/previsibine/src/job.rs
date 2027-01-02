// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One run for one plugin over a set of cells: their combined meshes, the tomes of the interiors and exterior clusters
//! they touch, and the plugin's shared geometry and index.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use rayon::prelude::*;

use crate::asset::{AssetSource, FileSink, Lent, PassedOver, Trouble};
use crate::at_once;
use crate::failure::Failure;
use crate::cdx::{self, FormKey, Location};
use crate::csg::{self, Csg};
use crate::generate::{self, BaseKind, CellPrevis, Land, Reference};
use crate::gpu::Gpu;
use crate::keys::{Marker, Place, Rooms};
use crate::options::Options;
use crate::precombine::{self, Apart, Placed, RefFacts, uncombined};
use crate::previs::Settings;
use crate::reuse::{self, AllMeshes, Built, Digests, Meshes, Notes, Previous, Recorder, State};
use crate::scene::{Model, Placement};

/// Form ids from here on are of forms the written plugin has no number for, by their low 24 bits.
pub const UNNAMED: u32 = 0xFF00_0000;

/// Ids from here on are a tome's own, of combined shapes.
const SHAPES: u32 = 0xFD00_0000;

/// A placed reference of a cell, as the load order has it.
pub struct RefInput {
    pub form_id: u32,
    pub kind: BaseKind,
    pub model: Model,
    /// The base model's colour remapping index.
    pub remap: Option<f32>,
    /// A static's leaf amplitude and frequency, 1 and 1 when its record has none; None for a static collection.
    pub leaf: Option<[f32; 2]>,
    pub placement: Placement,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: Option<[f32; 6]>,
    pub facts: RefFacts,
}

/// Where an exterior cell is.
pub struct Exterior {
    pub worldspace: FormKey,
    /// The worldspace's form id as the plugin's records have it, like [`CellInput::form_id`].
    pub worldspace_form_id: u32,
    pub grid: (i32, i32),
    pub land: Option<Land>,
    /// The worldspace's default land height, the floor of a cell without terrain.
    pub default_land: f32,
    /// The occlusion threshold the game asks with while the player is in it, if known: [`generate::THRESHOLD`] or what its
    /// regions raise that to.
    pub threshold: Option<f32>,
}

/// A cell, to build or only to read for the tome of a cluster it is in or beside.
pub struct CellInput {
    pub form_id: u32,
    /// File name of the plugin the cell's form id belongs to.
    pub plugin: String,
    pub exterior: Option<Exterior>,
    /// Room and portal markers of an interior.
    pub rooms: Vec<Marker>,
    /// Whether the combined meshes of an interior hang on the cell itself, as the game does with the keys 0 and 0x80000000 alone. While
    /// the cell has no previs, others cast no shadow in the light of the sun and of spot lights. Its rooms hide nothing of them then.
    pub whole: bool,
    pub refs: Vec<RefInput>,
    /// Its XPRI as the load order has it.
    pub physics: Vec<u32>,
    /// Its XCRI keys as the load order has it, for a cell whose combined meshes are kept.
    pub combined: Vec<u32>,
    /// Whether its combined meshes are built again. The tome it had no longer fits them, so it is to be built again too or its
    /// record to say it has none.
    pub precombine: bool,
    /// Whether its tome is built again: an exterior's is its cluster's.
    pub previs: bool,
}

/// What a built cell's record has to say.
#[derive(Debug, Default)]
pub struct CellOutput {
    pub form_id: u32,
    /// XCRI: its combined meshes in order, each with its references; None when they are kept.
    pub combined: Option<Vec<(u32, Vec<u32>)>>,
    /// References left out of its combined meshes, and why.
    pub apart: Vec<Apart>,
    /// XPRI: what its tome culls one by one; None when it has no tome of this run or the last.
    pub physics: Option<Vec<u32>>,
    /// RVIS: the centre of an exterior's cluster, whose tome it is in.
    pub in_tome_of: Option<u32>,
}

/// What a run has to say beside its files.
#[derive(Debug, Default)]
pub struct JobOutput {
    pub cells: Vec<CellOutput>,
    /// Files of the previous output that are what this run would build: tomes, combined meshes and their shared geometry. They
    /// are not given to the sink.
    pub kept: Vec<String>,
    /// For the next run's [`Previous`].
    pub state: Vec<u8>,
    /// Tomes left to a later run.
    pub left: Vec<Left>,
}

/// A tome a run did not build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Left {
    /// The cell it is named after.
    pub cell: u32,
    pub why: LeftWhy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftWhy {
    /// [`Host::later`] said so.
    Asked,
    /// There was no room for it beside [`Host::gpu_spare`].
    GpuMemory,
}

/// Cells around a cluster whose geometry its tome is built and checked with, all of it on the GPU at once.
const AROUND: i32 = 1;

/// A tome to build: of an interior, or of the exterior cluster around the cell at `centre`.
struct Tome {
    /// The cell it is named after.
    of: usize,
    centre: Option<(i32, i32)>,
    /// The cells it is built from.
    cells: Vec<usize>,
}

/// Memory to combine a cell with: the largest of the game took under 60 MB.
const COMBINING: u64 = 256 << 20;

/// Memory all tomes under way may take for each of [`most`]: more of the large ones at once take more and are no sooner done.
const EACH: u64 = 800 << 20;

/// GPU memory the first tome takes besides, which is then there for all: it is given out in blocks that tomes share.
const POOL: u64 = 1500 << 20;

/// Memory a tome from `cells` may take, the system's and the GPU's: over what each of 43 clusters and 46 interiors took, a spread of
/// the game's and the largest, by how many references they have, or in an interior the space those are in. The GPU's is over what
/// each more of 12 clusters and 14 interiors took beside others like it.
fn tome_needs<'a>(cells: impl Iterator<Item = &'a CellInput>, exterior: bool) -> [u64; 2] {
    let (mut lo, mut hi, mut refs) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], 0);
    for r in cells.flat_map(|c| &c.refs) {
        refs += 1;
        for (k, v) in r.placement.pos.into_iter().enumerate() {
            (lo[k], hi[k]) = (lo[k].min(v), hi[k].max(v));
        }
    }
    let side = |k: usize| f64::from((hi[k] - lo[k]).max(0.0) + 512.0);
    let refs = f64::from(refs).sqrt();
    let megabytes = if exterior { [5.5 * refs + 320.0, 10.0 * refs + 750.0] } else { [0.0009 * (side(0) * side(1) * side(2)).sqrt() + 120.0, 12.0 * refs + 400.0] };
    megabytes.map(|m| (m as u64) << 20)
}

/// Most cells combined at once, which only the CPU does.
fn combined_at_once(options: &Options) -> usize {
    if options.at_once > 0 { options.at_once } else { rayon::current_num_threads() }
}

/// Most tomes at once.
fn most(options: &Options) -> usize {
    if options.at_once > 0 { options.at_once } else { rayon::current_num_threads().div_ceil(2) }
}

/// The combined meshes of a run.
struct Made {
    /// Of each cell asked for.
    cells: Vec<CellMeshes>,
    written: Vec<String>,
    /// Files of the previous output that stay as they are.
    kept: Vec<String>,
    /// Whether the previous state has all of them by the same records, so that where sources are the same they are too.
    all_known: bool,
}

/// Key and references of each mesh of a cell, and what is in none.
struct CellMeshes {
    meshes: Vec<(u32, Vec<u32>)>,
    apart: Vec<Apart>,
}

/// A plugin to write, and the cells to build for it. Form ids are by a numbering of its own.
pub struct Patch<'a> {
    pub plugin: &'a str,
    pub cells: &'a [CellInput],
    /// Takes its files.
    pub to: &'a dyn FileSink,
    /// What an earlier run left of it.
    pub previous: Option<&'a Previous<'a>>,
    /// Form ids of cells whose tomes are built before all others, in this order: of an exterior cluster its centre's.
    pub first: &'a [u32],
}

/// What a run asks of the program it is in besides files.
#[derive(Default)]
pub struct Host<'a> {
    /// File names of plugins that are loaded. Combined meshes that are only read can have the shared geometry of any of them.
    pub plugins: &'a [&'a str],
    /// Paths of other files of shared geometry, `.csg` or `.psg`, that such meshes can name.
    pub geometry: &'a [&'a str],
    /// Called before each cell and tome, from many threads. May wait; false ends the run.
    pub go_on: Option<&'a (dyn Fn() -> bool + Sync)>,
    /// Asked with the index of a patch and the form id of the cell a tome is named after, before it is built and again each time
    /// that is put off: whether to leave it to a later run. Tomes that are kept are not asked for.
    pub later: Option<&'a (dyn Fn(usize, u32) -> bool + Sync)>,
    /// Bytes of GPU memory to leave to other programs. With any, tomes there is no room for beside them are left to a later run too.
    pub gpu_spare: u64,
    /// The GPU to check tomes with, by its place in [`Gpu::adapters`] from 1; 0 for the one [`Gpu::new`] takes.
    pub gpu: usize,
    /// Told once of each file the run goes on without, from many threads. Only what the run builds is looked at, not what it
    /// keeps from earlier ones.
    pub warn_file: Option<&'a WarnFile<'a>>,
    /// As [`Self::warn_file`], once for each cell and file, with the index of the patch and the form id of the cell.
    pub warn_cell: Option<&'a WarnCell<'a>>,
    /// Told how far the run is, one call at a time: each stage first with none done, then as its cells or tomes are finished,
    /// kept or left.
    pub progress: Option<&'a ProgressFn<'a>>,
}

impl Host<'_> {
    fn go_on(&self) -> io::Result<()> {
        self.go_on.is_none_or(|go_on| go_on()).then_some(()).ok_or_else(|| Failure::Stopped.error("stopped by the host"))
    }
}

/// Takes what is wrong and with which file.
pub type WarnFile<'a> = dyn Fn(Trouble, &str) + Sync + 'a;

/// Takes what is wrong, the index of a patch, the form id of its cell and the file.
pub type WarnCell<'a> = dyn Fn(Trouble, usize, u32, &str) + Sync + 'a;

/// What a run works through, one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Cells whose meshes are combined.
    Cells,
    Tomes,
}

/// Takes a stage, how many of it are done and how many there are.
pub type ProgressFn<'a> = dyn Fn(Stage, usize, usize) + Sync + 'a;

/// A stage under way.
struct Count<'a> {
    host: &'a Host<'a>,
    stage: Stage,
    total: usize,
    done: Mutex<usize>,
}

impl<'a> Count<'a> {
    fn new(host: &'a Host<'a>, stage: Stage, total: usize) -> Self {
        if let Some(tell) = host.progress {
            tell(stage, 0, total);
        }
        Self { host, stage, total, done: Mutex::default() }
    }

    fn add(&self, n: usize) {
        if let Some(tell) = self.host.progress
            && n > 0
        {
            // held over the call, so that none tells of fewer after one that told of more
            let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            *done += n;
            tell(self.stage, *done, self.total);
        }
    }
}

/// What the host has been told of.
#[derive(Default)]
struct Warned {
    files: Mutex<HashSet<(String, Trouble)>>,
    cells: Mutex<HashSet<(usize, u32, String, Trouble)>>,
}

impl Warned {
    fn file(&self, host: &Host, PassedOver { path, why }: &PassedOver) {
        if let Some(warn) = host.warn_file
            && self.files.lock().unwrap_or_else(PoisonError::into_inner).insert((path.clone(), *why))
        {
            warn(*why, path);
        }
    }

    fn cell(&self, host: &Host, patch: usize, cell: u32, of: &PassedOver) {
        self.file(host, of);
        if let Some(warn) = host.warn_cell
            && self.cells.lock().unwrap_or_else(PoisonError::into_inner).insert((patch, cell, of.path.clone(), of.why))
        {
            warn(of.why, patch, cell, &of.path);
        }
    }
}

/// What a run knows of a [`Patch`] on the way.
struct Part<'a> {
    tomes: Vec<Tome>,
    notes: Notes<'a>,
    out: JobOutput,
    /// Of each of its cells to build, its index in `out`.
    at: HashMap<u32, usize>,
    state: State,
    /// Whether all its tomes read is as `state` has it.
    same_sources: bool,
    combined_now: Option<AllMeshes>,
    /// XPRI and XCRI keys of each cell, with the combined meshes of the run.
    physics: Vec<Vec<u32>>,
    combined: Vec<Vec<u32>>,
}

/// Builds what the cells of `patches` ask for, as files of each, given to it once they are finished. All combined meshes
/// are built before any tome. An exterior cluster is read from the cells its patch has in it and the ring around it, so all 25 have
/// to be given, its centre cell included. A cell is built for one patch; another that has it to read reads what this run combines,
/// and has to have the same references of it in the same order. Tomes and combined meshes of an earlier run that would come out the
/// same are not made again.
pub fn run(patches: &[Patch], src: &dyn AssetSource, options: &Options, host: &Host) -> io::Result<Vec<JobOutput>> {
    let tomes = patches.iter().map(|p| tomes(p.cells)).collect::<io::Result<Vec<_>>>()?;
    let digests = Digests::default();
    let warned = Warned::default();
    let cells_done = Count::new(host, Stage::Cells, patches.iter().map(|p| p.cells.iter().filter(|c| c.precombine).count()).sum());
    let mut own = Vec::with_capacity(patches.len());
    let mut parts = Vec::with_capacity(patches.len());
    for (n, (Patch { plugin, cells, to, previous, .. }, tomes)) in patches.iter().zip(tomes).enumerate() {
        let mut out = JobOutput {
            cells: cells.iter().filter(|c| c.precombine || c.previs).map(|c| CellOutput { form_id: c.form_id, ..Default::default() }).collect(),
            ..Default::default()
        };
        let at: HashMap<u32, usize> = out.cells.iter().enumerate().map(|(i, c)| (c.form_id, i)).collect();
        let combining: Vec<usize> = (0..cells.len()).filter(|&i| cells[i].precombine).collect();
        let state = previous.map(|p| State::read(p.state, p.notes)).unwrap_or_default();
        let output = previous.map(|p| p.output);
        let (all, combined_now) = meshes(plugin, cells, &combining, src, *to, options, host, (&state, previous.as_deref(), &digests, n, &warned, &cells_done))?;
        let notes = Notes::new(*to);
        combined_now.iter().try_for_each(|c| notes.meshes(c))?;
        let mut physics: Vec<Vec<u32>> = cells.iter().map(|c| c.physics.clone()).collect();
        let mut combined: Vec<Vec<u32>> = cells.iter().map(|c| c.combined.clone()).collect();
        for (&i, m) in combining.iter().zip(all.cells) {
            physics[i] = uncombined(m.meshes.iter().flat_map(|(_, refs)| refs), &cells[i].physics);
            combined[i] = m.meshes.iter().map(|(key, _)| *key).collect();
            let o = &mut out.cells[at[&cells[i].form_id]];
            o.combined = Some(m.meshes);
            o.apart = m.apart;
        }
        own.push(Own { written: all.written, kept: all.kept.clone(), to: *to, output });
        out.kept = all.kept;
        let same_sources = all.all_known && previous.is_some_and(|p| p.same_sources);
        parts.push(Part { tomes, notes, out, at, state, same_sources, combined_now, physics, combined });
    }
    for (p, i, physics, combined) in elsewhere(patches, &parts)? {
        parts[p].physics[i] = physics;
        parts[p].combined[i] = combined;
    }
    for (c, physics) in patches.iter().zip(&parts).flat_map(|(patch, part)| patch.cells.iter().zip(&part.physics)) {
        numbered(c, physics)?;
    }
    let files = Overlay::new(own, src);
    let geometry = geometry_files(patches, host, &files);
    files.whole()?;
    for path in host.geometry.iter().map(|p| normal(p)) {
        if files.lend(&path).is_none() {
            warned.file(host, &PassedOver { path, why: Trouble::Missing });
        }
    }
    let csgs = geometry.iter().map(|(stem, bytes)| Csg::parse(stem, (**bytes).as_ref())).collect::<io::Result<Vec<_>>>()?;

    let references = |p: usize, t: &Tome| t.cells.iter().map(|&i| patches[p].cells[i].refs.iter().map(reference).collect()).collect::<Vec<Vec<Reference>>>();
    let settings = |p: usize, t: &Tome| {
        let place = if t.centre.is_some() { &options.exterior } else { &options.interior };
        asked_at(&place.tome, t.cells.iter().map(|&i| &patches[p].cells[i]))
    };
    let region = |t: &Tome| t.centre.map(generate::cluster_region);
    let all: Vec<(usize, usize)> = parts.iter().enumerate().flat_map(|(p, part)| (0..part.tomes.len()).map(move |n| (p, n))).collect();
    let asked: Vec<(String, Option<String>)> = all
        .par_iter()
        .map(|&(p, n)| {
            let (part, cells, t) = (&parts[p], patches[p].cells, &parts[p].tomes[n]);
            (generate::tome_path(&cells[t.of].plugin, cells[t.of].form_id), reuse::inputs(&read(t, &references(p, t), cells, &part.physics, &part.combined), region(t), &settings(p, t)))
        })
        .collect();
    let mut records: Vec<Option<Vec<CellPrevis>>> = Vec::with_capacity(all.len());
    for (patch, part) in patches.iter().zip(&mut parts) {
        let asked = &asked[records.len()..][..part.tomes.len()];
        let known = patch.previous.map_or_else(|| asked.iter().map(|_| None).collect(), |p| part.state.unchanged(asked, p.output, part.same_sources, &files, &csgs, &digests));
        for ((path, _), _) in asked.iter().zip(&known).filter(|(_, r)| r.is_some()) {
            patch.to.kept(path);
            part.out.kept.push(path.clone());
        }
        records.extend(known);
    }

    let tomes_done = Count::new(host, Stage::Tomes, all.len());
    tomes_done.add(records.iter().flatten().count());
    let named_after = |n: usize| {
        let (p, of) = all[n];
        patches[p].cells[parts[p].tomes[of].of].form_id
    };
    let later = |n: usize| host.later.is_some_and(|later| later(all[n].0, named_after(n)));
    let needs: Vec<[u64; 2]> = all
        .par_iter()
        .map(|&(p, n)| {
            let t = &parts[p].tomes[n];
            tome_needs(t.cells.iter().map(|&i| &patches[p].cells[i]), t.centre.is_some())
        })
        .collect();
    let ranks: Vec<HashMap<u32, usize>> = patches.iter().map(|p| p.first.iter().enumerate().map(|(rank, &id)| (id, rank)).collect()).collect();
    // after those asked for first the largest, so none is left to run alone at the end
    let mut order: Vec<usize> = (0..all.len()).filter(|&n| records[n].is_none()).collect();
    order.sort_by_key(|&n| (ranks[all[n].0].get(&named_after(n)).copied().unwrap_or(usize::MAX), Reverse(needs[n])));
    // a run that leaves all to later ones needs no GPU
    let mut left: Vec<(usize, LeftWhy)> = order.drain(..order.iter().take_while(|&&n| later(n)).count()).map(|n| (n, LeftWhy::Asked)).collect();
    tomes_done.add(left.len());
    let gpu = if order.is_empty() { None } else { gpu(options, host.gpu)? };
    // of the GPU's not all: others use it, and it is given out in blocks
    let free = || [at_once::free_memory().map(|f| f.min(most(options) as u64 * EACH)), gpu.as_ref().and_then(|g| g.free_memory()).map(|f| (f / 6 * 5).saturating_sub(host.gpu_spare))];
    let has_pool = AtomicBool::new(false);
    let need = |n: usize| {
        let [system, own] = needs[order[n]];
        [system, if n == 0 { own + POOL } else { own }]
    };
    let made = at_once::run(order.len(), most(options), free, need, |n| {
        host.go_on()?;
        if later(order[n]) {
            tomes_done.add(1);
            return Ok(Err(LeftWhy::Asked));
        }
        if host.gpu_spare > 0
            && let Some(free) = gpu.as_ref().and_then(|g| g.free_memory())
            && free < needs[order[n]][1] + if has_pool.load(Relaxed) { 0 } else { POOL } + host.gpu_spare
        {
            tomes_done.add(1);
            return Ok(Err(LeftWhy::GpuMemory));
        }
        let (p, of) = all[order[n]];
        let (part, t, (path, inputs)) = (&parts[p], &parts[p].tomes[of], &asked[order[n]]);
        let read_by_it = Recorder::new(&files, &csgs, &digests);
        let refs = references(p, t);
        let cells = read(t, &refs, patches[p].cells, &part.physics, &part.combined);
        let gpu = gpu.as_ref().map(|g| g.tome());
        let o = generate::tome(&cells, region(t), &read_by_it, &csgs, &settings(p, t), None, gpu.as_ref())?;
        has_pool.store(true, Relaxed);
        files.whole()?;
        o.passed_over.iter().for_each(|(cell, of)| warned.cell(host, p, *cell, of));
        named(path, o.spec.targets.iter().map(|t| t.id))?;
        patches[p].to.write(path, &o.tome)?;
        let built = inputs.clone().map(|inputs| Built::new(path.clone(), inputs, read_by_it, &o.tome, &o.cells));
        built.iter().try_for_each(|b| part.notes.tome(b))?;
        tomes_done.add(1);
        Ok(Ok((built, o.cells)))
    })?;
    let mut built: Vec<Vec<Built>> = parts.iter().map(|_| Vec::new()).collect();
    for (&n, made) in order.iter().zip(made) {
        match made {
            Ok((b, cells)) => {
                built[all[n].0].extend(b);
                records[n] = Some(cells);
            }
            Err(why) => left.push((n, why)),
        }
    }
    // in the order of the patches and their tomes, not that of building
    left.sort_unstable_by_key(|&(n, _)| n);
    let mut left_of: Vec<Vec<Left>> = parts.iter().map(|_| Vec::new()).collect();
    for (n, why) in left {
        left_of[all[n].0].push(Left { cell: named_after(n), why });
    }
    let mut records = records.into_iter();
    parts
        .into_iter()
        .zip(patches)
        .zip(built)
        .zip(left_of)
        .map(|(((Part { tomes, mut out, at, state, combined_now, .. }, Patch { plugin, cells, to, .. }), built), left)| {
            out.left = left;
            for (t, records) in tomes.iter().zip(records.by_ref()) {
                take(&mut out.cells, &at, records.unwrap_or_default(), t.centre.map(|_| cells[t.of].form_id));
            }
            out.state = state.next(built, combined_now);
            for c in &out.cells {
                let combined = c.combined.iter().flatten().flat_map(|(_, refs)| refs);
                named(&format!("cell {:08X}", c.form_id), combined.chain(c.physics.iter().flatten()).copied().chain([c.form_id]).chain(c.in_tome_of))?;
            }
            let entries: Vec<cdx::Entry> = cells.iter().filter(|c| at.contains_key(&c.form_id)).map(|c| entry(c, cells, &out.cells[at[&c.form_id]])).collect();
            let stem = plugin.rsplit_once('.').map_or(*plugin, |(stem, _)| stem);
            to.write(&format!("{stem}.cdx"), &cdx::encode(&entries))?;
            Ok(out)
        })
        .collect()
}

/// `s` for the tome of `cells`, by the highest threshold of them: no eye in them then walks farther than was chosen. Where
/// one is not known, [`Settings::coarse_units`] could be exceeded many times over and is left out.
fn asked_at<'a>(s: &Settings, cells: impl Iterator<Item = &'a CellInput>) -> Settings {
    let of: Option<Vec<f32>> = cells.filter_map(|c| c.exterior.as_ref()).map(|e| e.threshold).collect();
    match of {
        Some(of) => Settings { threshold: of.into_iter().fold(s.threshold, f32::max), ..s.clone() },
        None => Settings { coarse_units: 0.0, ..s.clone() },
    }
}

/// The tomes `cells` ask for.
fn tomes(cells: &[CellInput]) -> io::Result<Vec<Tome>> {
    let interiors = cells.iter().enumerate().filter(|(_, c)| c.previs && c.exterior.is_none()).map(|(i, _)| Tome { of: i, centre: None, cells: vec![i] });
    let exteriors = clusters(cells)?.into_iter().map(|(centre, middle)| Tome {
        of: middle,
        centre: Some(centre),
        cells: (0..cells.len()).filter(|&i| near(&cells[i], &cells[middle], centre, 1 + AROUND)).collect(),
    });
    Ok(interiors.chain(exteriors).collect())
}

/// The patch and index of a cell, its XPRI and its XCRI keys.
type Combined = (usize, usize, Vec<u32>, Vec<u32>);

/// Those of the cells that one patch only reads and another combines.
fn elsewhere(patches: &[Patch], parts: &[Part]) -> io::Result<Vec<Combined>> {
    let every = || patches.iter().enumerate().flat_map(|(p, patch)| patch.cells.iter().enumerate().map(move |(i, c)| (p, i, c)));
    let of: HashMap<FormKey, (usize, usize)> = every().filter(|(.., c)| c.precombine).map(|(p, i, c)| (key(c), (p, i))).collect();
    let invalid = |c: &CellInput, why| Failure::Input.error(format!("cell {:06X}:{} {why}", c.form_id & 0xFF_FFFF, c.plugin));
    let mut out = Vec::new();
    for (p, i, c) in every() {
        let Some(&(q, j)) = of.get(&key(c)).filter(|&&at| at != (p, i)) else { continue };
        let theirs = &patches[q].cells[j];
        if c.precombine || c.previs {
            return Err(invalid(c, "is built for two patches"));
        }
        if !c.refs.iter().map(|r| r.form_id & 0xFF_FFFF).eq(theirs.refs.iter().map(|r| r.form_id & 0xFF_FFFF)) {
            return Err(invalid(c, "has other references in another patch"));
        }
        let made = parts[q].out.cells[parts[q].at[&theirs.form_id]].combined.iter().flatten();
        let made: HashSet<u32> = made.flat_map(|(_, refs)| refs).copied().collect();
        let taken: Vec<u32> = c.refs.iter().zip(&theirs.refs).filter(|(_, r)| made.contains(&r.form_id)).map(|(r, _)| r.form_id).collect();
        out.push((p, i, uncombined(taken.iter(), &c.physics), parts[q].combined[j].clone()));
    }
    Ok(out)
}

/// Fails when `what` would have a form id its plugin has no number for.
fn named(what: &str, mut ids: impl Iterator<Item = u32>) -> io::Result<()> {
    ids.find(|&id| id >= UNNAMED).map_or(Ok(()), |id| Err(Failure::Input.error(format!("{what} would name {:06X} of a plugin that is not a master", id & 0xFF_FFFF))))
}

/// Fails when a tome with `c` in it would take one of its references or its land for a shape, which have the ids from [`SHAPES`] on.
fn numbered(c: &CellInput, physics: &[u32]) -> io::Result<()> {
    let land = c.exterior.as_ref().and_then(|e| e.land.as_ref()).map(|l| l.form_id);
    let taken = physics.iter().copied().chain(land).find(|id| (SHAPES..UNNAMED).contains(id));
    taken.map_or(Ok(()), |id| Err(Failure::Input.error(format!("cell {:08X}: a tome cannot tell {id:08X} from its own ids", c.form_id))))
}

/// The combined meshes of the cells `combining`, those `state` knows and `output` still has not made again, and what the next
/// run is to know of them all, None when that is what `state` does.
fn meshes(
    plugin: &str,
    cells: &[CellInput],
    combining: &[usize],
    src: &dyn AssetSource,
    to: &dyn FileSink,
    options: &Options,
    host: &Host,
    (state, previous, digests, patch, warned, count): (&State, Option<&Previous>, &Digests, usize, &Warned, &Count),
) -> io::Result<(Made, Option<AllMeshes>)> {
    if combining.is_empty() {
        return Ok((Made { cells: Vec::new(), written: Vec::new(), kept: Vec::new(), all_known: true }, None));
    }
    let output = previous.map(|p| p.output);
    let join = |c: &CellInput| if c.exterior.is_some() { options.exterior.join } else { options.interior.join };
    let floor = |c: &CellInput| c.exterior.as_ref().map(|e| e.land.as_ref().map_or(e.default_land, lowest));
    let wanted: Vec<(u32, String)> = combining.par_iter().map(|&i| (cells[i].form_id, reuse::mesh_inputs(plugin, &cells[i], floor(&cells[i]), &join(&cells[i])))).collect();
    let mut known = state.unchanged_meshes(&wanted, previous.is_some_and(|p| p.same_sources), src, digests);
    let all_known = known.iter().all(Option::is_some);
    let path = csg::path_of(plugin);
    let shared = output.filter(|_| known.iter().any(Option::is_some)).and_then(|o| o.lend(&path));
    if !state.is_geometry(shared.as_ref().map(|b| (**b).as_ref())) {
        known.fill(None);
    }
    if let Some(output) = output
        && state.all_meshes(wanted.iter().map(|w| w.0))
        && known.par_iter().all(|k| k.as_ref().is_some_and(|k| k.read(output).is_some()))
    {
        let kept: Vec<String> = known.iter().flatten().flat_map(Meshes::paths).chain(shared.is_some().then_some(path)).collect();
        kept.iter().for_each(|k| to.kept(k));
        count.add(combining.len());
        let cells = known.into_iter().flatten().map(|m| CellMeshes { meshes: m.meshes, apart: m.apart }).collect();
        return Ok((Made { cells, written: Vec::new(), kept, all_known }, None));
    }
    let old = shared.as_ref().and_then(|b| Csg::parse(path.trim_end_matches(".csg"), (**b).as_ref()).ok());

    let queue = csg::Queue::new(csg::Builder::new(plugin), combining.len());
    let made = at_once::run(combining.len(), combined_at_once(options), || [at_once::free_memory()], |_| [COMBINING], |n| {
        host.go_on()?;
        let mut turn = queue.turn(n);
        let cell = &cells[combining[n]];
        let join = join(cell);
        if let (Some(known), Some(output)) = (&known[n], output)
            && let Some(files) = known.read(output)
        {
            let mut now = files.clone();
            if !join.shared || reuse::share_again(&mut now[..known.for_pc()], old.as_ref(), &mut turn).is_some() {
                let (mut written, mut kept) = (Vec::new(), Vec::new());
                for ((path, was), now) in known.paths().into_iter().zip(&files).zip(&now) {
                    if was == now {
                        to.kept(&path);
                        kept.push(path);
                    } else {
                        to.write(&path, now)?;
                        written.push(path);
                    }
                }
                count.add(1);
                return Ok((known.clone().moved(&now), written, kept));
            }
        }
        let read_by_it = Recorder::new(src, &[], digests);
        let placed: Vec<Placed> = cell.refs.iter().map(placed).collect();
        let rooms = Rooms::new(cell.rooms.clone());
        let place = match &cell.exterior {
            Some(e) => Place::Exterior { grid: e.grid, floor: floor(cell).expect("an exterior") },
            None if cell.whole => Place::Whole,
            None => Place::Interior(&rooms),
        };
        let shared: Option<&mut dyn csg::Shared> = if join.shared { Some(&mut turn) } else { None };
        let (built, apart) = precombine::combine(cell.form_id, &cell.plugin, &place, &placed, &read_by_it, shared, &join);
        built.passed_over.iter().for_each(|of| warned.cell(host, patch, cell.form_id, of));
        let (meshes, mut files): (Vec<_>, Vec<_>) = built.meshes.into_iter().map(|m| ((m.key, m.refs), m.file)).unzip();
        files.push(built.physics);
        files.extend(built.ps4);
        files.iter().try_for_each(|f| to.write(&f.path, &f.bytes))?;
        let bytes: Vec<&[u8]> = files.iter().map(|f| &f.bytes[..]).collect();
        let m = Meshes::new(cell, wanted[n].1.clone(), read_by_it, &bytes, meshes, apart);
        count.add(1);
        Ok((m, files.into_iter().map(|f| f.path).collect(), Vec::new()))
    })?;
    let mut all = Made { cells: Vec::new(), written: Vec::new(), kept: Vec::new(), all_known };
    let mut now = Vec::with_capacity(made.len());
    for (m, written, kept) in made {
        all.cells.push(CellMeshes { meshes: m.meshes.clone(), apart: m.apart.clone() });
        all.written.extend(written);
        all.kept.extend(kept);
        now.push(m);
    }
    let file = queue.finish()?;
    let geometry = file.as_ref().map(|f| reuse::geometry(&f.bytes));
    // the file lent may be the one written
    drop(old);
    drop(shared);
    if let Some(f) = file {
        to.write(&f.path, &f.bytes)?;
        all.written.push(f.path);
    }
    Ok((all, Some((geometry, now))))
}

/// The GPU, which checks each tome from eyes over its floors and opens what they see hidden. Runs at the same time share it, or each
/// would take memory the others count on. `which` as [`Host::gpu`].
fn gpu(options: &Options, which: usize) -> io::Result<Option<Arc<Gpu>>> {
    static SHARED: Mutex<BTreeMap<usize, Weak<Gpu>>> = Mutex::new(BTreeMap::new());
    if options.exterior.tome.eyes == 0 && options.interior.tome.eyes == 0 {
        return Ok(None);
    }
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(gpu) = shared.get(&which).and_then(Weak::upgrade).filter(|gpu| !gpu.is_lost()) {
        return Ok(Some(gpu));
    }
    if which > 0 && which > Gpu::adapters().len() {
        return Err(Failure::Input.error(format!("there is no GPU {which}")));
    }
    let made = which.checked_sub(1).map_or_else(Gpu::new, Gpu::nth);
    let gpu = made.map(Arc::new).map_err(|e| Failure::NoGpu.error(format!("no GPU to check tomes with: {e}")))?;
    shared.insert(which, Arc::downgrade(&gpu));
    Ok(Some(gpu))
}

/// Exterior clusters with a tome to build: each centre and the index of the cell there, in a stable order.
fn clusters(cells: &[CellInput]) -> io::Result<Vec<((i32, i32), usize)>> {
    let wanted: BTreeSet<(&str, u32, (i32, i32))> = cells
        .iter()
        .filter(|c| c.previs)
        .filter_map(|c| c.exterior.as_ref())
        .map(|e| (e.worldspace.plugin.as_str(), e.worldspace.id, generate::cluster_centre(e.grid)))
        .collect();
    wanted
        .into_iter()
        .map(|(plugin, id, centre)| {
            let middle = cells.iter().position(|c| c.exterior.as_ref().is_some_and(|e| e.worldspace.id == id && e.worldspace.plugin == plugin && e.grid == centre));
            middle.map(|m| (centre, m)).ok_or_else(|| {
                Failure::Input.error(format!("cluster {centre:?} of {id:06X}:{plugin}: its centre cell is not given"))
            })
        })
        .collect()
}

/// Whether `c` is in the worldspace of `middle` within `reach` cells of `centre`.
fn near(c: &CellInput, middle: &CellInput, centre: (i32, i32), reach: i32) -> bool {
    match (&c.exterior, &middle.exterior) {
        (Some(e), Some(m)) => e.worldspace == m.worldspace && (e.grid.0 - centre.0).abs() <= reach && (e.grid.1 - centre.1).abs() <= reach,
        _ => false,
    }
}

/// Records what a tome says of the built cells in it.
fn take(out: &mut [CellOutput], at: &HashMap<u32, usize>, cells: Vec<CellPrevis>, centre: Option<u32>) {
    for c in cells {
        if let Some(&i) = at.get(&c.cell) {
            out[i].physics = Some(c.refs);
            out[i].in_tome_of = centre;
        }
    }
}

fn key(c: &CellInput) -> FormKey {
    FormKey { id: c.form_id & 0xFF_FFFF, plugin: c.plugin.clone() }
}

/// The `.cdx` rows of a built cell: its combined meshes, if built, and its tome, if built.
fn entry(c: &CellInput, cells: &[CellInput], o: &CellOutput) -> cdx::Entry {
    let location = match &c.exterior {
        Some(e) => Location::Exterior { worldspace: e.worldspace_form_id, grid: e.grid },
        None => Location::Interior,
    };
    let tome = o.physics.as_ref().map(|_| match o.in_tome_of.and_then(|centre| cells.iter().find(|c| c.form_id == centre)) {
        Some(centre) => key(centre),
        None => key(c),
    });
    cdx::Entry { cell: c.form_id, location, combined: o.combined.iter().flatten().map(|(k, _)| *k).collect(), tome }
}

fn lowest(land: &Land) -> f32 {
    land.heights.iter().copied().fold(f32::INFINITY, f32::min)
}

fn placed(r: &RefInput) -> Placed<'_> {
    Placed { form_id: r.form_id, facts: r.facts.clone(), placement: r.placement, model: &r.model, remap: r.remap, leaf: r.leaf, listed: false }
}

/// The cells of `t`, each with its `references`.
fn read<'a>(t: &Tome, references: &'a [Vec<Reference>], cells: &'a [CellInput], physics: &'a [Vec<u32>], combined: &'a [Vec<u32>]) -> Vec<generate::Cell<'a>> {
    t.cells
        .iter()
        .zip(references)
        .map(|(&i, refs)| generate::Cell {
            form_id: cells[i].form_id,
            plugin: &cells[i].plugin,
            grid: cells[i].exterior.as_ref().map(|e| e.grid),
            land: cells[i].exterior.as_ref().and_then(|e| e.land.as_ref()).map(|l| Land { form_id: l.form_id, heights: l.heights.clone() }),
            refs,
            physics: &physics[i],
            combined: &combined[i],
        })
        .collect()
}

fn reference(r: &RefInput) -> Reference {
    Reference {
        form_id: r.form_id,
        kind: r.kind,
        model: r.model.clone(),
        placement: r.placement,
        obnd: r.obnd,
        permanent: r.facts.permanent(),
        non_occluder: r.facts.non_occluder(),
        shuts: r.facts.shuts(),
    }
}

/// The shared geometry files the tomes read: the patches' own, those of the plugins the cells belong to, and those `host` names.
fn geometry_files<'a>(patches: &[Patch], host: &Host, src: &'a dyn AssetSource) -> Vec<(String, Lent<'a>)> {
    let paths: BTreeSet<String> = patches
        .iter()
        .flat_map(|p| p.cells.iter().map(|c| c.plugin.as_str()).chain([p.plugin]))
        .chain(host.plugins.iter().copied())
        .map(|p| csg::path_of(p).to_ascii_lowercase())
        .chain(host.geometry.iter().map(|p| normal(p)))
        .collect();
    let stem = |p: &str| p.rsplit('\\').next().and_then(|name| name.rsplit_once('.')).map_or(p, |(stem, _)| stem).to_owned();
    paths.into_iter().filter_map(|p| Some((stem(&p), src.lend(&p)?))).collect()
}

/// The files of a patch.
struct Own<'a> {
    /// By this run.
    written: Vec<String>,
    /// By an earlier one, and still what this one would write.
    kept: Vec<String>,
    to: &'a dyn FileSink,
    /// What the earlier run left.
    output: Option<&'a dyn AssetSource>,
}

/// The host's files with a run's own over them, which are read back from where they were written.
struct Overlay<'a> {
    /// Paths as they were written, whose they are, and whether by an earlier run, by [`normal`] ones.
    paths: HashMap<String, (String, usize, bool)>,
    own: Vec<Own<'a>>,
    src: &'a dyn AssetSource,
    failed: Mutex<Option<io::Error>>,
}

impl<'a> Overlay<'a> {
    fn new(mut own: Vec<Own<'a>>, src: &'a dyn AssetSource) -> Self {
        let mut paths = HashMap::new();
        for (i, o) in own.iter_mut().enumerate() {
            let (written, kept) = (std::mem::take(&mut o.written), std::mem::take(&mut o.kept));
            paths.extend(written.into_iter().map(|p| (p, false)).chain(kept.into_iter().map(|p| (p, true))).map(|(p, old)| (normal(&p), (p, i, old))));
        }
        Self { paths, own, src, failed: Mutex::default() }
    }

    fn own<T>(&self, path: &str, before: impl Fn(&'a dyn AssetSource, &str) -> Option<T>, now: impl Fn(&'a dyn FileSink, &str) -> io::Result<T>) -> Option<Option<T>> {
        let (path, of, old) = self.paths.get(&normal(path))?;
        let of = &self.own[*of];
        let read = if *old {
            of.output.and_then(|o| before(o, path)).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{path} of the previous output")))
        } else {
            now(of.to, path)
        };
        Some(read.map_err(|e| *self.failed.lock().expect("only set and taken") = Some(e)).ok())
    }

    /// The error of a file of its own that could not be read, for which `read` gave nothing.
    fn whole(&self) -> io::Result<()> {
        self.failed.lock().expect("only set and taken").take().map_or(Ok(()), Err)
    }
}

fn normal(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

impl AssetSource for Overlay<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.own(path, |o, p| o.read(p), |w, p| w.read(p)).unwrap_or_else(|| self.src.read(path))
    }

    fn lend(&self, path: &str) -> Option<Lent<'_>> {
        self.own(path, |o, p| o.lend(p), |w, p| w.lend(p)).unwrap_or_else(|| self.src.lend(path))
    }

    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        self.split(paths, |rest| self.src.read_all(rest))
    }

    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        self.split(paths, |rest| self.src.read_textures(rest, max_width))
    }
}

impl Overlay<'_> {
    /// Its own files, and the rest read in one batch.
    fn split(&self, paths: &[String], rest: impl FnOnce(&[String]) -> Vec<Option<Vec<u8>>>) -> Vec<Option<Vec<u8>>> {
        let own: Vec<Option<Option<Vec<u8>>>> = paths.par_iter().map(|p| self.own(p, |o, p| o.read(p), |w, p| w.read(p))).collect();
        let missing: Vec<String> = paths.iter().zip(&own).filter(|(_, o)| o.is_none()).map(|(p, _)| p.clone()).collect();
        let mut theirs = rest(&missing).into_iter();
        own.into_iter().map(|o| o.map_or_else(|| theirs.next().flatten(), |b| b)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch<'a>(cells: &'a [CellInput], to: &'a dyn FileSink) -> Patch<'a> {
        Patch { plugin: "Patch.esp", cells, to, previous: None, first: &[] }
    }

    struct Files(HashMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    impl FileSink for Files {
        fn write(&self, path: &str, _: &[u8]) -> io::Result<()> {
            Err(io::Error::other(path.to_owned()))
        }

        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            AssetSource::read(self, path).ok_or_else(|| io::Error::other(path.to_owned()))
        }
    }

    /// Takes every file and has none.
    struct Taken;
    impl FileSink for Taken {
        fn write(&self, _: &str, _: &[u8]) -> io::Result<()> {
            Ok(())
        }

        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            Err(io::Error::other(path.to_owned()))
        }
    }

    #[test]
    fn a_file_not_taken_ends_the_run() {
        let files = Files(HashMap::new());
        assert_eq!(run(&[patch(&[], &files)], &files, &Options::default(), &Host::default()).unwrap_err().to_string(), "Patch.cdx");
    }

    #[test]
    fn own_files_cover_the_hosts() {
        let src = Files(HashMap::from([("meshes\\a.nif".to_owned(), b"theirs".to_vec()), ("meshes\\b.nif".to_owned(), b"b".to_vec())]));
        let written = Files(HashMap::from([("Meshes/A.nif".to_owned(), b"ours".to_vec())]));
        let overlay = Overlay::new(vec![Own { written: vec!["Meshes/A.nif".to_owned()], kept: Vec::new(), to: &written, output: None }], &src);
        let paths = ["meshes\\b.nif", "meshes\\a.nif", "meshes\\c.nif"].map(str::to_owned);
        assert_eq!(overlay.read_all(&paths), [Some(b"b".to_vec()), Some(b"ours".to_vec()), None]);
        overlay.whole().unwrap();
    }

    #[test]
    fn own_files_that_are_gone_are_an_error() {
        let src = Files(HashMap::from([("meshes\\a.nif".to_owned(), b"theirs".to_vec())]));
        let written = Files(HashMap::new());
        let overlay = Overlay::new(vec![Own { written: vec!["Meshes/A.nif".to_owned()], kept: Vec::new(), to: &written, output: None }], &src);
        assert_eq!(overlay.read("meshes\\a.nif"), None);
        assert_eq!(overlay.whole().unwrap_err().to_string(), "Meshes/A.nif");
    }

    #[test]
    fn forms_without_a_number_are_not_written() {
        named("a", [1, 0xFD00_0001].into_iter()).unwrap();
        assert_eq!(named("a", [1, UNNAMED | 2].into_iter()).unwrap_err().to_string(), "a would name 000002 of a plugin that is not a master");
        let cell = CellInput {
            form_id: UNNAMED | 1,
            plugin: "A.esp".into(),
            exterior: None,
            rooms: Vec::new(),
            whole: false,
            refs: Vec::new(),
            physics: Vec::new(),
            combined: Vec::new(),
            precombine: true,
            previs: false,
        };
        let e = run(&[patch(&[cell], &Taken)], &Files(HashMap::new()), &Options::default(), &Host::default()).unwrap_err();
        assert!(e.to_string().starts_with("cell FF000001 would name"), "{e}");
    }

    #[test]
    fn a_cell_read_for_one_patch_has_the_meshes_another_builds() {
        let reference = |form_id| RefInput {
            form_id,
            kind: BaseKind::Static,
            model: Model { path: "a.nif".into(), swap: None, parts: Vec::new().into(), cutoff: None },
            remap: None,
            leaf: None,
            placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 },
            obnd: None,
            facts: RefFacts::default(),
        };
        let cell = |ids: [u32; 3], built| CellInput {
            form_id: 1,
            plugin: "Fallout4.esm".into(),
            exterior: None,
            rooms: Vec::new(),
            whole: false,
            refs: ids.map(reference).into(),
            physics: ids[1..].to_vec(),
            combined: vec![7],
            precombine: built,
            previs: false,
        };
        let files = Files(HashMap::new());
        let part = |c: &CellInput, combined: &[u32]| Part {
            tomes: Vec::new(),
            notes: Notes::new(&files),
            out: JobOutput { cells: vec![CellOutput { form_id: 1, combined: Some(vec![(8, combined.to_vec())]), ..Default::default() }], ..Default::default() },
            at: HashMap::from([(1, 0)]),
            state: State::default(),
            same_sources: false,
            combined_now: None,
            physics: vec![c.physics.clone()],
            combined: vec![if combined.is_empty() { vec![7] } else { vec![8] }],
        };
        // the same three references by the masters of each patch, the first with no number in the second
        let (theirs, ours) = ([cell([0x0100_0002, 0x0200_0003, 4], true)], [cell([UNNAMED | 2, 0x0100_0003, 4], false)]);
        let parts = [part(&theirs[0], &[0x0100_0002, 0x0200_0003]), part(&ours[0], &[])];
        let read = elsewhere(&[patch(&theirs, &files), patch(&ours, &files)], &parts).unwrap();
        assert_eq!(read, [(1, 0, vec![4], vec![8])]);

        let other = [cell([UNNAMED | 2, 4, 0x0100_0003], false)];
        assert!(elsewhere(&[patch(&theirs, &files), patch(&other, &files)], &parts).unwrap_err().to_string().contains("other references"));
        let twice = [cell([UNNAMED | 2, 0x0100_0003, 4], true)];
        assert!(elsewhere(&[patch(&theirs, &files), patch(&twice, &files)], &parts).unwrap_err().to_string().contains("two patches"));
    }

    #[test]
    fn a_cluster_needs_its_centre() {
        let exterior = |grid| Exterior { worldspace: FormKey { id: 0x3C, plugin: "Fallout4.esm".into() }, worldspace_form_id: 0x3C, grid, land: None, default_land: 0.0, threshold: Some(768.0) };
        let cell = CellInput {
            form_id: 1,
            plugin: "Fallout4.esm".into(),
            exterior: Some(exterior((1, 1))),
            rooms: Vec::new(),
            whole: false,
            refs: Vec::new(),
            physics: Vec::new(),
            combined: Vec::new(),
            precombine: false,
            previs: true,
        };
        let src = Files(HashMap::new());
        let e = run(&[patch(&[cell], &src)], &src, &Options::default(), &Host::default()).unwrap_err();
        assert!(e.to_string().contains("centre cell"), "{e}");
    }

    fn interior(physics: Vec<u32>) -> CellInput {
        CellInput { form_id: 1, plugin: "A.esm".into(), exterior: None, rooms: Vec::new(), whole: false, refs: Vec::new(), physics, combined: Vec::new(), precombine: true, previs: false }
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn runs_at_the_same_time_share_the_gpu() {
        let one = gpu(&Options::default(), 0).unwrap().unwrap();
        assert!(Arc::ptr_eq(&one, &gpu(&Options::default(), 0).unwrap().unwrap()));
    }

    #[test]
    fn a_host_can_end_a_run_before_any_cell() {
        let files = Files(HashMap::new());
        let host = Host { go_on: Some(&|| false), ..Default::default() };
        let e = run(&[patch(&[interior(Vec::new())], &files)], &files, &Options::default(), &host).unwrap_err();
        assert_eq!((Failure::of(&e), e.to_string().as_str()), (Failure::Stopped, "stopped by the host"));
    }

    #[test]
    fn a_gpu_that_is_not_there_is_wrong_input() {
        let host = Host { gpu: 1000, ..Default::default() };
        let cells = [CellInput { previs: true, precombine: false, ..interior(Vec::new()) }];
        let e = run(&[patch(&cells, &Taken)], &Files(HashMap::new()), &Options::default(), &host).unwrap_err();
        assert_eq!((Failure::of(&e), e.to_string().as_str()), (Failure::Input, "there is no GPU 1000"));
    }

    #[test]
    fn a_host_hears_how_far_each_stage_is() {
        let told = Mutex::new(Vec::new());
        let progress = |stage, done, total| told.lock().unwrap().push((stage, done, total));
        let host = Host { progress: Some(&progress), later: Some(&|_, _| true), ..Default::default() };
        let cells: Vec<CellInput> = (1..3).map(|form_id| CellInput { form_id, previs: true, ..interior(Vec::new()) }).collect();
        run(&[patch(&cells, &Taken)], &Files(HashMap::new()), &Options::default(), &host).unwrap();
        use Stage::{Cells, Tomes};
        assert_eq!(*told.lock().unwrap(), [(Cells, 0, 2), (Cells, 1, 2), (Cells, 2, 2), (Tomes, 0, 2), (Tomes, 2, 2)]);
    }

    #[test]
    fn tomes_left_to_later_are_asked_for_in_order() {
        let cells: Vec<CellInput> = (1..4).map(|form_id| CellInput { form_id, precombine: false, previs: true, ..interior(Vec::new()) }).collect();
        let asked = Mutex::new(Vec::new());
        let later = |patch, cell| {
            asked.lock().unwrap().push((patch, cell));
            true
        };
        let host = Host { later: Some(&later), ..Default::default() };
        let out = run(&[Patch { first: &[3, 2], ..patch(&cells, &Taken) }], &Files(HashMap::new()), &Options::default(), &host).unwrap();
        assert_eq!(*asked.lock().unwrap(), [(0, 3), (0, 2), (0, 1)]);
        assert!(out[0].cells.iter().all(|c| c.physics.is_none() && c.in_tome_of.is_none()));
        assert_eq!(out[0].left, [1, 2, 3].map(|cell| Left { cell, why: LeftWhy::Asked }));
    }

    #[test]
    fn geometry_of_loaded_plugins_and_files_the_host_names_is_read() {
        let src = Files(["fallout4 - geometry.csg", "prp - geometry.csg", "other - geometry.csg", "geometry\\own.psg"].map(|p| (p.to_owned(), Vec::new())).into());
        let (cells, files) = ([CellInput { plugin: "Fallout4.esm".into(), ..interior(Vec::new()) }], Files(HashMap::new()));
        let stems = |plugins: &[&str], geometry: &[&str]| geometry_files(&[patch(&cells, &files)], &Host { plugins, geometry, ..Default::default() }, &src).into_iter().map(|(stem, _)| stem).collect::<Vec<_>>();
        assert_eq!(stems(&[], &[]), ["fallout4 - geometry"]);
        assert_eq!(stems(&["PRP.esp", "Fallout4.esm", "none.esp"], &[]), ["fallout4 - geometry", "prp - geometry"]);
        assert_eq!(stems(&[], &["Geometry/Own.psg", "geometry\\none.psg"]), ["fallout4 - geometry", "own"]);
    }

    #[test]
    fn a_host_is_told_once_of_what_is_passed_over() {
        let reference = |form_id, path: &str| RefInput {
            form_id,
            kind: BaseKind::Static,
            model: Model { path: path.into(), swap: None, parts: Vec::new().into(), cutoff: None },
            remap: None,
            leaf: None,
            placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 },
            obnd: None,
            facts: RefFacts { static_base: true, ..Default::default() },
        };
        let cell = |form_id| CellInput { form_id, refs: vec![reference(0x10, "gone.nif"), reference(0x11, "gone.nif"), reference(0x12, "bad.nif")], ..interior(Vec::new()) };
        let src = Files(HashMap::from([("meshes\\bad.nif".to_owned(), b"not a model".to_vec())]));
        let (files, cells) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        let warn_file = |why, path: &str| files.lock().unwrap().push((why, path.to_owned()));
        let warn_cell = |why, patch, cell, path: &str| cells.lock().unwrap().push((patch, cell, why, path.to_owned()));
        let host = Host { geometry: &["Geometry/Gone.csg"], warn_file: Some(&warn_file), warn_cell: Some(&warn_cell), ..Default::default() };
        let built = [cell(1), cell(2)];
        run(&[patch(&built, &Taken)], &src, &Options::default(), &host).unwrap();
        files.lock().unwrap().sort_by(|a, b| a.1.cmp(&b.1));
        cells.lock().unwrap().sort_by(|a, b| (a.1, &a.3).cmp(&(b.1, &b.3)));
        let [bad, gone] = [(Trouble::Unreadable, "meshes\\bad.nif"), (Trouble::Missing, "meshes\\gone.nif")].map(|(why, path)| (why, path.to_owned()));
        assert_eq!(*files.lock().unwrap(), [(Trouble::Missing, "geometry\\gone.csg".to_owned()), bad.clone(), gone.clone()]);
        let of = |cell, (why, path): &(Trouble, String)| (0, cell, *why, path.clone());
        assert_eq!(*cells.lock().unwrap(), [of(1, &bad), of(1, &gone), of(2, &bad), of(2, &gone)]);
    }

    #[test]
    fn references_of_a_tome_keep_off_its_own_ids() {
        for id in [1, 0xFC00_0001, UNNAMED | 1] {
            numbered(&interior(vec![id]), &[id]).unwrap();
        }
        for id in [SHAPES | 1, 0xFE00_1801] {
            assert!(numbered(&interior(vec![id]), &[id]).unwrap_err().to_string().contains("its own ids"));
            // one in a combined mesh is no target
            numbered(&interior(vec![id]), &[]).unwrap();
        }
    }

    #[test]
    fn a_cluster_goes_by_its_highest_threshold() {
        let cell = |threshold: Option<Option<f32>>| CellInput {
            form_id: 1,
            plugin: "A.esm".into(),
            exterior: threshold.map(|threshold| Exterior {
                worldspace: FormKey { id: 0x3C, plugin: "A.esm".into() },
                worldspace_form_id: 0x3C,
                grid: (0, 0),
                land: None,
                default_land: 0.0,
                threshold,
            }),
            rooms: Vec::new(),
            whole: false,
            refs: Vec::new(),
            physics: Vec::new(),
            combined: Vec::new(),
            precombine: false,
            previs: true,
        };
        let of = |all: &[Option<Option<f32>>]| {
            let s = asked_at(&Settings::exterior(), all.iter().map(|&t| cell(t)).collect::<Vec<_>>().iter());
            (s.threshold, s.coarse_units)
        };
        let units = Settings::exterior().coarse_units;
        assert_eq!(of(&[None]), (768.0, units));
        assert_eq!(of(&[768.0, 4096.0, 2048.0].map(|t| Some(Some(t)))), (4096.0, units));
        assert_eq!(of(&[Some(Some(768.0)), Some(None)]).1, 0.0);
    }
}
