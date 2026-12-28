// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One run for one plugin over a set of cells: their combined meshes, the tomes of the interiors and exterior clusters
//! they touch, and the plugin's shared geometry and index.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::sync::Mutex;

use rayon::prelude::*;

use crate::asset::{AssetSource, FileSink, Lent};
use crate::at_once;
use crate::cdx::{self, FormKey, Location};
use crate::csg::{self, Csg};
use crate::generate::{self, BaseKind, CellPrevis, Land, Reference};
use crate::gpu::Gpu;
use crate::keys::{Marker, Place, Rooms};
use crate::options::Options;
use crate::precombine::{self, Apart, Placed, RefFacts, uncombined};
use crate::reuse::{self, AllMeshes, Built, Digests, Meshes, Previous, Recorder, State};
use crate::scene::{Model, Placement};

/// Form ids from here on are of forms the written plugin has no number for, by their low 24 bits.
pub const UNNAMED: u32 = 0xFF00_0000;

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
}

/// A cell, to build or only to read for the tome of a cluster it is in or beside.
pub struct CellInput {
    pub form_id: u32,
    /// File name of the plugin the cell's form id belongs to.
    pub plugin: String,
    pub exterior: Option<Exterior>,
    /// Room and portal markers of an interior.
    pub rooms: Vec<Marker>,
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
    /// XPRI: what its tome culls one by one; None when its tome is kept.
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

/// Memory to combine a cell with.
const COMBINING: u64 = 1 << 30;

/// Memory all tomes under way may take for each of [`most`]: more of the large ones at once take more and are no sooner done.
const EACH: u64 = 600 << 20;

/// Memory a tome from `cells` may take, the system's and the GPU's: over what each of 43 clusters and 46 interiors took, a spread of
/// the game's and the largest, by how many references they have, or in an interior the space those are in.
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
    let megabytes = if exterior { [5.5 * refs + 670.0, 22.5 * refs + 450.0] } else { [0.0015 * (side(0) * side(1) * side(2)).sqrt() + 300.0, 28.0 * refs + 720.0] };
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
}

/// Key and references of each mesh of a cell, and what is in none.
struct CellMeshes {
    meshes: Vec<(u32, Vec<u32>)>,
    apart: Vec<Apart>,
}

