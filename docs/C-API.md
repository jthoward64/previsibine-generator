<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# C API

This document describes the C interface of the generator: how to build and link it, every function and
struct, who owns each pointer, how errors and threads work, and a complete example. The interface builds
combined meshes, tomes and the index for a set of game cells in one call. What it builds is described in
[Algorithm.md](Algorithm.md); how the results go into plugin records is described in
[Records.md](Records.md). The program [`pvb`](CLI.md) is a complete host of the interface in C#.

## Building and linking

The interface is the crate `previsibine-ffi`. Its library is named `pvb`.

    cargo build --release -p previsibine-ffi

| File | Path |
|---|---|
| Shared library on Linux | `target/release/libpvb.so` |
| Header | `crates/previsibine-ffi/include/pvb.h` |

The header is generated from the Rust source by the build, and is not edited by hand.

    cc -std=c11 -I crates/previsibine-ffi/include example.c -L target/release -lpvb -o example

A GPU with Vulkan and hardware ray queries is needed at run time as soon as one tome is built. Combined
meshes are built without one.

## Conventions

- **Strings** are `PvbStr`: UTF-8 bytes and a length, without a terminating NUL.
- **Arrays** are a pointer and a count. The pointer is not read when the count is 0, so it can be null.
- **Absent numbers** are NaN, where a field says so.
- **Paths** are relative to the game's data folder and use backslashes.
- **Form ids** of one [patch](#pvbpatch) share one numbering, the one the written records and tomes use. A form that these never
  name needs no number there, and so its plugin need not be a master: its id is `PVB_UNNAMED`, `0xFF000000`, with the
  low 24 bits of its own. A run that would write such an id fails. Top bytes from `0xFD` on are not for numbered forms, as
  tomes have ids of their own there.
- **Input memory** belongs to the caller. Nothing passed to a call is kept after the call returns.

## Functions

### pvb_run

```c
bool pvb_run(const PvbPatch *patches,
             size_t patch_count,
             const PvbAssets *assets,
             const PvbOption *options,
             size_t option_count,
             PvbResult **result,
             PvbError **error);
```

Builds what the cells of each patch ask for, as files of its plugin.

| Parameter | Meaning |
|---|---|
| `patches`, `patch_count` | Plugins to write and their cells; see [PvbPatch](#pvbpatch) |
| `assets` | Callbacks through which game files are read. Must not be null |
| `options`, `option_count` | Settings that differ from the defaults; see [Options](#options). None for the defaults |
| `result` | Set to a new result on success |
| `error` | Set to a new error on failure |

Returns true on success and false on failure. Exactly one of `*result` and `*error` is written; the other is
left as it was. Both parameters must be valid to write to.

The library reads no environment variables. It writes no files, except those that the
[diagnostic options](Settings.md#diagnostics) name.

### pvb_options

```c
const PvbOption *pvb_options(size_t *count);
```

Returns an array of every option `pvb_run` knows, each with its default, and sets `*count` to their number.
`count` must not be null. The array and its strings belong to the library, are valid while it is loaded,
and are not freed. Every call returns the same array.

### pvb_options_check

```c
bool pvb_options_check(const PvbOption *options, size_t option_count, PvbError **error);
```

Returns true when `pvb_run` would take these options. On false, `*error` is set as `pvb_run` sets it, and is
freed with `pvb_error_free`. Nothing is built.

### pvb_ref_combinable

```c
bool pvb_ref_combinable(const PvbRef *reference);
```

Returns whether `pvb_run` may put a reference in a combined mesh. It reads only `kind`, `ref_flags`, `base_flags`, `facts`
and `linked`, and a `kind` that does not exist gives false. The rest of the struct can be zero.

The references that a run can name are those this is true for, in game cells with `precombine`, and those in the
`physics` of any cell. Cells, worldspaces, terrain and markers can be named too. All other forms can have
[`PVB_UNNAMED`](#conventions) ids.

### pvb_result_output

```c
const PvbOutput *pvb_result_output(const PvbResult *result, size_t patch);
```

Returns what the run has to say of the cells of a patch, by its place in `patches` from 0, or null when there is none. The struct and everything it points to belong to the result and are valid until
`pvb_result_free`. `result` must not be null.

### pvb_result_free

```c
void pvb_result_free(PvbResult *result);
```

Frees a result and its output. Null is allowed and does nothing. A result is freed once.

### pvb_error_message

```c
PvbStr pvb_error_message(const PvbError *error);
```

Returns the reason for a failure. The text belongs to the error and is valid until `pvb_error_free`.
`error` must not be null.

### pvb_error_free

```c
void pvb_error_free(PvbError *error);
```

Frees an error. Null is allowed and does nothing. An error is freed once.

## Options

```c
typedef struct {
  PvbStr name;
  PvbStr value;
} PvbOption;
```

An option sets one setting of the generator for one kind of place. The strings belong to the caller and are
not kept after the call.

**Names** are paths of fields, joined by dots. The first part is `exterior` or `interior`, the second `tome`
or `join`, and the rest is the setting: `exterior.tome.fine.gap`, `interior.join.side`. `at_once` alone is for
the whole run.
[Settings.md](Settings.md) describes each, and `pvb_options` lists them.

**Values** are JSON. Text that is not JSON is taken as a string, so a string needs no quotation marks unless
it reads as JSON itself, such as `12` or `true`.

| Setting | Value |
|---|---|
| Number | `8`, `0.25` |
| Switch | `true` or `false` |
| List | `[1.5, 256]`, with all its values |
| Text | `setdressing` or `"setdressing"` |
| Off, for a setting that can be off | `null` |
| Group | An object with all its fields |

A group that is off, such as `exterior.tome.knit`, is a single option whose value is `null`. The names below
it do not exist until an earlier option of the same call has set the group to an object. A group that is on,
such as `exterior.tome.fine`, is listed field by field. It is turned off by setting its own name to `null`.

Options are applied in the order given, over the defaults. A later one replaces an earlier one with the same
name. They are checked before anything is built, and the first that is wrong fails the call:

| Message contains | Cause |
|---|---|
| `no option` | The name does not exist |
| `is off; set it whole, as a JSON object` | The name lies in a group that is off |
| `option <name> = <value>:` | The value does not fit. The rest says how: a wrong type, a missing or unknown field of an object, `out of range`, or `not over 0` for a voxel or tile size |

## Input structs

### PvbCell

One game cell.

| Field | Meaning |
|---|---|
| `form_id` | The cell's form id. Its low 24 bits name the cell's files |
| `plugin` | File name of the plugin the form id belongs to |
| `exterior` | Whether the cell is in a worldspace. The fields down to `default_land` are used only if it is, but `land_deltas` is read whenever it is not null |
| `worldspace_id`, `worldspace_plugin` | The worldspace: its form id as the patch's records have it, like `form_id`, and the file name of its plugin |
| `grid_x`, `grid_y` | The cell's place in the worldspace |
| `land_deltas` | 33x33 height deltas from the LAND record's VHGT, x fastest. Null for no terrain |
| `land_id` | Form id of the LAND record |
| `land_offset` | Height offset of the VHGT |
| `default_land` | The worldspace's default land height |
| `markers`, `marker_count` | Room and portal markers, for interiors |
| `refs`, `ref_count` | Placed references |
| `physics`, `physics_count` | The cell's XPRI list as the load order has it |
| `combined`, `combined_count` | The cell's XCRI keys as the load order has them |
| `precombine` | Builds the cell's combined meshes |
| `previs` | Builds the cell's tome. For an exterior cell that is the tome of its exterior cluster |

| `precombine` | `previs` | Result |
|---|---|---|
| yes | yes | Combined meshes, and the tome that fits them |
| yes | no | Combined meshes only. A tome the cell had does not fit them; see [PvbCellOut](#pvbcellout) |
| no | yes | A tome for the combined meshes the cell has, by `combined` and `physics` |
| no | no | The cell is only read |

One cell with `previs` is enough for the tome of its exterior cluster to be built, whether or not the others
have it.

The tome of an exterior cluster, 3x3 cells, reads the given cells of the worldspace up to 2 cells from the
centre on either axis: the cluster and one ring around it, 25 cells. Given cells farther away are not read
for it. Cells that are missing are treated as not there, so what they hold neither occludes nor is culled.
The centre cell must be given. An interior needs only itself.

### PvbRef

One placed reference.

| Field | Meaning |
|---|---|
| `form_id` | Its form id |
| `kind` | Kind of its base, a `PVB_KIND_` value |
| `model` | The base's model, relative to `meshes\` |
| `swap`, `swap_count` | The reference's material swap, or its base's when it has none |
| `remap` | Colour remapping index of the base's model. NaN for none |
| `leaf` | Leaf amplitude and frequency of a static; 1 and 1 when its record has none. NaN in the first for a static collection |
| `pos`, `rot`, `scale` | Placement, as the record stores it |
| `obnd` | Object bounds of the base: least x, y, z, then greatest. NaN in the first for none |
| `ref_flags`, `base_flags` | Record flags of the reference and of its base |
| `facts` | `PVB_FACT_` bits |
| `linked`, `linked_count` | The keyword of each linked reference, 0 for a link without one |
| `room` | The room its XMBR field names, 0 for none |
| `parts`, `part_count` | The parts of a static collection, see [PvbPart](#pvbpart). None for other bases, or when a part has no model: the collection's own model is then combined |

| Kind | Value | Base record |
|---|---|---|
| `PVB_KIND_STATIC` | 0 | STAT |
| `PVB_KIND_STATIC_COLLECTION` | 1 | SCOL |
| `PVB_KIND_FURNITURE` | 2 | FURN |
| `PVB_KIND_OTHER` | 3 | Any other |
| `PVB_KIND_DOOR` | 4 | DOOR |

| Fact | Value | Set when |
|---|---|---|
| `PVB_FACT_ENABLE_PARENT` | 1 | The reference has an enable parent |
| `PVB_FACT_ATTACH` | 2 | It is attached to another reference |
| `PVB_FACT_EMITTANCE` | 4 | It has an emittance source |
| `PVB_FACT_LOCATION_REF_TYPE` | 8 | It has a location reference type |
| `PVB_FACT_SCRIPTED` | 16 | It has a script |
| `PVB_FACT_WORKSHOP` | 32 | A COBJ creates the base and the reference lies in a workbench's buildable area |
| `PVB_FACT_LOAD_DOOR` | 64 | It is a door that leads to another place |

A physics reference that is a target needs object bounds; without them the run fails.

### PvbPart

A static of a static collection, one ONAM and DATA pair of its record. References to one collection can
point at the same parts.

| Field | Meaning |
|---|---|
| `model` | The static's model, relative to `meshes\` |
| `swap`, `swap_count` | The static's own material swap. That of the reference or collection comes on top |
| `remap` | Colour remapping index of the static's model. NaN for none |
| `placements`, `placement_count` | Position, rotation and scale of each placement in the collection, as the record stores them |

### PvbSubstitution

One entry of a material swap: `from` and `to` are material paths, and `remap` is the entry's colour
remapping index, NaN for none. A `*` in `from` matches any text, which fills the next `*` of `to`.

### PvbMarker

One room or portal marker of an interior.

| Field | Meaning |
|---|---|
| `form_id` | Its form id |
| `portal` | True for a portal marker, false for a room marker |
| `master` | Bit 0 of the third byte of the marker's XRMR |
| `pos`, `rot`, `scale` | Placement |
| `half_extents` | Half its size on each axis |
| `linked`, `linked_count` | The rooms its XLRM fields name |

### PvbAssets and PvbBytes

`PvbAssets` holds the callbacks that supply game files.

| Field | Meaning |
|---|---|
| `ctx` | A pointer of the host's own, passed to both callbacks |
| `read` | Fills `*out` with the file at `path` and returns true, or returns false when there is none |
| `release` | Gives back the bytes one successful `read` lent |

| `PvbBytes` field | Meaning |
|---|---|
| `ptr`, `len` | The file's bytes |
| `handle` | The host's own, passed back to `release` |

- The generator calls `release` once for each `read` that returned true, on any thread and before `pvb_run`
  returns. It copies most files and releases them at once.
- It keeps `.csg` files for most of the run. They are the largest it reads, so a host saves memory by lending
  them from a memory map.
- Bytes must stay valid and unchanged until their `release`.
- Paths can have any letter case, and the game's file system is not case sensitive, so the host has to
  match them without regard to case.
- The host decides which file wins. The game takes loose files over archives, and later archives over
  earlier ones.
- `path` is valid only during the call.

### PvbPatch

A plugin to write, and what to build for it.

| Field | Meaning |
|---|---|
| `plugin` | File name of the plugin that will hold the records, such as `Patch.esp`. It names the shared geometry file and the index |
| `cells`, `cell_count` | Cells to build, and cells only to read |
| `files` | Callback that takes the files made for it; see [PvbSink](#pvbsink-and-pvbfile) |
| `previous` | What an earlier run left of it; see [PvbPrevious](#pvbprevious). Null for none |

More than one is for cells that one plugin cannot hold: a plugin has at most 253 masters here, and a `.csg` file at most
4 GiB of geometry. A run that would exceed the latter fails.

- All combined meshes of the run are built before any tome. A tome near the border of two patches so sees the new meshes of
  both, which it does not when they are built by two runs.
- A cell is built for one patch. Another patch whose clusters reach it is given it only to read, with the same references in the
  same order; ids can differ, as each patch has a numbering of its own. Anything else is an error.
- The cells that an exterior cluster is read from all have to be among those of its patch.

### PvbPrevious

What an earlier run left. Its tomes and combined meshes that this run would build the same are kept, and the shared
geometry if all of its meshes are: they are named in `kept` of the output and are not given to `write`.

| Field | Meaning |
|---|---|
| `state`, `state_len` | `state` of that run's `PvbOutput`. None when no run has ended |
| `notes`, `notes_len` | What [`note`](#pvbsink-and-pvbfile) took from runs since that did not end, one after another. None when there are none |
| `output` | Callbacks that read the files those runs made, by the `path` they gave them, the last given for a path. The rules are those of [PvbAssets](#pvbassets-and-pvbbytes) |

- A state that is damaged, cut short or of another build of the library counts as none. It is never an error. Of notes only
  those damaged do, and later ones of the same run.
- A file that `output` lends is given back before `write` is called for its path, so both can be the same file.
- A file that `output` does not have, or that is not as it was made, is built again.
- What a file was built from is compared through `assets`: each file its build read, and each it did not find.
- A tome is known by its path, so a run may ask for other cells than the last. What is known of tomes not
  asked for goes into the new state. Of combined meshes only those of the last run that built any are known.
- `output` may read the folder that `write` writes to.

## Output structs

### PvbOutput

| Field | Meaning |
|---|---|
| `cells`, `cell_count` | One entry for each cell with `precombine` or `previs`, in the order given |
| `kept`, `kept_count` | Paths of the files of the previous output that stay as they are. Their cells are in `cells` like any other |
| `state`, `state_len` | For `PvbPrevious` of the next run |

### PvbSink and PvbFile

`PvbSink` holds the callback that takes the files to install, each as soon as it is finished.

| Field | Meaning |
|---|---|
| `ctx` | A pointer of the host's own, passed to the callback |
| `write` | Takes one `PvbFile` and returns true, or returns false to end the run with an error |
| `note` | Null, or takes what the next run needs to go on from this one if it does not end, and returns as `write` does |
| `kept` | Null, or hears of each file of `PvbPrevious.output` that stays as it is, by its path and as soon as that is known. Called from many threads at once |
| `written` | A `PvbAssets` that reads the files taken, by the paths they were given with |

In `PvbFile`, `path` is relative to the data folder; `data` and `len` are the contents. They are lent for the length
of the call. The files come in no order, and one whose path was given before replaces it.

The bytes given to `note` are to be put after those it was given before, so that a host that is killed still has them. They
are for `notes` of [PvbPrevious](#pvbprevious), and speak of files that `write` has taken. `note` is called from one thread at a time.
After a run that returned true they are not needed: its `state` has all of it.

The files belong together, and with the records: until `pvb_run` has returned true they are not to be put where
the game reads them.

Tomes are built from the combined meshes and the shared geometry of the same run, which the library does not keep
in memory. It reads them through `written`, at any time from when `write` has returned until `pvb_run` returns.
A file that `written` does not have ends the run with an error.

### PvbCellOut

What a built cell's record has to say.

| Field | Meaning |
|---|---|
| `form_id` | The cell |
| `has_combined` | Whether XCRI is to be written. False when only the tome was built |
| `meshes`, `mesh_count` | The combined meshes, in the order XCRI lists them |
| `apart`, `apart_count` | References left out of the combined meshes |
| `has_physics` | Whether XPRI and VISI are to be written. True when the cell's tome was built, also by the `previs` of another cell of its exterior cluster |
| `physics`, `physics_count` | The references the tome culls one by one |
| `has_tome_of` | Whether RVIS is to be written. Set for exteriors whose tome was built |
| `in_tome_of` | Form id of the centre cell of the exterior cluster |

An exterior tome holds the cells of the whole exterior cluster. The output has record data only for those
of its cells that were asked for with `precombine` or `previs`.

When `has_combined` is true and `has_physics` is false, the cell has rebuilt meshes and no tome that fits them.
The host then either builds the tome in another call or writes the record without XPRI, VISI and RVIS.

### PvbMesh and PvbApart

`PvbMesh` is one combined mesh: its `key` and the form ids `refs` in it. `PvbApart` is one reference left
out: its `form_id` and `why`, a text for people to read.

## Errors

A failed call has no result, and the files it gave to `write` until then are to be thrown away.

| Message contains | Cause |
|---|---|
| `no assets` | `assets` is null |
| `no sink for the files` | `files` is null |
| `was not taken` | `write` returned false |
| `a string is not UTF-8` | An input string is not UTF-8 |
| `base kind` | `kind` of a reference is not a `PVB_KIND_` value |
| `no option`, `option` | An option is wrong; see [Options](#options) |
| `its centre cell is not given` | The tome of an exterior cell is to be built and the centre of its exterior cluster is not given |
| `no GPU to check tomes with` | A tome is to be built and no GPU with ray queries was found |
| `limits dumped` | The option `tome.told.limit_list` is set, which writes a file in place of a tome |
| `previsibine failed` | An internal error. It is caught and does not unwind into the caller |

Other messages come from reading game files and writing the results. The texts are meant for people and are
not a stable interface.

A model that is missing or cannot be read is not an error. The reference is left out of combined meshes and
does not occlude.

## Threads

- `pvb_run` blocks until the build is done and spreads its work over all processor threads. It builds several
  tomes at once, fewer while the system or the GPU is short of memory. The option `at_once` sets how many at most.
- `read`, `release` and `write` are called from many threads at once, so the host has to make them safe for
  that.
- No callback may unwind or jump out of the call, by a C++ exception or by `longjmp`.
- `pvb_options` and `pvb_options_check` can be called from several threads at once.
- A result can be read from several threads at once. It must not be read while it is freed.

## Example

The program builds the combined meshes and the tome of an interior with one static, with one setting
other than its default.
It reads loose files
below one folder given on the command line and writes the files made into another, which has to exist, with `_`
for the folders in their names.

```c
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "pvb.h"

static PvbStr str(const char *s) {
    return (PvbStr){ (const uint8_t *)s, strlen(s) };
}

/* Reads and closes f. */
static bool read_all(FILE *f, PvbBytes *out) {
    if (!f) return false;
    uint8_t *data = NULL;
    long len = -1;
    if (fseek(f, 0, SEEK_END) == 0) len = ftell(f);
    if (len >= 0 && fseek(f, 0, SEEK_SET) == 0) data = malloc(len ? (size_t)len : 1);
    bool ok = data && fread(data, 1, (size_t)len, f) == (size_t)len;
    fclose(f);
    if (!ok) {
        free(data);
        return false;
    }
    *out = (PvbBytes){ .ptr = data, .len = (size_t)len, .handle = data };
    return true;
}

/* Expects lower case file names below the folder. */
static bool read_file(void *ctx, PvbStr path, PvbBytes *out) {
    const char *root = ctx;
    size_t n = strlen(root);
    char *name = malloc(n + path.len + 2);
    if (!name) return false;
    memcpy(name, root, n);
    name[n] = '/';
    for (size_t i = 0; i < path.len; i++) {
        char c = (char)path.ptr[i];
        if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
        name[n + 1 + i] = c == '\\' ? '/' : c;
    }
    name[n + 1 + path.len] = '\0';
    FILE *f = fopen(name, "rb");
    free(name);
    return read_all(f, out);
}

static void release_file(void *ctx, PvbBytes bytes) {
    (void)ctx;
    free(bytes.handle);
}

static FILE *open_made(const char *root, PvbStr path, const char *mode) {
    char name[1024];
    int n = snprintf(name, sizeof name, "%s/%.*s", root, (int)path.len, (const char *)path.ptr);
    if (n < 0 || (size_t)n >= sizeof name) return NULL;
    for (char *c = name + strlen(root) + 1; *c; c++) {
        if (*c == '\\' || *c == '/') *c = '_';
    }
    return fopen(name, mode);
}

static bool write_made(void *ctx, PvbFile file) {
    FILE *f = open_made(ctx, file.path, "wb");
    if (!f) return false;
    bool ok = fwrite(file.data, 1, file.len, f) == file.len;
    return fclose(f) == 0 && ok;
}

static bool read_made(void *ctx, PvbStr path, PvbBytes *out) {
    return read_all(open_made(ctx, path, "rb"), out);
}

int main(int argc, char **argv) {
    if (argc != 3) {
        fprintf(stderr, "usage: %s <data folder> <output folder>\n", argv[0]);
        return 2;
    }

    PvbRef ref = {
        .form_id = 0x01000801,
        .kind = PVB_KIND_STATIC,
        .model = str("Architecture\\Example\\Wall01.nif"),
        .remap = NAN,
        .leaf = { 1.0f, 1.0f },
        .pos = { 0.0f, 0.0f, 0.0f },
        .rot = { 0.0f, 0.0f, 0.0f },
        .scale = 1.0f,
        .obnd = { -128, -8, 0, 128, 8, 256 },
    };
    PvbCell cell = {
        .form_id = 0x01000800,
        .plugin = str("Example.esp"),
        .exterior = false,
        .refs = &ref,
        .ref_count = 1,
        .precombine = true,
        .previs = true,
    };
    PvbAssets assets = { .ctx = argv[1], .read = read_file, .release = release_file };
    PvbSink files = {
        .ctx = argv[2],
        .write = write_made,
        .written = { .ctx = argv[2], .read = read_made, .release = release_file },
    };
    PvbPatch patch = { .plugin = str("Example.esp"), .cells = &cell, .cell_count = 1, .files = files };

    PvbOption options[] = {
        { .name = str("interior.tome.fine.crack"), .value = str("1") },
    };

    PvbResult *result = NULL;
    PvbError *error = NULL;
    if (!pvb_run(&patch, 1, &assets, options, sizeof options / sizeof *options, &result, &error)) {
        PvbStr why = pvb_error_message(error);
        fprintf(stderr, "%.*s\n", (int)why.len, (const char *)why.ptr);
        pvb_error_free(error);
        return 1;
    }

    const PvbOutput *out = pvb_result_output(result, 0);
    for (size_t i = 0; i < out->cell_count; i++) {
        const PvbCellOut *c = &out->cells[i];
        printf("cell %08x: %zu meshes, %zu physics references\n", (unsigned)c->form_id, c->mesh_count,
               c->physics_count);
        for (size_t j = 0; j < c->apart_count; j++) {
            const PvbApart *a = &c->apart[j];
            printf("  %08x left out: %.*s\n", (unsigned)a->form_id, (int)a->why.len, (const char *)a->why.ptr);
        }
    }
    pvb_result_free(result);
    return 0;
}
```

## Unknown

- Whether several `pvb_run` calls at once in one process are safe on every GPU driver is unconfirmed.
- Whether the library builds and runs on systems other than Linux is unconfirmed.
