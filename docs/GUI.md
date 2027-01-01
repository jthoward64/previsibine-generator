<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# GUI

`pvb-gui` shows game cells with their combined meshes and previs, marks what the previs wrongly hides, and builds new meshes and
previs with [`pvb`](CLI.md). The terms tome, target and exterior cluster are defined in [Previs.md](Previs.md).

![The whole window: a scrapyard in the Commonwealth on the left, the panel with the map of clusters on the right](gui/window.png)

- [GUI](#gui)
  - [Starting](#starting)
  - [Game files](#game-files)
  - [Looking at a cell](#looking-at-a-cell)
  - [Building](#building)
    - [While it builds](#while-it-builds)
  - [Comparing](#comparing)
  - [Reading the view](#reading-the-view)
  - [From the command line](#from-the-command-line)

## Starting

A release has `pvb` and `pvb-gui` in one archive. Keep them in the same folder. From the source:

    cargo build --release -p previsibine-ffi -p pvb-gui
    dotnet build cli -c Release
    target/release/pvb-gui

It needs a GPU with Vulkan. To build, the GPU also needs hardware ray queries. It looks for `pvb` beside itself, then for a
release build in this repository, then on the path. To use another `pvb`, choose it under **Game files**.

## Game files

![The section Game files, with an install and its plugins.txt chosen](gui/game-files.png)

Choose an install, or the game's Data folder. To look at a previsibine patch mod or Creation Kit/`pvb` output,
[compare](#comparing) with its folder. The [load order](CLI.md#load-order) is that of a `plugins.txt` if one is chosen,
else every plugin in the folder.

The list has the installs of Steam and of its non-Steam shortcuts, each with its `plugins.txt`, on Linux that of the
Proton prefix it runs in. For a shortcut that is the prefix that `STEAM_COMPAT_DATA_PATH` or `WINEPREFIX` in the launch
options names, or else the one Steam made. If you have not chosen an install before, the first one is opened. Choosing
the Data folder of a listed install by hand takes its `plugins.txt` too.

The list also has the Fallout 4 profiles of [Mod Organizer 2](CLI.md#mod-organizer-2), as `MO2: <instance>, <profile>`. `pvb-gui`
reads their mods itself, so Mod Organizer 2 need not start it. It finds the instances in `AppData/Local/ModOrganizer`, on Linux in
the Proton prefixes of Steam, and those that Steam has a shortcut to. For any other, such as a portable one, choose its
`ModOrganizer.ini`. It then stays in the list. To use a build, choose a new folder in the `mods` folder of the instance as the
output folder, and enable it in Mod Organizer 2.

Other mod managers that show their mods only to programs they start have to start `pvb-gui` too.

## Looking at a cell

Under **Cell**, choose an interior, or an exterior cluster of 3 x 3 cells on the map of a worldspace. Drag or use the arrow
keys to look, and fly with WASD, Q and E. Hold Shift to fly faster, and set the flying speed with the mouse wheel.

| Colour | Target |
|---|---|
| light grey | drawn and visible |
| dark grey | drawn but not visible |
| red | wrongly hidden: the previs culls it, but it has visible pixels |
| blue, with **Everything** shown | culled |
| tan | no target of this previs, such as what lies outside the cluster |
| yellow | selected |

Click a target to select it. Its card names its reference and says why the previs draws it or not. In a combined mesh, that is
the reference nearest to the click.

![A wrongly hidden target selected in AndrewStation01: its box in yellow, other wrongly hidden targets in red, and its card with the reason](gui/selected.png)

**Freeze culling here** (F) keeps drawing what the previs shows from the camera's current place, so that you can fly on and look at
it from elsewhere.

**Previs cells**, under **View**, shows the way the previs takes from the camera:

| Colour | Previs cell |
|---|---|
| green | the one the camera is in, with its portals as panes |
| blue | those one portal on that the previs gets to in this view |
| orange | the way to the selected target through the fewest portals, also behind walls |
| red | those that list the selected target, if the previs gets to none of them |

With culling frozen, it stays that of the frozen camera.

**Boxes on hovered and wrongly hidden** draws a white box around the target under the mouse and red ones around those wrongly hidden,
also behind walls. The selected target always has its yellow box.

**Go to** takes the form ID of a placed reference, opens its cell, turns the view to it and selects it. Give the ID as xEdit shows
it for the same load order (`0001BAE5`, `FE00180C`), or with its plugin (`01BAE5:Fallout4.esm`). Without a `plugins.txt` the load
order may differ from the game's, so use the second form then. The yellow box is that of the reference, even if it is only a part of
a combined mesh. If the reference is no target of the previs, such as an actor or a door, its card says so. Actors and loose
objects are not drawn: you see only their box.

**Things previs does not handle**, under **View**, are furniture and whatever a quest can switch off, such as the ground
of Diamond City. They are drawn in tan and hide what is behind them. Some may be switched off in the game. Without them, what they
hide can count as wrongly hidden.

**Hide fog, light beams and glows** is on at first, as they cover what is behind them and take its clicks. Glass stays. They still
count in the statistics, so a wrongly hidden one is listed but not seen until this is off.

**Sun**, under **View**, lights an exterior from the direction and height you set, with the shadows of what is within two game cells.
**Shadows as in game** draws them from what the game's own shadow passes draw: the stand-ins that a build makes for shadows only are
in, and shapes whose material casts none are out, as are combined shapes that lack vertex attributes the game's shaders ask for. A
line under the switch counts those. Switching this on loads the cell again. **Everything casts** takes all that is drawn instead. Neither
knows how far away the game stops drawing something into its shadows, and what the previs hides casts its shadow all the same.

## Building

![The section Build, with no output folder chosen yet](gui/build.png)

The section **Build** runs `pvb` on the files chosen under **Game files**.

1. Choose an **output folder**. Use a separate one, so that you can install it as a mod.
2. Choose what to build. **All** is everything that has combined meshes or previs. **Interiors** and **Exteriors** build
   one kind only. **This cell** is the interior or exterior cluster in view.
3. Press **Build**.

| Control | Argument of `pvb` | Meaning |
|---|---|---|
| Output folder | `--out` | Where the [files](CLI.md#output) go |
| Patch plugin | `--plugin` | File name of the patch, which must be enabled where the files are installed |
| Cells of every active plugin | `--only-plugin` | Builds only the cells that the plugins chosen in this list have a record of, and the exterior clusters they are in. Dimmed plugins are not active: those you choose [are loaded for the build](CLI.md#load-order), so enable them in the game too |
| Only cells that do not work | `--only-broken` | Builds the cells that **Check** names, and the exterior clusters they are in |
| Also cells that have none yet | `--new` | Also builds the cells that no plugin gives combined meshes or previs |
| Also previs of the clusters around | `--around` | Also builds previs for the clusters next to those built, which can otherwise [hide parts of them](CLI.md#building-a-part). Only for exteriors built in part |
| Build all of it again | `--rebuild` | Also builds what an earlier build left that [would come out the same](CLI.md#building-again) |
| Loose copies | `--loose-copies` | Also writes loose copies, for where [loose files of mods](CLI.md#loose-files-of-mods) would win over those of the patch |
| Load order IDs | `--load-order-ids` | Makes previs of references that mods add work, for [this load order alone](CLI.md#load-order-ids) |
| Build PS4 files (alpha) | `--ps4` | Also writes [an archive for the PS4](CLI.md#playstation-4) |
| Settings | `--set` | A `name=value` on each line, by the names in [Settings.md](Settings.md) |

**Check** names the cells whose combined meshes or previs [do not work](CLI.md#broken-game-cells) and the plugins at fault, and builds
nothing. It also reports wrong settings.

The other arguments of `pvb` are available only on the command line.

### While it builds

![The page of a build of a whole load order while it combines meshes, with two progress bars, Cancel and the output of pvb](gui/progress.png)

`pvb-gui` closes all game files and drops the cell in view, which frees GPU memory for the build. In place of the cell it shows
the progress and what `pvb` prints. `pvb` combines all meshes first and then builds the tomes, the largest first.

If you press **Cancel** or close the window, each finished tome is kept, and the combined meshes once all of a patch are
finished. **Go on**, or the same build at a later time, [continues from there](CLI.md#a-build-that-does-not-end). Files
of an earlier build that still fit count as done at once.

On Windows a file cannot be replaced while another program, such as the game or a mod tool, has it open. The build then fails at
its end and names the file. Close that program and press **Go on**.

## Comparing

![The section Statistics with the counts of both sides, which are the same here](gui/compare.png)

When a build is done, **Compare with the result** opens the cell again from where the camera was, with the output folder as a
second side. To compare with any other folder, choose it under **View**, **Compare with**. The folder is laid over the Data folder
as a mod would be: its plugins load last and its files win. The statistics show both sides, and C switches the picture between them.

## Reading the view

- Culling is the game's visibility query, [emulated](Occlusion.md) on the processor. Pixels are counted on the GPU at the size
  of the view, in the same geometry. A see-through target counts where nothing solid is in front of it.
- A wrongly hidden target of a few pixels may be an edge that the game's own picture would not show.
- A target that is hidden because it is past its draw distance is not a mistake: a setting of the previs sets that distance.
- Where the query fails, the game draws nothing that previs handles. The view then shows all targets, in blue, and says why.
- If the combined meshes and the previs were not made for each other, the view says so and still shows them. The counts then mean
  little.
- How finely the query walks the previs depends on the regions of the cell the camera is in, as it does in the game.
- The game asks the previs of a cluster together with that of the clusters around it, and so does the view. A target that
  reaches into the next cluster may be drawn by the previs of that one alone. If previs of a cluster around is missing, the
  view says so.
- One game cell around the cluster is shown too, all in tan: the view does not say whether the previs draws what lies
  there. To see that, choose the cluster next to it.
- The game also hides what no previs lists, where the [depth](Occlusion.md#depth) the query leaves covers it. The view never
  says so. It shows furniture and what a quest can switch off in tan, and containers, lamps, items, actors and distant terrain not at
  all. When such a thing is missing in the game, `pvb-harness` [`depth`](Testing.md#finding-out-why) finds where the depth is
  too near.

## From the command line

`--cell`, `--cluster` and `--ref` open a place, and `--pose` puts the camera somewhere in it. `--shot` writes a picture of the
view alone, without the panel, prints the counts on the standard output, and ends the program:

    pvb-gui --data "Fallout 4/Data" --cell ConcordMuseum01 --pose -1803.9,1059.2,528.9,90 --shot museum.png

`--poses` names a file with a pose on each line. With `--shot` the place is loaded once and each pose gets its own
picture and counts, in the order of the file: `museum.1.png`, `museum.2.png` and so on.

`--help` lists every option. Poses have the form that [`pvb-harness`](Testing.md#the-harness) takes. To build without a window, use
[`pvb`](CLI.md).