/// Builds what `cells` ask for, as files of `plugin`, each given to `to` once it is finished. An exterior cluster is read from
/// the cells given in it and the ring around it, so all 25 have to be given, its centre cell included. Tomes
/// and combined meshes of `previous` that would come out the same are not made again.
pub fn run(plugin: &str, cells: &[CellInput], src: &dyn AssetSource, to: &dyn FileSink, options: &Options, previous: Option<&Previous>) -> io::Result<JobOutput> {
    let mut out = JobOutput {
        cells: cells.iter().filter(|c| c.precombine || c.previs).map(|c| CellOutput { form_id: c.form_id, ..Default::default() }).collect(),
        ..Default::default()
    };
    let at: HashMap<u32, usize> = out.cells.iter().enumerate().map(|(i, c)| (c.form_id, i)).collect();
    let interiors = cells.iter().enumerate().filter(|(_, c)| c.previs && c.exterior.is_none()).map(|(i, _)| Tome { of: i, centre: None, cells: vec![i] });
    let exteriors = clusters(cells)?.into_iter().map(|(centre, middle)| Tome {
        of: middle,
        centre: Some(centre),
        cells: (0..cells.len()).filter(|&i| near(&cells[i], &cells[middle], centre, 1 + AROUND)).collect(),
    });
    let tomes: Vec<Tome> = interiors.chain(exteriors).collect();

    let combining: Vec<usize> = (0..cells.len()).filter(|&i| cells[i].precombine).collect();
    let state = previous.map(|p| State::read(p.state)).unwrap_or_default();
    let output = previous.map(|p| p.output);
    let digests = Digests::default();
    let (all, combined_now) = meshes(plugin, cells, &combining, src, to, options, (&state, output, &digests))?;
    let mut physics: Vec<Vec<u32>> = cells.iter().map(|c| c.physics.clone()).collect();
    let mut combined: Vec<Vec<u32>> = cells.iter().map(|c| c.combined.clone()).collect();
    for (&i, m) in combining.iter().zip(all.cells) {
        physics[i] = uncombined(m.meshes.iter().flat_map(|(_, refs)| refs), &cells[i].physics);
        combined[i] = m.meshes.iter().map(|(key, _)| *key).collect();
        let o = &mut out.cells[at[&cells[i].form_id]];
        o.combined = Some(m.meshes);
        o.apart = m.apart;
    }
    let files = Overlay::new(all.written, &all.kept, to, output, src);
    let geometry = geometry_files(plugin, cells, &files);
    files.whole()?;
    let csgs = geometry.iter().map(|(stem, bytes)| Csg::parse(stem, (**bytes).as_ref())).collect::<io::Result<Vec<_>>>()?;

    let references = |t: &Tome| t.cells.iter().map(|&i| cells[i].refs.iter().map(reference).collect()).collect::<Vec<Vec<Reference>>>();
    let settings = |t: &Tome| if t.centre.is_some() { &options.exterior.tome } else { &options.interior.tome };
    let region = |t: &Tome| t.centre.map(generate::cluster_region);
    let asked: Vec<(String, Option<String>)> = tomes
        .par_iter()
        .map(|t| (generate::tome_path(&cells[t.of].plugin, cells[t.of].form_id), reuse::inputs(&read(t, &references(t), cells, &physics, &combined), region(t), settings(t))))
        .collect();
    let mut records: Vec<Option<Vec<CellPrevis>>> = match previous {
        Some(p) => state.unchanged(&asked, p.output, &files, &csgs, &digests),
        None => tomes.iter().map(|_| None).collect(),
    };
    out.kept = all.kept;
    out.kept.extend(asked.iter().zip(&records).filter(|(_, r)| r.is_some()).map(|((path, _), _)| path.clone()));

    let needs: Vec<[u64; 2]> = tomes.par_iter().map(|t| tome_needs(t.cells.iter().map(|&i| &cells[i]), t.centre.is_some())).collect();
    // the largest first, so none is left to run alone at the end
    let mut order: Vec<usize> = (0..tomes.len()).filter(|&n| records[n].is_none()).collect();
    order.sort_by_key(|&n| Reverse(needs[n]));
    let gpu = if order.is_empty() { None } else { gpu(options)? };
    // of the GPU's not all: others use it, and it is given out in blocks
    let free = || [at_once::free_memory().map(|f| f.min(most(options) as u64 * EACH)), gpu.as_ref().and_then(Gpu::free_memory).map(|f| f / 6 * 5)];
    let made = at_once::run(order.len(), most(options), free, |n| needs[order[n]], |n| {
        let (t, (path, inputs)) = (&tomes[order[n]], &asked[order[n]]);
        let read_by_it = Recorder::new(&files, &csgs, &digests);
        let o = generate::tome(&read(t, &references(t), cells, &physics, &combined), region(t), &read_by_it, &csgs, settings(t), None, gpu.as_ref())?;
        files.whole()?;
        named(path, o.spec.targets.iter().map(|t| t.id))?;
        to.write(path, &o.tome)?;
        let built = inputs.clone().map(|inputs| Built::new(path.clone(), inputs, read_by_it, &o.tome, &o.cells));
        Ok((built, o.cells))
    })?;
    let mut built = Vec::with_capacity(made.len());
    for (&n, (b, cells)) in order.iter().zip(made) {
        built.extend(b);
        records[n] = Some(cells);
    }
    for (t, records) in tomes.iter().zip(records) {
        take(&mut out.cells, &at, records.expect("kept or built"), t.centre.map(|_| cells[t.of].form_id));
    }
    out.state = state.next(built, combined_now);

    for c in &out.cells {
        let combined = c.combined.iter().flatten().flat_map(|(_, refs)| refs);
        named(&format!("cell {:08X}", c.form_id), combined.chain(c.physics.iter().flatten()).copied().chain([c.form_id]).chain(c.in_tome_of))?;
    }
    let entries: Vec<cdx::Entry> = cells.iter().filter(|c| at.contains_key(&c.form_id)).map(|c| entry(c, cells, &out.cells[at[&c.form_id]])).collect();
    let bytes = cdx::encode(&entries);
    let stem = plugin.rsplit_once('.').map_or(plugin, |(stem, _)| stem);
    to.write(&format!("{stem}.cdx"), &bytes)?;
    Ok(out)
}

