// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! C API of [`previsibine::job`]. Strings are UTF-8 and not NUL-terminated. Absent floats are NaN. A pointer with a
//! count of 0 may be null. Nothing a call is given is kept past it.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};

use previsibine::asset::{AssetSource, FileSink, Lent};
use previsibine::cdx::FormKey;
use libmimalloc_sys::{mi_collect, mi_option_arena_eager_commit, mi_option_purge_delay, mi_option_set};
use previsibine::generate::{BaseKind, LAND_GRID, Land};
use previsibine::gpu::Gpu;
use previsibine::job::{self, CellInput, Exterior, JobOutput, Patch, RefInput};
use previsibine::keys::Marker;
use previsibine::options::Options;
use previsibine::precombine::{RefFacts, combinable};
use previsibine::reuse::Previous;
use previsibine::scene::{Model, Piece, Placement, Substitution, Swap};
use previsibine::threads;

/// The system's allocators spend much of a build on locks and on faulting pages in again.
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Keeps the system from giving this process huge pages until dropped: it clears 2 MB for each a thread first writes to, where
/// tomes often fill little of it, a third of the time of a build.
#[cfg(target_os = "linux")]
struct SmallPages(libc::c_int);

#[cfg(target_os = "linux")]
impl SmallPages {
    fn new() -> Self {
        // SAFETY: neither touches memory of this process
        unsafe {
            let was = libc::prctl(libc::PR_GET_THP_DISABLE, 0, 0, 0, 0);
            libc::prctl(libc::PR_SET_THP_DISABLE, 1, 0, 0, 0);
            Self(was)
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for SmallPages {
    fn drop(&mut self) {
        if self.0 == 0 {
            // SAFETY: as above
            unsafe { libc::prctl(libc::PR_SET_THP_DISABLE, 0, 0, 0, 0) };
        }
    }
}

/// A run under way. When the last one goes, the heap gives back what it kept for the next allocation: each thread has its own part, and
/// only that thread can.
struct Running;

static RUNNING: AtomicUsize = AtomicUsize::new(0);

impl Running {
    fn new() -> Self {
        RUNNING.fetch_add(1, SeqCst);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if RUNNING.fetch_sub(1, SeqCst) == 1 {
            // SAFETY: may be set at any time; the next run sets it back
            unsafe { mi_option_set(mi_option_purge_delay, 0) };
            // SAFETY: may be called at any time
            let collect = || unsafe { mi_collect(true) };
            rayon::spawn_broadcast(move |_| collect());
            collect();
        }
    }
}

/// A UTF-8 string, borrowed.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbStr {
    pub ptr: *const u8,
    pub len: usize,
}

/// Values of [`PvbRef::kind`].
pub const PVB_KIND_STATIC: u32 = 0;
pub const PVB_KIND_STATIC_COLLECTION: u32 = 1;
pub const PVB_KIND_FURNITURE: u32 = 2;
pub const PVB_KIND_OTHER: u32 = 3;
pub const PVB_KIND_DOOR: u32 = 4;

/// Bits of [`PvbRef::facts`].
pub const PVB_FACT_ENABLE_PARENT: u32 = 1;
pub const PVB_FACT_ATTACH: u32 = 2;
pub const PVB_FACT_EMITTANCE: u32 = 4;
pub const PVB_FACT_LOCATION_REF_TYPE: u32 = 8;
pub const PVB_FACT_SCRIPTED: u32 = 16;
/// A COBJ creates the base and the reference lies in a workbench's buildable area.
pub const PVB_FACT_WORKSHOP: u32 = 32;
/// A door that leads to another place (XTEL).
pub const PVB_FACT_LOAD_DOOR: u32 = 64;

/// One entry of a material swap.
#[repr(C)]
pub struct PvbSubstitution {
    pub from: PvbStr,
    pub to: PvbStr,
    pub remap: f32,
}

/// Where a collection has one of its parts, as the record stores it.
#[repr(C)]
pub struct PvbPlacement {
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
}

/// A static of a static collection.
#[repr(C)]
pub struct PvbPart {
    /// The static's model, data-relative below `meshes\`.
    pub model: PvbStr,
    /// The static's material swap.
    pub swap: *const PvbSubstitution,
    pub swap_count: usize,
    /// The static's colour remapping index.
    pub remap: f32,
    pub placements: *const PvbPlacement,
    pub placement_count: usize,
}

/// Added to the low 24 bits of the id of a form that the written plugin does not name.
pub const PVB_UNNAMED: u32 = 0xFF00_0000;
const _: () = assert!(PVB_UNNAMED == job::UNNAMED);

/// A placed reference.
#[repr(C)]
pub struct PvbRef {
    pub form_id: u32,
    /// `PVB_KIND_` value.
    pub kind: u32,
    /// The base's model, data-relative below `meshes\`.
    pub model: PvbStr,
    /// The reference's material swap, else its base's.
    pub swap: *const PvbSubstitution,
    pub swap_count: usize,
    /// The base model's colour remapping index.
    pub remap: f32,
    /// Its own alpha test reference, the first byte of its XALP, -1 for none.
    pub alpha_cutoff: i32,
    /// A static's leaf amplitude and frequency, 1 and 1 when its record has none; NaN for a static collection.
    pub leaf: [f32; 2],
    pub pos: [f32; 3],
    /// As the record stores it.
    pub rot: [f32; 3],
    pub scale: f32,
    /// Base object bounds, min xyz then max xyz; NaN for none.
    pub obnd: [f32; 6],
    pub ref_flags: u32,
    pub base_flags: u32,
    /// `PVB_FACT_` bits.
    pub facts: u32,
    /// Keyword of each linked reference, 0 for none.
    pub linked: *const u32,
    pub linked_count: usize,
    /// The room its XMBR names, 0 for none.
    pub room: u32,
    /// Of a static collection: its parts, none when not all of them are known. References can share them.
    pub parts: *const PvbPart,
    pub part_count: usize,
}

/// A room or portal marker of an interior.
#[repr(C)]
pub struct PvbMarker {
    pub form_id: u32,
    pub portal: bool,
    /// Bit 0 of the third byte of its XRMR.
    pub master: bool,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub half_extents: [f32; 3],
    /// Its XLRM rooms.
    pub linked: *const u32,
    pub linked_count: usize,
}

/// A cell, to build or only to read for the tome of a cluster it is in or beside. Form ids of one call share one
/// numbering, the one the written records and tomes use. From `PVB_UNNAMED` on they are of forms those have no number for: a run that
/// would write one ends in an error. So does one with `physics` or `land_id` from `0xFD000000` up to there, which tomes use themselves.
#[repr(C)]
pub struct PvbCell {
    pub form_id: u32,
    /// File name of the plugin the cell's form id belongs to.
    pub plugin: PvbStr,
    pub exterior: bool,
    /// As the plugin's records have it, like `form_id`.
    pub worldspace_id: u32,
    pub worldspace_plugin: PvbStr,
    pub grid_x: i32,
    pub grid_y: i32,
    /// The LAND's VHGT: 33 x 33 deltas, x fastest; null for none.
    pub land_deltas: *const i8,
    pub land_id: u32,
    pub land_offset: f32,
    /// The worldspace's default land height.
    pub default_land: f32,
    /// The occlusion threshold the game asks the previs with while the player is in it, 0 if not known.
    pub threshold: f32,
    pub markers: *const PvbMarker,
    pub marker_count: usize,
    /// Whether the combined meshes of an interior hang on the cell itself. Without previs, others cast no shadow in the light of the sun and
    /// of spot lights. Its markers count for nothing then.
    pub whole: bool,
    pub refs: *const PvbRef,
    pub ref_count: usize,
    /// Its XPRI as the load order has it.
    pub physics: *const u32,
    pub physics_count: usize,
    /// Its XCRI keys as the load order has it.
    pub combined: *const u32,
    pub combined_count: usize,
    /// Whether its combined meshes are built again. The tome it had no longer fits them, so it is to be built again too or its
    /// record to say it has none.
    pub precombine: bool,
    /// Whether its tome is built again: an exterior's is its cluster's.
    pub previs: bool,
}

/// Bytes the host lends until it is given them back.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbBytes {
    pub ptr: *const u8,
    pub len: usize,
    /// The host's own, given back with them.
    pub handle: *mut c_void,
}

/// The game's files, resolved as the game resolves them, loose over archives. Both functions are called from many
/// threads at once and must not unwind.
#[repr(C)]
pub struct PvbAssets {
    pub ctx: *mut c_void,
    /// Fills `out` with the file at the data-relative `path` (`meshes\...`) and returns true, or returns false when
    /// there is none.
    pub read: extern "C" fn(ctx: *mut c_void, path: PvbStr, out: *mut PvbBytes) -> bool,
    /// Gives back what `read` lent, on any thread.
    pub release: extern "C" fn(ctx: *mut c_void, bytes: PvbBytes),
}

/// Takes the files a run makes.
#[repr(C)]
pub struct PvbSink {
    pub ctx: *mut c_void,
    /// Takes a finished file, whose path and bytes are lent for the call, and returns true, or false to end the run. Called from
    /// many threads at once, for files in no order; must not unwind. A path given again replaces what was given for it.
    pub write: extern "C" fn(ctx: *mut c_void, file: PvbFile) -> bool,
    /// Null, or takes what the run says of the files taken, and returns as `write` does: bytes lent for the call, to be put after those given
    /// before as [`PvbPrevious::notes`], should the run not end. Never called from two threads at once.
    pub note: Option<extern "C" fn(ctx: *mut c_void, data: *const u8, len: usize) -> bool>,
    /// Null, or hears of each file of [`PvbPrevious::output`] that stays as it is, as soon as that is known: `path` is lent for the call.
    /// With `write`, for a host that shows how far the run is. Called from many threads at once.
    pub kept: Option<extern "C" fn(ctx: *mut c_void, path: PvbStr)>,
    /// Reads the files taken, by the paths they were given with, from when `write` returned until the run ends. One that
    /// cannot be read ends the run.
    pub written: PvbAssets,
}

/// What an earlier run left, whose tomes and combined meshes are kept where this one would build the same.
#[repr(C)]
pub struct PvbPrevious {
    /// [`PvbOutput::state`] of that run. Damaged bytes, or those of another version of the library, are as good as none.
    pub state: *const u8,
    pub state_len: usize,
    /// What [`PvbSink::note`] took from runs since that did not end, in order. What of it is damaged is as good as not there.
    pub notes: *const u8,
    pub notes_len: usize,
    /// Reads the files they made, by the paths they gave them. One lent of a path is given back before a file of that path is written.
    pub output: PvbAssets,
    /// Whether you know that no file those runs have read from [`PvbAssets`] has changed since, so that none is read again to see it.
    pub same_sources: bool,
}

/// What a run asks of the program it is in besides files. Its functions must not unwind.
#[repr(C)]
pub struct PvbHost {
    pub ctx: *mut c_void,
    /// Null, or called before each cell and tome, from many threads at once. It may wait, for the run to pause; false ends the run
    /// in an error.
    pub go_on: Option<extern "C" fn(ctx: *mut c_void) -> bool>,
    /// File names of the plugins that are loaded. Combined meshes that are only read can have the shared geometry of any of them.
    pub plugins: *const PvbStr,
    pub plugin_count: usize,
    /// Data-relative paths of other files of shared geometry, `.csg` or `.psg`, that such meshes can name. One that is not there is
    /// passed over.
    pub geometry: *const PvbStr,
    pub geometry_count: usize,
    /// Null, or asked before each tome that is not kept, from many threads at once and more than once for some: whether to leave it to
    /// a later run. `patch` is the index of its patch, `cell` the form id of its cell, of an exterior cluster the centre.
    pub later: Option<extern "C" fn(ctx: *mut c_void, patch: usize, cell: u32) -> bool>,
    /// Bytes of GPU memory to leave to other programs, 0 to take what is free. With any, tomes there is no room for beside them are
    /// left to a later run.
    pub gpu_spare: u64,
}

/// A plugin to write, and the cells to build for it.
#[repr(C)]
pub struct PvbPatch {
    /// Its file name.
    pub plugin: PvbStr,
    /// Form ids in them are by a numbering of the patch's own.
    pub cells: *const PvbCell,
    pub cell_count: usize,
    /// Takes its files.
    pub files: PvbSink,
    /// What an earlier run left of it, or null.
    pub previous: *const PvbPrevious,
    /// Form ids of cells whose tomes are built before all others, in this order: of an exterior cluster its centre's.
    pub first: *const u32,
    pub first_count: usize,
}

/// A file to install, data-relative.
#[repr(C)]
pub struct PvbFile {
    pub path: PvbStr,
    pub data: *const u8,
    pub len: usize,
}

/// A combined mesh and the references in it.
#[repr(C)]
pub struct PvbMesh {
    pub key: u32,
    pub refs: *const u32,
    pub ref_count: usize,
}

/// A reference left out of combined meshes.
#[repr(C)]
pub struct PvbApart {
    pub form_id: u32,
    pub why: PvbStr,
}

/// What a built cell's record has to say.
#[repr(C)]
pub struct PvbCellOut {
    pub form_id: u32,
    /// XCRI is written: its combined meshes, in order.
    pub has_combined: bool,
    pub meshes: *const PvbMesh,
    pub mesh_count: usize,
    pub apart: *const PvbApart,
    pub apart_count: usize,
    /// XPRI and VISI are written: what its tome culls one by one.
    pub has_physics: bool,
    pub physics: *const u32,
    pub physics_count: usize,
    /// RVIS is written: the centre of its exterior cluster.
    pub has_tome_of: bool,
    pub in_tome_of: u32,
}

/// What a run has to say of a patch beside its files, owned by its [`PvbResult`].
#[repr(C)]
pub struct PvbOutput {
    pub cells: *const PvbCellOut,
    pub cell_count: usize,
    /// Files of the previous output that stay as they are, not given to the sink.
    pub kept: *const PvbStr,
    pub kept_count: usize,
    /// For [`PvbPrevious::state`] of the next run.
    pub state: *const u8,
    pub state_len: usize,
}

/// A setting of a run by name, and its value: JSON, or a string as it is.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbOption {
    pub name: PvbStr,
    pub value: PvbStr,
}

