<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# C API

The C interface of the generator builds combined meshes, tomes and the index for a set of game cells in one call.
[Algorithm.md](Algorithm.md) describes what it builds, and [Records.md](Records.md) how the results go into plugin
records. The program [`pvb`](CLI.md) is a host of the interface in C#.

## Building and linking

The interface is the crate `previsibine-ffi`. Its library is named `pvb`.

    cargo build --release -p previsibine-ffi

| File                      | Path                                   |
| ------------------------- | -------------------------------------- |
| Shared library on Linux   | `target/release/libpvb.so`             |
| Shared library on Windows | `target/release/pvb.dll`               |
| Header                    | `crates/previsibine-ffi/include/pvb.h` |

The library exports the `pvb_` names alone on Linux. On Windows the DLL also exports those of C++ code it is built with, which
are not part of the interface.

The build generates the header from the Rust source, so do not edit it by hand.

    cc -std=c11 -I crates/previsibine-ffi/include example.c -L target/release -lpvb -o example

A run that builds a tome needs a GPU with Vulkan and hardware ray queries, unless `tome.eyes` is 0 for both kinds of
place. A run that builds only combined meshes does not.

## Conventions

- **Strings** are `PvbStr`: UTF-8 bytes and a length, without a terminating NUL.
- **Arrays** are a pointer and a count. The pointer is not read when the count is 0, so it can be null.
- **Absent numbers** are NaN, where a field says so.
- **Paths** are relative to the game's data folder and use backslashes.
- **Form ids** of one [patch](#pvbpatch) share one numbering, the one the written records and tomes use. If these never name a
  form, it needs no number and its plugin need not be a master. Give such a form the id `PVB_UNNAMED`, `0xFF000000`, plus the
  low 24 bits of its own id. A run that would write such an id fails.
- **Ids of a running game** can be used as they are. Tomes use the top bytes `0xFD` and `0xFE` for ids of their own, so a run fails
  when `physics` or `land_id` has one of them. Leave references of light and medium plugins out of `physics`: the game then draws them
  without previs. They can be in combined meshes. XPRI entries and tomes with such ids are right for that load order alone.
- **Sizes:** `PvbPatch`, `PvbSink`, `PvbPrevious` and `PvbHost` start with `size`, which you set to `sizeof` the struct. Later
  versions add fields to their ends. Zero whatever you do not set, as `= { .size = sizeof x }` does: a library takes a
  struct with fields it does not know only if they are zero, and fields that an older program lacks read as zero, which
  means the same as before. The other structs do not change.
- **Input memory** belongs to the caller. Except for `begin` and `ctx` of [pvb_threads](#pvb_threads), nothing passed to
  a call is kept after it returns.

## Stability

Programs compiled against an earlier `pvb.h` of the same [interface number](#pvb_interface) keep working. The number
changes only when a struct, a function or the meaning of either changes in a way that breaks them. New functions,
settings, fields at the end of a struct with `size` and values of the `PVB_ERROR_`, `PVB_WARNING_`, `PVB_LEFT_` and `PVB_STAGE_` codes leave it as
it is, so take a code you do not know as one of the kind.

The settings that `stable` says so of keep their names, kinds and initial values. Other settings, the texts of errors and
of `why`, and the bytes of `state` and of notes can differ in any version.

## Functions

### pvb_run

```c
bool pvb_run(const PvbPatch *const *patches,
             size_t patch_count,
             const PvbAssets *assets,
             const PvbSettingValue *values,
             size_t value_count,
             const PvbHost *host,
             PvbResult **result,
             PvbError **error);
```

Builds the combined meshes and tomes that the cells of each patch ask for, as files of the patch's plugin.

| Parameter                 | Meaning                                                                                |
| ------------------------- | -------------------------------------------------------------------------------------- |
| `patches`, `patch_count`  | Plugins to write and their cells; see [PvbPatch](#pvbpatch)                            |
| `assets`                  | Callbacks through which game files are read. Must not be null                          |
| `values`, `value_count`   | Settings that differ from the defaults; see [Settings](#settings). None for the defaults |
| `host`                    | What else the run asks of your program; see [PvbHost](#pvbhost). Can be null           |
| `result`                  | Set to a new result on success                                                         |
| `error`                   | Set to a new error on failure                                                          |

Returns true on success and false on failure. Exactly one of `*result` and `*error` is written; the other is
left as it was. Both parameters must be valid to write to.

The library has no environment variables of its own, but its thread pool reads `RAYON_NUM_THREADS` and the GPU layer
reads `WGPU_*`. It writes no files, except those that the [diagnostic options](Settings.md#diagnostics) name.

### pvb_interface

```c
#define PVB_INTERFACE 1

uint32_t pvb_interface(void);
```

Returns the number of the interface. Before any other call, compare it with `PVB_INTERFACE` of the header your program was
compiled with. The number is another one only after a change that breaks programs: to a struct or function there was, or to
what one of them means. New functions, new settings and fields added to the end of a struct leave it as it is.

### pvb_version and pvb_build

```c
PvbStr pvb_version(void);
PvbStr pvb_build(void);
```

`pvb_version` returns the release of the library, such as `0.1.0`. `pvb_build` returns a text that differs between libraries
built from different source or dependencies. Compare it only for equality, as a program that keeps what a run made does to
see whether another library is in place. Both belong to the library and are valid while it is loaded.

### pvb_gpu_check

```c
bool pvb_gpu_check(PvbError **error);
```

Returns true when there is a GPU that can build tomes. Otherwise it returns false and sets `*error` to the reason. `pvb_run` builds all
combined meshes before it needs the GPU, so call this first if your program has another way to go without one. Nothing is built.

### pvb_gpus

```c
typedef struct {
  PvbStr name;
  uint64_t memory;
  bool ray_queries;
} PvbGpu;

const PvbGpu *const *pvb_gpus(size_t *count);
```

Returns the GPUs there are and sets `count`, 0 where there is no Vulkan. `memory` is the bytes of the card's own memory, not
what is free, and 0 when the driver does not say. Tomes can be checked with those that have `ray_queries`.
[`PvbHost.gpu`](#pvbhost) picks one by its place in the list, from 1. A run with a place past the list fails with
`PVB_ERROR_INPUT`. The list belongs to the library; it is made once in a process and can hold software renderers too.
`count` must not be null.

### pvb_threads

```c
bool pvb_threads(size_t count, void (*begin)(void *ctx), void *ctx, PvbError **error);
```

Limits the processor threads of all runs in this process to a pool of `count`, 0 for as many as the processor has. Each thread the library
starts for its work calls `begin` with `ctx` first, where your program can lower the thread's priority. `begin` can be null. Call this once
in a process and before any run; otherwise it returns false and sets `*error`. `begin` and `ctx` must be valid until the process ends.

Each cell being combined and each tome under way has threads of its own besides the pool, which mostly wait. The setting
`at_once` limits how many cells and tomes are under way. Threads of the GPU driver are not affected.

### pvb_settings

```c
const PvbSetting *const *pvb_settings(size_t *count);
```

Returns the settings that are listed and sets `*count` to their number. `count` must not be null. The array, the settings and
their strings belong to the library, are valid while it is loaded, and are not freed.

### pvb_setting

```c
const PvbSetting *pvb_setting(PvbStr name);
```

Returns the setting of that name, or null when there is none. It also finds the ones that `pvb_settings` leaves out: the
[diagnostic](Settings.md#diagnostics) ones, and `exterior.tome.fine` and `interior.tome.fine`, groups that are on by
default, which have these names so that they can be turned off.

### pvb_validate_settings

```c
bool pvb_validate_settings(const PvbSettingValue *values, size_t value_count, PvbError **error);
```

Returns true when `pvb_run` would accept these values. Otherwise it returns false and sets `*error` as `pvb_run`
does. Free that error with `pvb_error_free`. Nothing is built.

### pvb_ref_combinable

```c
bool pvb_ref_combinable(const PvbRef *reference);
```

Returns whether `pvb_run` may put a reference in a combined mesh. It reads only `kind`, `ref_flags`, `base_flags`, `facts`
and `linked`, and a `kind` that does not exist gives false. The rest of the struct can be zero.

A run can name two kinds of references: those in game cells with `precombine` for which this function returns true, and
those in the `physics` of any cell. It can also name cells, worldspaces, terrain and markers. All other forms can have
[`PVB_UNNAMED`](#conventions) ids.

### pvb_result_output

```c
const PvbOutput *pvb_result_output(const PvbResult *result, size_t patch);
```

Returns the record data for the cells of one patch. `patch` is its index in `patches`, from 0. Returns null when there is no such
patch. The struct and everything it points to belong to the result and are valid until `pvb_result_free`. `result` must not be null.

### pvb_result_left

```c
typedef struct {
  uint32_t cell;
  uint32_t why;
} PvbLeft;

const PvbLeft *pvb_result_left(const PvbResult *result, size_t patch, size_t *count);
```

Returns the tomes of one patch that were left to a later run, in the order of its cells, and sets `count`. `cell` is the
form id of the cell the tome is named after, of an exterior cluster the centre. `why` is `PVB_LEFT_LATER` where
[`later`](#pvbhost) said so and `PVB_LEFT_GPU_MEMORY` where there was no room for the tome beside `gpu_spare`; a later
version may add values. Returns null and a count of 0 past the last patch. The array belongs to the result. `result` and
`count` must not be null.

### pvb_result_free

```c
void pvb_result_free(PvbResult *result);
```

Frees a result and its output. Null is allowed and does nothing. Free each result only once.

### pvb_error_message

```c
PvbStr pvb_error_message(const PvbError *error);
```

Returns the reason for a failure. The text belongs to the error and is valid until `pvb_error_free`.
`error` must not be null.

### pvb_error_code

```c
uint32_t pvb_error_code(const PvbError *error);
```

Returns which kind of failure it is, for a program to act on; the message is for people. Later versions can add values, so
take one you do not know as `PVB_ERROR_OTHER`. `error` must not be null.

| Value                  | Meaning                                                                          |
| ---------------------- | -------------------------------------------------------------------------------- |
| `PVB_ERROR_OTHER`      | Anything else, such as a game file that cannot be read                           |
| `PVB_ERROR_STOPPED`    | `go_on` returned false                                                           |
| `PVB_ERROR_INPUT`      | What the call was given is wrong                                                 |
| `PVB_ERROR_NO_GPU`     | There is no GPU that can build tomes                                             |
| `PVB_ERROR_GPU_LOST`   | The GPU stopped working for the program, as after a driver reset. Try another run |
| `PVB_ERROR_NOT_TAKEN`  | `write` or `note` returned false                                                 |
| `PVB_ERROR_INTERNAL`   | An error in the library                                                          |

### pvb_error_free

```c
void pvb_error_free(PvbError *error);
```

Frees an error. Null is allowed and does nothing. Free each error only once.

## Settings

```c
typedef union {
  bool boolean;
  uint64_t uint;
  float number;
  PvbStr text;
} PvbValueOf;

typedef struct {
  uint32_t kind;
  PvbValueOf of;
} PvbValue;

typedef struct {
  PvbStr name;
  uint32_t kind;
  PvbValue initial;
  bool stable;
  PvbStr help;
  PvbValue min;
  PvbValue max;
} PvbSetting;

typedef struct {
  const PvbSetting *setting;
  PvbValue value;
} PvbSettingValue;
```

A `PvbSetting` is one setting of the generator for one kind of place, and a `PvbSettingValue` gives it a value. Values are
set in order over the defaults, so the last one of a setting wins. What the caller passes is not kept after the call.

**Names** are paths of fields, joined by dots. The first part is `exterior` or `interior`, the second `tome`
or `join`, and the rest is the setting: `exterior.tome.fine.gap`, `interior.join.side`. The exception is `at_once`,
which applies to the whole run. [Settings.md](Settings.md) describes each setting.

**Help and limits.** `help` is a sentence in English to show a user, and `min` and `max` are the least and the most a
setting takes, of kind `PVB_VALUE_OFF` where there is no such limit or it is not known. The stable settings have help, and
the two numbers among them a `min`; the others have neither yet.

**Stable** settings keep their name, kind and initial value in later versions. The others can change. Each stable one also
has a pointer that the library exports, so that it need not be found by name:

| Pointer                          | Setting               |
| -------------------------------- | --------------------- |
| `pvb_setting_at_once`            | `at_once`             |
| `pvb_setting_exterior_join_ps4`  | `exterior.join.ps4`   |
| `pvb_setting_interior_join_ps4`  | `interior.join.ps4`   |
| `pvb_setting_exterior_tome_eyes` | `exterior.tome.eyes`  |
| `pvb_setting_interior_tome_eyes` | `interior.tome.eyes`  |

Each is a variable that holds the pointer. A program that loads the library at run time looks the variable up by its name
and reads the pointer from it.

**Kinds** of a value, and the member of `of` that holds it:

| `kind`               | Member    | For                                                  |
| -------------------- | --------- | ---------------------------------------------------- |
| `PVB_VALUE_BOOL`     | `boolean` | A switch                                             |
| `PVB_VALUE_UNSIGNED` | `uint`    | A count                                              |
| `PVB_VALUE_FLOAT`    | `number`  | Any other number                                     |
| `PVB_VALUE_OFF`      | None      | Turning off a setting that can be off                |
| `PVB_VALUE_TEXT`     | `text`    | Any setting, and the only way for lists and groups   |

A value must be of the setting's kind, or be off or text. `PvbSetting.kind` is the kind, and is `PVB_VALUE_TEXT` for lists,
groups and settings that are off by default.

**Text** is JSON, as on a command line. Text that is not JSON is taken as a string, so a string needs no quotation marks
unless it reads as JSON itself, such as `12` or `true`.

**Values** are JSON. Text that is not JSON is taken as a string, so a string needs no quotation marks unless
it reads as JSON itself, such as `12` or `true`.

| Setting                            | Value                             |
| ---------------------------------- | --------------------------------- |
| Number                             | `8`, `0.25`                       |
| Switch                             | `true` or `false`                 |
| List                               | `[1.5, 256]`, with all its values |
| Text                               | `setdressing` or `"setdressing"`  |
| Off, for a setting that can be off | `null`                            |
| Group                              | An object with all its fields     |

A group that is off, such as `exterior.tome.knit`, is a single option whose value is `null`. The names below
it do not exist until an earlier option of the same call has set the group to an object. A group that is on,
such as `exterior.tome.fine`, is listed field by field. It is turned off by setting its own name to `null`.

Options are applied in the order given, over the defaults. A later one replaces an earlier one with the same
name. They are checked before anything is built, and the first that is wrong fails the call:

| Message contains                         | Cause                                                                                                                                                      |
| ---------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `no option`                              | The name does not exist                                                                                                                                    |
| `is off; set it whole, as a JSON object` | The name lies in a group that is off                                                                                                                       |
| `option <name> = <value>:`               | The value does not fit. The rest says how: a wrong type, a missing or unknown field of an object, `out of range`, or `not over 0` for a voxel or tile size |

## Input structs

### PvbCell

One game cell.

| Field                                | Meaning                                                                                                                                          |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| `form_id`                            | The cell's form id. Its low 24 bits name the cell's files                                                                                        |
| `plugin`                             | File name of the plugin the form id belongs to                                                                                                   |
| `exterior`                           | Whether the cell is in a worldspace. The fields down to `threshold` are used only if it is, but `land_deltas` is read whenever it is not null    |
| `worldspace_id`, `worldspace_plugin` | The worldspace: its form id as the patch's records have it, like `form_id`, and the file name of its plugin                                      |
| `grid_x`, `grid_y`                   | The cell's place in the worldspace                                                                                                               |
| `land_deltas`                        | 33x33 height deltas from the LAND record's VHGT, with x varying fastest. Null for no terrain                                                     |
| `land_id`                            | Form id of the LAND record                                                                                                                       |
| `land_offset`                        | Height offset of the VHGT                                                                                                                        |
| `default_land`                       | The worldspace's default land height                                                                                                             |
| `threshold`                          | 768, or the highest `ANAM` of the regions over the cell if that is higher. 0 if not known: `coarse_units` does not count then                    |
| `markers`, `marker_count`            | Room and portal markers, for interiors                                                                                                           |
| `whole`                              | True for an interior whose combined meshes hang on the cell itself. While a cell has no previs, its other meshes cast no shadow in the light of the sun and of spot lights. Rooms hide nothing of them then |
| `refs`, `ref_count`                  | Placed references                                                                                                                                |
| `physics`, `physics_count`           | The cell's XPRI list as the load order has it                                                                                                    |
| `combined`, `combined_count`         | The cell's XCRI keys as the load order has them                                                                                                  |
| `precombine`                         | Builds the cell's combined meshes                                                                                                                |
| `previs`                             | Builds the cell's tome. For an exterior cell that is the tome of its exterior cluster                                                            |

| `precombine` | `previs` | Result                                                                                     |
| ------------ | -------- | ------------------------------------------------------------------------------------------ |
| yes          | yes      | Combined meshes, and the tome that fits them                                               |
| yes          | no       | Combined meshes only. A tome the cell had does not fit them; see [PvbCellOut](#pvbcellout) |
| no           | yes      | A tome for the combined meshes the cell has, by `combined` and `physics`                   |
| no           | no       | The cell is only read                                                                      |

One cell with `previs` is enough for the tome of its exterior cluster to be built, whether or not the others
have it.

The tome of an exterior cluster, 3x3 cells, reads the given cells of the worldspace up to 2 cells from the
centre on either axis: the cluster and one ring around it, 25 cells. Given cells farther away are not read
for it. If you leave out a cell, nothing in it occludes or is culled. The centre cell must be given. An interior needs only itself.

### PvbRef

One placed reference.

| Field                     | Meaning                                                                                                                                                   |
| ------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `form_id`                 | Its form id                                                                                                                                               |
| `kind`                    | Kind of its base, a `PVB_KIND_` value                                                                                                                     |
| `model`                   | The base's model, relative to `meshes\`                                                                                                                   |
| `swap`, `swap_count`      | The reference's material swap, or its base's when it has none                                                                                             |
| `remap`                   | Colour remapping index of the base's model. NaN for none                                                                                                  |
| `alpha_cutoff`            | Alpha test reference of its own: the first byte of its XALP field, -1 for none                                                                            |
| `leaf`                    | Leaf amplitude and frequency of a static; 1 and 1 when its record has none. NaN in the first for a static collection                                      |
| `pos`, `rot`, `scale`     | Placement, as the record stores it                                                                                                                        |
| `obnd`                    | Object bounds of the base: least x, y, z, then greatest. NaN in the first for none                                                                        |
| `ref_flags`, `base_flags` | Record flags of the reference and of its base                                                                                                             |
| `facts`                   | `PVB_FACT_` bits                                                                                                                                          |
| `linked`, `linked_count`  | The keyword of each linked reference, 0 for a link without one                                                                                            |
| `room`                    | The room its XMBR field names, 0 for none                                                                                                                 |
| `parts`, `part_count`     | The parts of a static collection, see [PvbPart](#pvbpart). None for other bases, or when a part has no model: the collection's own model is then combined |

| Kind                         | Value | Base record |
| ---------------------------- | ----- | ----------- |
| `PVB_KIND_STATIC`            | 0     | STAT        |
| `PVB_KIND_STATIC_COLLECTION` | 1     | SCOL        |
| `PVB_KIND_FURNITURE`         | 2     | FURN        |
| `PVB_KIND_OTHER`             | 3     | Any other   |
| `PVB_KIND_DOOR`              | 4     | DOOR        |

| Fact                         | Value | Set when                                                                       |
| ---------------------------- | ----- | ------------------------------------------------------------------------------ |
| `PVB_FACT_ENABLE_PARENT`     | 1     | The reference has an enable parent                                             |
| `PVB_FACT_ATTACH`            | 2     | It is attached to another reference                                            |
| `PVB_FACT_EMITTANCE`         | 4     | It has an emittance source                                                     |
| `PVB_FACT_LOCATION_REF_TYPE` | 8     | It has a location reference type                                               |
| `PVB_FACT_SCRIPTED`          | 16    | It has a script                                                                |
| `PVB_FACT_WORKSHOP`          | 32    | A COBJ creates the base and the reference lies in a workbench's buildable area |
| `PVB_FACT_LOAD_DOOR`         | 64    | It is a door that leads to another place                                       |

A physics reference that is a target needs object bounds; without them the run fails.

### PvbPart

A static of a static collection, one ONAM and DATA pair of its record. References to one collection can
point at the same parts.

| Field                           | Meaning                                                                                                  |
| ------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `model`                         | The static's model, relative to `meshes\`                                                                |
| `swap`, `swap_count`            | The static's own material swap. That of the reference or collection comes on top                         |
| `remap`                         | Colour remapping index of the static's model. NaN for none                                               |
| `placements`, `placement_count` | Each placement in the collection, a `PvbPlacement` of `pos`, `rot` and `scale` as the record stores them |

### PvbSubstitution

One entry of a material swap: `from` and `to` are material paths, and `remap` is the entry's colour
remapping index, NaN for none. A `*` in `from` matches any text, which fills the next `*` of `to`.

### PvbMarker

One room or portal marker of an interior.

| Field                    | Meaning                                           |
| ------------------------ | ------------------------------------------------- |
| `form_id`                | Its form id                                       |
| `portal`                 | True for a portal marker, false for a room marker |
| `master`                 | Bit 0 of the third byte of the marker's XRMR      |
| `pos`, `rot`, `scale`    | Placement                                         |
| `half_extents`           | Half its size on each axis                        |
| `linked`, `linked_count` | The rooms its XLRM fields name                    |

### PvbAssets and PvbBytes

`PvbAssets` holds the callbacks that supply game files.

| Field     | Meaning                                                                                    |
| --------- | ------------------------------------------------------------------------------------------ |
| `ctx`     | A pointer of the host's own, passed to both callbacks                                      |
| `read`    | Fills `*out` with the file at `path` and returns true, or returns false when there is none |
| `release` | Gives back the bytes one successful `read` lent                                            |

| `PvbBytes` field | Meaning                                               |
| ---------------- | ----------------------------------------------------- |
| `ptr`, `len`     | The file's bytes                                      |
| `handle`         | A pointer of the host's own, passed back to `release` |

- The generator calls `release` once for each `read` that returned true, on any thread and before `pvb_run`
  returns. It copies most files and releases them at once.
- It keeps `.csg` files for most of the run. They are the largest files it reads, so a host saves memory by
  lending them from a memory map.
- Bytes must stay valid and unchanged until their `release`.
- Paths can have any letter case. The host must match them without regard to case, as the game does.
- The host decides which file wins. The game takes loose files over archives, and later archives over
  earlier ones.
- `path` is valid only during the call.

### PvbHost

What a run asks of your program besides files. All of it can be null or empty.

| Field                        | Meaning                                                                                                                                                                                     |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `size`                       | `sizeof(PvbHost)`                                                                                                                                                                           |
| `ctx`                        | A pointer of the host's own, passed to the functions below                                                                                                                                  |
| `go_on`                      | Called before each cell it combines and each tome it builds, from many threads at once. Returns true to go on and false to end the run                                                      |
| `plugins`, `plugin_count`    | File names of all loaded plugins, whose shared geometry the combined meshes of cells that are only read may refer to                                                                        |
| `geometry`, `geometry_count` | Paths of other files of shared geometry such meshes may refer to, `.csg` or `.psg`, by any name. One that is not there is passed over                                                       |
| `later`                      | Null, or asked before each tome that is not kept, with the index of its patch and the form id of its cell, the centre of an exterior cluster. Returns true to leave the tome to a later run |
| `gpu_spare`                  | Bytes of GPU memory to leave to other programs, 0 to take what is free. With any, a tome there is no room for beside them is left to a later run                                            |
| `warn_file`                  | Null, or `void (*)(void *ctx, uint32_t code, PvbStr path)`, told of each file the run goes on without, once                                                                                |
| `warn_cell`                  | Null, or `void (*)(void *ctx, uint32_t code, size_t patch, uint32_t cell, PvbStr path)`, the same for each cell and file, with the index of the cell's patch and its form id                |
| `progress`                   | Null, or `void (*)(void *ctx, uint32_t stage, size_t done, size_t total)`, told how far the run is                                                                                        |
| `gpu`                        | The GPU to check tomes with, by its place in the list of [`pvb_gpus`](#pvb_gpus) from 1; 0 for the one the library chooses                                              |

- `go_on` may wait before it returns, which pauses the run. The cells and tomes under way are finished first. When it returns
  false, the run fails with `stopped by the host`. A later run can [continue from there](#pvbprevious).
- `later` is asked from many threads at once, and more than once for some tomes, so it can go by the time or by what the program around it
  does. The cells of a tome left out have `has_physics` false in the output, and the run ends well. A run that leaves all tomes out needs
  no GPU. Give its `state` to the next run, which then builds tomes only, as the combined meshes are kept.
- `progress` is told of one stage after the other, `PVB_STAGE_CELLS` for the cells whose meshes are combined, then
  `PVB_STAGE_TOMES`, each first with `done` 0. `total` counts the cells or tomes of all patches; kept and left ones count as
  done. Tomes differ greatly in how long they take, so `done` of `total` is not a measure of time. It is called from many
  threads, but one call at a time, and the run waits for it.
- `warn_file` and `warn_cell` are called from many threads at once. `path` is Data-relative and valid only during the call. They
  cover what the run builds: combined meshes and tomes kept from earlier runs are not looked at again. `code` is one of these;
  a later version may add more.

| Code                      | Meaning                                                                              |
| ------------------------- | ------------------------------------------------------------------------------------ |
| `PVB_WARNING_MISSING`     | A model, material, combined mesh or file of `geometry` is not there                  |
| `PVB_WARNING_UNREADABLE`  | A model or material cannot be read as one                                            |
| `PVB_WARNING_NO_GEOMETRY` | A combined mesh whose shared geometry file is not among those read           |
- A combined mesh names the `.csg` file its geometry is in, and that can be of another plugin than the cell's: a previs patch has
  new meshes for cells of `Fallout4.esm`. Without that file a mesh occludes only as far as the models of its references can stand in for it.

### PvbPatch

A plugin to write, and what to build for it.

| Field                 | Meaning                                                                                                                  |
| --------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `size`                | `sizeof(PvbPatch)`                                                                                                       |
| `plugin`              | File name of the plugin that will hold the records, such as `Patch.esp`. It names the shared geometry file and the index |
| `cells`, `cell_count` | Cells to build, and cells only to read                                                                                   |
| `files`               | Callback that takes the files made for it; see [PvbSink](#pvbsink-and-pvbfile)                                           |
| `previous`            | What an earlier run left of it; see [PvbPrevious](#pvbprevious). Null for none                                           |
| `first`, `first_count` | Form ids of cells whose tomes are built before all others, in this order: of an exterior cluster its centre's. The rest follow, the largest first |

Pass several patches when one plugin cannot hold all the cells. A plugin can have at most 253 masters here, and a `.csg` file
at most 4 GiB of geometry. A run that would exceed the 4 GiB fails.

- All combined meshes of the run are built before any tome. A tome near the border of two patches therefore sees the new meshes
  of both. It would not if two runs built the patches.
- A cell is built for one patch only. If the clusters of another patch reach the cell, pass it to that patch as a cell that is only
  read, with the same references in the same order. The ids can differ, as each patch has its own numbering. Anything else is an
  error.
- A tome reads only the cells of its own patch.

### PvbPrevious

What an earlier run left. Tomes and combined meshes that this run would build the same are kept, and so is the shared geometry
if all of its meshes are. `kept` of the output names the kept files, and they are not given to `write`.

With the setting `join.ps4` the files include combined meshes for the PS4. Their paths are those of the meshes for the PC after `ps4\`.

| Field                | Meaning                                                                                                                                                                                                                                                                                                                |
| -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `size`               | `sizeof(PvbPrevious)`                                                                                                                                                                                                                                                                                                  |
| `state`, `state_len` | `state` of that run's `PvbOutput`. None when no run has finished                                                                                                                                                                                                                                                       |
| `notes`, `notes_len` | What [`note`](#pvbsink-and-pvbfile) took from later runs that did not finish, one after another. None when there are none                                                                                                                                                                                              |
| `output`             | Callbacks that read the files those runs made, by the `path` given to `write`. When a path was given more than once, the last file counts. The rules are those of [PvbAssets](#pvbassets-and-pvbbytes)                                                                                                                 |
| `same_sources`       | True when you know that no file those runs read through `assets` has changed since. None is then read again to compare it, unless combined meshes have to be built by changed records. That reading is most of the time of a run that has nothing to combine. Cells whose records changed are built again all the same |

- A state that is damaged, cut short or from another build of the library is ignored. It is never an error. A damaged note is
  ignored too, along with the later notes of the same run.
- A file that `output` lends is released before `write` is called for its path, so both can be the same file.
- A file that `output` does not have, or that has changed since it was made, is built again.
- To see whether the sources of a file have changed, the library reads them again through `assets`: each file its build
  read, and each it did not find, unless `same_sources` is true.
- A tome is known by its path, so a run may ask for other cells than the last one did. The new state still holds what is known of
  the tomes not asked for. For combined meshes it holds only those of the last run that built any.
- `output` may read the folder that `write` writes to.

## Output structs

### PvbOutput

| Field                 | Meaning                                                                                            |
| --------------------- | -------------------------------------------------------------------------------------------------- |
| `cells`, `cell_count` | One entry for each cell with `precombine` or `previs`, in the order given                          |
| `kept`, `kept_count`  | Paths of the files of the previous output that are kept. Their cells are in `cells` like any other |
| `state`, `state_len`  | For `PvbPrevious` of the next run                                                                  |

### PvbSink and PvbFile

`PvbSink` holds the callback that takes the files to install, each as soon as it is finished.

| Field     | Meaning                                                                                                                                  |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `size`    | `sizeof(PvbSink)`                                                                                                                        |
| `ctx`     | A pointer of the host's own, passed to the callback                                                                                      |
| `write`   | Takes one `PvbFile` and returns true, or returns false to end the run with an error                                                      |
| `note`    | Can be null. Takes what the next run needs to continue from this one if it does not finish. Returns as `write` does                      |
| `kept`    | Can be null. Called with the path of each file of `PvbPrevious.output` that is kept, as soon as that is known, from many threads at once |
| `written` | A `PvbAssets` that reads the files `write` has taken, by the same paths                                                                  |

In `PvbFile`, `path` is relative to the data folder; `data` and `len` are the contents. They are lent for the length
of the call. The files come in no particular order. A file with the same path as an earlier one replaces it.

Append the bytes given to `note` to those it was given before, and store them at once, so that they survive if the host is killed.
Pass them as `notes` of [PvbPrevious](#pvbprevious) in the next run. They describe files that `write` has taken. `note` is called
from one thread at a time. After a run that returned true you do not need them, as its `state` has the same information.

The files fit only each other and the records. Do not put them where the game reads them until `pvb_run` has returned true.

Tomes are built from the combined meshes and the shared geometry of the same run, which the library does not keep in
memory. It reads them through `written`, at any time from when `write` has returned until `pvb_run` returns. Kept ones
it reads through `output` of [PvbPrevious](#pvbprevious). A file that `written` does not have ends the run with an
error.

### PvbCellOut

The data to write to a built cell's record.

| Field                      | Meaning                                                                                                                                   |
| -------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `form_id`                  | The cell                                                                                                                                  |
| `has_combined`             | Whether to write XCRI. False when only the tome was built                                                                                 |
| `meshes`, `mesh_count`     | The combined meshes, in the order XCRI lists them                                                                                         |
| `apart`, `apart_count`     | References left out of the combined meshes                                                                                                |
| `has_physics`              | Whether to write XPRI and VISI. True when the cell's tome was built or kept, also by the `previs` of another cell of its exterior cluster |
| `physics`, `physics_count` | The references the tome culls one by one                                                                                                  |
| `has_tome_of`              | Whether to write RVIS. Set for exteriors whose tome was built or kept                                                                     |
| `in_tome_of`               | Form id of the centre cell of the exterior cluster                                                                                        |

An exterior tome holds the cells of the whole exterior cluster. The output has record data only for those
of its cells that were asked for with `precombine` or `previs`.

When `has_combined` is true and `has_physics` is false, the cell has rebuilt meshes and no tome that fits them. The host
then either builds the tome in another call or writes the record without XPRI, VISI and RVIS and with record flag `0x80`
(No Previs).

### PvbMesh and PvbApart

`PvbMesh` is one combined mesh: its `key` and the form ids `refs` in it. `PvbApart` is one reference left
out: its `form_id` and `why`, the reason as text for people to read.

## Errors

A failed call has no result. Discard the files it gave to `write`, or keep them with the bytes from `note` for the next run to
continue from; see [PvbPrevious](#pvbprevious).

| Message contains               | Cause                                                                                           |
| ------------------------------ | ----------------------------------------------------------------------------------------------- |
| `no assets`                    | `assets` is null                                                                                |
| `was not taken`                | `write` or `note` returned false                                                                |
| `a string is not UTF-8`        | An input string is not UTF-8                                                                    |
| `base kind`                    | `kind` of a reference is not a `PVB_KIND_` value                                                |
| `stopped by the host`          | `go_on` returned false                                                                          |
| `its own ids`                  | `physics` or `land_id` has an id of a light or medium plugin; see [Conventions](#conventions)   |
| `option`                       | A setting or its value is wrong; see [Settings](#settings)                                      |
| `its centre cell is not given` | The tome of an exterior cell is to be built and the centre of its exterior cluster is not given |
| `no GPU to check tomes with`   | A tome is to be built and no GPU with ray queries was found                                     |
| `limits dumped`                | The option `tome.told.limit_list` is set, which writes a file in place of a tome                |
| `the GPU stopped working`      | The driver took the GPU from the program during the run. Another run can work                   |
| `previsibine failed`           | An internal error. It is caught and does not unwind into the caller                             |

Other messages come from reading game files and writing the results. The texts are meant for people and are
not a stable interface.

A model that is missing or cannot be read is not an error. The reference is left out of combined meshes and
does not occlude. [PvbHost](#pvbhost) has callbacks that tell of such files.

## Threads

- `pvb_run` blocks until the build is done and spreads its work over all processor threads, or those
  [pvb_threads](#pvb_threads) allows. It combines several cells and builds several tomes at once, fewer while the system
  or the GPU is short of memory. The setting `at_once` sets how many at most.
- `read` and `release` of every `PvbAssets`, `write`, `kept`, `go_on`, `later`, `warn_file`, `warn_cell`, `progress` and `begin`
  are called from many threads, so the host must make them thread-safe. `note` is not.
- No callback may unwind or jump out of the call, by a C++ exception or by `longjmp`.
- `pvb_settings`, `pvb_setting` and `pvb_validate_settings` can be called from several threads at once.
- A result can be read from several threads at once. It must not be read while it is freed.

## Example

This program builds the combined meshes and the tome of an interior with one static, with one setting changed from
its default. It takes two folders on the command line. It reads loose files from the first and writes the files made
to the second, which must exist, with `_` in place of the folder separators in their names.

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
        .alpha_cutoff = -1,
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
        .size = sizeof files,
        .ctx = argv[2],
        .write = write_made,
        .written = { .ctx = argv[2], .read = read_made, .release = release_file },
    };
    PvbPatch patch = { .size = sizeof patch, .plugin = str("Example.esp"), .cells = &cell, .cell_count = 1, .files = &files };
    const PvbPatch *patches[] = { &patch };

    PvbSettingValue values[] = {
        { .setting = pvb_setting(str("interior.tome.fine.crack")),
          .value = { .kind = PVB_VALUE_TEXT, .of = { .text = str("1") } } },
    };

    PvbResult *result = NULL;
    PvbError *error = NULL;
    if (!pvb_run(patches, 1, &assets, values, sizeof values / sizeof *values, NULL, &result, &error)) {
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