/// Fails when `what` would have a form id its plugin has no number for.
fn named(what: &str, mut ids: impl Iterator<Item = u32>) -> io::Result<()> {
    ids.find(|&id| id >= UNNAMED).map_or(Ok(()), |id| Err(io::Error::other(format!("{what} would name {:06X} of a plugin that is not a master", id & 0xFF_FFFF))))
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
    (state, output, digests): (&State, Option<&dyn AssetSource>, &Digests),
) -> io::Result<(Made, Option<AllMeshes>)> {
    if combining.is_empty() {
        return Ok((Made { cells: Vec::new(), written: Vec::new(), kept: Vec::new() }, None));
    }
    let join = |c: &CellInput| if c.exterior.is_some() { options.exterior.join } else { options.interior.join };
    let floor = |c: &CellInput| c.exterior.as_ref().map(|e| e.land.as_ref().map_or(e.default_land, lowest));
    let wanted: Vec<(u32, String)> = combining.par_iter().map(|&i| (cells[i].form_id, reuse::mesh_inputs(plugin, &cells[i], floor(&cells[i]), &join(&cells[i])))).collect();
    let mut known = state.unchanged_meshes(&wanted, src, digests);
    let path = csg::path_of(plugin);
    let shared = output.filter(|_| known.iter().any(Option::is_some)).and_then(|o| o.lend(&path));
    if !state.is_geometry(shared.as_ref().map(|b| (**b).as_ref())) {
        known.fill(None);
    }
    if let Some(output) = output
        && state.all_meshes(wanted.iter().map(|w| w.0))
        && known.par_iter().all(|k| k.as_ref().is_some_and(|k| k.read(output).is_some()))
    {
        let kept = known.iter().flatten().flat_map(Meshes::paths).chain(shared.is_some().then_some(path)).collect();
        let cells = known.into_iter().flatten().map(|m| CellMeshes { meshes: m.meshes, apart: m.apart }).collect();
        return Ok((Made { cells, written: Vec::new(), kept }, None));
    }
    let old = shared.as_ref().and_then(|b| Csg::parse(path.trim_end_matches(".csg"), (**b).as_ref()).ok());

    let queue = csg::Queue::new(csg::Builder::new(plugin), combining.len());
    let made = at_once::run(combining.len(), combined_at_once(options), || [at_once::free_memory()], |_| [COMBINING], |n| {
        let mut turn = queue.turn(n);
        let cell = &cells[combining[n]];
        let join = join(cell);
        if let (Some(known), Some(output)) = (&known[n], output)
            && let Some(files) = known.read(output)
        {
            let mut now = files.clone();
            if !join.shared || reuse::share_again(&mut now, old.as_ref(), &mut turn).is_some() {
                let (mut written, mut kept) = (Vec::new(), Vec::new());
                for ((path, was), now) in known.paths().into_iter().zip(&files).zip(&now) {
                    if was == now {
                        kept.push(path);
                    } else {
                        to.write(&path, now)?;
                        written.push(path);
                    }
                }
                return Ok((known.clone().moved(&now), written, kept));
            }
        }
        let read_by_it = Recorder::new(src, &[], digests);
        let placed: Vec<Placed> = cell.refs.iter().map(placed).collect();
        let rooms = Rooms::new(cell.rooms.clone());
        let place = match &cell.exterior {
            Some(e) => Place::Exterior { grid: e.grid, floor: floor(cell).expect("an exterior") },
            None => Place::Interior(&rooms),
        };
        let shared: Option<&mut dyn csg::Shared> = if join.shared { Some(&mut turn) } else { None };
        let (built, apart) = precombine::combine(cell.form_id, &cell.plugin, &place, &placed, &read_by_it, shared, &join);
        let (meshes, mut files): (Vec<_>, Vec<_>) = built.meshes.into_iter().map(|m| ((m.key, m.refs), m.file)).unzip();
        files.push(built.physics);
        files.iter().try_for_each(|f| to.write(&f.path, &f.bytes))?;
        let bytes: Vec<&[u8]> = files.iter().map(|f| &f.bytes[..]).collect();
        let m = Meshes::new(cell, wanted[n].1.clone(), read_by_it, &bytes, meshes, apart);
        Ok((m, files.into_iter().map(|f| f.path).collect(), Vec::new()))
    })?;
    let mut all = Made { cells: Vec::new(), written: Vec::new(), kept: Vec::new() };
    let mut now = Vec::with_capacity(made.len());
    for (m, written, kept) in made {
        all.cells.push(CellMeshes { meshes: m.meshes.clone(), apart: m.apart.clone() });
        all.written.extend(written);
        all.kept.extend(kept);
        now.push(m);
    }
    let file = queue.finish()?;
    let geometry = file.as_ref().map(|f| reuse::geometry(&f.bytes));
    if let Some(f) = file {
        to.write(&f.path, &f.bytes)?;
        all.written.push(f.path);
    }
    Ok((all, Some((geometry, now))))
}

/// The GPU, which checks each tome from eyes over its floors and opens what they see hidden.
fn gpu(options: &Options) -> io::Result<Option<Gpu>> {
    (options.exterior.tome.eyes > 0 || options.interior.tome.eyes > 0).then(Gpu::new).transpose().map_err(|e| io::Error::other(format!("no GPU to check tomes with: {e}")))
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
                io::Error::new(io::ErrorKind::InvalidInput, format!("cluster {centre:?} of {id:06X}:{plugin}: its centre cell is not given"))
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

/// The shared geometry files the tomes read: the plugin's own, and those of the plugins the cells belong to.
fn geometry_files<'a>(plugin: &str, cells: &[CellInput], src: &'a dyn AssetSource) -> Vec<(String, Lent<'a>)> {
    let stems: BTreeSet<String> = cells
        .iter()
        .map(|c| c.plugin.as_str())
        .chain([plugin])
        .map(|p| format!("{} - geometry", p.rsplit_once('.').map_or(p, |(stem, _)| stem)).to_ascii_lowercase())
        .collect();
    stems.into_iter().filter_map(|stem| Some((stem.clone(), src.lend(&format!("{stem}.csg"))?))).collect()
}