/// A run's output: that of each patch.
pub struct PvbResult(Vec<Made>);

/// The output of a patch.
struct Made {
    job: JobOutput,
    /// What `cells` point into.
    _meshes: Vec<Vec<PvbMesh>>,
    _apart: Vec<Vec<PvbApart>>,
    cells: Vec<PvbCellOut>,
    kept: Vec<PvbStr>,
    view: PvbOutput,
}

/// Why a call failed.
pub struct PvbError(String);

/// Builds what the cells of `patches` ask for, as files of each, given to its sink as they are finished. On success sets `result`
/// and returns true; else sets `error` and returns false, and the files given are not to be used. An exterior cluster is read
/// from the cells its patch has in it and the ring around it, 25 in all, centre cell included. A cell is built for one patch; those that
/// have it only to read are given the same references of it in the same order, and read what this run combines. `options` are set in
/// order over the defaults [`pvb_options`] lists; an unknown name or a value that does not fit it is an error. `host` can be null.
///
/// # Safety
/// Every pointer is valid for its count, as each struct says, for the length of the call; `result` and `error` are
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_run(
    patches: *const PvbPatch,
    patch_count: usize,
    assets: *const PvbAssets,
    options: *const PvbOption,
    option_count: usize,
    host: *const PvbHost,
    result: *mut *mut PvbResult,
    error: *mut *mut PvbError,
) -> bool {
    // tomes free gigabytes that the next ones ask for from other threads: kept for good by the heap they are held twice, given
    // back at once the system clears them each time
    // SAFETY: may be set at any time
    unsafe {
        mi_option_set(mi_option_purge_delay, 1000);
        mi_option_set(mi_option_arena_eager_commit, 0);
    }
    let _running = Running::new();
    #[cfg(target_os = "linux")]
    let _small = SmallPages::new();
    let run = catch_unwind(AssertUnwindSafe(|| -> Result<Box<PvbResult>, String> {
        // SAFETY: the caller's contract
        let (given, assets) = unsafe { (slice(patches, patch_count), assets.as_ref().ok_or("no assets")?) };
        let mut texts = Texts::default();
        let mut inputs = Vec::with_capacity(given.len());
        for p in given {
            // SAFETY: the caller's contract
            let cells = unsafe { slice(p.cells, p.cell_count) }.iter().map(|c| unsafe { cell(c, &mut texts) }).collect::<Result<Vec<_>, _>>()?;
            // SAFETY: the caller's contract
            inputs.push((unsafe { text(p.plugin) }?, cells, Taker(&p.files), unsafe { p.previous.as_ref() }.map(|p| (p, Host(&p.output))), unsafe { slice(p.first, p.first_count) }));
        }
        // SAFETY: the caller's contract
        let settings = unsafe { settings(options, option_count) }?;
        // SAFETY: the caller's contract
        let previous: Vec<Option<Previous>> = inputs.iter().map(|i| i.3.as_ref().map(|(p, output)| Previous { state: unsafe { slice(p.state, p.state_len) }, notes: unsafe { slice(p.notes, p.notes_len) }, output, same_sources: p.same_sources })).collect();
        let patches: Vec<Patch> = inputs.iter().zip(&previous).map(|((plugin, cells, to, _, first), p)| Patch { plugin, cells, to, previous: p.as_ref(), first }).collect();
        // SAFETY: the caller's contract
        let host = unsafe { host.as_ref() }.map(Asked);
        // SAFETY: the caller's contract
        let names = |of: fn(&PvbHost) -> (*const PvbStr, usize)| {
            let given = host.as_ref().map(|h| of(h.0)).map_or(&[][..], |(p, n)| unsafe { slice(p, n) });
            given.iter().map(|&p| unsafe { text(p) }).collect::<Result<Vec<_>, _>>()
        };
        let (plugins, geometry) = (names(|h| (h.plugins, h.plugin_count))?, names(|h| (h.geometry, h.geometry_count))?);
        let go_on = || host.as_ref().is_none_or(Asked::go_on);
        let later = |patch, cell| host.as_ref().is_some_and(|h| h.later(patch, cell));
        let gpu_spare = host.as_ref().map_or(0, |h| h.0.gpu_spare);
        let host = job::Host { plugins: &plugins, geometry: &geometry, go_on: Some(&go_on), later: Some(&later), gpu_spare };
        let made = job::run(&patches, &Host(assets), &settings, &host).map_err(|e| e.to_string())?;
        Ok(Box::new(PvbResult(made.into_iter().map(Made::new).collect())))
    }));
    match run.unwrap_or_else(|panic| Err(panicked(&*panic))) {
        Ok(r) => {
            // SAFETY: the caller's contract
            unsafe { *result = Box::into_raw(r) };
            true
        }
        Err(e) => {
            // SAFETY: the caller's contract
            unsafe { *error = Box::into_raw(Box::new(PvbError(e))) };
            false
        }
    }
}

