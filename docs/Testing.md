<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Testing

This document describes how the generator is tested: the cargo tests, the harness `pvb-harness` with its
emulated query and its pixel truth, and the checks of `uvd-dump`. For each it says what is measured and what
it cannot see. The terms tome, tile, cell, portal, target, cluster and locator are defined in
[Previs.md](Previs.md), and the game's query is described in [Occlusion.md](Occlusion.md).

## Cargo tests

    cargo test --workspace

Some tests need a GPU with Vulkan and ray queries and fail without one.

| Where | Covers |
|---|---|
| `previsibine/src` | Voxels, gaps, cracks, cells and portals on small made-up scenes; keys; combining and its reasons for leaving references out; shared geometry, index and collision files; clusters and draw ranges |
| `previsibine/tests/doorway.rs` | A wall is a cell boundary with its doorway as the only portal; cells over the cap split into tiles that still locate every cell; a closed door parts two rooms |
| `previsibine-ffi/src` | Errors, bad strings and panics come back as errors; an empty call gives an index |
| `uvd/src` | Bit packing, checksum, trees and run lists |
| `uvd/tests/encode.rs` | Tomes read back as they were written: one tile, two tiles, coarse blocks, face trees, gates, changed lists; bad input is refused |
| `uvd/tests/gates.rs` | Gates of shipped tomes survive being written again |
| `pvb-harness/src` | Archive reading, floors, hidden triangles, the emulated walk |

Three tests of `uvd` read shipped tomes. `UVD_SAMPLES` names their folder; without it a fixed folder below
the home directory is tried. **When the folder does not exist these tests pass without checking
anything.** With `UVD_WRITE_DIR` set, the rewritten tomes are kept there.

The cargo tests use made-up scenes. They do not show that a tome of a real place is right.

## The harness

`pvb-harness` runs the library on real game cells and measures the result.

    pvb-harness <command> ... <archive>...

### Inputs

| Input | Form |
|---|---|
| Game cells (`refs.tsv`) | Text dumps of a game cell's references, one file each, several joined by commas. The program that writes them, `bt probe cell-refs`, is not part of the repository |
| Archives | BA2 files or data folders, last on the command line. Later ones win, and loose folders win over archives |
| Tomes | One path, or several joined by commas: neighbouring exterior tomes loaded together |
| Poses | `x,y,z,heading[,pitch]` in degrees, joined by `;` where one argument holds several |

| Variable | Meaning |
|---|---|
| `PVB_CLUSTER=x,y` | The run is for the exterior cluster with that centre cell. Without it, it is for an interior |
| `PVB_CSG` | Shared geometry files for combined meshes that refer to them |
| `PVB_EXCLUDE` | Leaves out models whose path contains this text |
| `PVB_PROFILE=<file.svg>` | Writes a flame graph of the run |
| `PVB_HEAP=1` | Counts memory in use and its peak |

Settings are overridden as [Settings.md](Settings.md) describes.

### Building

| Command | Does |
|---|---|
| `build <refs> <base or derive> <out> <archive>...` | Builds one tome. `derive` works out the targets; a tome given as base lends its targets and bounds |
| `batch <jobs.tsv> <archive>...` | Builds many tomes in one process. Each line holds refs, output, and optionally cluster and more archives, separated by tabs |
| `precombine`, `precombine-batch` | Builds combined meshes, by a given list of keys or by the generator's own |
| `job <refs> <plugin> <out folder> <archive>...` | One library run as the [C API](C-API.md) does it: meshes, tomes and index. `:read` after a file marks a cell that is only read |

`PVB_JOBS` limits how many jobs of a batch run at once, and `PVB_WAVE` how many share their loaded models.
A job that fails is reported and the others go on.

### Emulated query: previs

    pvb-harness previs <tome[,...]> <pose>...

Runs the game's visibility query in software: four jobs, one for each quarter of the screen, each walking
from the camera's cell through the portals with a 64x64 coverage buffer and limited working memory. For
each pose it prints whether the query failed, how many targets are drawn and culled, and what the walk did.

| Variable | Default | Meaning |
|---|---|---|
| `PVB_HFOV` | 80 | Horizontal field of view in degrees, for a 16:9 view |
| `PVB_FAR` | 353840 | Far plane |
| `PVB_THRESHOLD` | 768 | Distance threshold of coarse blocks |
| `PVB_GROWTH` | 0 | Camera growth on each axis |
| `PVB_GATES` | `open` | `open`, `closed`, or a file with the form ids of open doors |
| `PVB_PREVIS_IDS` | | Prints the ids of the targets drawn |
| `PVB_PREVIS_LIST` | | Prints the targets culled |
| `PVB_PREVIS_WHY` | | Prints why each job left out the targets named |
| `PVB_PREVIS_CELLS` | | Prints the cells tested and what each shows |
| `PVB_PREVIS_DEPTH` | | Folder to write the depth buffer to |

