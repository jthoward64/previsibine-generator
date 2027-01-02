<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Testing

The generator is tested with cargo tests, with the harness `pvb-harness`, which emulates the game's visibility
query and compares it with a rendered picture, and with the checks of `uvd-dump`. For each, this document says what
it measures and what it cannot see. The terms tome, tile, cell, portal, target, exterior cluster and locator are defined
in [Previs.md](Previs.md), and the game's query is described in [Occlusion.md](Occlusion.md).

## Cargo tests

    cargo test --workspace

Some tests need a GPU with Vulkan and ray queries and fail without one. `RUSTFLAGS="--cfg pvb_no_gpu"` leaves those out, as CI
does.

| Where                              | Covers                                                                                                                                                                                                                                                                                         |
| ---------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `previsibine/src`                  | Voxels, gaps, cracks, cells and portals on small made-up scenes; keys; combining and its reasons for leaving references out; shared geometry, index and collision files; collision for the PS4; exterior clusters and draw limits; options by name; tomes kept and built again by what changed |
| `previsibine/tests/doorway.rs`     | A wall is a cell boundary with its doorway as the only portal; cells over the cap split into tiles that still locate every cell; a closed door parts two rooms                                                                                                                                 |
| `previsibine-ffi/src`              | Errors, bad strings and panics come back as errors; settings are listed and taken, and wrong ones refused; an empty call gives an index                                                                                                                                                        |
| `previsibine-ffi/tests/threads.rs` | The thread pool has as many threads as asked, and each calls `begin` first                                                                                                                                                                                                                     |
| `uvd/src`                          | Bit packing, checksum, records, trees, compacted locators and run lists                                                                                                                                                                                                                        |
| `uvd/tests/encode.rs`              | Tomes read back as they were written: one tile, two tiles, coarse blocks, face trees, gates, changed lists; bad input is refused                                                                                                                                                               |
| `uvd/tests/gates.rs`               | Gates of shipped tomes survive being written again                                                                                                                                                                                                                                             |
| `pvb-harness/src`                  | Floors, hidden triangles, naming of a stalled run                                                                                                                                                                                                                                              |
| `pvb-scene/src`                    | Path hashes of archives, the graph of a walk, combined references that moved since                                                                                                                                                                                                             |
| `pvb-gui/src`                      | Flying by mouse and keys, finding installs through Steam, arguments and progress of a build, stopping a build. Eight tests that need the game are [run by hand](../crates/pvb-gui/README.md#tests)                                                                                             |

`dotnet run tests/OutputFolder.cs` tests that `pvb` keeps a build whose files cannot be put in place, and what goes
in the archive for the PS4, `dotnet run tests/Workshops.cs` what a workshop can scrap, `dotnet run tests/LinkedReferences.cs`
which linked references `pvb` combines, `dotnet run tests/Regions.cs` how regions set the occlusion threshold of a cell,
`dotnet run tests/Neighbours.cs` what a build does about the clusters around it, `dotnet run tests/LoadOrder.cs` which plugins
are loaded, and `dotnet run tests/Mo2.cs` what is read of an instance of Mod Organizer 2. The rest of the program `pvb` in `cli/` has no tests.

Three tests of `uvd` read shipped tomes. `UVD_SAMPLES` names their folder; without it a fixed folder below
the home directory is tried. **When the folder does not exist these tests pass without checking
anything.** With `UVD_WRITE_DIR` set, the rewritten tomes are kept there.

One test of `previsibine` reads collision the Creation Kit wrote for pointers of 8 and of 4 bytes, from the folders `pc`
and `stock` of each folder that `HAVOK_SAMPLES` lists. It too passes without checking anything when there are none.

Apart from these files of the game and the Creation Kit, the cargo tests use made-up scenes. They do not show that a tome of a real place is right.

## The harness

`pvb-harness` runs the library on real game cells and measures the result.

    pvb-harness <command> ... <archive>...

Without a valid command, it prints its usage. The usage leaves out `inside`, `lists`, `unseen`,
`farthest`, `extract` and the `list-` commands other than `list-rule`.

### Inputs

| Input                   | Form                                                                                                                                                               |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Game cells (`refs.tsv`) | Text dumps of a game cell's references, one file each, several joined by commas. The program that writes them, `bt probe cell-refs`, is not part of the repository |
| Archives                | BA2 files or data folders, last on the command line. Later ones win, and loose folders win over archives                                                           |
| Tomes                   | One path, or several joined by commas: neighbouring exterior tomes loaded together                                                                                 |
| Poses                   | `x,y,z,heading[,pitch]` in degrees, joined by `;` where one argument holds several                                                                                 |

| Variable                 | Meaning                                                                                                                                                  |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `PVB_CLUSTER=x,y`        | The run is for the exterior cluster with that centre cell. Without it, it is for an interior. `batch` takes this from each line and `job` from the dumps |
| `PVB_CSG`                | Shared geometry files, joined by commas, for combined meshes that refer to them                                                                          |
| `PVB_EXCLUDE`            | `build` and `batch` leave out models whose path contains this text                                                                                       |
| `PVB_PROFILE=<file.svg>` | Writes a flame graph of the run and prints its busiest functions                                                                                         |
| `PVB_HEAP=1`             | Counts memory in use and its peak                                                                                                                        |

Settings are overridden as [Settings.md](Settings.md) describes, in `job` as in the other commands that build.

### Building

| Command                                            | Does                                                                                                                                                                                  |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `build <refs> <base or derive> <out> <archive>...` | Builds one tome. `derive` works out the targets; a tome given as base lends its targets and bounds                                                                                    |
| `batch <jobs.tsv> <archive>...`                    | Builds many tomes in one process. Each line holds refs, output, and optionally the centre of an exterior cluster (`x,y`, or `-` for an interior) and more archives, separated by tabs |
| `precombine`, `precombine-batch`                   | Builds combined meshes, by a given list of keys or by the generator's own                                                                                                             |
| `job <refs> <plugin> <out folder> <archive>...`    | One library run as the [C API](C-API.md) does it, with the settings of the environment: meshes, tomes and index. `:read` after a file marks a cell that is only read                  |

`PVB_JOBS` limits how many jobs of a batch, or tomes of a `job`, run at once. `PVB_WAVE` limits for how many of them models are
loaded at a time. When a job fails, the harness reports it and the others go on.

### Emulated query: previs

    pvb-harness previs <tome[,...]> <pose>...

Runs the game's visibility query in software. The query has four jobs, one for each quarter of the screen. Each
walks from the camera's cell through the portals with a 64x64 coverage buffer and limited working memory. For
each pose the command prints whether the query failed, how many targets are drawn and culled, and what the walk
did. With several tomes, the targets counted are those of the first.

| Variable           | Default | Meaning                                                                                      |
| ------------------ | ------- | -------------------------------------------------------------------------------------------- |
| `PVB_HFOV`         | 80      | Horizontal field of view in degrees. The game keeps the height: 80 at 16:9 are 97 at 21:9    |
| `PVB_SHAPE`        | 0.5625  | Height of the view over its width                                                            |
| `PVB_FAR`          | 353840  | Far plane                                                                                    |
| `PVB_THRESHOLD`    | 768     | Distance threshold of coarse blocks                                                          |
| `PVB_GROWTH`       | 0       | Camera growth on each axis                                                                   |
| `PVB_GATES`        | `open`  | `open`, `closed`, or a file with the form ids of open doors                                  |
| `PVB_PREVIS_IDS`   |         | Prints the ids of the targets drawn                                                          |
| `PVB_PREVIS_LIST`  |         | Prints the targets culled, by their index in the tome                                        |
| `PVB_PREVIS_WHY`   |         | Prints what each job made of the targets named, by index or as `x<hex id>`, joined by commas |
| `PVB_PREVIS_CELLS` |         | Prints the cells tested and what each shows                                                  |
| `PVB_PREVIS_DEPTH` |         | Folder to write the depth buffer to                                                          |

A query fails when there is no cell at the camera, or when a job evicts more finished cells in one tile
than its budget allows. In that case no target counts as drawn.

**Measures:** which targets a tome makes the game draw, and how much work the walk is.
**Cannot see:** whether a culled target is visible, or how long the game takes for a frame.

### Pixel truth: pixels

    pvb-harness pixels <refs> <tome[,...]> <poses> <archive>...

Renders the combined shapes, the physics references, the other statics that occlude and the terrain at
each pose, with no culling, into a picture where each pixel holds the target nearest to the camera, from
the view's near distance on, as the game clips what is nearer. For
each pose it prints the targets that have pixels, by their index in the tome, and those tied for depth
with the nearest. See-through shapes of targets write no depth. Each of their fragments with nothing
solid in front counts as a pixel of their target. The tome only supplies the target list.

An exterior tome lists what is in its cluster or reaches over 32 units into it, and only the geometry inside the cluster and 32 units
around it counts as a target's. The rest hides what is behind it but belongs to no target. With several
tomes, joined by commas, all that any of them lists counts, wherever it is. Give it the tome of the cluster and of the eight around it,
as the game holds them. The first line then has the ids that the indices stand for.

The command fails when the tome and the meshes do not belong together. It takes this to be so when more than 5%
of the targets matched with the tome are 2 units or more off their own box and nearer to another.

| Variable                 | Default   | Meaning                                                                           |
| ------------------------ | --------- | --------------------------------------------------------------------------------- |
| `PVB_PIXEL_RES`          | 1920x1080 | Size of the picture                                                               |
| `PVB_PIXEL_COUNTS=1`     | off       | Pixels of each target, not only which                                             |
| `PVB_PIXEL_PLACED`       | 0         | See below                                                                         |
| `PVB_PIXEL_MISSING=1`    | off       | Reports combined instances drawn as their file holds them: those no source shape matches (`gone`), and those whose shape lies elsewhere (`stray`), with the distance and the reference |
| `PVB_PIXEL_MATCH`        | 8         | Most units a source shape's box may differ from an instance's to count as its own. An instance whose shape is further off, or that matches none, is drawn from the combined mesh, as part of its target |
| `PVB_PIXEL_OWN=1`        | off       | Draws combined meshes as their files hold them, without matching them to source shapes |
| `PVB_PIXEL_WHOLE=1`      | off       | Keeps the geometry of targets past the exterior cluster                           |
| `PVB_PIXEL_TEX`          | 1024      | Widest texture level used for alpha tests                                         |
| `PVB_PIXEL_ALPHA=opaque` | off       | Draws alpha tested shapes as solid                                                |
| `PVB_PIXEL_THROUGH=0`    | on        | See-through shapes of targets are left out and never count                        |
| `PVB_PIXEL_SOLID`        |           | Targets whose see-through shapes are drawn as solid, as hex ids joined by commas. `trace` and `why` follow only solid pixels |
| `PVB_PIXEL_SURFACE=1`    | off       | Matches instances to source shapes by where their surface lies too. A wall and the decal copied from it each get an instance |
| `PVB_PIXEL_TWINS`        | 0         | With `PVB_PIXEL_SURFACE`, units within which a shape is a copy of another. At 0 only exact copies are, and a wall whose decal is a rounding error off is not drawn |
| `PVB_PIXEL_FRONT`        | `ccw`     | Winding of front faces: `ccw`, `cw`, or `none` for both                           |
| `PVB_PIXEL_TIE`          | 0.1       | Units of distance from the eye within which two surfaces are tied                 |
| `PVB_PIXEL_DUMP`         |           | Folder to write the pictures to                                                   |

Geometry that is missing from the picture leaves a hole through which targets behind it count as visible.
A query that rightly culls those targets is then scored as wrong. `PVB_PIXEL_PLACED` adds such geometry, drawn as
belonging to no target:

| Value | Adds                                                                                                                 |
| ----- | -------------------------------------------------------------------------------------------------------------------- |
| 1     | Doors that lead to another place                                                                                     |
| 2     | Every door, shut                                                                                                     |
| 3     | Also statics, collections, furniture, containers, activators, movable statics and terminals that are not disabled    |
| 4     | As 3, without doors that lead nowhere else                                                                           |

It is off by default, so set it if a score is to count this geometry. Of what it adds, the generator takes only
statics and static collections that cannot move or disappear as occluders.

**Measures:** which targets are visible at a pose, by pixels. **Cannot see:** actors, loose objects,
distant terrain, or anything else that is not in the refs. Nor how faint a see-through surface is: a card of mist
that fades out counts with all of its area.

### What no tome lists: loose

    pvb-harness loose <refs>[,...] <tome[,...]> <poses> <archive>...

The game tests what no tome lists against the depth that the query leaves, see [Occlusion.md](Occlusion.md#depth). This command
draws the picture of `pixels` with every reference in it that is neither combined nor in the lists of its cell, and counts what
is seen of each of their shapes. It then runs the query and applies the game's test to these shapes.

It prints a line for each pose: `ok` or `FAIL` for the query, the shapes seen, their solid and their see-through pixels, and the
same three for those the depth hides. Then follows each hidden shape as `id:solid:see-through:near:depth`. The last two are
distances along the view, of the near corner of its box and of the farthest depth in the squares it covers. The last column is how
many of these shapes the game draws, seen or not. Where a pose loses over
2,000 pixels, the query runs twice more from a hair aside, and the least loss counts.

The variables of `pixels` apply, and `PVB_HFOV`, `PVB_SHAPE` and `PVB_THRESHOLD` as for `previs`. The picture has the shape of
`PVB_PIXEL_RES`, so set `PVB_SHAPE` to its height over its width.

It assumes that the box of a shape is the cube around the bounding sphere in its file. A shape with a skin has none there, so the
command takes a sphere around its vertices, which may differ from the game's. Doors are shut in the picture and open for the query.

**Measures:** which doors, furniture, containers, lamps and items the game would leave out of a view though they are seen.
**Cannot see:** actors, particles, distant terrain, or what a script or a quest moves or switches.

### Shadows of the sun: shadows

    pvb-harness shadows <refs>[,...] <archive>...

Compares what stops the sun's light in the combined meshes with what stops it in the references they stand for, alpha
tests and shapes made for shadows only included. For each place of the sun it draws both from there, a texel a
unit, and counts the texels where one side stops the light over 8 units before the other: `lost` where the
references do and the meshes do not, `added` the other way about. A texel counts only when its eight neighbours are
of the same kind, so edges that lie a little off do not. It then names what the most texels are of, and about where. References that are not combined, and
the terrain, are drawn on both sides.

It also lists the shapes whose vertices lack an attribute that their shader declares: position, UV, normal and tangent,
and colour where the shader has the flag for it. The game draws no shadow of such shapes.

It exits with an error when a shape lacks an attribute, or when more than 0.5% of what the references stop is lost or
added. With several dumps, as of a cluster and the cells around it, it takes them all. `PVB_CSG` names the
`.csg` files.

| Variable           | Default                             | Meaning                                                                  |
| ------------------ | ----------------------------------- | ------------------------------------------------------------------------ |
| `PVB_SUNS`         | `90,20;107,45;180,60;250,45;270,20` | Places of the sun: degrees clockwise from north and over the horizon      |
| `PVB_SHADOW_UNITS` | 1                                   | Units to a texel                                                         |
| `PVB_SHADOW_APART` | 8                                   | Units along the light that both sides may differ by                      |
| `PVB_SHADOW_LIMIT` | 0.5                                 | Percent lost or added from which on it fails                             |
| `PVB_SHADOW_LIST`  | 10                                  | Shapes named for each result                                             |
| `PVB_SHADOW_RULES` | `game`                              | `files` leaves out the two rules below                                   |

Two rules come from pictures of the game, not from the files, and are applied to the combined meshes: a
shape that lacks an attribute casts nothing, and a shape for shadows only casts as if it had no alpha test. A fault
in how the game draws a kind of shape that no one has seen yet is not found.

**Measures:** whether the geometry that casts shadows is the same.
**Cannot see:** the shadows of lamps, whether previs or the game's own culling leaves a caster out, or what the game does with flags
beyond those two rules. Back faces are taken not to cast unless the material is two sided, on both sides alike; whether
the game does so is unconfirmed. References under the terrain count as well, such as those a mod has put out of the way at a
height of -30,000.

### Scoring a pose

A target is *wrongly hidden* at a pose when it has pixels in the picture and the emulated query does not
draw it. The score of a pose is the number of pixels of its wrongly hidden targets.

No command prints a score. `pixels` with `PVB_PIXEL_COUNTS=1` prints each target that is seen with its
pixels, as `[index, pixels]`, and `previs` with `PVB_PREVIS_LIST=1` prints the indices of the targets
culled. The score is the sum of the pixels of the targets in both.

Both commands must have the same view. `PVB_HFOV` goes for both, but `previs` does not read `PVB_PIXEL_RES`: set `PVB_SHAPE` to
the height of the picture over its width. Only the defaults fit each other. The project's results use `PVB_PIXEL_RES=3440x1440`,
`PVB_HFOV=97` and `PVB_SHAPE=0.4186`.

The project's results call a pose bad when its score is over 2,000 pixels. No code uses that threshold.

Two scores can be compared only when they use the same resolution, field of view, shape of the view, and value of
`PVB_PIXEL_PLACED`. A score says nothing about needless draws. For those, look at the
count of targets drawn.

### Standing test: footing

    pvb-harness footing <refs> <navmesh or -> <points> <archive>...

Measures the surroundings of points, to help judge whether a player's eyes could be there.
`points` holds a line `x,y,z` for each point. The navmesh file has nine numbers on a line for each
triangle; `-` is for none.

Solid here means the opaque shapes of statics, collections, furniture, containers, activators, movable
statics, terminals and doors to other places, and the terrain. Models under `effects\` and models whose
path starts with `marker` are left out. The command prints a line for each point with these columns,
separated by tabs. `-` stands for none. Distances are measured only up to 400:

| Column | Meaning                                                                                                                  |
| ------ | ------------------------------------------------------------------------------------------------------------------------ |
| 1      | The point                                                                                                                |
| 2, 3   | Its height over the navmesh below it, within 400 units, and how far beside the navmesh it is, at most 24                 |
| 4      | Height of the first solid surface under the point over that navmesh                                                      |
| 5, 6   | How far below the point that surface is, and whether it faces `up` or `down`                                             |
| 7      | Room overhead                                                                                                            |
| 8      | Least room about a body: 16 level directions at 44, 70 and 96 units over the floor and at the eye                        |
| 9      | Least room from the eye along 256 lines all round                                                                        |
| 10, 11 | Of those 256 lines, taken to 20,000 units, the ones that meet the back of a surface first and the ones that meet nothing |

Outdoors four more follow:

| Column | Meaning                                                                              |
| ------ | ------------------------------------------------------------------------------------ |
| 12     | What the point stands on: `land` or `solid`                                          |
| 13     | Of 8 places 16 units aside, how many have footing within 40 units of the same height |
| 14     | Steepest slope between two opposite places, rise over distance                       |
| 15     | Height of the eye over the terrain                                                   |

The command prints only these measures. The rule that decides from them whether a player can stand at a point is not
part of the repository.

**Cannot see:** whether a player can get to the point. `linked` answers part of that: it groups standing positions
that have clear straight ways between them, and prints the largest group each point is joined to.

### Places to stand

[tests/poses](../tests/poses) lists the eyes the project's results are measured at: 7,747 in 323 interiors and 3,600 in 75
exterior clusters. Each stands for four poses, a quarter turn apart from the heading given.

They are places a player can walk to, spread evenly over them:

- They lie on navmesh, at least 40 units from its edge, or where a door puts the player.
- In an interior that navmesh is joined to where a door from elsewhere arrives; interiors without one are left out.
  Outdoors it is the largest joined part of the 7x7 cells around the cluster.
- The eye is 120 units over the navmesh, that of a player who stands. Every fourth is at 70, crouched.
- There are at most 24 in an interior and 48 in a cluster.
- Behind three doors of `MQ203KelloggsBrain` that nobody comes through there are none.

[mods.tsv](../tests/poses/mods.tsv) has 428 more in what mods add: 21 interiors and 11 clusters of three worldspaces, 12 and 16 a
place. They were chosen the same way in a load order of 2026-12, and need the plugin named in the first column.

**Cannot see:** a navmesh that is wrong. A few eyes still have no floor drawn below them or stand in an elevator shaft
whose car is elsewhere. Three outdoors are nearer to a wall than the camera's near plane, so their picture looks through it.

### Finding out why

| Command                                   | Tells                                                                                                                                                            |
| ----------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `trace`                                   | For targets on screen that the query leaves out: whether no cell on the way lists them, the walk stops before them, or the coverage buffer hides them. Takes several tomes, by commas |
| `why` with a file of voxels and a pose    | For the same targets: which step of the build made solid the voxels that separate the cells on the way, or by how far the line of sight misses the portals there |
| `losses`, `follow`                        | Where rays to such targets are stopped, in a tome that the command builds again with the same settings. `follow` takes the same rays through another tome        |
| `depth`                                   | View rays that reach past the depth the query wrote. The game hides what no tome lists there, such as actors and loose objects. `loose` tells it of the objects that are there |
| `reach`                                   | Cells walked that no view ray gets to, and the targets only they draw                                                                                            |
| `walk`                                    | The cells walked at a pose, how the walk got there, and what each draws                                                                                          |
| `in-front`, `unseen`                      | What covers the targets drawn that show no pixel                                                                                                                 |
| `visible`, `why`, `blockers`, `attribute` | Visibility by rays instead of pixels, and what stands in the way                                                                                                 |
| `farthest`                                | How far off each target is seen from sampled standing positions                                                                                                  |

`why` is in the table twice, as it has two forms. With a file of voxels it needs the ones that the build of the tome
wrote beside it with `PVB_VOXELS=1`, and refuses those of another build. With an eye and the index of a target in
their place, it works by rays, as the last rows say. `trace` reads the same voxels when `PVB_TRACE_VOXELS` names them.
[Settings.md](Settings.md#diagnostics) has the other variables that make a build report on itself.

### Looking at tomes and meshes

| Command                                                                              | Tells                                                                                                 |
| ------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------- |
| `portals`, `lists`                                                                   | Portals of each cell; cells and their target lists                                                    |
| `cells`, `boxes`, `refboxes`, `targets`                                              | A tome's cells and target boxes against the geometry and the generator's own                          |
| `anatomy`, `labels`, `detail`, `transit`                                             | Size and shape of cells, where they are cut, and ways through them no line of sight takes             |
| `joined`                                                                             | Why a tome with joined cells draws more than the one it was joined from                               |
| `keys`, `select`, `cdx`                                                              | The generator's keys, choice of references and index rows against those of existing records and files |
| `members`, `clusters`, `whose`, `xforms`, `pcmb`, `pcounts`, `pobjects`, `nifshapes` | Contents of combined meshes and models                                                                |
| `below-ground`, `never-seen`, `buried`                                               | Combined triangles under the terrain, or that nobody can see                                          |
| `inside`, `outlook`                                                                  | What lines from a point meet: backs or nothing, or how many run free                                  |
| `extract`                                                                            | Writes the listed files of the archives to a folder                                                   |

### Changing tomes

`relist`, `our-lists`, `list-rule`, `list-pairs`, `list-coarse`, `list-above`, `list-vox`, `slabs`,
`reencode` and `splice` write or compare tomes with changed lists, cells or sections. In `build` and
`batch`, `PVB_INT_RETARGET=<vis folders>` takes an interior's tome from the first of those folders that has one. It
keeps the cells of that tome and makes its targets and lists again.

## uvd-dump

    uvd-dump [-v] <tome or @list>...
    uvd-dump --lint <tome>...
    uvd-dump --graph <tome>...
    uvd-dump --at x,y,z <tome>...

`@list` names a file with one path on each line. `-v` prints every cell of each block with its portals.

Without an option, it prints the structure of each tome and checks it. It exits with an error when any of
these fails:

- the checksum;
- writing the sections back gives the same file;
- the target array, tile tree, blocks, locators, face trees and target runs can be read and are
  consistent;
- the box of each block is the region of its tile;
- the centre of each region of a locator can be located.

It counts further checks and, when given more than one tome, prints how many of each held.

`--lint` reports the largest counts and sizes found, and faults in the cells of one-tile tomes: empty
boxes, faces off their cell's side or outside it, a neighbour that is the cell itself or does not exist,
and faces without a counterpart. Faults do not make it exit with an error. `--graph` prints how cells are
linked, and `--at` the cell at a point with its targets.

**Measures:** that a file is well formed.
**Cannot see:** whether it fits the place it is for.

## Measuring in the game

Tools that launch the game, take pictures or measure frame times are not part of the repository. The harness only
emulates the game's visibility query, so it cannot tell the frame time.
