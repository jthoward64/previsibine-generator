<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# CLI

`pvb` is a command-line host of the [C API](C-API.md) in C#. It reads a data folder, builds combined meshes and
tomes for the game cells you choose, and writes the files and a patch plugin to a separate folder. The terms tome
and exterior cluster are defined in [Previs.md](Previs.md), and the record fields are described in
[Records.md](Records.md).

## Building

You need the .NET SDK, version 10 or later, and the Rust toolchain. From the root of the repository:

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

The program loads the library from `native` alone. It needs the library to build and for `--list-options`.
`--dry-run` and `--help` work without it.

Building tomes takes a GPU with Vulkan and hardware ray queries.

## Use

    pvb --data <Data folder> --out <folder> [options]
    pvb --mo2 <ModOrganizer.ini> --profile <name> --out <folder> [options]

| Argument               | Meaning                                                                                                                                                                           |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--data <folder>`      | The data folder to read. Required, except with `--mo2`, `--help` and `--list-options`                                                                                             |
| `--out <folder>`       | The folder to write to. It is made if it is missing. Required to build                                                                                                            |
| `--plugin <name>`      | File name of the patch plugin, which also names the shared geometry and the index. `Previsibines.esp` by default                                                                  |
| `--plugins <file>`     | A `plugins.txt` to take the [load order](#load-order) from                                                                                                                        |
| `--mo2 <file>`         | The `ModOrganizer.ini` of an instance of [Mod Organizer 2](#mod-organizer-2), or its folder. In place of `--data` and `--plugins`                                                 |
| `--profile <name>`     | With `--mo2`, the profile to read. The one last used by default                                                                                                                   |
| `--list-profiles`      | Prints the profiles of each `--mo2`, which can then be given more than once, and does nothing else                                                                                |
| `--config <file>`      | Arguments from a [config file](#config-file)                                                                                                                                      |
| `--set <name>=<value>` | A setting of the generator, by its option name in [Settings.md](Settings.md)                                                                                                      |
| `--list-options`       | Prints every setting with its default, and does nothing else                                                                                                                      |
| `--rebuild`            | Builds everything, including the tomes and combined meshes that would be [kept](#building-again) from an earlier build or from one that [did not end](#a-build-that-does-not-end) |
| `--loose-copies`       | Where [loose files of mods](#loose-files-of-mods) would win over files in the archive, also writes those files loose                                                              |
| `--ps4`                | Also writes an archive [for the PS4](#playstation-4). Experimental                                                                                                                |
| `--load-order-ids`     | Makes the XPRI entries of mods work, for [this load order alone](#load-order-ids). Needs `--plugins` or `--mo2`                                                                   |
| `--progress`           | Prints [how far the build is](#progress) on the standard output                                                                                                                   |
| `--dry-run`            | Prints the load order and what would be built, and builds nothing                                                                                                                 |
| `--check`              | Prints the game cells whose combined meshes or previs [do not work](#broken-game-cells), and builds nothing                                                                       |
| `--view`               | Tells a viewer what the load order holds, over [standard input and output](#for-a-viewer), and builds nothing                                                                     |
| `--over <folder>`      | With `--view`, a folder laid over the data folder: its plugins load last and its files win                                                                                        |
| `--help`, `-h`         | Prints the arguments and the rules of the load order                                                                                                                              |

These choose what is built:

| Argument               | Meaning                                                                                          |
| ---------------------- | ------------------------------------------------------------------------------------------------ |
| `--only-plugin <name>` | Game cells this plugin has a record of, and the exterior clusters they are in. It is loaded even if it [is not enabled](#load-order) |
| `--only-broken`        | Game cells that `--check` prints, and the exterior clusters they are in                          |
| `--new`                | Also game cells that have no combined meshes or previs yet                                       |
| `--worldspace <id>`    | Exteriors of this worldspace, whether or not they have combined meshes or previs                 |
| `--cell <id>`          | This game cell, or the exterior cluster it is in                                                 |
| `--cluster <x,y>`      | The exterior cluster that holds the game cell at this position; needs exactly one `--worldspace` |
| `--around`             | Also the tomes [of the clusters next to](#building-a-part) those built                           |
| `--interiors`          | No exteriors                                                                                     |
| `--exteriors`          | No interiors                                                                                     |
| `--no-precombine`      | Keeps the combined meshes there are and builds tomes for them                                    |
| `--no-previs`          | Builds combined meshes only, and leaves the game cells without previs                            |

An id is an editor id or a form key, `05A925:Fallout4.esm`. Letter case does not matter in either.
`--only-plugin`, `--worldspace`, `--cell`, `--cluster` and `--set` can be given more than once.

The program exits with 0 when it is done and with 1 when it fails, with a message on the standard error
stream.

### What is chosen

By default, `pvb` builds every game cell that has combined meshes or previs in any plugin of the load order: a PCMB
or VISI field, or a combined mesh in XCRI. For an exterior game cell it builds the whole exterior cluster.

- Arguments of one kind add to each other, and different kinds narrow each other. Two `--worldspace` give the
  exteriors of both. `--worldspace` with `--only-plugin` gives the exteriors that the plugin has a record of.
- What `--cell`, `--cluster` or `--worldspace` names is built whether or not it has combined meshes or previs.
  Anything else without them is built only with `--new`.
- `--worldspace` and `--cluster` leave out all interiors.
- `--cluster` without `--worldspace`, or with more than one, is an error: every worldspace has a game cell
  at a given position.
- An exterior cluster is built as a whole, all 3x3 game cells, when one of its game cells is chosen.
- A `--cell` or `--worldspace` that does not exist is an error, and so are an `--only-plugin` that is not in the data folder and a
  choice that leaves nothing.

These are built only in part, or not at all:

| Game cell                                                                               | Built                                                                                                                           |
| --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| Deleted                                                                                 | Nothing                                                                                                                         |
| Marked as without previs (record flag `0x80`)                                           | Combined meshes. In an exterior cluster, the tome is still built when another of its game cells asks for it                     |
| Of a light plugin                                                                       | No combined meshes. In an interior no tome either: the game [finds no files](Records.md#how-the-game-loads-these-fields) for it |
| In an exterior cluster without a game cell at its centre, or with one of a light plugin | Combined meshes, as the tome is named for the centre                                                                            |

On the standard error stream the program names the interiors and exterior clusters it leaves out completely, the
exterior clusters without a centre, and the interiors that get no tome because of the flag. Those it leaves out for
having no combined meshes or previs yet it counts, the interiors together and the clusters of each worldspace. It does not name
exterior game cells with the flag. Game cells around an exterior cluster are read for its tome and are not
built.

### Progress

With `--progress` a build prints lines on the standard output. Each has three fields separated by tabs: a kind, how many are done,
and how many there will be. It prints a line of each kind once the load order is read, and another whenever a count changes.

| Line    | Counts                                                                                                 |
| ------- | ------------------------------------------------------------------------------------------------------ |
| `cells` | Game cells whose combined meshes are finished. All of them are finished before the first tome is built |
| `tomes` | Finished tomes                                                                                         |

A file that is [kept](#building-again) counts as done as soon as the program knows that it will be. After the last tome the
program still writes the archive and the patch, so the build is done when it exits with 0.

### Broken game cells

`--check` goes by the [rules of the game](Records.md#how-the-game-loads-these-fields) and names, for each game
cell and fault, the plugin that causes it. These are faults of a game cell that has combined meshes:

| Fault                                                                                                                                 | Effect                                        |
| ------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- |
| A combined reference or the terrain has no date or one after PCMB, and the game reads it after the last override with combined meshes | The game drops the combined meshes and previs |
| The last override has no PCMB, and its plugin is not a master                                                                         | The same                                      |
| A later plugin deletes, disables, enables or moves a combined reference, or gives it another base or material                         | The combined meshes show it as it was         |
| A combined mesh has no file, or a VISI has no tome                                                                                    | They are missing in the game                  |
| The game cell belongs to a light plugin                                                                                               | The game finds no files for it                |

The other arguments that choose game cells narrow `--check` too. It does not look inside the files, does not
find changes to references that are not combined, and does not see that a base or a model has changed. A game
cell without combined meshes is not checked.

`--only-broken` cannot repair everything it chooses. When some game cells of an exterior cluster belong to another
plugin than its centre, the game looks for their tome in the folder of their own plugin, where `pvb` does not write
one.

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt --check
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt --only-broken --out fixed

### Settings

`--set` takes a name and a value as [Settings.md](Settings.md#by-option-name) describes:

    --set exterior.tome.fine.gap=12
    --set interior.tome.sight_limit=null
    --set 'interior.tome.sight_limit=[2.0, 256]'

Settings are applied in the order given. The library checks them before anything is read, even with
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

| Value                  | Stands for                                              |
| ---------------------- | ------------------------------------------------------- |
| Text                   | The argument with this value                            |
| List                   | The argument once for each entry                        |
| `true`                 | An argument without a value                             |
| `false`                | Nothing                                                 |
| Object, for `set` only | One `--set` for each entry, whose value can be any JSON |

Any other value is an error, including a bare number outside `set`. The arguments of the file take the place of
`--config` on the command line. When an argument takes one value, a later one replaces an earlier one, so arguments
after `--config` win over the file. Paths in the file are relative to the working folder, not to the file. A config
file cannot name another.

## Load order

The plugins are the files of the data folder itself that end in `.esm`, `.esl` or `.esp`. They are ordered as
follows:

1. `Fallout4.esm` and the masters of the DLCs that are present, in the game's fixed order.
2. The plugins that `Fallout4.ccc` names, in its order. The file is looked for in the folder above the data
   folder and can be missing. Names in it that are not in the data folder are skipped.
3. With `--plugins`, the plugins of that file on lines that start with `*`, in its order. Without it, **every
   other plugin of the data folder**, by name, whether or not the game has it enabled. The program then prints
   their number on the standard error stream.
4. The plugins that `--only-plugin` names, and their masters, if `--plugins` does not enable them: where that file has them
   without a `*`, or else last, by name. The program names them on the standard error stream. Enable them where the patch
   is used, as it may have them as masters.

Of the plugins of steps 2 to 4, masters come before all others. A master is a plugin that ends in
`.esm` or `.esl` or has the master flag in its header. Each plugin also comes after all of its own masters: a
master that is not placed yet is placed just before it.

These are errors:

- there is no `Fallout4.esm`;
- a plugin of `--plugins` is not in the data folder;
- a master of a plugin is not in the data folder;
- a line of `Fallout4.ccc`, or one with `*` in `--plugins`, is not a plugin name. Empty lines and lines that
  start with `#` are skipped;
