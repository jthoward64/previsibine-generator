// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a host gives, as the library's own types.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io;
use std::mem::{MaybeUninit, align_of, offset_of, size_of};
use std::sync::Arc;

use previsibine::cdx::FormKey;
use previsibine::failure::Failure;
use previsibine::generate::{BaseKind, LAND_GRID, Land};
use previsibine::job::{CellInput, Exterior, RefInput};
use previsibine::keys::Marker;
use previsibine::options::{Given, Options};
use previsibine::precombine::RefFacts;
use previsibine::scene::{Model, Piece, Placement, Substitution, Swap};

use crate::types::*;

/// A struct that starts with its own size, by which later versions add to its end. Its bytes all zero are valid for every field
/// added after [`Versioned::FIRST`].
pub(crate) trait Versioned {
    const NAME: &'static str;
    /// Its size in 0.1.0, which no program can have less of.
    const FIRST: usize;
}

macro_rules! versioned {
    ($($of:ident ends in $last:ident: $as:ty;)*) => {
        $(impl Versioned for $of {
            const NAME: &'static str = stringify!($of);
            const FIRST: usize = (offset_of!($of, $last) + size_of::<$as>()).next_multiple_of(align_of::<usize>());
        })*
    };
}

versioned! {
    PvbSink ends in written: PvbAssets;
    PvbPrevious ends in same_sources: bool;
    PvbHost ends in warn_cell: Option<extern "C" fn(*mut c_void, u32, usize, u32, PvbStr)>;
    PvbPatch ends in first_count: usize;
}

/// The struct at `at` as this version has it: fields a smaller one lacks are zero, and what a larger one has besides must be.
///
/// # Safety
/// `at` is null or valid for the size it starts with.
pub(crate) unsafe fn versioned<T: Versioned>(at: *const T) -> io::Result<T> {
    let name = T::NAME;
    if at.is_null() {
        return Err(Failure::Input.error(format!("no {name}")));
    }
    // SAFETY: the caller's contract, here and below
    let size = unsafe { at.cast::<usize>().read() };
    if size < T::FIRST {
        return Err(Failure::Input.error(format!("{name}: its size is {size}, and the least there is {}", T::FIRST)));
    }
    let known = size_of::<T>();
    if size > known && unsafe { slice(at.cast::<u8>().add(known), size - known) }.iter().any(|&b| b != 0) {
        return Err(Failure::Input.error(format!("{name}: it has fields set that this version of the library does not know; a newer one is needed")));
    }
    let mut read = MaybeUninit::<T>::zeroed();
    // SAFETY: at least `FIRST` bytes are the caller's, which hold all fields that cannot be zero, and the rest is valid as zero
    unsafe {
        std::ptr::copy_nonoverlapping(at.cast::<u8>(), read.as_mut_ptr().cast::<u8>(), size.min(known));
        Ok(read.assume_init())
    }
}

/// The defaults with `values` set over them in order.
///
/// # Safety
/// `values` is valid for `count`, and so are its settings and texts.
pub(crate) unsafe fn settings(values: *const PvbSettingValue, count: usize) -> io::Result<Options> {
    let mut settings = Options::default();
    // SAFETY: the caller's contract, here and below
    for v in unsafe { slice(values, count) } {
        let setting = unsafe { v.setting.as_ref() }.ok_or_else(|| Failure::Input.error("a value without its setting"))?;
        let name = unsafe { text(setting.name) }?;
        let value = unsafe {
            match v.value.kind {
                PVB_VALUE_BOOL => Given::Bool(v.value.of.boolean),
                PVB_VALUE_UNSIGNED => Given::Unsigned(v.value.of.uint),
                PVB_VALUE_FLOAT => Given::Float(v.value.of.number),
                PVB_VALUE_OFF => Given::Off,
                PVB_VALUE_TEXT => Given::Text(text(v.value.of.text)?),
                kind => return Err(Failure::Input.error(format!("option {name}: value kind {kind}"))),
            }
        };
        settings.set_value(name, value)?;
    }
    Ok(settings)
}

/// # Safety
/// `ptr` is valid for `len` items, or `len` is 0.
pub(crate) unsafe fn slice<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if len == 0 {
        &[]
    } else {
        // SAFETY: the caller's contract
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// # Safety
/// As [`slice`].
pub(crate) unsafe fn text<'a>(s: PvbStr) -> io::Result<&'a str> {
    // SAFETY: the caller's contract
    std::str::from_utf8(unsafe { slice(s.ptr, s.len) }).map_err(|e| Failure::Input.error(format!("a string is not UTF-8: {e}")))
}

fn some(v: f32) -> Option<f32> {
    (!v.is_nan()).then_some(v)
}

/// What many references name, once.
#[derive(Default)]
pub(crate) struct Texts<'a> {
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
pub(crate) unsafe fn cell<'a>(c: &'a PvbCell, texts: &mut Texts<'a>) -> io::Result<CellInput> {
    // SAFETY: the caller's contract, here and below
    let land = if c.land_deltas.is_null() {
        None
    } else {
        let deltas = unsafe { slice(c.land_deltas, LAND_GRID * LAND_GRID) };
        Some(Land::from_vhgt(c.land_id, c.land_offset, deltas).ok_or_else(|| Failure::Input.error("land deltas of the wrong size"))?)
    };
    let exterior = c
        .exterior
        .then(|| -> io::Result<Exterior> {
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
unsafe fn substitutions(swap: *const PvbSubstitution, count: usize) -> io::Result<Vec<Substitution>> {
    // SAFETY: the caller's contract, here and below
    let swap = unsafe { slice(swap, count) }.iter();
    swap.map(|s| Ok(Substitution::new(unsafe { text(s.from) }?, unsafe { text(s.to) }?, some(s.remap)))).collect()
}

/// # Safety
/// Its pointers are valid for their counts.
unsafe fn parts<'a>(r: &'a PvbRef, texts: &mut Texts<'a>) -> io::Result<Arc<[Piece]>> {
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
pub(crate) unsafe fn facts(r: &PvbRef) -> io::Result<(BaseKind, RefFacts)> {
    let kind = match r.kind {
        PVB_KIND_STATIC => BaseKind::Static,
        PVB_KIND_STATIC_COLLECTION => BaseKind::StaticCollection,
        PVB_KIND_FURNITURE => BaseKind::Furniture,
        PVB_KIND_OTHER => BaseKind::Other,
        PVB_KIND_DOOR => BaseKind::Door,
        k => return Err(Failure::Input.error(format!("reference {:08x}: base kind {k}", r.form_id))),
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
unsafe fn reference<'a>(r: &'a PvbRef, texts: &mut Texts<'a>) -> io::Result<RefInput> {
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
