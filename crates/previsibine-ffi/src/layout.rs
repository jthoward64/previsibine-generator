// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What hosts compiled against an earlier header count on. A line here changes only along with [`PVB_INTERFACE`], except that
//! one is added for each new field, in `since`.

use std::mem::{offset_of, size_of};

use crate::*;

/// Name, offset and size.
type Field = (&'static str, usize, usize);

fn size_of_field<S, F>(_: fn(&S) -> &F) -> usize {
    size_of::<F>()
}

/// Checks a struct against its fields of 0.1.0, which end at `size`. Only a struct with `since` can gain fields, past `size`.
macro_rules! pinned {
    ($of:ident, $size:literal, { $($field:ident: $at:literal $len:literal),* }) => {
        pinned!(@fields $of, { $($field)* }, { $($field: $at $len),* });
        assert_eq!(size_of::<$of>(), $size, "{} is fixed", stringify!($of));
    };
    ($of:ident, $size:literal, { $($field:ident: $at:literal $len:literal),* }, since { $($new:ident: $new_at:literal $new_len:literal),* }) => {
        pinned!(@fields $of, { $($field)* $($new)* }, { $($field: $at $len,)* $($new: $new_at $new_len),* });
        let since: &[Field] = &[$((stringify!($new), $new_at, $new_len)),*];
        assert!(size_of::<$of>() >= $size && since.iter().all(|&(_, at, _)| at >= $size), "{} grows past its first size alone", stringify!($of));
    };
    (@fields $of:ident, { $($all:ident)* }, { $($field:ident: $at:literal $len:literal),* $(,)? }) => {{
        // a field with no line here does not compile
        let _ = |v: &$of| {
            let $of { $($all: _),* } = v;
        };
        let now: &[Field] = &[$((stringify!($field), offset_of!($of, $field), size_of_field(|s: &$of| &s.$field))),*];
        let then: &[Field] = &[$((stringify!($field), $at, $len)),*];
        assert_eq!(now, then, "{}", stringify!($of));
    }};
}

#[test]
#[cfg(target_pointer_width = "64")]
fn the_layouts_hosts_have_do_not_change() {
    pinned!(PvbStr, 16, { ptr: 0 8, len: 8 8 });
    pinned!(PvbSubstitution, 40, { from: 0 16, to: 16 16, remap: 32 4 });
    pinned!(PvbPlacement, 28, { pos: 0 12, rot: 12 12, scale: 24 4 });
    pinned!(PvbPart, 56, { model: 0 16, swap: 16 8, swap_count: 24 8, remap: 32 4, placements: 40 8, placement_count: 48 8 });
    pinned!(PvbRef, 160, {
        form_id: 0 4, kind: 4 4, model: 8 16, swap: 24 8, swap_count: 32 8, remap: 40 4, alpha_cutoff: 44 4, leaf: 48 8, pos: 56 12,
        rot: 68 12, scale: 80 4, obnd: 84 24, ref_flags: 108 4, base_flags: 112 4, facts: 116 4, linked: 120 8, linked_count: 128 8,
        room: 136 4, parts: 144 8, part_count: 152 8
    });
    pinned!(PvbMarker, 64, { form_id: 0 4, portal: 4 1, master: 5 1, pos: 8 12, rot: 20 12, scale: 32 4, half_extents: 36 12, linked: 48 8, linked_count: 56 8 });
    pinned!(PvbCell, 160, {
        form_id: 0 4, plugin: 8 16, exterior: 24 1, worldspace_id: 28 4, worldspace_plugin: 32 16, grid_x: 48 4, grid_y: 52 4,
        land_deltas: 56 8, land_id: 64 4, land_offset: 68 4, default_land: 72 4, threshold: 76 4, markers: 80 8, marker_count: 88 8,
        whole: 96 1, refs: 104 8, ref_count: 112 8, physics: 120 8, physics_count: 128 8, combined: 136 8, combined_count: 144 8,
        precombine: 152 1, previs: 153 1
    });
    pinned!(PvbBytes, 24, { ptr: 0 8, len: 8 8, handle: 16 8 });
    pinned!(PvbAssets, 24, { ctx: 0 8, read: 8 8, release: 16 8 });
    pinned!(PvbFile, 32, { path: 0 16, data: 16 8, len: 24 8 });
    pinned!(PvbMesh, 24, { key: 0 4, refs: 8 8, ref_count: 16 8 });
    pinned!(PvbApart, 24, { form_id: 0 4, why: 8 16 });
    pinned!(PvbCellOut, 72, {
        form_id: 0 4, has_combined: 4 1, meshes: 8 8, mesh_count: 16 8, apart: 24 8, apart_count: 32 8, has_physics: 40 1,
        physics: 48 8, physics_count: 56 8, has_tome_of: 64 1, in_tome_of: 68 4
    });
    pinned!(PvbValue, 24, { kind: 0 4, of: 8 16 });
    pinned!(PvbSettingValue, 32, { setting: 0 8, value: 8 24 });
    pinned!(PvbLeft, 8, { cell: 0 4, why: 4 4 });

    pinned!(PvbSink, 64, { size: 0 8, ctx: 8 8, write: 16 8, note: 24 8, kept: 32 8, written: 40 24 }, since {});
    pinned!(PvbPrevious, 72, { size: 0 8, state: 8 8, state_len: 16 8, notes: 24 8, notes_len: 32 8, output: 40 24, same_sources: 64 1 }, since {});
    pinned!(PvbHost, 104, {
        size: 0 8, ctx: 8 8, go_on: 16 8, plugins: 24 8, plugin_count: 32 8, geometry: 40 8, geometry_count: 48 8, later: 56 8,
        gpu_spare: 64 8, warn_file: 72 8, warn_cell: 80 8, progress: 88 8, gpu: 96 4
    }, since {});
    pinned!(PvbPatch, 72, { size: 0 8, plugin: 8 16, cells: 24 8, cell_count: 32 8, files: 40 8, previous: 48 8, first: 56 8, first_count: 64 8 }, since {});
    pinned!(PvbGpu, 32, { name: 0 16, memory: 16 8, ray_queries: 24 1 }, since {});
    // the library owns these
    pinned!(PvbOutput, 48, { cells: 0 8, cell_count: 8 8, kept: 16 8, kept_count: 24 8, state: 32 8, state_len: 40 8 }, since {});
    pinned!(PvbSetting, 120, { name: 0 16, kind: 16 4, initial: 24 24, stable: 48 1, help: 56 16, min: 72 24, max: 96 24 }, since {});
}

#[test]
fn the_stable_settings_stay_as_they_are() {
    let mut count = 0;
    // SAFETY: the count is written, and what is listed stays for good
    let listed = unsafe { std::slice::from_raw_parts(pvb_settings(&mut count), count) };
    // SAFETY: as above, and a bool initial value is read as one
    let stable: Vec<(&str, u32, u64)> = (listed.iter().map(|&s| unsafe { &*s }).filter(|s| s.stable))
        .map(|s| unsafe {
            let name = std::str::from_utf8(std::slice::from_raw_parts(s.name.ptr, s.name.len)).unwrap();
            (name, s.kind, if s.kind == PVB_VALUE_BOOL { u64::from(s.initial.of.boolean) } else { s.initial.of.uint })
        })
        .collect();
    let (bool, number) = (PVB_VALUE_BOOL, PVB_VALUE_UNSIGNED);
    let then = [("at_once", number, 0), ("exterior.join.ps4", bool, 0), ("exterior.tome.eyes", number, 262144), ("interior.join.ps4", bool, 0), ("interior.tome.eyes", number, 262144)];
    let mut now = stable.clone();
    now.sort_unstable();
    assert_eq!(now, then);
}