/// Whether [`pvb_run`] would take `options`; on false, `*error` is why.
///
/// # Safety
/// `options` is valid for `option_count`; `error` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_options_check(options: *const PvbOption, option_count: usize, error: *mut *mut PvbError) -> bool {
    // SAFETY: the caller's contract
    unsafe { told(|| settings(options, option_count).map(drop), error) }
}

/// Whether `done` is, and if not sets `*error` to why.
///
/// # Safety
/// `error` is writable.
unsafe fn told(done: impl FnOnce() -> Result<(), String>, error: *mut *mut PvbError) -> bool {
    match catch_unwind(AssertUnwindSafe(done)).unwrap_or_else(|panic| Err(panicked(&*panic))) {
        Ok(()) => true,
        Err(e) => {
            // SAFETY: the caller's contract
            unsafe { *error = Box::into_raw(Box::new(PvbError(e))) };
            false
        }
    }
}

/// Whether there is a GPU that [`pvb_run`] can build tomes with; on false, `*error` is why there is none.
///
/// # Safety
/// `error` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_gpu_check(error: *mut *mut PvbError) -> bool {
    // SAFETY: the caller's contract
    unsafe { told(Gpu::there, error) }
}

/// Has all runs of this process share a pool of `count` threads, 0 for as many as the processor has. Each thread started for the
/// work calls `begin` first, unless that is null: a host can lower its priority there. Once in a process, before any run. On false,
/// `*error` is why. `begin` must not unwind, and it and `ctx` are used until the process ends.
///
/// # Safety
/// `error` is writable; `begin` can be called with `ctx` from any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_threads(count: usize, begin: Option<extern "C" fn(ctx: *mut c_void)>, ctx: *mut c_void, error: *mut *mut PvbError) -> bool {
    let ctx = ctx as usize;
    let begun = move || {
        if let Some(begin) = begin {
            begin(ctx as *mut c_void);
        }
    };
    // SAFETY: the caller's contract
    unsafe { told(|| threads::set(count, begun).map_err(|e| e.to_string()), error) }
}

