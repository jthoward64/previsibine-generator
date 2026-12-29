<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# GUI

This document describes `pvb-gui`, a window that shows game cells with their combined meshes and previs, marks what the previs
hides wrongly, and builds new ones with [`pvb`](CLI.md). The terms tome, target and exterior cluster are defined in
[Previs.md](Previs.md).

![The whole window: a scrapyard in the Commonwealth on the left, the panel with the map of clusters on the right](gui/window.png)

- [Starting](#starting)
- [Game files](#game-files)
- [Looking at a cell](#looking-at-a-cell)
- [Building](#building)
- [Comparing](#comparing)
- [What the view tells](#what-the-view-tells)
- [Without a hand on it](#without-a-hand-on-it)

## Starting

A release has `pvb` and `pvb-gui` in one archive. Keep them in the same folder. From the source:

    cargo build --release -p previsibine-ffi -p pvb-gui
    dotnet build cli -c Release
    target/release/pvb-gui

It needs a GPU with Vulkan, and one with hardware ray queries to build. It looks for `pvb` beside itself, then for a release build
in this repository, then on the path. Another place is chosen under **Game files**.

## Game files

![The section Game files, with an install and its plugins.txt chosen](gui/game-files.png)

Choose an install, or any Data folder: the game's own, the output of the Creation Kit, or that of `pvb`. The
[load order](CLI.md#load-order) is that of a `plugins.txt` if one is chosen, else every plugin in the folder.

The installs listed are Steam's own and those of its non-Steam shortcuts, with the `plugins.txt` of the Proton prefix each runs in:
the one that `STEAM_COMPAT_DATA_PATH` or `WINEPREFIX` in the launch options names, else the one Steam made for it. The first is
opened when nothing was chosen before.

A mod manager that shows its mods only to the programs it starts, such as Mod Organizer 2, has to start `pvb-gui` too.

## Looking at a cell

Under **Cell**, choose an interior, or an exterior cluster of 3 x 3 cells on the map of a worldspace. Drag to look and fly with
WASD, Q and E. Shift is faster, the wheel sets the speed.

| Colour | Target |
|---|---|
| light grey | drawn |
| red | wrongly hidden: the previs culls it, but it has visible pixels |
| blue, with **Everything** shown | culled |
| tan | no target of this previs, such as what lies outside the cluster |
| yellow | selected |

A click selects a target and tells its reference, and why the previs draws it or not. In a combined mesh the reference named is
the one nearest to the click.

![A wrongly hidden target selected in AndrewStation01: its box in yellow, other wrongly hidden targets in red, and its card with the reason](gui/selected.png)

**Freeze culling here** (F) keeps what is drawn from where the camera is, to fly on and look at it from elsewhere.

**Go to** takes the form ID of a placed reference, opens its cell, and has it in view and selected. The ID is as xEdit shows it for
the same load order (`0001BAE5`, `FE00180C`), or with its plugin (`01BAE5:Fallout4.esm`). Without a `plugins.txt` the order may not
be the game's, so the second form is the safe one. The yellow box is that of the reference, also where it is only a part of a
combined mesh. One that is no target of the previs, such as an actor or a door, has a card that says so. What can move or change is
not drawn, so only its box is there.

## Building

![The section Build, with no output folder chosen yet](gui/build.png)

The section **Build** runs `pvb` on the files chosen under **Game files**.

1. Choose an **output folder**. One of its own is best, to be installed as a mod.
2. Choose what to build. **All** is everything that has combined meshes or previs. **This cell** is the interior or exterior cluster in view.
3. Press **Build**.

| Control | Argument of `pvb` | Meaning |
|---|---|---|
| Output folder | `--out` | Where the [files](CLI.md#output) go |
| Patch plugin | `--plugin` | File name of the patch, which has to be enabled where the files are installed |
| Only cells that do not work | `--only-broken` | Those that **Check** names, and the exterior clusters they are in |
| Build all of it again | `--rebuild` | Also what an earlier build left that [would come out the same](CLI.md#building-again) |
| Loose copies | `--loose-copies` | For [loose files of mods](CLI.md#loose-files-of-mods) that would win over those of the patch |
| Load order IDs | `--load-order-ids` | Previs of references that mods add, for [this load order alone](CLI.md#load-order-ids) |
| Settings | `--set` | A `name=value` on each line, by the names in [Settings.md](Settings.md) |

**Check** names the cells whose combined meshes or previs [do not work](CLI.md#broken-game-cells) and the plugins at fault, and builds
nothing. It reports a setting that is wrong too.

The other arguments of `pvb` are for the command line alone.

### While it builds

![The page of a build of a whole load order while it combines meshes, with two progress bars, Cancel and the output of pvb](gui/progress.png)

All game files are closed and the cell in view is dropped, so that the build has the memory of the GPU. In its place are the
progress and what `pvb` prints. All meshes are combined first, then the tomes are built, the largest first.

**Cancel** loses nothing that is finished, and neither does closing the window. **Go on**, or the same build at a later time,
[starts from there](CLI.md#a-build-that-does-not-end). What an earlier build left that still fits counts as done at once.

On Windows a file cannot be replaced while another program has it open, such as the game or a mod tool. The build then fails at its end and names the
file. Close that program and press **Go on**.

## Comparing

![The section Statistics with the counts of both sides, which are the same here](gui/compare.png)

**Compare with the result**, once a build is done, opens the cell again from where the camera was, with the output folder as a second side. Any other
folder is chosen under **View**, **Compare with**. It is laid over the Data folder as a mod would be: its plugins load last and its
files win. The statistics show both sides, and C switches the picture between them.

## What the view tells

- Culling is the game's visibility query, [emulated](Occlusion.md) on the processor. Pixels are counted on the GPU at the size
  of the view, in the same geometry, with see-through targets counted where nothing solid is before them.
- A wrongly hidden target of a few pixels may be an edge that the game's own picture would not show.
- One hidden because it is past its draw distance is dropped by a setting of the previs, not by a mistake in it.
- Where the query fails, the game draws nothing that previs handles. The view shows all targets then, in blue, and says why.
- Combined meshes and previs that were not made for each other are reported, not refused. Counts of such a pair mean little.
- Only the previs of the chosen cluster is loaded. Outside of the cluster the query fails.
- Distant terrain is not shown.

## Without a hand on it

`--cell`, `--cluster`, `--ref`, `--pose` and `--shot` open a place, write a picture of the window with the counts on the standard output, and end:

    pvb-gui --data "Fallout 4/Data" --cell ConcordMuseum01 --pose -1803.9,1059.2,528.9,90 --shot museum.png

`--help` lists every option. Poses are those of [`pvb-harness`](Testing.md#the-harness). To build without a window, use
[`pvb`](CLI.md).
