<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-viewer

Shows a game cell as its combined meshes and previs have it, and marks what the previs hides though it is in view. It reads
any Data folder: the game's own files, the output of the Creation Kit, or that of [`pvb`](../../cli/README.md).

    cargo build --release -p pvb-viewer
    target/release/pvb-viewer

It needs a GPU with Vulkan, and [`pvb`](../../docs/CLI.md#for-a-viewer) to read plugins. It looks for `pvb` beside itself,
then for a release build in this repository, then on the path. Another place is chosen under **Game files**.

## Use

1. Under **Game files**, choose an install, or any Data folder. The [load order](../../docs/CLI.md#load-order) is that of a `plugins.txt`
   if one is chosen, else every plugin in the folder.
2. Under **Cell**, choose an interior, or a cluster of 3 x 3 cells on the map of a worldspace.
3. Drag to look and fly with WASD, Q and E. Shift is faster, the wheel sets the speed.

The installs listed are Steam's own and those of its non-Steam shortcuts, with the `plugins.txt` of the Proton prefix each runs in:
the one that `STEAM_COMPAT_DATA_PATH` or `WINEPREFIX` in the launch options names, else the one Steam made for it. The first is opened when nothing
was chosen before. A mod manager that shows its mods only to the programs it starts has to start the viewer too.

| Colour | Target |
|---|---|
| light grey | drawn |
| red | wrongly hidden: the previs culls it, but it has visible pixels |
| blue, with **Everything** shown | culled |
| tan | no target of this previs, such as what lies outside the cluster |
| yellow | selected |

A click selects a target and tells its reference, and why the previs draws it or not. In a combined mesh the reference named is
the one nearest to the click. **Freeze culling here** (F) keeps what is drawn from where the camera is, to fly on and look at
it from elsewhere.

**Compare with** takes a second folder that is laid over the Data folder as a mod would be: its plugins load last and its files
win. The statistics show both sides, and C switches the picture between them.

## What it tells

- Culling is the game's visibility query, [emulated](../../docs/Occlusion.md) on the processor. Pixels are counted on the GPU at the size
  of the view, in the same geometry, with see-through targets counted where nothing solid is before them.
- A wrongly hidden target of a few pixels may be an edge that the game's own picture would not show.
- One hidden because it is past its draw distance is dropped by a setting of the previs, not by a mistake in it.
- Where the query fails, the game draws nothing that previs handles. The view shows all targets then, in blue, and says why.
- Combined meshes and previs that were not made for each other are reported, not refused. Counts of such a pair mean little.
- Only the previs of the chosen cluster is loaded. Outside of the cluster the query fails.
- Distant terrain is not shown.

## Without a hand on it

`--cell`, `--cluster`, `--pose` and `--shot` open a place, write a picture of the window with the counts on the standard output, and end:

    pvb-viewer --data "Fallout 4/Data" --cell ConcordMuseum01 --pose -1803.9,1059.2,528.9,90 --shot museum.png

`--help` lists every option. Poses are those of [`pvb-harness`](../pvb-harness/README.md).