/// Whether [`pvb_run`] may put the reference in a combined mesh, by its `kind`, `ref_flags`, `base_flags`, `facts` and `linked`, all
/// it reads. The records and tomes of a run name no other reference but those in a cell's `physics`.
///
/// # Safety
/// `reference` is valid, and its `linked` for its count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_ref_combinable(reference: *const PvbRef) -> bool {
    // SAFETY: the caller's contract
    unsafe { facts(&*reference) }.is_ok_and(|(_, f)| combinable(&f).is_ok())
}

/// The defaults with `options` set over them in order.
///
/// # Safety
/// `options` is valid for `option_count`.
unsafe fn settings(options: *const PvbOption, option_count: usize) -> Result<Options, String> {
    let mut settings = Options::default();
    // SAFETY: the caller's contract
    for o in unsafe { slice(options, option_count) } {
        // SAFETY: the caller's contract
        let (name, value) = unsafe { (text(o.name)?, text(o.value)?) };
        settings.set(name, value).map_err(|e| e.to_string())?;
    }
    Ok(settings)
}

/// Every option [`pvb_run`] knows with its default, `count` of them, valid while the library is loaded. One whose value is
/// `null` is off; a group that is off is one option, turned on by a JSON object of all its fields.
///
/// # Safety
/// `count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_options(count: *mut usize) -> *const PvbOption {
    static LISTED: OnceLock<Listed> = OnceLock::new();
    let listed = LISTED.get_or_init(|| {
        let texts = Options::default().list();
        let options = texts.iter().map(|(name, value)| PvbOption { name: str_of(name), value: str_of(value) }).collect();
        Listed { _texts: texts, options }
    });
    // SAFETY: the caller's contract
    unsafe { *count = listed.options.len() };
    listed.options.as_ptr()
}

struct Listed {
    /// What `options` point into.
    _texts: Vec<(String, String)>,
    options: Vec<PvbOption>,
}

// SAFETY: neither vector changes once made
unsafe impl Send for Listed {}
// SAFETY: as above
unsafe impl Sync for Listed {}

/// The number of this interface, another one with any change to its functions or structs. Compare it with the one your program was
/// written for before any other call.
#[unsafe(no_mangle)]
pub extern "C" fn pvb_interface() -> u32 {
    const { match u32::from_str_radix(env!("PVB_INTERFACE"), 10) { Ok(n) => n, Err(_) => panic!("build.rs gives a number") } }
}

/// What the run made of patch number `patch`, from 0 as they were given, valid until the result is freed; null when there is none.
///
/// # Safety
/// `result` came from [`pvb_run`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_result_output(result: *const PvbResult, patch: usize) -> *const PvbOutput {
    // SAFETY: the caller's contract
    unsafe { &*result }.0.get(patch).map_or(std::ptr::null(), |m| &raw const m.view)
}

/// # Safety
/// `result` came from [`pvb_run`] and is not freed, or is null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_result_free(result: *mut PvbResult) {
    if !result.is_null() {
        // SAFETY: the caller's contract
        drop(unsafe { Box::from_raw(result) });
    }
}