A failed query is one with no cell at the camera or with its working memory used up.

**Measures:** which targets a tome makes the game draw, and how much work the walk is.
**Cannot see:** whether a culled target is visible, or how long the game takes for a frame.

### Pixel truth: pixels

    pvb-harness pixels <refs> <tome> <poses> <archive>...

Renders the geometry the game draws at each pose, with no culling, into a picture where each pixel holds
the target nearest to the camera. It prints for each pose the targets that have pixels, and those tied for
depth with the nearest. The tome only supplies the target list. The command fails when more than 5% of the
targets lie nearer to another box of the tome, because the tome and the meshes then do not belong together.

| Variable | Default | Meaning |
|---|---|---|
| `PVB_PIXEL_RES` | 1920x1080 | Size of the picture |
| `PVB_PIXEL_COUNTS=1` | off | Pixels of each target, not only which |
| `PVB_PIXEL_UNMATCHED` | 0 | See below |
| `PVB_PIXEL_PLACED` | 0 | See below |
| `PVB_PIXEL_MISSING=1` | off | Reports combined instances that match no source shape |
| `PVB_PIXEL_MATCH` | 8 | Most units a source shape's box may differ from an instance's to count as its own |
| `PVB_PIXEL_WHOLE=1` | off | Keeps the geometry of targets past the cluster |
| `PVB_PIXEL_TEX` | 1024 | Widest texture level used for alpha tests |
| `PVB_PIXEL_ALPHA=opaque` | off | Draws alpha tested shapes as solid |
| `PVB_PIXEL_THROUGH=0` | on | Targets seen only through see-through shapes do not count |
| `PVB_PIXEL_FRONT` | `ccw` | Winding of front faces: `ccw`, `cw`, or `none` for both |
| `PVB_PIXEL_TIE` | 0.1 | How near in depth two surfaces are tied |
| `PVB_PIXEL_DUMP` | | Folder to write the pictures to |

Geometry that is missing from the picture leaves a hole through which targets behind it count as visible.
A query that rightly culls those targets is then scored as wrong. Two variables add such geometry, drawn as
belonging to no target:

| Variable | Value | Adds |
|---|---|---|
| `PVB_PIXEL_UNMATCHED` | 1 | Source shapes of references with a combined instance that matches none of them |
| | 2 | Also static collections with no matching shape at all where such an instance is |
| `PVB_PIXEL_PLACED` | 1 | Doors that lead to another place |
| | 2 | Every door, shut |
| | 3 | Also statics, collections, furniture, containers, activators, movable statics and terminals that are not disabled |
| | 4 | As 3, without doors that lead nowhere else |

A score needs `PVB_PIXEL_UNMATCHED`, as unmatched shapes are walls and floors the game does draw. An
interior also needs `PVB_PIXEL_PLACED` of at least 1, because a door to another place never opens and hides
the void behind it. The higher values answer what a player would see with movable things in their places.
Those things can be moved or disabled in the game, so a tome does not count on them.

**Measures:** which targets are visible at a pose, by pixels.
**Cannot see:** actors, effects, loose objects, distant terrain, or anything else that is not in the refs.

### Scoring a pose

A target is *wrongly hidden* at a pose when it has pixels in the picture and the emulated query does not
draw it. The score of a pose is the number of pixels of its wrongly hidden targets. **A pose is bad when
the score is over 2,000 pixels.** This threshold is a convention: `pixels` with `PVB_PIXEL_COUNTS=1` and
`previs` with `PVB_PREVIS_IDS=1` print what is needed, and no command combines them.

Two scores compare only when they use the same resolution, field of view, and values of the two variables
above. A score says nothing about needless draws; the count of targets drawn does.

### Standing test: footing

    pvb-harness footing <refs> <navmesh or -> <points> <archive>...

Tells whether a player could have their eyes at a point. A tome need not be right inside a wall, so a
bad pose at a place nobody can reach is no fault. `points` holds a line `x,y,z` for each point. The navmesh file
has nine numbers on a line for each triangle; `-` is for none.

Solid here means the opaque shapes of statics, collections, furniture, containers, activators, movable
statics, terminals and doors to other places, and the terrain. The command prints these columns:

