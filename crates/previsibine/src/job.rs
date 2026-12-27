// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One run for one plugin over a set of cells: their combined meshes, the tomes of the interiors and exterior clusters
//! they touch, and the plugin's shared geometry and index.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use crate::asset::{AssetSource, FileSink};
use crate::at_once;
use crate::cdx::{self, FormKey, Location};
use crate::csg::{self, Csg};
use crate::generate::{self, BaseKind, CellPrevis, Land, Reference};
use crate::gpu::Gpu;
use crate::keys::{Marker, Place, Rooms};
use crate::options::Options;
use crate::precombine::{self, Apart, File, Placed, RefFacts};
use crate::reuse::{self, Built, Previous, Recorder, State};
use crate::scene::{Model, Placement};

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
    /// Cells the plugin's `.cdx` cannot name: of neither Fallout4.esm nor the plugin.
    pub unnamed: Vec<u32>,
    /// Tomes of the previous output that are what this run would build. They are not given to the sink.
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

/// Memory a tome of `refs` references may take: over what each of 15 vanilla ones of all sizes took.
fn tome_memory(refs: usize, exterior: bool) -> u64 {
    let megabytes = if exterior { 27.0 } else { 45.0 } * (refs as f64).sqrt();
    (megabytes as u64 + 512) << 20
}

/// What building the combined meshes of a cell gives.
struct Combined {
    /// Key and references of each.
    meshes: Vec<(u32, Vec<u32>)>,
    apart: Vec<Apart>,
    /// The physics references in none of them.
    physics: Vec<u32>,
    files: Vec<File>,
}

/// The combined meshes of a cell, until the last tome that reads them is built.
struct Kept {
    files: Mutex<Arc<Vec<File>>>,
    left: AtomicUsize,
}

impl Kept {
    fn files(&self) -> Arc<Vec<File>> {
        self.files.lock().expect("only cloned and dropped").clone()
    }

    /// One tome less to read them.
    fn read(&self) {
        if self.left.fetch_sub(1, Relaxed) == 1 {
            *self.files.lock().expect("only cloned and dropped") = Arc::default();
        }
    }
}