/// The host's files with a run's own over them, which are read back from where they were written.
struct Overlay<'a> {
    /// Paths as they were written, and whether by an earlier run, by [`normal`] ones.
    own: HashMap<String, (String, bool)>,
    written: &'a dyn FileSink,
    /// What the earlier run left.
    output: Option<&'a dyn AssetSource>,
    src: &'a dyn AssetSource,
    failed: Mutex<Option<io::Error>>,
}

impl<'a> Overlay<'a> {
    fn new(own: Vec<String>, kept: &[String], written: &'a dyn FileSink, output: Option<&'a dyn AssetSource>, src: &'a dyn AssetSource) -> Self {
        let own = own.into_iter().map(|p| (p, false)).chain(kept.iter().map(|p| (p.clone(), true)));
        Self { own: own.map(|(p, old)| (normal(&p), (p, old))).collect(), written, output, src, failed: Mutex::default() }
    }

    fn own<T>(&self, path: &str, before: impl Fn(&'a dyn AssetSource, &str) -> Option<T>, now: impl Fn(&'a dyn FileSink, &str) -> io::Result<T>) -> Option<Option<T>> {
        let (path, old) = self.own.get(&normal(path))?;
        let read = if *old {
            self.output.and_then(|o| before(o, path)).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{path} of the previous output")))
        } else {
            now(self.written, path)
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

    #[test]
    fn a_file_not_taken_ends_the_run() {
        let files = Files(HashMap::new());
        assert_eq!(run("Patch.esp", &[], &files, &files, &Options::default(), None).unwrap_err().to_string(), "Patch.cdx");
    }

    #[test]
    fn own_files_cover_the_hosts() {
        let src = Files(HashMap::from([("meshes\\a.nif".to_owned(), b"theirs".to_vec()), ("meshes\\b.nif".to_owned(), b"b".to_vec())]));
        let written = Files(HashMap::from([("Meshes/A.nif".to_owned(), b"ours".to_vec())]));
        let overlay = Overlay::new(vec!["Meshes/A.nif".to_owned()], &[], &written, None, &src);
        let paths = ["meshes\\b.nif", "meshes\\a.nif", "meshes\\c.nif"].map(str::to_owned);
        assert_eq!(overlay.read_all(&paths), [Some(b"b".to_vec()), Some(b"ours".to_vec()), None]);
        overlay.whole().unwrap();
    }

    #[test]
    fn own_files_that_are_gone_are_an_error() {
        let src = Files(HashMap::from([("meshes\\a.nif".to_owned(), b"theirs".to_vec())]));
        let written = Files(HashMap::new());
        let overlay = Overlay::new(vec!["Meshes/A.nif".to_owned()], &[], &written, None, &src);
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
            refs: Vec::new(),
            physics: Vec::new(),
            combined: Vec::new(),
            precombine: true,
            previs: false,
        };
        struct Taken;
        impl FileSink for Taken {
            fn write(&self, _: &str, _: &[u8]) -> io::Result<()> {
                Ok(())
            }

            fn read(&self, path: &str) -> io::Result<Vec<u8>> {
                Err(io::Error::other(path.to_owned()))
            }
        }
        let e = run("Patch.esp", &[cell], &Files(HashMap::new()), &Taken, &Options::default(), None).unwrap_err();
        assert!(e.to_string().starts_with("cell FF000001 would name"), "{e}");
    }

    #[test]
    fn a_cluster_needs_its_centre() {
        let exterior = |grid| Exterior { worldspace: FormKey { id: 0x3C, plugin: "Fallout4.esm".into() }, worldspace_form_id: 0x3C, grid, land: None, default_land: 0.0 };
        let cell = CellInput {
            form_id: 1,
            plugin: "Fallout4.esm".into(),
            exterior: Some(exterior((1, 1))),
            rooms: Vec::new(),
            refs: Vec::new(),
            physics: Vec::new(),
            combined: Vec::new(),
            precombine: false,
            previs: true,
        };
        let src = Files(HashMap::new());
        let e = run("Patch.esp", &[cell], &src, &src, &Options::default(), None).unwrap_err();
        assert!(e.to_string().contains("centre cell"), "{e}");
    }
}
