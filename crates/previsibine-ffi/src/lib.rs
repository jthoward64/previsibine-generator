// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! C API of [`previsibine::job`]. Strings are UTF-8 and not NUL-terminated. Absent floats are NaN. A pointer with a
//! count of 0 may be null. Nothing a call is given is kept past it.

use std::ffi::c_void;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use libmimalloc_sys::{mi_collect, mi_option_arena_eager_commit, mi_option_purge_delay, mi_option_set};
use previsibine::failure::Failure;
use previsibine::gpu::{DeviceLost, Gpu};
use previsibine::job::{self, Patch};
use previsibine::precombine::combinable;
use previsibine::reuse::Previous;
use previsibine::threads;

mod callbacks;
mod gpus;
mod input;
#[cfg(test)]
mod layout;
mod output;
mod settings;
mod types;

pub use settings::*;
pub use types::*;

use callbacks::{Asked, Host, Taker};
use input::{Texts, cell, facts, settings, slice, text, versioned};
use output::str_of;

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

/// Builds what the cells of `patches` ask for, as files of each, given to its sink as they are finished. On success sets `result`
/// and returns true; else sets `error` and returns false, and the files given are not to be used. An exterior cluster is read
/// from the cells its patch has in it and the ring around it, 25 in all, centre cell included. A cell is built for one patch; those that
/// have it only to read are given the same references of it in the same order, and read what this run combines. `values` are set in
/// order over the defaults; a value that does not fit its setting is an error. `host` can be null.
///
/// # Safety
/// Every pointer is valid for its count, as each struct says, for the length of the call; `result` and `error` are
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_run(
    patches: *const *const PvbPatch,
    patch_count: usize,
    assets: *const PvbAssets,
    values: *const PvbSettingValue,
    value_count: usize,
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
    let run = catch_unwind(AssertUnwindSafe(|| -> io::Result<Box<PvbResult>> {
        // SAFETY: the caller's contract
        let (given, assets) = unsafe { (slice(patches, patch_count), assets.as_ref().ok_or_else(|| Failure::Input.error("no assets"))?) };
        // each struct as this version has it
        let mut read = Vec::with_capacity(given.len());
        for &patch in given {
            // SAFETY: the caller's contract
            let patch = unsafe { versioned(patch) }?;
            // SAFETY: the caller's contract
            let sink = unsafe { versioned(patch.files) }?;
            // SAFETY: the caller's contract
            let previous = (!patch.previous.is_null()).then(|| unsafe { versioned(patch.previous) }).transpose()?;
            read.push((patch, sink, previous));
        }
        let mut texts = Texts::default();
        let mut inputs = Vec::with_capacity(read.len());
        for (p, sink, previous) in &read {
            // SAFETY: the caller's contract
            let cells = unsafe { slice(p.cells, p.cell_count) }.iter().map(|c| unsafe { cell(c, &mut texts) }).collect::<Result<Vec<_>, _>>()?;
            // SAFETY: the caller's contract
            inputs.push((unsafe { text(p.plugin) }?, cells, Taker(sink), previous.as_ref().map(|p| (p, Host(&p.output))), unsafe { slice(p.first, p.first_count) }));
        }
        // SAFETY: the caller's contract
        let settings = unsafe { settings(values, value_count) }?;
        // SAFETY: the caller's contract
        let previous: Vec<Option<Previous>> = inputs.iter().map(|i| i.3.as_ref().map(|(p, output)| Previous { state: unsafe { slice(p.state, p.state_len) }, notes: unsafe { slice(p.notes, p.notes_len) }, output, same_sources: p.same_sources })).collect();
        let patches: Vec<Patch> = inputs.iter().zip(&previous).map(|((plugin, cells, to, _, first), p)| Patch { plugin, cells, to, previous: p.as_ref(), first }).collect();
        // SAFETY: the caller's contract
        let asked = (!host.is_null()).then(|| unsafe { versioned(host) }).transpose()?;
        let host = asked.as_ref().map(Asked);
        // SAFETY: the caller's contract
        let names = |of: fn(&PvbHost) -> (*const PvbStr, usize)| {
            let given = host.as_ref().map(|h| of(h.0)).map_or(&[][..], |(p, n)| unsafe { slice(p, n) });
            given.iter().map(|&p| unsafe { text(p) }).collect::<io::Result<Vec<_>>>()
        };
        let (plugins, geometry) = (names(|h| (h.plugins, h.plugin_count))?, names(|h| (h.geometry, h.geometry_count))?);
        let go_on = || host.as_ref().is_none_or(Asked::go_on);
        let later = |patch, cell| host.as_ref().is_some_and(|h| h.later(patch, cell));
        let (gpu_spare, gpu) = host.as_ref().map_or((0, 0), |h| (h.0.gpu_spare, h.0.gpu as usize));
        let warn_file = |why, path: &str| host.iter().for_each(|h| h.warn_file(why, path));
        let warn_cell = |why, patch, cell, path: &str| host.iter().for_each(|h| h.warn_cell(why, patch, cell, path));
        let progress = |stage, done, total| host.iter().for_each(|h| h.progress(stage, done, total));
        let host = job::Host {
            plugins: &plugins,
            geometry: &geometry,
            go_on: Some(&go_on),
            later: Some(&later),
            gpu_spare,
            gpu,
            warn_file: Some(&warn_file),
            warn_cell: Some(&warn_cell),
            progress: Some(&progress),
        };
        let made = job::run(&patches, &Host(assets), &settings, &host)?;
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
            unsafe { *error = Box::into_raw(Box::new(PvbError::from(e))) };
            false
        }
    }
}

/// Whether [`pvb_run`] would take `values`; on false, `*error` is why.
///
/// # Safety
/// `values` is valid for `value_count`, and so are its settings and texts; `error` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_validate_settings(values: *const PvbSettingValue, value_count: usize, error: *mut *mut PvbError) -> bool {
    // SAFETY: the caller's contract
    unsafe { told(|| settings(values, value_count).map(drop), error) }
}