- a plugin cannot be read as one. The message names it.

The plugin named by `--plugin` is left out of the load order, with its [parts](#several-patches), so that a patch can be built
again. A patch under another name is a plugin like any other. A plugin that has the patch as its master is an error.

### Mod Organizer 2

With `--mo2` the program reads the mods of a profile from their own folders, so Mod Organizer 2 need not start it. These
folders take the place of the data folder, each one over those before it:

1. `Data` of the game the instance manages;
2. the enabled mods of the profile, by priority;
3. the overwrite folder.

The load order is that of the profile's `plugins.txt`. `Fallout4.ccc` is looked for in the folder of the game.

An enabled mod without a folder is skipped, and the program names it on the standard error stream. Files that Root Builder would
put beside the game are not read. An instance for another game is an error, and so is one that has never been started.

On Linux, paths of Windows in `ModOrganizer.ini` are those of the Wine prefix the instance is in. For an instance outside of any
prefix, only paths on `Z:` can be read.

`--list-profiles` prints a line for each profile, the one last used first: `profile`, the `--mo2` as given and the name, separated
by tabs. For an instance that cannot be read, the line has `error`, the `--mo2` and the reason.

## Game files

Paths are looked up first among loose files, then in the archives. Letter case does not matter.

- **Loose files** are all files in the data folder and the folders below it. They win over every archive.
- **Archives** are read in this order, a later one winning over an earlier one:
  1. every `Fallout4 - *.ba2` in the data folder, by name, except `Fallout4 - Nvflex.ba2`;
  2. for each other plugin in load order, `<plugin> - Main.ba2` and then `<plugin> - Textures.ba2`, with the
     plugin's name without its extension.

Every other archive is skipped. That includes archives of a plugin with another ending, archives without a
plugin in the load order, those of the patch itself, and those that only an `.ini` file lists. No `.ini`
file is read.

An archive can be of version 1, 7 or 8 and hold general files (`GNRL`) or textures (`DX10`). Textures are
passed to the library as DDS files. An archive in the list that is anything else stops the run, and so does a
file that cannot be read. The output folder is then left as it was.

**Loose files of an installed patch are not read.** When a plugin with the name of the patch, or a part of it, is in the data
folder, the program ignores these loose files and looks for them in the archives alone:

- `<patch name> - Geometry.csg` and `<patch name>.cdx`;
- the combined meshes and the tome of every game cell that plugin has a record of.

Any other loose files of an earlier run are read like all others. An example is a mesh of a game cell that the
installed plugin no longer has a record of.

## Output

    <out>/
      Previsibines.esp
      Previsibines.cdx
      Previsibines - Geometry.csg
      Previsibines - Main.ba2
      Previsibines.esp.tomes
      PS4/Previsibines - Main.ba2    with --ps4

The archive holds the combined meshes and the tomes:

    meshes\precombined\[<plugin>\]<cell>_<key>_oc.nif
    meshes\precombined\[<plugin>\]<cell>_physics.nif
    vis\<plugin>\<cell>.uvd

All files except `<plugin>.tomes` and `<plugin>.loose` go in the game's data folder. In the archive, `<plugin>` is the plugin the
game cell belongs to, in lower case, and is left out for meshes of `Fallout4.esm`. `<cell>` is the game cell's form id without the
load order byte. The formats are described in [Precombine.md](Precombine.md) and [Previs.md](Previs.md).

The archive is of version 1. Its files are packed with zlib and sorted by path. The game loads it by the plugin's name, with no
entry in an `.ini` file. [Loose files](#loose-files-of-mods) win over it. Earlier versions of `pvb` wrote loose files and no
archive: delete those files. The program says so when it finds any in `<out>`.

Files are written as they are finished, to `<out>/.pvb-unfinished`. Once the whole build has succeeded they are
moved into place, the patch plugin last. Files of the same name are replaced, and others already in the
folder or its archive stay. When a file in the archive changes, the whole archive is written again, so there must be
room for three copies of it.

#### Loose files of mods

A mod can bring combined meshes or a tome of its own as loose files. Where they have the names of files in the archive,
**the game takes the mod's**, which do not fit the patch. The program prints how many files of the archive are affected.

With `--loose-copies` it also writes those files to `<out>` as loose files, in folders spelled as in the data folder. The archive
still holds them. **The copies must win over the mod's files where they are installed**: in a mod manager, give the patch the
higher priority.

- The program sees only loose files that are in the data folder during the build, including those of an installed patch. After you
  add a mod with such files, build again.
- `<out>/<plugin>.loose` lists the copies. The game does not read it. The next build removes the listed copies and writes the ones
  that are needed then. Without the list, the copies count as files of a mod.
- A file in `<out>` that differs from what the list says is never replaced or deleted. If `<out>` is the data folder itself, the
  mod's files therefore stay, and the program names the first of them.

#### A build that does not end

A build that fails or is killed leaves what it finished in `<out>/.pvb-unfinished/<plugin>`. The files already in place stay as
they were. **Run the same command again to continue from there.** The rules of [Building again](#building-again) apply: files that
would come out the same are kept, and the rest is built. You can therefore change the load order or the settings first, to leave
out what made the build fail.

- The same happens when a file in `<out>` cannot be replaced at the end, as on Windows when the game or a mod tool has it open. The
  program names the file. In a build of [several patches](#several-patches), none of them is then put in place.
- Each tome is kept as soon as it is finished. The combined meshes of a patch are kept once all of them are finished.
- A file that was cut off or damaged is built again.
- With `--rebuild` the unfinished files are not read, and are removed.
- A build that finishes removes `.pvb-unfinished`. You can also delete that folder to discard what is in it.

When two builds of the same `--plugin` write to one folder at the same time, the second one fails.

The index, the `.cdx` file, has rows only for game cells of `Fallout4.esm` and of the patch. The program prints
each game cell it built that cannot be in the index.

**The patch plugin must be enabled wherever the other files are installed.** The game opens the `.csg` file
only for a loaded plugin, while it loads the meshes by name even without it, and a mesh whose geometry it
cannot find can crash the game: see [Loading](Precombine.md#loading). With `--set exterior.join.shared=false
--set interior.join.shared=false` each mesh holds its own geometry, and no `.csg` file is written.

### Several patches

When one patch cannot hold a build, the same run writes several. The first has the name of `--plugin`. The others add a number to
that name, such as `Previsibines 2.esp`, and each has its own `.cdx`, `.csg`, archive and `.tomes` file. **Install and enable all of
them**, in any order: no two have records of the same game cell.

A patch holds at most 253 masters, and game cells with at most 1,000,000 references that can be combined. The second limit keeps
its `.csg` file below the 4 GiB it can hold. In 25 patches of a large mod list, each combined reference took 2.5 KB of geometry on
average, and at most 3.7 KB in patches with over 50,000 of them. If a `.csg` file fills up anyway, the build fails.

The program makes as few patches as it can find a way to. A worldspace goes in one patch if it fits, and is otherwise halved until
its parts fit. A change of the load order can change which cells go together, and a cell that changes patches is built again.

The combined meshes of all patches are built before the tomes, so the tomes along a border between two patches are the same as in a
single patch. If you split a build by hand, see [Building a part](#building-a-part).

The program recognises the other patches by a note in their header, `Part 2 of Previsibines.esp`. If an earlier build left patches
that this one does not need, the program deletes them and their files from `<out>` and names them. Remove them where they are
installed too. A plugin with such a name but without the note is never replaced or deleted. If its name is needed, the build stops.

### Building a part

When `--cluster`, `--cell`, `--only-plugin` or `--only-broken` leave out clusters next to those built, the tomes at the border are made from
the meshes those neighbours have. Their own tomes stay, and do not list the new meshes. **From a neighbour, parts of a rebuilt cluster can be
hidden**, and `--check` does not see it. Before it builds, the program names the neighbours in one line.

With `--around` the same patch also has new tomes for those neighbours, which keep their combined meshes. That is up to eight more tomes,
and 72 more game cells with a record in the patch, for a single cluster. A full build has no such neighbours. `--around` does not go with
`--no-precombine`, which keeps all meshes, or with `--no-previs`.

### PlayStation 4

**Experimental: nobody has loaded such a build on a console yet.** With `--ps4` the same run also writes
`<out>/PS4/<plugin> - Main.ba2`. The plugin and the tomes are built once and are the same for both.

To make the mod for the PS4:

1. Take the patch plugin and the archive in `PS4`, which replaces the one beside the plugin.
2. Leave out the `.csg` file. The meshes for the PS4 hold their own geometry, so they are larger.
3. Leave out the `.cdx` file as well. PJM's previs scripts make neither file for consoles.

The meshes differ from those for the PC in two ways: they hold their own geometry, and their collision is laid out
[as the PS4 has it](Physics.md#ps4). **The PC cannot use them.** The archive has the same format as the one for the PC. If the
console or the upload does not take it, pack its files again with a tool that makes archives for the PS4.

- A reference whose collision has constraints, such as a hinge, stays out of the combined meshes of both, as they share the
  plugin and tomes. It was one of about 107,000 in 220 game cells.
- The first build with `--ps4` over an earlier one without combines all meshes again, but keeps the tomes.
- A build of only some places with `--ps4` leaves the archive without the meshes that were built without it. The program says how
  many are missing.
- A build without `--ps4` that changes the patch removes the archive for the PS4, which no longer fits it.

### Building again

When the output folder holds an earlier build with the same `--plugin`, the program keeps the tomes and combined meshes that
would come out the same and builds the others. It prints how many files it kept. It always makes the index and the patch again.
To decide what to keep, it reads the file `<plugin>.tomes`. The game does not read that file. Without it, everything is built.

A tome is kept when none of these has changed:

- the generator itself: another version, or a build from changed source, keeps nothing
- the settings for its kind of place, `exterior.tome` or `interior.tome`
- the references, terrain and combined meshes of every game cell it was built from, their form ids in the patch
  included, which shift when the patch gets another set of masters
- every file its build asked for, by content: models, materials and textures. Files that were not found count too
- the tome in the archive

Tomes built with a setting that prints or writes [diagnostics](Settings.md#diagnostics) are never kept. A run that
builds only some places does not forget the tomes of others, so a later run over everything can still keep them.

The combined meshes of a game cell are kept when none of these has changed:

- the generator itself
- the settings `exterior.join` or `interior.join`
- the references of the game cell, its rooms and portals, and the lowest height of its terrain
- every model and material its build asked for, by content. Files that were not found count too
- its meshes in the archive and the `.csg` file in the folder

The `.csg` file holds the geometry of the last run that built combined meshes, so only meshes of that run can be kept.
When some game cells change, the geometry of the others can move within the file. Their meshes are then written again with
the new offsets, which is still faster than combining them.

### The patch plugin

The patch holds an override of each game cell that was built, exteriors within an override of their
worldspace. The override of a game cell is a copy of its last version in the load order without its
references, navmeshes and terrain. Partial overrides are skipped, as in the game. The program sets these fields:

| Field                                   | Combined meshes built                 | Tome built                                    | Tome not built                                                         |
| --------------------------------------- | ------------------------------------- | --------------------------------------------- | ---------------------------------------------------------------------- |
| PCMB                                    | Date of the run                       |                                               |                                                                        |
| XCRI                                    | The meshes built and their references |                                               |                                                                        |
| VISI                                    |                                       | Date of the run                               | Removed                                                                |
| XPRI                                    |                                       | The references the tome culls one by one      | Removed                                                                |
| RVIS                                    |                                       | Centre of the exterior cluster, for exteriors | Removed                                                                |
| Version control, in the record's header | Date of the run                       | Date of the run                               |                                                                        |
| Record flag `0x80`                      |                                       |                                               | Set, because the game would otherwise load a tome of an earlier plugin |

Fields of anything that is not built stay as they were, unless the last column says otherwise. With `--no-precombine`
the override has the PCMB and XCRI of the last version.

An empty XPRI would leave that of an earlier plugin in force, so one with a single null form id is written in its
place.

**Edits that a later plugin lost are put back.** Suppose a plugin changes a field of a game cell, but the last version
has the field as its own masters do, or not at all. The patch then takes the changed one. This applies to the editor
id, location, regions, encounter zone, music, acoustic space, image space, water and its height, velocity and environment map,
lighting, lighting template, god rays, sky region and height data. The program prints what it put back for each pair of
plugins.

**The patch can hold references of interiors.** Combined references whose last version is in a master and has no date,
or one after PCMB, would make the game drop the combined meshes. The patch holds copies of them that differ only in
their date, which is that of PCMB. In a patch that ends in `.esm`, the ONAM field lists them.

**A patch that ends in `.esm` loads before every plugin that is not a master**, and those that override its game cells
can undo it. `--check` with that patch enabled, and another name for `--plugin`, shows where.

The masters of the patch are, in load order, `Fallout4.esm`, the DLCs that are present, and every plugin with a form that the
records, tomes or index of the patch can name. A plugin whose references are only read for the build is not a master.
**The patch needs those DLCs**, whether or not it has records of them: with all of them as masters, they have the same places as
in the game, and so their entries in XPRI [work](Records.md#how-the-game-loads-these-fields). **There can be at most 253
masters**, and a build that needs more is written as [several patches](#several-patches).

The patch has the master flag when its name ends in `.esm`. It always has the light flag, so it takes no full plugin slot. It
can have that flag because it holds only overrides and no records of its own.

#### Load order ids

The game does not translate the form ids in XPRI, so those of a mod's references work only when the mod has the same place
in the masters of the patch as in the load order. The tome does not cull the others, so they are always drawn.

With `--load-order-ids` the patch gives each XPRI entry the id it has in the load order of `--plugins` or `--mo2`. This has drawbacks:

- xEdit and other tools read these ids by the masters of the patch, and show them as other references or as errors. A tool
  that changes the masters of the patch breaks them.
- When full plugins before a mod are added, removed or moved, the entries of the mod stop working until the patch is built
  again.

References of light plugins do not work either way. A later run of `pvb` that reads such a patch finds the references by
the lower three bytes of the ids, among those in the game cell.

## For a viewer

[`pvb-gui`](GUI.md) runs `pvb --view` with `--data` or `--mo2` to read plugins. In this mode no patch is left out of the load
order, and the native library is not needed. Fields are separated by tabs. The program first prints:

| Line       | Fields                                                                                     |
| ---------- | ------------------------------------------------------------------------------------------ |
| `folder`   | A folder with loose files, a later one over an earlier                                     |
| `archive`  | An archive, a later one over an earlier                                                    |
| `plugin`   | A plugin, in load order                                                                    |
| `inactive` | A plugin of the data folder that is not loaded, after the one it follows in `--plugins`    |
| `interior` | Form key, editor ID, the plugins its previs and its combined meshes are from, or empty     |
| `world`    | Form key and editor ID of a worldspace                                                     |
| `cluster`  | Of the worldspace above it: `x,y` of the centre cell, and 1 when any cell of it has previs |
| `ready`    | None: requests can follow                                                                  |

Each line of standard input is then a request:

| Request                                       | Answer                                                                                                                                                                                                                  |
| --------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `interior`, a form key                        | For each game cell, a line `cell` with the editor ID, and a dump. Then `done`                                                                                                                                           |
| `cluster`, the form key of a worldspace, x, y | The same for all game cells of the cluster and those around it, the centre first                                                                                                                                        |
| `reference`, a form ID                        | A line `reference` with the form key, the editor ID of the base, x, y and z, as the last plugin that changes the reference has them. Then the `interior` or `cluster` line that requests the cells it is in, and `done` |

When a request fails, the answer is `error` and what is wrong. The form ID of a `reference` request is a form key, or eight digits
by the `plugin` lines printed above, with light plugins under `FE`.

The program ends when its input does.

A dump has the format of `bt probe cell-refs`, which `pvb-harness` reads too. Read the form IDs in it by the masters of the
plugin on the line `# plugin`. That is the last plugin that changes the centre cell, and the tome numbers its form IDs the same way.
Three lines are not in dumps of `bt`:

| Line                    | Fields                                                                                                                                    |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `# centres around`      | In the centre cell of a cluster: the form keys of the centres of the clusters around it that have previs, with spaces between              |
| `# part`                | For each static of a collection: a number, the model, its material swap, its colour remapping index and its placements. A reference of the collection has `parts=` and the number |
| `# occlusion threshold` | The [threshold](Occlusion.md#tiles) the game uses while the player is in the cell, where its regions raise it from the default |

## Examples

This builds an interior with one setting changed from its default. The first command shows what would be built:

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --cell ConcordMuseum01 --dry-run
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --cell ConcordMuseum01 \
        --plugin Museum.esp --out museum --set interior.tome.fine.crack=1

The dry run ends with:

    1 interiors:
      ConcordMuseum01 (017DF7:Fallout4.esm)
    0 exterior clusters:

The build writes `museum/Museum.esp`, `museum/Museum.cdx`, `museum/Museum - Geometry.csg` and `museum/Museum - Main.ba2`,
which holds the meshes `meshes\precombined\00017df7_*.nif` and the tome `vis\fallout4.esm\00017df7.uvd`.

This builds an exterior cluster with the load order of a `plugins.txt`:

    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --plugins plugins.txt \
        --worldspace Commonwealth --cluster -21,21 --plugin Sanctuary.esp --out sanctuary

This builds the meshes of the 9 game cells from -22,20 to -20,22 and one tome, named for the game cell at
-21,21. The 16 game cells around them are read.

## Unknown

- Whether a build runs on Windows is unconfirmed. CI builds the program and the native library there and runs `--list-options`,
  but has no GPU.
- How much memory a large mod list needs is not known exactly. A list of 2,445 plugins (32,201 cells, 4,214 tomes) took 19 min
  46 s with 16 threads and an RTX 4080 ([fabf756]) and made 3 patches, with `.csg` files of at most 0.75 GiB
  unpacked. It ran under a limit of 18 GB and reached it, counting the files the system caches. The base game with its DLC
  took 7 min 38 s with 16 threads ([fabf756]), and at most 12 GB of memory, counting cached files, at [51c78d0].
- Whether the game reads the patch plugin and its files as intended is unconfirmed.
- Whether the order by name of the `Fallout4 - *.ba2` archives gives the same winner as the game's own order,
  where two of them hold the same file, is unconfirmed.
- Without `--plugins`, the program cannot tell whether its load order is the game's, as it does not read which plugins
  are enabled.

[fabf756]: https://github.com/jthoward64/previsibine-generator/commit/fabf756bdef707a96bb665a7de982c4e50b26650
[51c78d0]: https://github.com/jthoward64/previsibine-generator/commit/51c78d04dffa0abb50a48a7109c15e814ad0d34d
