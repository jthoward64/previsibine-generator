<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# CLI

This document describes `pvb`, a command-line host of the [C API](C-API.md) in C#: how to build it, what it
takes and writes, its arguments and config file, how it determines the load order and finds game files, and
two worked examples. It reads a data folder, builds combined meshes and tomes for the game cells chosen, and
writes the files and a patch plugin to a folder of their own. The terms tome and exterior cluster are
defined in [Previs.md](Previs.md), and the record fields are described in [Records.md](Records.md).

## Building

The .NET SDK, version 10 or later, and the Rust toolchain are needed. From the root of the repository:

    cargo build --release -p previsibine-ffi
    dotnet build cli -c Release

The program is `cli/bin/Release/net10.0/pvb.dll`, run with `dotnet`, with a launcher `pvb` beside it. It
reads plugins and writes the patch with the package `Mutagen.Bethesda.Fallout4`, which the build restores.

The build copies the native library, `libpvb.so` or `pvb.dll`, to the folder `native` beside the program. It
takes it from the first of these that is given:

1. the MSBuild property `PvbNativeDir`, as in `dotnet build cli -c Release -p:PvbNativeDir=<folder>`;
2. `release` below the environment variable `CARGO_TARGET_DIR`;
3. `target/release` of the repository.

A build that finds the library in none of them fails.

The program loads the library from `native` alone. **A build that finds no library succeeds without it**, and
the program then fails when it needs the library: to build, and for `--list-options`. `--dry-run` and
`--help` do not need it.

A GPU with Vulkan and hardware ray queries is needed to build tomes.

## Use

    pvb --data <Data folder> --out <folder> [options]