/// Whether `done` is, and if not sets `*error` to why.
///
/// # Safety
/// `error` is writable.
unsafe fn told(done: impl FnOnce() -> io::Result<()>, error: *mut *mut PvbError) -> bool {
    match catch_unwind(AssertUnwindSafe(done)).unwrap_or_else(|panic| Err(panicked(&*panic))) {
        Ok(()) => true,
        Err(e) => {
            // SAFETY: the caller's contract
            unsafe { *error = Box::into_raw(Box::new(PvbError::from(e))) };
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
    unsafe { told(|| Gpu::there().map_err(|e| Failure::NoGpu.error(e)), error) }
}

/// The GPUs there are, `count` of them; none where there is no Vulkan. They are looked for once in a process, and the list
/// and what it points at belong to the library.
///
/// # Safety
/// `count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_gpus(count: *mut usize) -> *const *const PvbGpu {
    let all = gpus::all();
    // SAFETY: the caller's contract
    unsafe { *count = all.len() };
    all.as_ptr()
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
    unsafe { told(|| threads::set(count, begun).map_err(io::Error::other), error) }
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

/// The number of this interface, which `pvb_interface` of the library gives. It is another one only after a change that breaks a
/// program written for the one before: to a struct or function there was, or to what one of them means.
pub const PVB_INTERFACE: u32 = 1;

/// [`PVB_INTERFACE`] of the library. Compare it with the one your program was compiled with before any other call.
#[unsafe(no_mangle)]
pub extern "C" fn pvb_interface() -> u32 {
    PVB_INTERFACE
}

/// The release of the library, such as `0.1.0`, valid while it is loaded.
#[unsafe(no_mangle)]
pub extern "C" fn pvb_version() -> PvbStr {
    str_of(env!("CARGO_PKG_VERSION"))
}

/// Differs between libraries built from different source or dependencies, valid while it is loaded. Only to be compared for
/// equality, as by a program that keeps what a run made.
#[unsafe(no_mangle)]
pub extern "C" fn pvb_build() -> PvbStr {
    static BUILD: OnceLock<String> = OnceLock::new();
    str_of(BUILD.get_or_init(|| format!("{}{}", previsibine::BUILD, env!("PVB_FFI_BUILD"))))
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

/// The tomes of a patch that were left to a later run, `count` of them, in the order of its cells; null and none past the
/// last patch. They belong to the result.
///
/// # Safety
/// `result` came from [`pvb_run`] and is not freed, and `count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_result_left(result: *const PvbResult, patch: usize, count: *mut usize) -> *const PvbLeft {
    // SAFETY: the caller's contract
    let left = unsafe { &*result }.0.get(patch).map(|m| &m.left[..]);
    // SAFETY: as above
    unsafe { *count = left.map_or(0, <[_]>::len) };
    left.map_or(std::ptr::null(), <[_]>::as_ptr)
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
    str_of(unsafe { &(*error).message })
}

/// Which kind of failure it is, a `PVB_ERROR_` value.
///
/// # Safety
/// `error` is not freed, and came from this library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_error_code(error: *const PvbError) -> u32 {
    // SAFETY: the caller's contract
    unsafe { (*error).code }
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

fn panicked(panic: &(dyn std::any::Any + Send)) -> io::Error {
    if let Some(DeviceLost(why)) = panic.downcast_ref() {
        return Failure::GpuLost.error(format!("previsibine failed: {why}"));
    }
    let what = panic.downcast_ref::<&str>().copied().or_else(|| panic.downcast_ref::<String>().map(String::as_str));
    Failure::Internal.error(format!("previsibine failed: {}", what.unwrap_or("panic")))
}

impl From<io::Error> for PvbError {
    fn from(error: io::Error) -> Self {
        let code = match Failure::of(&error) {
            Failure::Other => PVB_ERROR_OTHER,
            Failure::Stopped => PVB_ERROR_STOPPED,
            Failure::Input => PVB_ERROR_INPUT,
            Failure::NoGpu => PVB_ERROR_NO_GPU,
            Failure::GpuLost => PVB_ERROR_GPU_LOST,
            Failure::NotTaken => PVB_ERROR_NOT_TAKEN,
            Failure::Internal => PVB_ERROR_INTERNAL,
        };
        Self { code, message: error.to_string() }
    }
}
#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use previsibine::asset::AssetSource;

    use crate::input::Versioned;

    use super::*;

    #[test]
    fn the_cli_is_written_for_this_interface() {
        let native = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../cli/Native.cs")).unwrap();
        let line = format!("private const uint Interface = {PVB_INTERFACE};");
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

    fn run(cells: &[PvbCell]) -> Result<Box<PvbResult>, (u32, String)> {
        run_with(cells, &[])
    }

    fn run_with(cells: &[PvbCell], values: &[PvbSettingValue]) -> Result<Box<PvbResult>, (u32, String)> {
        run_into(&mut Mutex::default(), cells, values)
    }

    fn run_into(taken: *mut Mutex<Vec<String>>, cells: &[PvbCell], values: &[PvbSettingValue]) -> Result<Box<PvbResult>, (u32, String)> {
        let written = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
        let files = PvbSink { size: size_of::<PvbSink>(), ctx: taken.cast(), write, note: None, kept: None, written };
        let assets = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
        let (mut result, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
        let patch = PvbPatch { size: size_of::<PvbPatch>(), plugin: s("Patch.esp"), cells: cells.as_ptr(), cell_count: cells.len(), files: &files, previous: std::ptr::null(), first: std::ptr::null(), first_count: 0 };
        // SAFETY: everything lives for the call
        let ok = unsafe { pvb_run(&std::ptr::from_ref(&patch), 1, &assets, values.as_ptr(), values.len(), std::ptr::null(), &mut result, &mut error) };
        if ok {
            // SAFETY: just made
            Ok(unsafe { Box::from_raw(result) })
        } else {
            // SAFETY: just made
            let e = unsafe { Box::from_raw(error) };
            Err((e.code, e.message))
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
        let (code, e) = run(&[exterior((1, 1))]).err().unwrap();
        assert!(code == PVB_ERROR_INPUT && e.contains("centre cell"), "{code} {e}");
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
        let (code, e) = run(&[cell]).err().unwrap();
        assert!(code == PVB_ERROR_INPUT && e.contains("UTF-8"), "{code} {e}");
    }

    #[test]
    fn panics_come_back_as_errors() {
        let told = |panic: Box<dyn std::any::Any + Send>| PvbError::from(panicked(&*panic));
        let e = told(catch_unwind(|| panic!("boom")).unwrap_err());
        assert_eq!((e.code, &*e.message), (PVB_ERROR_INTERNAL, "previsibine failed: boom"));
        let e = told(Box::new(DeviceLost("the GPU stopped working".to_owned())));
        assert_eq!((e.code, &*e.message), (PVB_ERROR_GPU_LOST, "previsibine failed: the GPU stopped working"));
    }

    fn setting(name: &str) -> *const PvbSetting {
        // SAFETY: lives for the call
        unsafe { pvb_setting(s(name)) }
    }

    /// The value of `name` that `text` gives, and what [`pvb_validate_settings`] says of it.
    fn validated(name: &str, value: PvbValue) -> Result<(), String> {
        let value = PvbSettingValue { setting: setting(name), value };
        let mut error = std::ptr::null_mut();
        // SAFETY: one value, error is writable and then set
        unsafe {
            if pvb_validate_settings(&value, 1, &mut error) {
                return Ok(());
            }
            let why = text(pvb_error_message(error)).unwrap().to_owned();
            pvb_error_free(error);
            Err(why)
        }
    }

    fn typed(text: &str) -> PvbValue {
        PvbValue { kind: PVB_VALUE_TEXT, of: PvbValueOf { text: s(text) } }
    }

    #[test]
    fn settings_are_listed_and_taken() {
        let mut n = 0;
        // SAFETY: n is writable, and what is listed is there for good
        let listed: Vec<&PvbSetting> = unsafe { slice(pvb_settings(&mut n), n).iter().map(|&p| &*p).collect() };
        let values: Vec<PvbSettingValue> = listed.iter().map(|&setting| PvbSettingValue { setting, value: setting.initial }).collect();
        assert!(run_with(&[], &values).is_ok());
        // SAFETY: listed for good
        let names: Vec<&str> = listed.iter().map(|o| unsafe { text(o.name) }.unwrap()).collect();
        assert!(names.contains(&"interior.tome.fine.crack"));
        assert!(!names.contains(&"interior.tome.fine") && !names.iter().any(|n| n.contains(".told.")));
        assert!(!setting("interior.tome.told.limits").is_null() && setting("exterior.tome.voxell").is_null());
        let off = PvbValue { kind: PVB_VALUE_OFF, of: PvbValueOf { uint: 0 } };
        assert_eq!(validated("interior.tome.fine", off), Ok(()));
        assert_eq!(validated("exterior.join.small", typed("false")), Ok(()));
        for (value, why) in [(typed("16"), "expected a boolean"), (PvbValue { kind: 99, ..off }, "value kind 99")] {
            let e = validated("exterior.join.small", value).unwrap_err();
            assert!(e.contains(why) && e.contains("exterior.join.small"), "{e}");
        }
        assert!(validated("exterior.tome.voxell", off).unwrap_err().contains("without its setting"));
        let fine_off_then_set = [("exterior.tome.fine", off), ("exterior.tome.fine.voxel", typed("16"))].map(|(name, value)| PvbSettingValue { setting: setting(name), value });
        let (code, e) = run_with(&[], &fine_off_then_set).err().unwrap();
        assert!(code == PVB_ERROR_INPUT && e.contains("exterior.tome.fine is off"), "{code} {e}");
    }

    #[test]
    fn the_exported_pointers_are_the_settings_by_name() {
        for (pointer, name) in [
            (pvb_setting_at_once, "at_once"),
            (pvb_setting_exterior_join_ps4, "exterior.join.ps4"),
            (pvb_setting_interior_join_ps4, "interior.join.ps4"),
            (pvb_setting_exterior_tome_eyes, "exterior.tome.eyes"),
            (pvb_setting_interior_tome_eyes, "interior.tome.eyes"),
        ] {
            assert!(std::ptr::eq(pointer, setting(name)) && pointer.stable, "{name}");
        }
    }

    #[test]
    fn a_host_is_warned_through_its_callbacks() {
        extern "C" fn warn(told: *mut c_void, code: u32, path: PvbStr) {
            // SAFETY: as the test makes it, and the path is lent for the call
            let told = unsafe { told.cast::<Mutex<Vec<(u32, String)>>>().as_ref() }.unwrap();
            told.lock().unwrap().push((code, unsafe { text(path) }.unwrap().to_owned()));
        }
        let told = Mutex::<Vec<(u32, String)>>::default();
        let assets = PvbAssets { ctx: std::ptr::null_mut(), read: none, release };
        let geometry = [s("Geometry/Gone.csg")];
        let host = PvbHost { size: size_of::<PvbHost>(), ctx: (&raw const told).cast_mut().cast(), go_on: None, plugins: std::ptr::null(), plugin_count: 0, geometry: geometry.as_ptr(), geometry_count: 1, later: None, gpu_spare: 0, warn_file: Some(warn), warn_cell: None, progress: None, gpu: 0 };
        let (mut result, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: everything lives for the call, and the result is just made
        unsafe {
            assert!(pvb_run(std::ptr::null(), 0, &assets, std::ptr::null(), 0, &host, &mut result, &mut error));
            pvb_result_free(result);
        }
        assert_eq!(*told.lock().unwrap(), [(PVB_WARNING_MISSING, "geometry\\gone.csg".to_owned())]);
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
            let files = PvbSink { size: size_of::<PvbSink>(), ctx: (&raw mut taken).cast(), write, note: None, kept: None, written: PvbAssets { ctx: std::ptr::null_mut(), read: none, release } };
            let cell = PvbCell { exterior: false, precombine: true, previs: false, ..exterior((0, 0)) };
            let patch = PvbPatch { size: size_of::<PvbPatch>(), plugin: s("Patch.esp"), cells: &cell, cell_count: 1, files: &files, previous: std::ptr::null(), first: std::ptr::null(), first_count: 0 };
            let (mut result, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
            // SAFETY: everything lives for the call, and the error is just made
            unsafe {
                assert!(!pvb_run(&std::ptr::from_ref(&patch), 1, &assets, std::ptr::null(), 0, host, &mut result, &mut error));
                Box::from_raw(error).message
            }
        };
        let (asked, bad) = (Mutex::new(0u32), PvbStr { ptr: [0xFFu8].as_ptr(), len: 1 });
        let host = PvbHost { size: size_of::<PvbHost>(), ctx: (&raw const asked).cast_mut().cast(), go_on: Some(stop), plugins: std::ptr::null(), plugin_count: 0, geometry: std::ptr::null(), geometry_count: 0, later: None, gpu_spare: 0, warn_file: None, warn_cell: None, progress: None, gpu: 0 };
        assert_eq!((run(&host).as_str(), *asked.lock().unwrap()), ("stopped by the host", 1));
        assert!(run(&PvbHost { plugins: &bad, plugin_count: 1, ..host }).contains("UTF-8"));
        assert!(run(&PvbHost { geometry: &bad, geometry_count: 1, ..host }).contains("UTF-8"));
    }

    #[test]
    fn a_struct_of_another_size_is_read_or_refused() {
        /// A [`PvbHost`] of a later version, with one field more.
        #[repr(C)]
        struct Later {
            host: PvbHost,
            more: u64,
        }
        let host = PvbHost { size: size_of::<Later>(), ctx: std::ptr::null_mut(), go_on: None, plugins: std::ptr::null(), plugin_count: 0, geometry: std::ptr::null(), geometry_count: 0, later: None, gpu_spare: 7, warn_file: None, warn_cell: None, progress: None, gpu: 0 };
        let mut later = Later { host, more: 0 };
        let read = |later: &Later| unsafe { versioned::<PvbHost>(std::ptr::from_ref(later).cast()) };
        assert_eq!(read(&later).map(|h| h.gpu_spare).ok(), Some(7));
        later.more = 1;
        assert!(read(&later).is_err_and(|e| e.to_string().contains("newer")));
        later.host.size = size_of::<PvbHost>() - 8;
        assert!(read(&later).is_err_and(|e| e.to_string().contains("the least")));
        assert_eq!((PvbHost::FIRST, PvbSink::FIRST), (size_of::<PvbHost>(), size_of::<PvbSink>()));
        assert_eq!((PvbPatch::FIRST, PvbPrevious::FIRST), (size_of::<PvbPatch>(), size_of::<PvbPrevious>()));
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
        assert_eq!(e, (PVB_ERROR_NOT_TAKEN, "Patch.cdx was not taken".to_owned()));
    }
}