/// Why the call failed, valid until the error is freed.
///
/// # Safety
/// `error` came from [`pvb_run`] and is not freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_error_message(error: *const PvbError) -> PvbStr {
    // SAFETY: the caller's contract
    str_of(unsafe { &(*error).0 })
}

/// # Safety
/// `error` came from [`pvb_run`] and is not freed, or is null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_error_free(error: *mut PvbError) {
    if !error.is_null() {
        // SAFETY: the caller's contract
        drop(unsafe { Box::from_raw(error) });
    }
}

fn panicked(panic: &(dyn std::any::Any + Send)) -> String {
    let what = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    format!("previsibine failed: {}", what.unwrap_or("panic"))
}

impl Made {
    fn new(job: JobOutput) -> Self {
        let meshes: Vec<Vec<PvbMesh>> = job
            .cells
            .iter()
            .map(|c| c.combined.iter().flatten().map(|(key, refs)| PvbMesh { key: *key, refs: refs.as_ptr(), ref_count: refs.len() }).collect())
            .collect();
        let apart: Vec<Vec<PvbApart>> =
            job.cells.iter().map(|c| c.apart.iter().map(|a| PvbApart { form_id: a.form_id, why: str_of(&a.why) }).collect()).collect();
        let cells = job
            .cells
            .iter()
            .zip(&meshes)
            .zip(&apart)
            .map(|((c, m), a)| {
                let physics = c.physics.as_deref().unwrap_or_default();
                PvbCellOut {
                    form_id: c.form_id,
                    has_combined: c.combined.is_some(),
                    meshes: m.as_ptr(),
                    mesh_count: m.len(),
                    apart: a.as_ptr(),
                    apart_count: a.len(),
                    has_physics: c.physics.is_some(),
                    physics: physics.as_ptr(),
                    physics_count: physics.len(),
                    has_tome_of: c.in_tome_of.is_some(),
                    in_tome_of: c.in_tome_of.unwrap_or_default(),
                }
            })
            .collect();
        let kept = job.kept.iter().map(|k| str_of(k)).collect();
        let mut r = Self { job, _meshes: meshes, _apart: apart, cells, kept, view: PvbOutput::EMPTY };
        // the vectors' buffers stay where they are while the result lives, moved or not
        r.view = PvbOutput {
            cells: r.cells.as_ptr(),
            cell_count: r.cells.len(),
            kept: r.kept.as_ptr(),
            kept_count: r.kept.len(),
            state: r.job.state.as_ptr(),
            state_len: r.job.state.len(),
        };
        r
    }
}

impl PvbOutput {
    const EMPTY: Self = Self {
        cells: std::ptr::null(),
        cell_count: 0,
        kept: std::ptr::null(),
        kept_count: 0,
        state: std::ptr::null(),
        state_len: 0,
    };
}

fn str_of(s: &str) -> PvbStr {
    PvbStr { ptr: s.as_ptr(), len: s.len() }
}

/// # Safety
/// `ptr` is valid for `len` items, or `len` is 0.
unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if len == 0 {
        &[]
    } else {
        // SAFETY: the caller's contract
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// # Safety
/// As [`slice`].
unsafe fn text<'a>(s: PvbStr) -> Result<&'a str, String> {
    // SAFETY: the caller's contract
    std::str::from_utf8(unsafe { slice(s.ptr, s.len) }).map_err(|e| format!("a string is not UTF-8: {e}"))
}

fn some(v: f32) -> Option<f32> {
    (!v.is_nan()).then_some(v)
}

/// What many references name, once.
#[derive(Default)]
struct Texts<'a> {
    paths: HashMap<&'a str, Arc<str>>,
    swaps: HashSet<Swap>,
    /// By where the host has them.
    parts: HashMap<(*const PvbPart, usize), Arc<[Piece]>>,
}

impl<'a> Texts<'a> {
    fn path(&mut self, path: &'a str) -> Arc<str> {
        self.paths.entry(path).or_insert_with(|| path.into()).clone()
    }

    fn swap(&mut self, swap: Vec<Substitution>) -> Swap {
        if let Some(known) = self.swaps.get(&swap[..]) {
            return known.clone();
        }
        let swap = Swap::from(swap);
        self.swaps.insert(swap.clone());
        swap
    }
}

/// # Safety
/// Its pointers are valid for their counts.
unsafe fn cell<'a>(c: &'a PvbCell, texts: &mut Texts<'a>) -> Result<CellInput, String> {
    // SAFETY: the caller's contract, here and below
    let land = if c.land_deltas.is_null() {
        None
    } else {
        let deltas = unsafe { slice(c.land_deltas, LAND_GRID * LAND_GRID) };
        Some(Land::from_vhgt(c.land_id, c.land_offset, deltas).ok_or("land deltas of the wrong size")?)
    };
    let exterior = c
        .exterior
        .then(|| -> Result<Exterior, String> {
            let worldspace = FormKey { id: c.worldspace_id & 0xFF_FFFF, plugin: unsafe { text(c.worldspace_plugin) }?.to_owned() };
            Ok(Exterior { worldspace, worldspace_form_id: c.worldspace_id, grid: (c.grid_x, c.grid_y), land, default_land: c.default_land, threshold: (c.threshold > 0.0).then_some(c.threshold) })
        })
        .transpose()?;
    // collecting results would leave room for up to twice as many
    let mut refs = Vec::with_capacity(c.ref_count);
    for r in unsafe { slice(c.refs, c.ref_count) } {
        refs.push(unsafe { reference(r, texts) }?);
    }
    Ok(CellInput {
        form_id: c.form_id,
        plugin: unsafe { text(c.plugin) }?.to_owned(),
        exterior,
        rooms: unsafe { slice(c.markers, c.marker_count) }.iter().map(marker).collect(),
        whole: c.whole,
        refs,
        physics: unsafe { slice(c.physics, c.physics_count) }.to_vec(),
        combined: unsafe { slice(c.combined, c.combined_count) }.to_vec(),
        precombine: c.precombine,
        previs: c.previs,
    })
}