| Argument | Meaning |
|---|---|
| `--data <folder>` | The data folder to read. Required, except with `--help` and `--list-options` |
| `--out <folder>` | The folder to write to, made if it is missing. Required to build |
| `--plugin <name>` | File name of the patch plugin, which also names the shared geometry and the index. `Previsibines.esp` by default |
| `--plugins <file>` | A `plugins.txt` to take the [load order](#load-order) from |
| `--config <file>` | Arguments from a [config file](#config-file) |
| `--set <name>=<value>` | A setting of the generator, by its option name in [Settings.md](Settings.md) |
| `--list-options` | Prints every setting with its default, and does nothing else |
| `--rebuild` | Builds everything, also the tomes and combined meshes that would be [kept](#building-again), of a build that [did not end](#a-build-that-does-not-end) too |
| `--loose-copies` | Writes the files that [loose files of mods](#loose-files-of-mods) would win over as loose files too |
| `--load-order-ids` | Makes the XPRI entries of mods work too, for [this load order alone](#load-order-ids). Needs `--plugins` |
| `--progress` | Prints [how far the build is](#progress) on the standard output |
| `--dry-run` | Prints the load order and what would be built, and builds nothing |
| `--check` | Prints the game cells whose combined meshes or previs [do not work](#broken-game-cells), and builds nothing |
| `--view` | Tells a viewer what the load order holds, over [standard input and output](#for-a-viewer), and builds nothing |
| `--over <folder>` | With `--view`, a folder laid over the data folder: its plugins load last and its files win |
| `--help`, `-h` | Prints the arguments and the rules of the load order |

These choose what is built:

| Argument | Meaning |
|---|---|
| `--only-plugin <name>` | Game cells this plugin has a record of, and the exterior clusters they are in |
| `--only-broken` | Game cells that `--check` prints, and the exterior clusters they are in |
| `--worldspace <id>` | Exteriors of this worldspace |
| `--cell <id>` | This game cell, or the exterior cluster it is in |
| `--cluster <x,y>` | The exterior cluster that holds the game cell at this position; needs exactly one `--worldspace` |
| `--interiors` | No exteriors |
| `--exteriors` | No interiors |
| `--no-precombine` | Keeps the combined meshes there are and builds tomes for them |
| `--no-previs` | Builds combined meshes only, and leaves the game cells without previs |

An id is an editor id or a form key, `05A925:Fallout4.esm`. Letter case does not matter in either.
`--only-plugin`, `--worldspace`, `--cell`, `--cluster` and `--set` can be given more than once.

The program exits with 0 when it is done and with 1 when it fails, with a message on the standard error
stream.

### What is chosen

Without a choice, `pvb` builds every interior, and every exterior cluster with a game cell, that has
combined meshes or previs in any plugin of the load order: a PCMB or VISI field, or a combined mesh in XCRI.

- Arguments of one kind add to each other, and different kinds narrow each other: two `--worldspace` give the
  exteriors of both, and `--worldspace` with `--only-plugin` those the plugin has a record of.
- What `--cell` or `--cluster` names is built whether or not it has combined meshes or previs.
- `--worldspace` and `--cluster` leave out all interiors.
- `--cluster` without `--worldspace`, or with more than one, is an error: every worldspace has a game cell
  at a given position.
- An exterior cluster is built as a whole, all 3x3 game cells, when one of its game cells is chosen.
- A `--cell` or `--worldspace` that does not exist is an error, and so is a choice that leaves nothing.

These are not built, or in part:

| Game cell | Built |
|---|---|
| Deleted | Nothing |
| Marked as without previs (record flag `0x80`) | Combined meshes. In an exterior cluster, the tome is still built when another of its game cells asks for it |
| Of a light plugin | No combined meshes. In an interior no tome either: the game [finds no files](Records.md#how-the-game-loads-these-fields) for it |
| In an exterior cluster without a game cell at its centre, or with one of a light plugin | Combined meshes, as the tome is named for the centre |

The program names on the standard error stream the interiors and exterior clusters it leaves out whole, the
exterior clusters without a centre, and the interiors that get no tome for the flag. It does not name
exterior game cells with the flag. Game cells around an exterior cluster are read for its tome and are not
built.

### Progress

With `--progress` a build prints lines on the standard output, of three fields separated by tabs: a kind, how many are done and
how many there are to be. It prints one of each kind when it begins, after the load order is read, and one whenever a count changes.

| Line | Counts |
|---|---|
| `cells` | Game cells whose combined meshes are there. All of them come before the first tome is built |
| `tomes` | Tomes that are there |

What is [kept](#building-again) counts as done as soon as the program knows that it is. After the last tome the program still writes
the archive and the patch, so the build is done when it exits with 0.

### Broken game cells

`--check` goes by the [rules of the game](Records.md#how-the-game-loads-these-fields) and names, for each game
cell and fault, the plugin that causes it. These are faults of a game cell that has combined meshes:

| Fault | Effect |
|---|---|
| A combined reference, or the terrain, without a date or with one after PCMB, that the game reads after the last override with combined meshes | The game drops the combined meshes and previs |
| An override without PCMB that is the last, of a plugin that is not a master | The same |
| A combined reference that a later plugin deletes, disables, enables, moves or gives another base or material | The combined meshes show it as it was |
| A combined mesh without a file, or a VISI without a tome | They are missing |
| A game cell of a light plugin | The game finds no files for it |

The other arguments that choose game cells narrow `--check` too. It does not look inside the files, does not
find changes to references that are not combined, and does not see that a base or a model has changed. A game
cell without combined meshes is not checked.

`--only-broken` cannot repair everything it chooses. In an exterior cluster whose centre belongs to another
plugin than some of its game cells, the game looks for the tome of those in the folder of their own plugin, where
`pvb` does not write one.

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt --check
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt --only-broken --out fixed

### Settings

`--set` takes a name and a value as [Settings.md](Settings.md#by-option-name) describes:

    --set exterior.tome.fine.gap=12
    --set interior.tome.sight_limit=null
    --set 'interior.tome.sight_limit=[2.0, 256]'

Settings are applied in the order given. The library checks them before anything is read, also with
`--dry-run`: an unknown name or a value that does not fit is an error.

### Config file

A config file is a JSON object. Its keys are the arguments above without the dashes. Comments and trailing
commas are allowed.

```json
{
  // the same as --data ... --out ... --worldspace ... --worldspace ... --exteriors
  "data": "/games/Fallout 4/Data",
  "out": "/tmp/pvb-out",
  "worldspace": ["Commonwealth", "DLC03FarHarbor"],
  "exteriors": true,
  "set": {
    "exterior.tome.fine.gap": 12,
    "exterior.tome.small": [102.4, 8192, 256]
  }
}
```

| Value | Stands for |
|---|---|
| Text | The argument with this value |
| List | The argument once for each entry |
| `true` | An argument without a value |
| `false` | Nothing |
| Object, for `set` only | One `--set` for each entry, whose value can be any JSON |

Any other value is an error, also a bare number outside `set`. The arguments of the file take the place of
`--config` on the command line: an argument that takes one value is replaced by a later one, so those after
`--config` win over the file. Paths in the file are relative to the working folder, not to the file. A config
file cannot name another.

## Load order

The plugins are the files of the data folder itself that end in `.esm`, `.esl` or `.esp`. They are ordered as
follows:

1. `Fallout4.esm` and the masters of the DLCs that are present, in the game's fixed order.
2. The plugins that `Fallout4.ccc` names, in its order. The file is looked for in the folder above the data
   folder and can be missing. Names in it that are not in the data folder are skipped.
3. With `--plugins`, the plugins of that file on lines that start with `*`, in its order. Without it, **every
   other plugin of the data folder**, by name, whether or not the game has it enabled. The program then says
   on the standard error stream how many those are.

Masters of steps 2 and 3 come before the plugins of both that are not. A master is a plugin that ends in
`.esm` or `.esl` or has the master flag in its header. Each plugin also comes after all of its own masters: a
master that is not placed yet is placed just before it.

These are errors:

- there is no `Fallout4.esm`;
- a plugin of `--plugins` is not in the data folder;
- a master of a plugin is not in the data folder;
- a line of `Fallout4.ccc`, or one with `*` in `--plugins`, is not a plugin name. Empty lines and lines that
  start with `#` are skipped;
- a plugin cannot be read as one. The message names it.

The plugin named by `--plugin` is left out of the load order, with its [parts](#several-patches), so that a patch can be built again. A patch
under another name is a plugin like any other. A plugin that has the patch as its master is an error.

## Game files

A path is looked up without regard to letter case, first among loose files, then in the archives.

- **Loose files** are all files in the data folder and the folders below it. They win over every archive.
- **Archives** are read in this order, a later one winning over an earlier one:
  1. every `Fallout4 - *.ba2` in the data folder, by name, except `Fallout4 - Nvflex.ba2`;
  2. for each other plugin in load order, `<plugin> - Main.ba2` and then `<plugin> - Textures.ba2`, with the
     plugin's name without its extension.

Every other archive is skipped. That includes archives of a plugin with another ending, archives without a
plugin in the load order, those of the patch itself, and those that only an `.ini` file lists. No `.ini`
file is read.

An archive can be of version 1, 7 or 8 and hold general files (`GNRL`) or textures (`DX10`). Textures are
handed to the library as DDS files. An archive in the list that is anything else stops the run, and so does a
file that cannot be read. The output folder keeps what it had.

**Loose files of an installed patch are not read.** When a plugin with the name of the patch, or a part of it, is in the data
folder, these loose files are passed over, and what the archives or nothing give is read in their place:

- `<patch name> - Geometry.csg` and `<patch name>.cdx`;
- the combined meshes and the tome of every game cell that plugin has a record of.

Other loose files of an earlier run, such as those of game cells the installed plugin no longer has a
record of, are read like all others.

## Output

    <out>/
      Previsibines.esp
      Previsibines.cdx
      Previsibines - Geometry.csg
      Previsibines - Main.ba2
      Previsibines.esp.tomes

The archive holds the combined meshes and the tomes:

    meshes\precombined\[<plugin>\]<cell>_<key>_oc.nif
    meshes\precombined\[<plugin>\]<cell>_physics.nif
    vis\<plugin>\<cell>.uvd

All files but `<plugin>.tomes` and `<plugin>.loose` go in the game's data folder. In the archive, `<plugin>` is the plugin the game cell belongs to, in lower
case, and is left out for meshes of `Fallout4.esm`. `<cell>` is the game cell's form id without the load
order byte. The formats are described in [Precombine.md](Precombine.md) and [Previs.md](Previs.md).

The archive is of version 1, each file in it packed with zlib and in the order of their paths. The game loads it for the
plugin's name, with no entry in an `.ini` file. [Loose files](#loose-files-of-mods) win over it: those of an earlier version of `pvb`,
which wrote no archive, have to be deleted, and the program says when it finds such files in `<out>`.

Files are written as they are finished, to `<out>/.pvb-unfinished`. Once the whole build has succeeded they are
moved into place, the patch plugin last: files of the same name are replaced, and others already in the
folder or its archive stay. The archive is written anew when a file in it changes, so there has to be room for it
three times over.

#### Loose files of mods

A mod can bring combined meshes or a tome of its own as loose files. Where they have the names of files in the archive,
**the game takes the mod's**, which do not fit the patch. The program says how many files of the archive this is so for.

With `--loose-copies` it writes those files to `<out>` as loose files too, in folders spelled as in the data folder. The archive holds them
all the same. **The copies have to win over the mod's files where they are installed**: in a mod manager, give the patch the higher
priority.

- Only loose files that are in the data folder during the build count, those of an installed patch included. After a mod with
  such files is added, build again.
- Copies are listed in `<out>/<plugin>.loose`, which the game does not read. The next build removes them, and writes those that are
  needed then. Without the list they count as files of a mod.
- A file in `<out>` that is not as the list has it is never replaced or deleted. So with the data folder itself as `<out>` the mod's
  files stay, and the program names the first of them.

#### A build that does not end

A build that fails or is killed leaves what it finished in `<out>/.pvb-unfinished/<plugin>`, and what is in place as it was.
**The same command again goes on from there**, by the rules of [Building again](#building-again): what would come out
the same is kept, and the rest is built. So the load order or the settings can be changed first, to leave out what made it fail.

- This is also so when a file in `<out>` cannot be replaced at the end, on Windows because the game or a mod tool has it open. The
  program names the file. Of a build of [several patches](#several-patches) none is put in place then.
- Tomes are kept each as it is finished, and the combined meshes of a patch once all of them are.
- A file that was cut off or damaged is built again.
- With `--rebuild` nothing of it is read, and it is removed.
- A finished build removes it. To do without it, delete `.pvb-unfinished`.

Two builds of one `--plugin` into one folder at the same time are an error, for the second.

The index, the `.cdx` file, has rows only for game cells of `Fallout4.esm` and of the patch. The program prints
each game cell it built that the index cannot name.

**The patch plugin must be enabled wherever the other files are installed.** The game opens the `.csg` file
only for a loaded plugin, while it loads the meshes by name even without it, and a mesh whose geometry it
cannot find can crash the game: see [Loading](Precombine.md#loading). With `--set exterior.join.shared=false
--set interior.join.shared=false` each mesh holds its own geometry, and no `.csg` file is written.

### Several patches

A build that one patch cannot hold is written as several, by the same run. The first has the name of `--plugin`, and each other
one that name and a number: `Previsibines 2.esp`, with a `.cdx`, `.csg`, archive and `.tomes` file of its own. **All of them have
to be installed and enabled**, in any order: no two have records of the same game cell.

A patch holds at most 253 masters, and game cells with 1,000,000 references that can be combined. The latter keeps
its `.csg` file below the 4 GiB it can hold: of 25 patches of a large mod list, 2.5 KB of geometry went to a combined
reference on average, and at most 3.7 KB in those with over 50,000. A build that fills one all the same fails.

As few patches are made as the program finds a way to. A worldspace goes in one where it fits, and else is halved until
its parts do. Which cells go together can change with the load order, and a cell that changes patches is built again.

The combined meshes of all patches are built before the tomes, so the tomes along a border between two are those a single patch would
have. This is not so for a build parted by hand, with `--cluster` or `--cell`: there the tomes at the border are made from the
meshes the neighbours had before.

The other patches are known by a note in their header, `Part 2 of Previsibines.esp`. Those of an earlier build that this one does not
need are deleted from `<out>`, with their files, and the program names them: they have to be removed where they are installed too.
A plugin of such a name without the note is never replaced or deleted, and stops the build when its name is needed.

### Building again

A run into a folder that holds the output of an earlier one, with the same `--plugin`, keeps the tomes and combined
meshes that would come out the same and builds the others. The program prints how many files it kept. The index and the patch are always made anew. The file
`<plugin>.tomes` is what it goes by. The game does not read that file, and without it everything is built.

A tome is kept when all of these are as they were:

- the generator itself: another version, or a build of changed source, keeps nothing
- the settings for its kind of place, `exterior.tome` or `interior.tome`
- the references, terrain and combined meshes of every game cell it was built from, their form ids in the patch
  included. Those shift when the patch gets another set of masters
- every file its build asked for, by content: models, materials and textures, and also files that were not found
- the tome in the archive

Tomes of a setting that prints or writes [diagnostics](Settings.md#diagnostics) are never kept. A run that
builds only some places leaves what is known of the tomes of others, so a later run over everything can still keep them.

The combined meshes of a game cell are kept when these are as they were:

- the generator itself
- the settings `exterior.join` or `interior.join`
- the references of the game cell, its rooms and portals, and the lowest height of its terrain
- every model and material its build asked for, by content, and also files that were not found
- its meshes in the archive and the `.csg` file in the folder

The `.csg` file holds the geometry of the last run that built combined meshes, so only meshes of that run can be kept.
When some game cells change, the geometry of the others can move within the file. Their meshes are then written again with
its new places in them, which is still faster than combining them.

### The patch plugin

The patch holds an override of each game cell that was built, exteriors within an override of their
worldspace. The override of a game cell is a copy of its last version in the load order without its
references, navmeshes and terrain. Partial overrides are passed over, as the game does. These fields are set in it:

| Field | Combined meshes built | Tome built | Tome not built |
|---|---|---|---|
| PCMB | Date of the run | | |
| XCRI | The meshes built and their references | | |
| VISI | | Date of the run | Removed |
| XPRI | | The references the tome culls one by one | Removed |
| RVIS | | Centre of the exterior cluster, for exteriors | Removed |
| Version control, in the record's header | Date of the run | Date of the run | |
| Record flag `0x80` | | | Set, as the game would load a tome of an earlier plugin |

What is not built and not in the last column stays as it was: with `--no-precombine` the override has the PCMB
and XCRI of the last version.

An empty XPRI would leave that of an earlier plugin in force, so one with a single null form id is written in its
place.

**Edits that a later plugin lost are put back.** When a plugin changes a field of a game cell and the last version
has it as its own masters do, or not at all, the patch takes the changed one. This is so for the editor id, location,
regions, encounter zone, music, acoustic space, image space, water and its height, velocity and environment map,
lighting, lighting template, god rays, sky region and height data. The program prints what it put back for each pair of
plugins.

**The patch can hold references of interiors.** Combined references whose last version is in a master and has no date,
or one after PCMB, would make the game drop the combined meshes. The patch has copies of them with the date of
PCMB and no other change. In a patch that ends in `.esm`, the ONAM field lists them.

**A patch that ends in `.esm` loads before every plugin that is not a master**, and those that override its game cells
can undo it. `--check` with that patch enabled, and another name for `--plugin`, shows where.

The masters of the patch are `Fallout4.esm` and the DLCs that are present, and the plugins that forms its records, tomes
or index can name belong to, in load order. A plugin whose references are only read for the build is not among them. **The patch needs those DLCs**, whether or not it has records of
them: with all of them it has them in the places the game does, and so their entries in XPRI
[work](Records.md#how-the-game-loads-these-fields). **There can be at most 253**, and a build that needs more is written as [several patches](#several-patches). The patch has
the master flag when its name ends in `.esm`. It always has the light flag: it holds only overrides, no
records of its own, and so takes no full plugin slot.

#### Load order ids

The game does not translate the form ids in XPRI, so those of a mod's references work only when the mod has the same place
in the masters of the patch as in the load order. The tome does not cull the others, which are drawn all the same.

With `--load-order-ids` the patch has each XPRI entry with the id it has in the load order of `--plugins`. This has a price:

- xEdit and other tools read these ids by the masters of the patch, and show them as other references or as errors. A tool
  that changes the masters of the patch spoils them.
- When full plugins before a mod are added, removed or moved, the entries of the mod stop working until the patch is built
  again.

References of light plugins do not work either way. A later run of `pvb` that reads such a patch finds the references by
the lower three bytes of the ids, among those in the game cell.

## For a viewer

`pvb --data <Data folder> --view` is how [`pvb-viewer`](../crates/pvb-viewer/README.md) reads plugins. No patch is
left out of the load order, and the native library is not needed. Fields are separated by tabs. It first prints:

| Line | Fields |
|---|---|
| `folder` | A folder with loose files, a later one over an earlier |
| `archive` | An archive, a later one over an earlier |
| `plugin` | A plugin, in load order |
| `interior` | Form key, editor ID, the plugins its previs and its combined meshes are from, or empty |
| `world` | Form key and editor ID of a worldspace |
| `cluster` | Of the worldspace above it: `x,y` of the centre cell, and 1 when any cell of it has previs |
| `ready` | None: requests can follow |

Each line of standard input then asks for game cells: `interior` and a form key, or `cluster`, the form key of a
worldspace, x and y. The answer is a line `cell` with the editor ID and a dump for each, the centre first and with the
cells around a cluster, then `done`; or `error` and what is wrong.

`reference` and a form ID asks where a placed reference is. The ID is a form key, or eight digits by the load order printed
above, light plugins under `FE`. The answer is a line `reference` with its form key, the editor ID of its base, x, y and z, as
the last plugin that changes it has them; then `interior` or `cluster` as such cells are asked for; then `done`, or `error`.

The program ends with its input.

A dump has the format of `bt probe cell-refs`, which `pvb-harness` reads too. Form IDs in it are to be numbered by the
masters of the plugin on the line `# plugin`, the last one that changes the centre cell, as those in the tome are.

## Examples

An interior, with one setting other than its default. The first command shows what would be built:

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --cell ConcordMuseum01 --dry-run
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --cell ConcordMuseum01 \
        --plugin Museum.esp --out museum --set interior.tome.fine.crack=1

The dry run ends with:

    1 interiors:
      ConcordMuseum01 (017DF7:Fallout4.esm)
    0 exterior clusters:

The build writes `museum/Museum.esp`, `museum/Museum.cdx`, `museum/Museum - Geometry.csg` and `museum/Museum - Main.ba2`,
which holds the meshes `meshes\precombined\00017df7_*.nif` and the tome `vis\fallout4.esm\00017df7.uvd`.

An exterior cluster, with the load order of a `plugins.txt`:

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt \
        --worldspace Commonwealth --cluster -21,21 --plugin Sanctuary.esp --out sanctuary

This builds the meshes of the 9 game cells from -22,20 to -20,22 and one tome, named for the game cell at
-21,21. The 16 game cells around them are read.

## Unknown

- Whether the program and the native library build and run on Windows is unconfirmed.
- How much memory a large mod list needs is not known exactly. One of 2,445 plugins (32,201 cells, 4,214 tomes) took 24 min
  53 s with 24 threads and an RTX 4080 (one run, at 98af6c1) and made 3 patches, with `.csg` files of at most 0.75 GiB
  unpacked. It ran under a limit of 18 GB, which it reached with the files the system caches. The base game with its DLC
  took 5 min 24 s (one run, at 22039fd), and 7 GB of memory at most, or 11 GB with those files.
- Whether the game reads the patch plugin and its files as intended is not established here.
- Whether the order by name of the `Fallout4 - *.ba2` archives gives the same winner as the game's own order,
  where two of them hold the same file, is unconfirmed.
- Whether the load order without `--plugins` is that of the game is unknown to the program, as it does not
  read which plugins are enabled.
