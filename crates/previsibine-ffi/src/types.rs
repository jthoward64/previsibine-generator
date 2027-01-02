// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The types of the interface.

use std::ffi::c_void;

use previsibine::job::{self, JobOutput};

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
    /// `sizeof` this struct.
    pub size: usize,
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
    /// `sizeof` this struct.
    pub size: usize,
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
    /// `sizeof` this struct.
    pub size: usize,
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
    /// Null, or told of each file the run goes on without, once, from many threads at once. `code` is a `PVB_WARNING_` value,
    /// `path` Data-relative and valid during the call. Only what the run builds is looked at, not what it keeps from earlier runs.
    pub warn_file: Option<extern "C" fn(ctx: *mut c_void, code: u32, path: PvbStr)>,
    /// As `warn_file`, once for each cell and file: `patch` is the index of the cell's patch, `cell` its form id.
    pub warn_cell: Option<extern "C" fn(ctx: *mut c_void, code: u32, patch: usize, cell: u32, path: PvbStr)>,
    /// Null, or told how far the run is, one call at a time: each `stage`, a `PVB_STAGE_` value, first with `done` 0, then as
    /// its cells or tomes are finished, kept or left. `total` counts them in all patches.
    pub progress: Option<extern "C" fn(ctx: *mut c_void, stage: u32, done: usize, total: usize)>,
    /// The GPU to check tomes with, by its place in the list of `pvb_gpus` from 1; 0 for the one the library chooses.
    pub gpu: u32,
}

/// A GPU there is, owned by the library and valid while it is loaded. Later versions can add to its end.
#[repr(C)]
pub struct PvbGpu {
    pub name: PvbStr,
    /// Bytes of its own memory, 0 when the driver does not say.
    pub memory: u64,
    /// Whether tomes can be checked with it.
    pub ray_queries: bool,
}

/// Cells whose meshes are combined.
pub const PVB_STAGE_CELLS: u32 = 0;
/// Tomes, once all cells are done.
pub const PVB_STAGE_TOMES: u32 = 1;

/// The file is not there.
pub const PVB_WARNING_MISSING: u32 = 0;
/// The file cannot be read as what it is taken for.
pub const PVB_WARNING_UNREADABLE: u32 = 1;
/// A combined mesh whose shared geometry file is not among those read.
pub const PVB_WARNING_NO_GEOMETRY: u32 = 2;

/// A plugin to write, and the cells to build for it.
#[repr(C)]
pub struct PvbPatch {
    /// `sizeof` this struct.
    pub size: usize,
    /// Its file name.
    pub plugin: PvbStr,
    /// Form ids in them are by a numbering of the patch's own.
    pub cells: *const PvbCell,
    pub cell_count: usize,
    /// Takes its files.
    pub files: *const PvbSink,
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

/// A tome a run left to a later one.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbLeft {
    /// Form id of the cell it is named after, of an exterior cluster the centre.
    pub cell: u32,
    /// `PVB_LEFT_` value.
    pub why: u32,
}

/// `later` returned true.
pub const PVB_LEFT_LATER: u32 = 0;
/// There was no room for it in the GPU's memory beside `gpu_spare`.
pub const PVB_LEFT_GPU_MEMORY: u32 = 1;

/// Values of [`PvbValue::kind`] and [`PvbSetting::kind`].
pub const PVB_VALUE_BOOL: u32 = 0;
pub const PVB_VALUE_UNSIGNED: u32 = 1;
pub const PVB_VALUE_FLOAT: u32 = 2;
/// Turns off a setting that can be off. No setting is of this kind.
pub const PVB_VALUE_OFF: u32 = 3;
/// Read by the kind of the setting, as on a command line: JSON, or a string as it is. A whole group is a JSON object of all its fields.
pub const PVB_VALUE_TEXT: u32 = 4;

/// The member that [`PvbValue::kind`] says, none for `PVB_VALUE_OFF`.
#[repr(C)]
#[derive(Clone, Copy)]
pub union PvbValueOf {
    pub boolean: bool,
    pub uint: u64,
    pub number: f32,
    pub text: PvbStr,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbValue {
    /// `PVB_VALUE_` value.
    pub kind: u32,
    pub of: PvbValueOf,
}

/// A setting of a run, owned by the library and valid while it is loaded. Later versions can add to its end.
#[repr(C)]
pub struct PvbSetting {
    /// The path of the field from the top, such as `exterior.tome.fine.voxel`.
    pub name: PvbStr,
    /// `PVB_VALUE_` value of what it takes besides text. One that is off by default takes text.
    pub kind: u32,
    /// What it is where it is not set.
    pub initial: PvbValue,
    /// Whether its name, kind and initial value stay as they are in later versions.
    pub stable: bool,
    /// A sentence for a user, in English; empty where there is none.
    pub help: PvbStr,
    /// The least and the most it takes, of kind `PVB_VALUE_OFF` where there is no such limit or it is not known.
    pub min: PvbValue,
    pub max: PvbValue,
}

// SAFETY: what it points at is never changed or freed
unsafe impl Sync for PvbSetting {}
// SAFETY: as above
unsafe impl Send for PvbSetting {}

/// A setting and the value to give it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PvbSettingValue {
    pub setting: *const PvbSetting,
    pub value: PvbValue,
}

/// A run's output: that of each patch.
pub struct PvbResult(pub(crate) Vec<Made>);

/// The output of a patch.
pub(crate) struct Made {
    pub(crate) job: JobOutput,
    /// What `cells` point into.
    pub(crate) _meshes: Vec<Vec<PvbMesh>>,
    pub(crate) _apart: Vec<Vec<PvbApart>>,
    pub(crate) cells: Vec<PvbCellOut>,
    pub(crate) kept: Vec<PvbStr>,
    pub(crate) left: Vec<PvbLeft>,
    pub(crate) view: PvbOutput,
}

/// Values of `pvb_error_code`. Later versions can add to them: take one you do not know as `PVB_ERROR_OTHER`.
pub const PVB_ERROR_OTHER: u32 = 0;
/// `go_on` returned false.
pub const PVB_ERROR_STOPPED: u32 = 1;
/// What the call was given is wrong.
pub const PVB_ERROR_INPUT: u32 = 2;
pub const PVB_ERROR_NO_GPU: u32 = 3;
/// The GPU stopped working for this program, as after a driver reset. Another run can work.
pub const PVB_ERROR_GPU_LOST: u32 = 4;
/// `write` or `note` returned false.
pub const PVB_ERROR_NOT_TAKEN: u32 = 5;
/// An error in the library.
pub const PVB_ERROR_INTERNAL: u32 = 6;

/// Why a call failed.
pub struct PvbError {
    pub(crate) code: u32,
    pub(crate) message: String,
}