/// Builds what `cells` ask for, as files of `plugin`, each given to `to` once it is finished. An exterior cluster is read from
/// the cells given in it and the ring around it, so all 25 have to be given, its centre cell included. Tomes of
/// `previous` that would come out the same are not made again.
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
    let most = if options.at_once > 0 { options.at_once } else { rayon::current_num_threads().div_ceil(2) };

    let mut kept: Vec<Kept> = cells.iter().map(|_| Kept { files: Mutex::default(), left: AtomicUsize::new(0) }).collect();
    tomes.iter().flat_map(|t| &t.cells).for_each(|&i| *kept[i].left.get_mut() += 1);
    let combining: Vec<usize> = (0..cells.len()).filter(|&i| cells[i].precombine).collect();
    let shared = csg::Queue::new(csg::Builder::new(plugin), combining.len());
    let built = at_once::run(combining.len(), most, at_once::free_memory, |_| COMBINING, |n| {
        let mut turn = shared.turn(n);
        let i = combining[n];
        let mut made = combine(&cells[i], src, &mut turn, options);
        made.files.iter().try_for_each(|f| to.write(&f.path, &f.bytes))?;
        if kept[i].left.load(Relaxed) == 0 {
            made.files = Vec::new();
        }
        Ok(made)
    })?;
    let mut physics: Vec<Vec<u32>> = cells.iter().map(|c| c.physics.clone()).collect();
    let mut combined: Vec<Vec<u32>> = cells.iter().map(|c| c.combined.clone()).collect();
    for (&i, made) in combining.iter().zip(built) {
        physics[i] = made.physics;
        combined[i] = made.meshes.iter().map(|(key, _)| *key).collect();
        kept[i].files = Mutex::new(Arc::new(made.files));
        let o = &mut out.cells[at[&cells[i].form_id]];
        o.combined = Some(made.meshes);
        o.apart = made.apart;
    }
    let shared = shared.finish()?;
    if let Some(f) = &shared {
        to.write(&f.path, &f.bytes)?;
    }
    let geometry = geometry_files(plugin, cells, &Overlay::new(&shared, src));
    drop(shared);
    let csgs = geometry.iter().map(|(stem, bytes)| Csg::parse(stem, bytes)).collect::<io::Result<Vec<_>>>()?;

    let references: Vec<Vec<Reference>> = cells.iter().map(|c| c.refs.iter().map(reference).collect()).collect();
    let lib = |i: usize| generate::Cell {
        form_id: cells[i].form_id,
        plugin: &cells[i].plugin,
        grid: cells[i].exterior.as_ref().map(|e| e.grid),
        land: cells[i].exterior.as_ref().and_then(|e| e.land.as_ref()).map(|l| Land { form_id: l.form_id, heights: l.heights.clone() }),
        refs: &references[i],
        physics: &physics[i],
        combined: &combined[i],
    };
    let read = |t: &Tome| t.cells.iter().map(|&i| lib(i)).collect::<Vec<generate::Cell>>();
    let settings = |t: &Tome| if t.centre.is_some() { &options.exterior.tome } else { &options.interior.tome };
    let region = |t: &Tome| t.centre.map(generate::cluster_region);
    let done = |t: &Tome| t.cells.iter().for_each(|&i| kept[i].read());
    let asked: Vec<(String, Option<String>)> = tomes
        .par_iter()
        .map(|t| (generate::tome_path(&cells[t.of].plugin, cells[t.of].form_id), reuse::inputs(&read(t), region(t), settings(t))))
        .collect();
    let state = previous.map(|p| State::read(p.state)).unwrap_or_default();
    let mut records: Vec<Option<Vec<CellPrevis>>> = match previous {
        Some(p) => {
            let own: Vec<Arc<Vec<File>>> = kept.iter().map(Kept::files).collect();
            state.unchanged(&asked, p.output, &Overlay::new(own.iter().flat_map(|f| f.iter()), src), &csgs)
        }
        None => tomes.iter().map(|_| None).collect(),
    };
    for (n, t) in tomes.iter().enumerate().filter(|(n, _)| records[*n].is_some()) {
        out.kept.push(asked[n].0.clone());
        done(t);
    }

    // the longest first, so none is left to run alone at the end
    let mut order: Vec<usize> = (0..tomes.len()).filter(|&n| records[n].is_none()).collect();
    let refs = |n: usize| tomes[n].cells.iter().map(|&i| cells[i].refs.len()).sum::<usize>();
    order.sort_by_key(|&n| Reverse(refs(n)));
    let need = |n: usize| tome_memory(refs(order[n]), tomes[order[n]].centre.is_some());
    let gpu = if order.is_empty() { None } else { gpu(options)? };
    let made = at_once::run(order.len(), most, at_once::free_memory, need, |n| {
        let (t, (path, inputs)) = (&tomes[order[n]], &asked[order[n]]);
        let own: Vec<Arc<Vec<File>>> = t.cells.iter().map(|&i| kept[i].files()).collect();
        let files = Overlay::new(own.iter().flat_map(|f| f.iter()), src);
        let files = Recorder::new(&files, &csgs);
        let o = generate::tome(&read(t), region(t), &files, &csgs, settings(t), None, gpu.as_ref())?;
        to.write(path, &o.tome)?;
        let built = inputs.clone().map(|inputs| Built::new(path.clone(), inputs, files, &o.tome, &o.cells));
        done(t);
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
    out.state = state.next(built);

    let entries: Vec<cdx::Entry> = cells.iter().filter(|c| at.contains_key(&c.form_id)).map(|c| entry(c, cells, &out.cells[at[&c.form_id]])).collect();
    let (bytes, unnamed) = cdx::encode(&entries, plugin);
    out.unnamed = unnamed.iter().map(|e| cells.iter().find(|c| key(c) == e.cell).map_or(e.cell.id, |c| c.form_id)).collect();
    let stem = plugin.rsplit_once('.').map_or(plugin, |(stem, _)| stem);
    to.write(&format!("{stem}.cdx"), &bytes)?;
    Ok(out)
}

/// The combined meshes of `cell`, their geometry added at its `turn` if it is to be shared.
fn combine(cell: &CellInput, src: &dyn AssetSource, turn: &mut csg::Turn, options: &Options) -> Combined {
    let placed: Vec<Placed> = cell.refs.iter().map(placed).collect();
    let rooms = Rooms::new(cell.rooms.clone());
    let (place, join) = match &cell.exterior {
        Some(e) => (Place::Exterior { grid: e.grid, floor: e.land.as_ref().map_or(e.default_land, lowest) }, &options.exterior.join),
        None => (Place::Interior(&rooms), &options.interior.join),
    };
    let shared: Option<&mut dyn csg::Shared> = if join.shared { Some(turn) } else { None };
    let (built, apart) = precombine::combine(cell.form_id, &cell.plugin, &place, &placed, src, shared, join);
    let physics = built.uncombined(&cell.physics);
    let (meshes, files): (Vec<_>, Vec<_>) = built.meshes.into_iter().map(|m| ((m.key, m.refs), m.file)).unzip();
    Combined { meshes, apart, physics, files: files.into_iter().chain([built.physics]).collect() }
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
        Some(e) => Location::Exterior { worldspace: e.worldspace.clone(), grid: e.grid },
        None => Location::Interior,
    };
    let tome = o.physics.as_ref().map(|_| match o.in_tome_of.and_then(|centre| cells.iter().find(|c| c.form_id == centre)) {
        Some(centre) => key(centre),
        None => key(c),
    });
    cdx::Entry { cell: key(c), location, combined: o.combined.iter().flatten().map(|(k, _)| *k).collect(), tome }
}