fn marker(m: &PvbMarker) -> Marker {
    Marker {
        form_id: m.form_id,
        portal: m.portal,
        placement: Placement { pos: m.pos, rot: m.rot, scale: m.scale },
        half_extents: m.half_extents,
        master: m.master,
        // SAFETY: the caller's contract
        linked: unsafe { slice(m.linked, m.linked_count) }.to_vec(),
    }
}

/// # Safety
/// `swap` is valid for `count`, and so are the texts in it.
unsafe fn substitutions(swap: *const PvbSubstitution, count: usize) -> Result<Vec<Substitution>, String> {
    // SAFETY: the caller's contract, here and below
    let swap = unsafe { slice(swap, count) }.iter();
    swap.map(|s| Ok(Substitution::new(unsafe { text(s.from) }?, unsafe { text(s.to) }?, some(s.remap)))).collect()
}

/// # Safety
/// Its pointers are valid for their counts.
unsafe fn parts<'a>(r: &'a PvbRef, texts: &mut Texts<'a>) -> Result<Arc<[Piece]>, String> {
    let at = (r.parts, r.part_count);
    if let Some(known) = texts.parts.get(&at) {
        return Ok(known.clone());
    }
    let mut parts = Vec::with_capacity(r.part_count);
    // SAFETY: the caller's contract, here and below
    for p in unsafe { slice(r.parts, r.part_count) } {
        let swap = unsafe { substitutions(p.swap, p.swap_count) }?;
        let placement = |p: &PvbPlacement| Placement { pos: p.pos, rot: p.rot, scale: p.scale };
        let placements: Vec<Placement> = unsafe { slice(p.placements, p.placement_count) }.iter().map(placement).collect();
        parts.push(Piece::new(texts.path(unsafe { text(p.model) }?), (!swap.is_empty()).then(|| texts.swap(swap)), some(p.remap), &placements));
    }
    Ok(texts.parts.entry(at).or_insert(parts.into()).clone())
}

/// The kind of a reference's base, and what its record says about combining it.
///
/// # Safety
/// Its `linked` is valid for its count.
unsafe fn facts(r: &PvbRef) -> Result<(BaseKind, RefFacts), String> {
    let kind = match r.kind {
        PVB_KIND_STATIC => BaseKind::Static,
        PVB_KIND_STATIC_COLLECTION => BaseKind::StaticCollection,
        PVB_KIND_FURNITURE => BaseKind::Furniture,
        PVB_KIND_OTHER => BaseKind::Other,
        PVB_KIND_DOOR => BaseKind::Door,
        k => return Err(format!("reference {:08x}: base kind {k}", r.form_id)),
    };
    let fact = |bit| r.facts & bit != 0;
    let facts = RefFacts {
        static_base: matches!(kind, BaseKind::Static | BaseKind::StaticCollection),
        ref_flags: r.ref_flags,
        base_flags: r.base_flags,
        enable_parent: fact(PVB_FACT_ENABLE_PARENT),
        attach: fact(PVB_FACT_ATTACH),
        emittance: fact(PVB_FACT_EMITTANCE),
        location_ref_type: fact(PVB_FACT_LOCATION_REF_TYPE),
        scripted: fact(PVB_FACT_SCRIPTED),
        workshop: fact(PVB_FACT_WORKSHOP),
        load_door: fact(PVB_FACT_LOAD_DOOR),
        // SAFETY: the caller's contract
        linked: unsafe { slice(r.linked, r.linked_count) }.to_vec(),
        room: (r.room != 0).then_some(r.room),
    };
    Ok((kind, facts))
}

/// # Safety
/// Its pointers are valid for their counts.
unsafe fn reference<'a>(r: &'a PvbRef, texts: &mut Texts<'a>) -> Result<RefInput, String> {
    // SAFETY: the caller's contract, here and below
    let swap = unsafe { substitutions(r.swap, r.swap_count) }?;
    let (kind, facts) = unsafe { facts(r) }?;
    Ok(RefInput {
        form_id: r.form_id,
        kind,
        model: Model {
            path: texts.path(unsafe { text(r.model) }?),
            swap: (!swap.is_empty()).then(|| texts.swap(swap)),
            parts: unsafe { parts(r, texts) }?,
            cutoff: u8::try_from(r.alpha_cutoff).ok(),
        },
        remap: some(r.remap),
        leaf: (!r.leaf[0].is_nan()).then_some(r.leaf),
        placement: Placement { pos: r.pos, rot: r.rot, scale: r.scale },
        obnd: (!r.obnd[0].is_nan()).then_some(r.obnd),
        facts,
    })
}

/// The host's files through its callbacks.
struct Host<'a>(&'a PvbAssets);

// SAFETY: PvbAssets requires its functions to be callable from many threads at once
unsafe impl Sync for Host<'_> {}

impl<'a> Host<'a> {
    fn file(&self, path: &str) -> Option<HostFile<'a>> {
        let mut out = PvbBytes { ptr: std::ptr::null(), len: 0, handle: std::ptr::null_mut() };
        (self.0.read)(self.0.ctx, str_of(path), &raw mut out).then(|| HostFile(self.0, out))
    }
}

impl AssetSource for Host<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        Some(self.file(path)?.as_ref().to_vec())
    }

    fn lend(&self, path: &str) -> Option<Lent<'_>> {
        Some(Box::new(self.file(path)?))
    }
}

/// A file of the host until it is dropped.
struct HostFile<'a>(&'a PvbAssets, PvbBytes);

// SAFETY: the bytes do not change until release, and PvbAssets requires its functions to be callable from any thread
unsafe impl Send for HostFile<'_> {}
// SAFETY: as above
unsafe impl Sync for HostFile<'_> {}

impl AsRef<[u8]> for HostFile<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the host lends `len` bytes at `ptr` until release
        unsafe { slice(self.1.ptr, self.1.len) }
    }
}

impl Drop for HostFile<'_> {
    fn drop(&mut self) {
        (self.0.release)(self.0.ctx, self.1);
    }
}

/// What the host is asked through its callback.
struct Asked<'a>(&'a PvbHost);

// SAFETY: PvbHost requires its function to be callable from many threads at once
unsafe impl Sync for Asked<'_> {}