| Column | Meaning |
|---|---|
| 1 | The point |
| 2, 3 | Its height over the navmesh below it, within 400 units, and how far beside the navmesh it is, at most 24 |
| 4 | Height of the first solid surface under the point over that navmesh |
| 5, 6 | How far below the point that surface is, and whether it faces `up` or `down` |
| 7 | Room overhead |
| 8 | Least room about a body: 16 directions at 44, 70 and 96 units over the floor and at the eye |
| 9 | Least room from the eye in any direction |
| 10, 11 | Of 256 lines from the eye, those that meet the back of a surface first and those that meet nothing |

Outdoors four more follow:

| Column | Meaning |
|---|---|
| 12 | What the point stands on: `land` or `solid` |
| 13 | Of 8 places 16 units aside, how many have footing within 40 units of the same height |
| 14 | Steepest rise between two opposite places |
| 15 | Height of the eye over the terrain |

The command prints measures and passes no verdict. A point fit to stand at has a floor under it that faces
up, room overhead and about the body, and few lines that meet backs or nothing.

**Cannot see:** whether a player can get to the point. `linked` answers a part of that: it groups standing
positions that have clear straight ways between them, and tells the group each point belongs to.

### Finding out why

| Command | Tells |
|---|---|
| `trace` | For targets on screen that the query leaves out: whether no cell on the way lists them, the walk stops before, or the coverage buffer hides them |
| `losses`, `follow` | Where rays to such targets are stopped, in a tome that is built again with the same settings. `follow` takes the same rays through another tome |
| `depth` | View rays that reach past the depth the query wrote. The game hides what no tome lists there, such as actors and loose objects |
| `reach` | Cells walked that no view ray gets to, and the targets only they draw |
| `walk` | The cells walked at a pose, how the walk got there, and what each draws |
| `in-front`, `unseen` | What covers the targets drawn that show no pixel |
| `visible`, `why`, `blockers`, `attribute` | Visibility by rays instead of pixels, and what stands in the way |
| `farthest` | How far off targets are seen, for the interior draw limit |

`trace` reads voxels a build wrote with `PVB_FINE_DUMP=<file>` when `PVB_TRACE_VOXELS` names them.

### Looking at tomes and meshes

| Command | Tells |
|---|---|
| `portals`, `lists` | Portals of each cell; cells and their target lists |
| `cells`, `boxes`, `refboxes`, `targets` | A tome's cells and target boxes against the geometry and the generator's own |
| `anatomy`, `labels`, `detail`, `transit` | Size and shape of cells, where they are cut, and ways through them no line of sight takes |
| `joined` | Why a tome with joined cells draws more than the one it was joined from |
| `keys`, `select`, `cdx` | The generator's keys, choice of references and index rows against those of existing records and files |
| `members`, `clusters`, `whose`, `xforms`, `pcmb`, `pcounts`, `pobjects`, `nifshapes` | Contents of combined meshes and models |
| `below-ground`, `never-seen`, `buried` | Combined triangles under the terrain, or that nobody can see |
| `inside`, `outlook` | What lines from a point meet: backs or nothing, or how many run free |

### Changing tomes

`relist`, `our-lists`, `list-rule`, `list-pairs`, `list-coarse`, `list-above`, `list-vox`, `slabs`,
`reencode` and `splice` write or compare tomes with changed lists, cells or sections. They serve to tell
which part of a tome causes an effect. In a batch, `PVB_INT_RETARGET=<vis folders>` keeps the cells of an
interior's tome found in those folders and makes its targets and lists anew.

## uvd-dump

    uvd-dump [-v] <tome or @list>...
    uvd-dump --lint <tome>...
    uvd-dump --graph <tome>...
    uvd-dump --at x,y,z <tome>...

`@list` names a file with one path on each line. `-v` prints more of each block.

Without an option, it prints the structure of each tome and checks it. It exits with an error when any of
these fails:

- the checksum;
- writing the sections back gives the same file;
- the target array, tile tree, blocks, face trees and target runs can be read;
- the box of each block is the region of its tile;
- the points checked are located in the cells they should be.

`--lint` reports the largest counts and sizes found, and faults in the cells of one-tile tomes: empty boxes,
faces off their cell's side or outside it, a neighbour that is the cell itself or does not exist, and
faces without a counterpart. `--graph` prints how cells are linked, and `--at` the cells at a point.

**Measures:** that a file is well formed.
**Cannot see:** whether it fits the place it is for.

## Measuring in the game

Tools that launch the game, take pictures or measure frame times are not part of the repository. What the
harness reports about visibility is an emulation, and frame time cannot be told from it.

## Unknown

- Whether the emulated query draws the same targets as the game in every case is unconfirmed.
- The limits by which the columns of `footing` count as a place to stand are not defined in the repository.
- Whether exteriors need `PVB_PIXEL_PLACED` for a fair score is unconfirmed.