fn lowest(land: &Land) -> f32 {
    land.heights.iter().copied().fold(f32::INFINITY, f32::min)
}

fn placed(r: &RefInput) -> Placed<'_> {
    Placed { form_id: r.form_id, facts: r.facts.clone(), placement: r.placement, model: &r.model, remap: r.remap, leaf: r.leaf, listed: false }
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
fn geometry_files(plugin: &str, cells: &[CellInput], src: &dyn AssetSource) -> Vec<(String, Vec<u8>)> {
    let stems: BTreeSet<String> = cells
        .iter()
        .map(|c| c.plugin.as_str())
        .chain([plugin])
        .map(|p| format!("{} - geometry", p.rsplit_once('.').map_or(p, |(stem, _)| stem)).to_ascii_lowercase())
        .collect();
    stems.into_iter().filter_map(|stem| Some((stem.clone(), src.read(&format!("{stem}.csg"))?))).collect()
}

/// The host's files with some of a run's own over them.
struct Overlay<'a> {
    own: HashMap<String, &'a [u8]>,
    src: &'a dyn AssetSource,
}

impl<'a> Overlay<'a> {
    fn new(files: impl IntoIterator<Item = &'a File>, src: &'a dyn AssetSource) -> Self {
        Self { own: files.into_iter().map(|f| (normal(&f.path), f.bytes.as_slice())).collect(), src }
    }
}

fn normal(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

impl AssetSource for Overlay<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.own.get(&normal(path)).map(|b| b.to_vec()).or_else(|| self.src.read(path))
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
        let own: Vec<Option<&[u8]>> = paths.iter().map(|p| self.own.get(&normal(p)).copied()).collect();
        let missing: Vec<String> = paths.iter().zip(&own).filter(|(_, o)| o.is_none()).map(|(p, _)| p.clone()).collect();
        let mut theirs = rest(&missing).into_iter();
        own.into_iter().map(|o| o.map_or_else(|| theirs.next().flatten(), |b| Some(b.to_vec()))).collect()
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
    }

    #[test]
    fn a_file_not_taken_ends_the_run() {
        let files = Files(HashMap::new());
        assert_eq!(run("Patch.esp", &[], &files, &files, &Options::default(), None).unwrap_err().to_string(), "Patch.cdx");
    }

    #[test]
    fn meshes_go_with_the_last_tome_that_reads_them() {
        let k = Kept { files: Mutex::new(Arc::new(vec![File { path: String::new(), bytes: Vec::new() }])), left: AtomicUsize::new(2) };
        k.read();
        assert_eq!(k.files().len(), 1);
        k.read();
        assert!(k.files().is_empty());
    }

    #[test]
    fn own_files_cover_the_hosts() {
        let src = Files(HashMap::from([("meshes\\a.nif".to_owned(), b"theirs".to_vec()), ("meshes\\b.nif".to_owned(), b"b".to_vec())]));
        let own = [File { path: "Meshes/A.nif".to_owned(), bytes: b"ours".to_vec() }];
        let overlay = Overlay::new(&own, &src);
        let paths = ["meshes\\b.nif", "meshes\\a.nif", "meshes\\c.nif"].map(str::to_owned);
        assert_eq!(overlay.read_all(&paths), [Some(b"b".to_vec()), Some(b"ours".to_vec()), None]);
    }

    #[test]
    fn a_cluster_needs_its_centre() {
        let exterior = |grid| Exterior { worldspace: FormKey { id: 0x3C, plugin: "Fallout4.esm".into() }, grid, land: None, default_land: 0.0 };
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