impl Asked<'_> {
    fn go_on(&self) -> bool {
        self.0.go_on.is_none_or(|go_on| go_on(self.0.ctx))
    }

    fn later(&self, patch: usize, cell: u32) -> bool {
        self.0.later.is_some_and(|later| later(self.0.ctx, patch, cell))
    }
}

/// The host's callback for finished files.
struct Taker<'a>(&'a PvbSink);

// SAFETY: PvbSink requires its function to be callable from many threads at once
unsafe impl Sync for Taker<'_> {}

impl FileSink for Taker<'_> {
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let file = PvbFile { path: str_of(path), data: bytes.as_ptr(), len: bytes.len() };
        (self.0.write)(self.0.ctx, file).then_some(()).ok_or_else(|| io::Error::other(format!("{path} was not taken")))
    }

    fn note(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.note.is_none_or(|note| note(self.0.ctx, bytes.as_ptr(), bytes.len())).then_some(()).ok_or_else(|| io::Error::other("a note was not taken"))
    }

    fn kept(&self, path: &str) {
        if let Some(kept) = self.0.kept {
            kept(self.0.ctx, str_of(path));
        }
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        Ok(self.lend(path)?.as_ref().as_ref().to_vec())
    }

    fn lend(&self, path: &str) -> io::Result<Lent<'_>> {
        let file = Host(&self.0.written).file(path).ok_or_else(|| io::Error::other(format!("{path} was taken and cannot be read")))?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn the_cli_is_written_for_this_interface() {
        let native = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../cli/Native.cs")).unwrap();
        let line = format!("private const uint Interface = 0x{:08X};", pvb_interface());
        assert!(native.contains(&line), "once the structs of cli/Native.cs are those of include/pvb.h, it needs: {line}");
    }

    /// Keeps the paths in the `Mutex<Vec<String>>` it is given, and refuses all without one.
    extern "C" fn write(ctx: *mut c_void, file: PvbFile) -> bool {
        // SAFETY: as the tests make it
        let Some(taken) = (unsafe { ctx.cast::<Mutex<Vec<String>>>().as_ref() }) else { return false };
        // SAFETY: lent for the call
        taken.lock().unwrap().push(unsafe { text(file.path) }.unwrap().to_owned());
        true
    }

    extern "C" fn none(_: *mut c_void, _: PvbStr, _: *mut PvbBytes) -> bool {
        false
    }

    #[test]
    fn a_file_is_given_back_once_and_only_if_lent() {
        extern "C" fn read(_: *mut c_void, path: PvbStr, out: *mut PvbBytes) -> bool {
            // SAFETY: as the test makes it
            let has = unsafe { text(path) }.unwrap() == "a";
            if has {
                // SAFETY: valid for writes
                unsafe { *out = PvbBytes { ptr: b"abc".as_ptr(), len: 3, handle: std::ptr::null_mut() } };
            }
            has
        }
        extern "C" fn release(ctx: *mut c_void, _: PvbBytes) {
            // SAFETY: as the test makes it
            *unsafe { ctx.cast::<Mutex<u32>>().as_ref() }.unwrap().lock().unwrap() += 1;
        }
        let given = Mutex::new(0u32);
        let assets = PvbAssets { ctx: (&raw const given).cast_mut().cast(), read, release };
        let host = Host(&assets);
        assert!(host.read("b").is_none() && host.lend("b").is_none());
        assert_eq!(*given.lock().unwrap(), 0);
        assert_eq!(host.read("a").unwrap(), b"abc");
        assert_eq!(*given.lock().unwrap(), 1);
        let lent = host.lend("a").unwrap();
        assert_eq!(((*lent).as_ref(), *given.lock().unwrap()), (&b"abc"[..], 1));
        drop(lent);
        assert_eq!(*given.lock().unwrap(), 2);
    }

    extern "C" fn release(_: *mut c_void, _: PvbBytes) {}

    fn s(v: &str) -> PvbStr {
        str_of(v)
    }

    fn run(cells: &[PvbCell]) -> Result<Box<PvbResult>, String> {
        run_with(cells, &[])
    }

    fn run_with(cells: &[PvbCell], options: &[PvbOption]) -> Result<Box<PvbResult>, String> {
        run_into(&mut Mutex::default(), cells, options)
    }

    fn run_into(taken: *mut Mutex<Vec<String>>, cells: &[PvbCell], options: &[PvbOption]) -> Result<Box<PvbResult>, String> {
        let written = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
        let files = PvbSink { ctx: taken.cast(), write, note: None, kept: None, written };
        let assets = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
        let (mut result, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
        let patch = PvbPatch { plugin: s("Patch.esp"), cells: cells.as_ptr(), cell_count: cells.len(), files, previous: std::ptr::null(), first: std::ptr::null(), first_count: 0 };
        // SAFETY: everything lives for the call
        let ok = unsafe { pvb_run(&patch, 1, &assets, options.as_ptr(), options.len(), std::ptr::null(), &mut result, &mut error) };
        if ok {
            // SAFETY: just made
            Ok(unsafe { Box::from_raw(result) })
        } else {
            // SAFETY: just made
            let e = unsafe { Box::from_raw(error) };
            Err(e.0)
        }
    }

    fn exterior(grid: (i32, i32)) -> PvbCell {
        PvbCell {
            form_id: 0x1234,
            plugin: s("Fallout4.esm"),
            exterior: true,
            worldspace_id: 0x3C,
            worldspace_plugin: s("Fallout4.esm"),
            grid_x: grid.0,
            grid_y: grid.1,
            land_deltas: std::ptr::null(),
            land_id: 0,
            land_offset: 0.0,
            default_land: 0.0,
            threshold: 0.0,
            markers: std::ptr::null(),
            marker_count: 0,
            whole: false,
            refs: std::ptr::null(),
            ref_count: 0,
            physics: std::ptr::null(),
            physics_count: 0,
            combined: std::ptr::null(),
            combined_count: 0,
            precombine: false,
            previs: true,
        }
    }

    #[test]
    fn errors_come_back_as_errors() {
        let e = run(&[exterior((1, 1))]).err().unwrap();
        assert!(e.contains("centre cell"), "{e}");
    }

    #[test]
    fn references_are_combinable_by_their_record() {
        let nothing = PvbStr { ptr: std::ptr::null(), len: 0 };
        let combinable = |kind, facts, linked: &[u32]| {
            let r = PvbRef {
                form_id: PVB_UNNAMED | 1,
                kind,
                model: nothing,
                swap: std::ptr::null(),
                swap_count: 0,
                remap: 0.0,
                alpha_cutoff: -1,
                leaf: [1.0; 2],
                pos: [0.0; 3],
                rot: [0.0; 3],
                scale: 1.0,
                obnd: [0.0; 6],
                ref_flags: 0,
                base_flags: 0,
                facts,
                linked: linked.as_ptr(),
                linked_count: linked.len(),
                room: 0,
                parts: std::ptr::null(),
                part_count: 0,
            };
            // SAFETY: all of it lives for the call
            unsafe { pvb_ref_combinable(&r) }
        };
        assert!(combinable(PVB_KIND_STATIC, 0, &[]) && combinable(PVB_KIND_STATIC_COLLECTION, 0, &[0x19_5411]));
        assert!(!combinable(PVB_KIND_OTHER, 0, &[]) && !combinable(PVB_KIND_STATIC, PVB_FACT_SCRIPTED, &[]));
        assert!(!combinable(PVB_KIND_STATIC, 0, &[PVB_UNNAMED | 0x19_5411]) && !combinable(99, 0, &[]));
    }

    #[test]
    fn bad_strings_come_back_as_errors() {
        let bad = [0xFFu8];
        let mut cell = exterior((0, 0));
        cell.plugin = PvbStr { ptr: bad.as_ptr(), len: 1 };
        let e = run(&[cell]).err().unwrap();
        assert!(e.contains("UTF-8"), "{e}");
    }

    #[test]
    fn panics_come_back_as_errors() {
        let e = catch_unwind(|| panic!("boom")).map_err(|p| panicked(&*p)).unwrap_err();
        assert_eq!(e, "previsibine failed: boom");
    }

    #[test]
    fn options_are_listed_and_taken() {
        let mut n = 0;
        // SAFETY: n is writable
        let listed = unsafe { slice(pvb_options(&mut n), n) };
        assert!(run_with(&[], listed).is_ok());
        // SAFETY: listed for good
        let names: Vec<&str> = listed.iter().map(|o| unsafe { text(o.name) }.unwrap()).collect();
        assert!(names.contains(&"interior.tome.fine.crack"));
        for (name, value, why) in [("exterior.tome.voxell", "16", "no option"), ("exterior.join.small", "16", "expected a boolean")] {
            let e = run_with(&[], &[PvbOption { name: s(name), value: s(value) }]).err().unwrap();
            assert!(e.contains(why) && e.contains(name), "{e}");
            let (option, mut error) = (PvbOption { name: s(name), value: s(value) }, std::ptr::null_mut());
            // SAFETY: one option, error is writable and then set
            let checked = unsafe {
                assert!(!pvb_options_check(&option, 1, &mut error));
                let why = text(pvb_error_message(error)).unwrap().to_owned();
                pvb_error_free(error);
                why
            };
            assert_eq!(checked, e);
        }
        let mut error = std::ptr::null_mut();
        // SAFETY: listed for good, error is writable
        assert!(unsafe { pvb_options_check(listed.as_ptr(), listed.len(), &mut error) } && error.is_null());
    }

    #[test]
    fn a_host_ends_a_run_and_bad_names_of_its_plugins_are_an_error() {
        extern "C" fn stop(asked: *mut c_void) -> bool {
            // SAFETY: as the test makes it
            *unsafe { asked.cast::<Mutex<u32>>().as_ref() }.unwrap().lock().unwrap() += 1;
            false
        }
        let run = |host: &PvbHost| {
            let assets = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
            let mut taken = Mutex::<Vec<String>>::default();
            let files = PvbSink { ctx: (&raw mut taken).cast(), write, note: None, kept: None, written: PvbAssets { ctx: std::ptr::null_mut(), read: none, release } };
            let cell = PvbCell { exterior: false, precombine: true, previs: false, ..exterior((0, 0)) };
            let patch = PvbPatch { plugin: s("Patch.esp"), cells: &cell, cell_count: 1, files, previous: std::ptr::null(), first: std::ptr::null(), first_count: 0 };
            let (mut result, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
            // SAFETY: everything lives for the call, and the error is just made
            unsafe {
                assert!(!pvb_run(&patch, 1, &assets, std::ptr::null(), 0, host, &mut result, &mut error));
                Box::from_raw(error).0
            }
        };
        let (asked, bad) = (Mutex::new(0u32), PvbStr { ptr: [0xFFu8].as_ptr(), len: 1 });
        let host = PvbHost { ctx: (&raw const asked).cast_mut().cast(), go_on: Some(stop), plugins: std::ptr::null(), plugin_count: 0, geometry: std::ptr::null(), geometry_count: 0, later: None, gpu_spare: 0 };
        assert_eq!((run(&host).as_str(), *asked.lock().unwrap()), ("stopped by the host", 1));
        assert!(run(&PvbHost { plugins: &bad, plugin_count: 1, ..host }).contains("UTF-8"));
        assert!(run(&PvbHost { geometry: &bad, geometry_count: 1, ..host }).contains("UTF-8"));
    }

    #[test]
    fn nothing_to_build_writes_an_empty_index() {
        let mut taken = Mutex::default();
        let r = run_into(&mut taken, &[], &[]).unwrap();
        // SAFETY: r lives
        assert_eq!(unsafe { &*pvb_result_output(&*r, 0) }.cell_count, 0);
        // SAFETY: r lives
        assert!(unsafe { pvb_result_output(&*r, 1) }.is_null());
        assert_eq!(taken.into_inner().unwrap(), ["Patch.cdx"]);
    }

    #[test]
    fn a_file_not_taken_is_an_error() {
        let e = run_into(std::ptr::null_mut(), &[], &[]).err().unwrap();
        assert_eq!(e, "Patch.cdx was not taken");
    }
}
