<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Settings

This document lists every setting of the generator: its field, its environment variable in the harness,
its default for exteriors and for interiors, its unit, and what raising or lowering it does. The stages
the settings belong to are described in [Algorithm.md](Algorithm.md), and the terms tome, tile, cell,
portal, target and locator in [Previs.md](Previs.md).

## How settings are given

There are three structs:

| Struct | Module | Governs |
|---|---|---|
| `Join` | `precombine` | How shapes of combined meshes are joined |
| `Settings` | `previs` | Occluders, targets, draw limits, coarse blocks |
| `Fine` | `fine` | Voxels, cells, portals, lists and tiles; held in `Settings::fine` |

`exterior()` and `interior()` of each struct give the defaults. The [C API](C-API.md) always uses them.

The harness reads overrides from the environment (`crates/pvb-harness/src/settings.rs`). `PVB_X` applies
to exteriors only and `PVB_INT_X` to interiors only. The tables give the exterior name; the interior name
has `PVB_INT_` in place of `PVB_`. An override that is not a number is ignored. A switch is on for a value
above 0; `PVB_NON_OCCLUDERS` and `PVB_BASE_NON_OCCLUDERS` are on for any value but 0. `PVB_DETAIL` and
`PVB_VERIFY_AT` take text. The harness command `job` runs the library as the C API does and reads no
overrides.

    PVB_FINE_GAP=12 pvb-harness build ...        # an exterior
    PVB_INT_FINE_CRACK=0 pvb-harness build ...   # an interior

## Two constructions

The library has two ways to build cells. `Settings::fine` selects between them:

- **Set, the default:** cells are built from 16-unit voxels as [Algorithm.md](Algorithm.md) describes.
- **Not set** (`PVB_FINE=0`): the *layered construction*, which builds cells from coarser voxels and
  opens or closes portals by what sample positions see.

With `fine` set, most fields of `Settings` have no effect. The tables before [Layered
construction](#layered-construction) list the fields that are still read. Some of those have no effect at
their defaults, as said with each.

## Values that are not what they seem

| Setting | Value | Meaning |
|---|---|---|
| `Fine::voxel` | 0 or less | Selects the layered construction |
| `Fine::cover` | 0 | Any touch makes a voxel solid: the strictest value, not the loosest |
| `Fine::sealed` | 0 | Every shut space is filled when `fill_enclosed` is on: the most filling, not none |
| `Fine::sealed_under` | 0 | The rule is off |
| `Fine::sealed_block` | 0 | Each space is judged as a whole |
| `Fine::tile_join` | 0 | No limit |
| `Fine::back` | 1 | The rule is off |
| `Fine::void` | 1 or more | Nothing is excluded |
| `Fine::loose` | under 0 | One voxel; 0 is no margin at all |
| `Fine::grow` | 0 | One voxel |
| `Fine::sink` | on | Targets of filled spaces are listed **nowhere** |
| `Settings::tile` | | The rounding of the tome's box and the unit of coarse block distance, not the largest tile; that is `Fine::tile` |
| `Settings::eyes` | 0 | Also turns off the GPU in the harness, and every stage that needs it. Targets are then listed by box, and every shut space is filled |
| `Settings::min_closed_occluder`, `max_open` | `min_closed_occluder` at or above `min_occluder`, as by default | Neither has an effect |
| `Settings::pair_cells` | `PVB_PAIR_CELLS=0` | On, for any pair; only leaving it unset turns it off |
| `Join::side` | 0 | Nothing is joined across keys |
| `Join::load` | 0 | No limit |
| `Join::shadows` | 0 | No shadow stand-ins |

## Occluders

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `min_occluder` | `PVB_MIN_OCCLUDER` | 32 | 32 | units |
| `min_closed_occluder` | `PVB_MIN_CLOSED_OCCLUDER` | 128 | 128 | units |
| `max_open` | `PVB_MAX_OPEN` | 0.15 | 0.15 | share of area |
| `max_cut` | `PVB_MAX_CUT` | 0.05 | 0.05 | share of a shape's surface |
| `non_occluders` | `PVB_NON_OCCLUDERS` | off | off | switch |
| `base_non_occluders` | `PVB_BASE_NON_OCCLUDERS` | on | on | switch |
| `ground_depth` | `PVB_GROUND_DEPTH` | 4 | 0 | voxels |
| `detail` | `PVB_DETAIL` | none | none | model paths |

- **`min_occluder`**: least second-largest extent of an occluder. Higher leaves out more objects.
- **`min_closed_occluder`**, **`max_open`**: an occluder under `min_occluder` still counts when its
  second-largest extent is at least `min_closed_occluder`, it has no see-through shape, and at most
  `max_open` of its outline is open. **At the defaults neither has any effect:** nothing under 32 units is
  at least 128. They matter only when `min_closed_occluder` is below `min_occluder`.
- **`max_cut`**: a shape is see-through when the alpha test cuts away more than this share of its surface,
  by the texture's alpha times the vertex alpha at up to 2048 points spread over it. Higher takes more
  alpha tested shapes as solid.
- **`non_occluders`**: leave out shapes whose material is marked as no occluder.
- **`base_non_occluders`**: leave out references whose base is marked as no occluder.
- **`ground_depth`**: voxels under the terrain made solid in each column. 0 leaves the voxelised surface
  as it is.
- **`detail`**: occluders left out of the voxels, by the starts of their model paths separated by commas,
  or `all`. `PVB_DETAIL_LARGE` and `PVB_DETAIL_TALL` keep those of at least that second-largest extent or
  that height, both unlimited by default. With `PVB_DETAIL_JOIN` on, they stay in the voxels and are
  ignored only when the cost of joining cells is worked out.

## Voxels

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `voxel` | `PVB_FINE` | 16 | 16 | units |
| `cover` | `PVB_FINE_COVER` | 0 | 0 | share of a face |
| `flush` | `PVB_FINE_FLUSH` | 1.5 | 1.5 | units |
| `gap` | `PVB_FINE_GAP` | 8 | 16 | units |
| `crumb` | `PVB_FINE_CRUMB` | 64 | 64 | voxels |
| `thin` | `PVB_FINE_THIN` | 0 | 0 | units |

- **`voxel`**: edge of a voxel. Smaller keeps smaller openings and takes more voxels for the same space.
  The smallest tile is 32 voxels, and the box of the tome is snapped to that size.
- **`cover`**: share of a voxel face that must be covered for the voxel to be solid. Higher leaves more
  voxels free.
- **`flush`**: how far a surface along a voxel side may be off it and still occupy only the voxel behind
  it. 0 turns this off.
- **`gap`**: side of the smallest square hole that stays open however it lies across the grid. Smaller
  opens narrower slits. The side is rounded to a multiple of a quarter voxel, 4 units, and kept between 4
  units and two voxels, 32. 0 turns the stage off.
- **`crumb`**: connected free regions with fewer voxels are made solid. Higher fills more of them.
- **`thin`**: makes one layer of solid voxels behind each surface instead of every voxel touched, where a
  surface comes this near the line between two voxel middles. 0 turns this off.

## Shut space

The `sealed` settings apply to exteriors only.

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `fill_enclosed` (`Settings`) | `PVB_FILL_ENCLOSED` | on | off | switch |
| `sealed` | `PVB_FINE_SEALED` | 0.25 | 0 | share of lines |
| `sealed_under` | `PVB_FINE_SEALED_UNDER` | 0.5 | 0 | share of voxels |
| `sealed_room` | `PVB_FINE_SEALED_ROOM` | 0 | 0 | voxels |
| `sealed_block` | `PVB_FINE_SEALED_BLOCK` | 0 | 0 | voxels |
| `sealed_why` | `PVB_FINE_SEALED_WHY` | off | off | switch |
| `sink` | `PVB_FINE_SINK` | off | off | switch |
| `back` | `PVB_FINE_BACK` | 1 | 1 | share of lines |

- **`fill_enclosed`**: whether shut spaces are looked for at all; off, no `sealed` setting has an effect.
  A shut space is one not connected to the top layer of the grid, which in an interior is every room that
  does not reach that layer.
- **`sealed`**: a shut space is made solid when at least this share of its lines ends on the back of a
  one-sided surface or on nothing. Higher keeps more spaces. 0 fills every shut space, and the other
  `sealed` settings then have no effect.
- **`sealed_under`**: a shut space with at least this share of its voxels below the terrain is made solid
  whatever its lines meet. Lower fills more. 0 turns the rule off.
- **`sealed_room`**: a shut space that holds no free cube of this side is made solid whatever its lines
  meet. One that holds such a cube is still judged by its lines. 0 turns the rule off.
- **`sealed_block`**: side of the blocks a space is judged in, each by its own lines. 0 judges the space
  as a whole.
- **`sealed_why`**: prints the figures behind each decision. It does not change the tome.
- **`sink`**: on, targets that lie in or face a filled space are listed in no cell for that. Off, they are
  listed in the free pieces near it. Such a target is still listed in other free pieces it lies at.
- **`back`**: interiors only; a free piece from which at least this share of 64 lines meets backs or
  nothing is made solid. 1 turns the rule off.

## Cells

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `hides` | `PVB_FINE_HIDES` | 8192 | 8192 | square units |
| `hides_far` | `PVB_FINE_HIDES_FAR` | 2048 | 2048 | square units |
| `cap` | `PVB_FINE_CAP` | 80 | 80 | cells |
| `list` | `PVB_FINE_LIST` | 0 | 0 | square units |
| `gain` | `PVB_FINE_GAIN` | off | off | switch |
| `skins` | `PVB_FINE_SKINS` | 8 | 8 | cells |

- **`hides`**: two cells of a tile are joined while the cost is at most this. Higher gives fewer cells,
  each with a longer target list.
- **`hides_far`**: the same when two tiles are made one.
- **`cap`**: cells a tile may hold, skins not counted. Joining goes on past `hides` while a tile is over
  it. Two tiles that would still be over it at `hides_far` stay apart.
- **`list`**: cost added for each target a join lists in the joined cell for the first time. Higher keeps
  cells with different lists apart. 0 adds none.
- **`gain`**: divides the cost `list` adds by the portals the join removes. It has no effect while `list` is 0.
- **`skins`**: most extra cells of a tile for solid voxels between two cells with no opening there. 0
  gives none, and such a voxel is then named for the cell on one side.

## Tiles and locators

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `tile` | `PVB_FINE_TILE` | 2048 | 8192 | units |
| `tile_join` | `PVB_FINE_TILE_JOIN` | 0 | 0 | units |
| `nodes` | `PVB_FINE_NODES` | 57344 | 57344 | nodes |
| `halves` | `PVB_FINE_HALVES` | on | on | switch |
| `tile` (`Settings`) | none | 512 | 512 | units |

- **`tile`**: longest side of a tile. Larger gives fewer tiles, and fewer planes between tiles where cells
  end. Coarse blocks stand in only for whole tiles, two or more at once.
- **`tile_join`**: longest side of a tile whose two halves have their cells joined with each other. 0 is any
  size.
- **`nodes`**: estimated locator nodes a tile made of two may have. One that has more once its locator is
  compacted is parted again. The format's limit is 65,536, and a tome over it cannot be written.
- **`halves`**: locator splits lie at powers of two, whose positions need not be written.
- **`Settings::tile`**: the tome's box is rounded outward to multiples of this, and it is written to the
  tome as the tile size, by which the distance of coarse blocks is scaled.

## Portals

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `waste` | `PVB_FINE_WASTE` | 0.5 | 0.5 | share of area |
| `grow` | `PVB_FINE_GROW` | 0 | 0 | units |

- **`waste`**: how much of a fused portal may be closed. Higher gives fewer portals that let more through.
- **`grow`**: the portal growth written to the tome. Larger widens every portal further when the game
  walks it. 0 is one voxel.

## Target lists

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `near` | `PVB_FINE_NEAR` | 2 | 1 | voxels |
| `reach` | `PVB_FINE_REACH` | 3 | 3 | voxels |
| `loose` | `PVB_FINE_LOOSE` | -1 | -1 | units |
| `face` | `PVB_FINE_FACE` | off | off | switch |

- **`near`**: how far from a target in solid voxels free ones are searched to list it in. Higher lists
  targets in more cells.
- **`reach`**: how far the search goes when nothing is found within `near`.
- **`loose`**: margin round the box of a target that is listed by box. Under 0 is one voxel.
- **`face`**: lists a target in the free voxels that share a side with its solid voxel, and elsewhere only
  when there are none.

## Cracks and further views

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `crack` | `PVB_FINE_CRACK` | 0 | 2 | voxels |
| `agree` | `PVB_FINE_AGREE` | 1 | 8 | lines |
| `void` | `PVB_FINE_VOID` | 1 | 0.25 | share of lines |
| `through` | `PVB_FINE_THROUGH` | 0 | 0 | lines a voxel |
| `spots` | `PVB_FINE_SPOTS` | 0 | 0 | positions |
| `fill` | `PVB_FINE_FILL` | 1 | 1 | lines |
| `behind` | `PVB_FINE_BEHIND` | 0 | 0 | voxels |

- **`crack`**: most solid voxels in a row across which two cells get a portal when lines run clear between
  them. Higher tries more pairs of voxels and gives more portals. 0 turns it off.
- **`agree`**: lines of 64 that must run clear for a crack. Higher ignores narrower cracks. It is also the
  count of lines `through` needs to list a target. It has no effect while both are off.
- **`void`**: voxels from which more than this share of lines meets a back, or nothing in an interior,
  take no part in `crack` and `through`. Lower excludes more. It has no effect while both are off.
- **`through`**: lines cast from each free voxel at a solid one beside it. What they show beyond it, and no
  portal leads to, is listed in the last cell on the way. 0 turns it off.
- **`spots`**: interiors only; standing positions from which lines all round do the same. 0 turns it off.
- **`fill`**: lines of the 4096 of a spot that must show a target for it to be listed. It has no effect
  while `spots` is 0.
- **`behind`**: most solid voxels in a row across which a cell gets a portal through a surface seen from
  its back. It has no effect while `thin` is 0. 0 turns it off.

## Draw limits

| Field | Variable | Exterior | Interior |
|---|---|---|---|
| `small` | `PVB_SMALL`, `PVB_SMALL_RANGE`, `PVB_SMALL_MOST` | (102.4, 8192, 256) | none |
| `sight_limit` | `PVB_LIMIT`, `PVB_LIMIT_PLUS` | none | (1.5, 256) |

- **`small`** (length, range, most): a target no longer than *length* on any side is not drawn from
  *range* on. One up to *most* long gets a proportionally longer range. A larger length limits more
  targets, and a smaller range limits them nearer the camera. `PVB_SMALL_RANGE` and `PVB_SMALL_MOST` are
  read only when `PVB_SMALL` is set, and then default to 4096 and 0; 0 for *most* gives no proportional
  range. `PVB_SMALL=0` turns the limit off.
- **`sight_limit`** (times, plus): a target is not drawn from farther than *times* the farthest distance
  it is seen from, plus *plus* units, and that limit is never under 1024. Lower brings the limits nearer
  the camera. It has no effect on exteriors. `PVB_LIMIT_PLUS` is read only when `PVB_LIMIT` is set.
  `PVB_LIMIT=0` turns the limit off, and its lines are then not cast.

## Coarse blocks

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `coarse_side` | `PVB_COARSE_SIDE` | 1 | 1 | share of tile size |
| `coarse_extra` | `PVB_COARSE_EXTRA` | 4 | 4 | targets |
| `coarse_fill` | `PVB_COARSE_FILL` | 0 | 0 | share of volume |
| `coarse_gain` | `PVB_COARSE_GAIN` | 1 | 1 | share of cells |
| `coarse_near` | `PVB_COARSE_NEAR` | 0.5 | 0.5 | share of distance |
| `coarse_from` | `PVB_COARSE_FROM` | 2 | 2 | game thresholds |
| `cell_cap` | `PVB_CELL_CAP` | 95 | 95 | cells |

- **`coarse_side`**: longest side of a coarse cell over the cube root of its tile's volume. 0 or less writes
  no coarse blocks.
- **`coarse_extra`**: targets a coarse cell may list beyond the longer list of the two it joins. Higher
  gives fewer cells with longer lists.
- **`coarse_fill`**: least share of the joined box that the two cells fill. Higher joins less.
- **`coarse_gain`**: most cells a coarse block may hold, as a share of the cells below it. Lower writes
  fewer blocks.
- **`coarse_near`**: a block is used from this share of the distance its size alone would give. Lower uses
  blocks nearer the camera.
- **`coarse_from`**: no block is used from nearer than this many times the game's distance threshold.
- **`cell_cap`**: most cells of a coarse block.

## Combined meshes

| Field | Variable | Exterior | Interior | Unit |
|---|---|---|---|---|
| `side` | `PVB_JOIN` | 9999 | 0 | units |
| `load` | `PVB_JOIN_LOAD` | 8,000,000 | 0 | triangles x units |
| `free` | `PVB_JOIN_FREE` | 1024 | 0 | units |
| `small` | `PVB_JOIN_SMALL` | on | off | switch |
| `layered` | `PVB_JOIN_LAYERED` | off | off | switch |
| `loose` | `PVB_JOIN_LOOSE` | on | off | switch |
| `colour` | `PVB_JOIN_COLOUR` | on | off | switch |
| `split` | `PVB_JOIN_SPLIT` | 0 | 0 | units |
| `compact_main` | `PVB_JOIN_COMPACT_MAIN` | 0 | 0 | triangles |
| `shadows` | `PVB_JOIN_SHADOWS` | 100,000,000 | 0 | triangles x units |
| `tested` | `PVB_JOIN_TESTED` | on | off | switch |
| `slim` | `PVB_JOIN_SLIM` | on | off | switch |
| `compact` | `PVB_JOIN_COMPACT` | 6000 | 0 | triangles |

- **`side`**: longest side of a joined chunk. Larger gives fewer and larger chunks, each one draw and one
  target. At 0 nothing is joined or grouped, and `compact` and `compact_main` have no effect.
- **`load`**: most triangles times longest side of a joined chunk once its side is over `free`. Higher
  gives fewer and larger chunks.
- **`free`**: chunks up to this long are joined whatever their load, by `load` or by `shadows`. It has no
  effect on a limit that is 0.
- **`small`**: chunks of keys for small references join the others.
- **`layered`**: blended shapes and decals are joined too.
- **`loose`**: chunks that differ only in values no pass shows count as alike.
- **`colour`**: chunks without vertex colours get white ones where that lets them join.
- **`split`**: longest side of a chunk before its instances are taken apart and joined anew. 0 leaves
  chunks whole.
- **`compact_main`**: triangles one draw is worth when shapes of the main view are grouped by place. 0
  joins them by `load` instead. Above 0, `side`, `load` and `free` set no limit for those shapes.
- **`shadows`**: `load` for shapes that only shadow passes draw. 0 makes no such shapes. While `compact`
  is above 0, as in exteriors by default, only whether `shadows` is above 0 matters.
- **`tested`**: those shapes also stand in for alpha tested shapes, joined by texture.
- **`slim`**: their vertices hold only what shadow passes read.
- **`compact`**: triangles one draw is worth when their instances are grouped by place. Higher gives fewer
  and larger groups. 0 joins them by `shadows` instead.

## Steps after the build

These run on a finished set of cells and are all off by default. With `fine` set there are no sample
positions, so `paths` does nothing, and `knit` and `meld` run without sample views to weigh. `boxes` then
cuts no tiles: it only fuses portals by `PVB_BOX_WASTE` and joins tiles up to `max_cells` cells, and its
side, `PVB_BOX_STEP`, `PVB_BOX_BLOCKED` and `PVB_BOX_CLEAR` have no effect.

| Field | Variable | Meaning |
|---|---|---|
| `pair_cells` | `PVB_PAIR_CELLS` | Joins pairs of neighbouring cells: 0 joins any pair, above 0 only those whose union is not a box; unset joins none |
| `knit` | `PVB_KNIT` | Joins cells into rooms, also across tiles, up to this longest side |
| `meld` | `PVB_MELD` | Joins cells and portals where sample views walk the tome more cheaply; the number of views |
| `boxes` | `PVB_BOX` | Cuts tiles into boxes up to this longest side and makes one cell of each connected piece |
| `paths` | `PVB_PATHS` | Copies cells by the way into them, from the lines of this many positions |

Each has values of its own, read only when the step is on:

| Variable | Default | Meaning |
|---|---|---|
| `PVB_KNIT_DRAW` | 1 | Cost of a target drawn for nothing, in cells walked |
| `PVB_KNIT_LEAK` | 0.5 | Cost of a cell a view is led on to for nothing, in cells walked |
| `PVB_KNIT_WASTE` | 0.25 | Share of a joined face that may be closed |
| `PVB_KNIT_CAP` | 95 | Most cells of a tile made of two |
| `PVB_KNIT_FACE` | 0 | Cost of a face between two cells to a view across both, in cells walked |
| `PVB_MELD_DRAW` | 2500 | Cost of a target drawn, in nanoseconds of query |
| `PVB_MELD_SIDE` | 4096 | Longest side of a joined cell |
| `PVB_MELD_CAP` | 95 | Most cells of a tile made of two |
| `PVB_MELD_ROUNDS` | 24 | Rounds of joining |
| `PVB_MELD_WHOLE` | 0 | Above 0, first tries what is connected within a tile as one cell |
| `PVB_MELD_FAR` | 0 | Above 0, coarse blocks are joined by sample views too |
| `PVB_BOX_STEP` | 128 | Cuts lie at multiples of this many units |
| `PVB_BOX_BLOCKED` | 0.1 | Share of lines within a connected piece that may be blocked |
| `PVB_BOX_CLEAR` | 0.25 | Weight of a clear line a cut parts against a blocked one |
| `PVB_BOX_WASTE` | 1 | Share of a joined portal that may be closed |
| `PVB_PATHS_MORE` | 1 | Most cells added, as a share of those there are |
| `PVB_PATHS_FEW` | 64 | A way in that fewer rays take leads to every way out |
| `PVB_PATHS_LEAST` | 1 | Rays from a way in to a way out for one to lead to the other |
| `PVB_PATHS_BEYOND` | 1 | Units past the first way out within which others are taken too |
| `PVB_PATHS_CAP` | 95 | Most cells of a tile afterwards |

The harness has one step of its own: `PVB_MERGE=<views>` joins cells where its emulated walk gets cheaper,
with a drawn target worth `PVB_MERGE_DRAW` (30) portal records.

## Layered construction

These fields apply only when `Settings::fine` is not set, with two exceptions. With `fine` set, whether
`eyes` is above 0 still matters, and `max_cells` still limits the tiles that `boxes` joins.

### Voxels and cells

| Field | Variable | Exterior | Interior | Meaning |
|---|---|---|---|---|
| `voxel` | `PVB_VOXEL` | 32 | 32 | Voxel edge, the smallest hole that stays open |
| `min_cover` | `PVB_MIN_COVER` | 0.05 | 0.5 | Share of a voxel face that must be covered for it to be solid |
| `speck` | `PVB_SPECK` | 4 | 4 | Solid voxels a cell may hold and still be open |
| `fill_holes` | `PVB_FILL_HOLES` | 16 | 0 | Enclosed free parts of at most this many voxels are made solid, in cells at most two voxels thick; 0 keeps them |
| `seal` | `PVB_SEAL` | 0 | 0 | Free space thinner than one more than this many voxels is made solid; 0 keeps it |
| `walkable` | `PVB_WALKABLE` | on | off | Free voxels someone can stand in are not sealed. No effect while `seal` is 0 and `walk_cover` is at most `min_cover` |
| `walk_cover` | `PVB_WALK_COVER` | 0 | 0.5 | `min_cover` for those voxels, when higher |
| `cube` | `PVB_CUBE` | 16 | none | Cuts cells into cubes of this many voxels; none cuts layers |
| `standing` | `PVB_STANDING` | 0.25 | 0 | Share of a cube's lines that may be blocked before it is cut |
| `max_side` | `PVB_MAX_SIDE` | none | 24 | Longer cells are halved, in voxels |
| `sight_cut` | `PVB_SIGHT_CUT` | none | none | Cuts cells while more than this share of lines through them is blocked; negative for none |
| `cross_cut`, `cross_rounds` | `PVB_CROSS_CUT`, `PVB_CROSS_ROUNDS` | 0, 4 | 0, 4 | Cuts cells at a surface this many rays cross, in this many rounds; 0 for none |
| `max_cells` | `PVB_MAX_CELLS` | 64 | 64 | Open cells of a tile |
| `max_total_cells` | `PVB_MAX_TOTAL_CELLS` | 1,000,000 | 7600 | Open cells of a tome; voxels are coarsened until it fits |
| `skins` | `PVB_SKINS` | off | on | Gives solid voxels beside another cell a cell of their own |
| `peel` | `PVB_PEEL` | off | off | Cuts solid layers off the sides of open cells |
| `list_margin` | `PVB_LIST_MARGIN` | 16 | 16 | Distance from a cell within which a target's box is listed in it, at least one voxel |

### Portals

| Field | Variable | Exterior | Interior | Meaning |
|---|---|---|---|---|
| `merge_gap` | `PVB_MERGE_GAP` | none | none | Voxels between two openings that are still made one; negative for none |
| `merge_waste` | `PVB_MERGE_WASTE` | 1 | 1 | Share of a merged portal that may be closed |
| `portal_square` | `PVB_PORTAL_SQUARE` | none | none | Openings grow to their bounds within squares of this many voxels; 1 or less for none |
| `portal_grow` | `PVB_PORTAL_GROW` | 0 | 0 | Units each portal is grown by in the file |
| `block_scale` | `PVB_BLOCK_SCALE` | 2 | 0 | Portal growth written to the tome, in units |
| `max_portals` | `PVB_MAX_PORTALS` | 128 | 128 | Cells with more portals are halved |
| `gates` | `PVB_GATES` | off | on | Ways through doors are shut while the door is closed |

`PVB_GATES` is also read by the emulated query with other values; see [Testing.md](Testing.md).

### Sample positions

| Field | Variable | Exterior | Interior | Meaning |
|---|---|---|---|---|
| `eyes` | `PVB_EYES` | 262,144 | 262,144 | Positions sampled over the floors; 0 for no check and no GPU |
| `eye_rays` | `PVB_EYE_RAYS` | 256 | 256 | Rays from each |
| `eye_high` | `PVB_EYE_HIGH`, `PVB_EYE_TOP` | 0, 384 | 0, 384 | Share of positions up to a height over the floor, and that height |
| `eye_back` | `PVB_EYE_BACK` | 0.15 | 0.15 | Share of rays meeting backs above which a position is dropped |
| `aims` | `PVB_AIMS` | 0 | 0 | Further rays aimed at what positions near it see |
| `aim_near` | `PVB_AIM_EYES`, `PVB_AIM_NEAR` | 32, 128 | 32, 128 | How many near positions, and within what distance |
| `aim_rounds` | `PVB_AIM_ROUNDS` | 1 | 1 | Rounds of aiming |
| `aim_size` | `PVB_AIM_SIZE` | 0 | 0 | Least size over distance of a target aimed at |
| `verify` | `PVB_VERIFY` | 0 | 0 | Fresh positions that report what the finished tome hides |
| `verify_at` | `PVB_VERIFY_AT` | none | none | File of `x,y,z` lines used in place of those |

### Opening and closing portals

A *pair* is a sample position and a target it sees that the tome hides from it.

| Field | Variable | Exterior | Interior | Meaning |
|---|---|---|---|---|
| `min_pairs` | `PVB_MIN_PAIRS` | 16 | 2 | Pairs lost behind a closed face that open it |
| `open_near` | `PVB_OPEN_NEAR` | 0 | 0 | A face this near the position opens for one pair |
| `outward` | `PVB_OUTWARD` | 8 | 0 | Rays leaving by the tome's sides count as pairs, by squares of this many voxels; 0 ignores them |
| `few_eyes` | `PVB_FEW_EYES` | 0 | 0 | Raises the weight of pairs in cells with few positions; 0 counts each once |
| `rock_eyes` | `PVB_ROCK_EYES` | 8 | 0 | Weight of a pair whose position is in a solid voxel; 0 for one |
| `rock_cells` | `PVB_ROCK_CELLS` | on | off | Opens solid cells around positions in them |
| `few_reach` | `PVB_FEW_REACH` | 64 | unlimited | Distance within which those two weights apply |
| `exit_rays` | `PVB_EXIT_RAYS` | 0 | 30 | An exit that fewer rays pass can be closed |
| `exit_share` | `PVB_EXIT_SHARE` | 0.95 | 0.5 | and under this share of the rays aimed at it |
| `exit_sure` | `PVB_EXIT_SURE` | 0 | 0 | Standard errors under that share needed to close it |
| `exit_few` | `PVB_EXIT_FEW` | 64 | 0 | An exit this many rays or fewer aim for is kept whole |
| `exit_need` | `PVB_EXIT_NEED` | 24 | 4 | Pairs lost behind a closed exit that give it back; 0 gives none back |
| `exit_list` | `PVB_EXIT_LIST` | on | on | Lists the targets behind closed exits in the cell before them |
| `exit_margin` | `PVB_EXIT_MARGIN` | 8 | 8 | Units an exit is kept beyond the rays that take it |

### Rooms

| Field | Variable | Exterior | Interior | Meaning |
|---|---|---|---|---|
| `room_side` | `PVB_ROOM_SIDE` | 1024 | none | Longest side of a joined cell; 0 or less joins none |
| `room_open` | `PVB_ROOM_OPEN` | 0 | 0 | Least share of the shared area an opening must be |
| `room_extra` | `PVB_ROOM_EXTRA` | 0 | none | Targets a joined cell may list beyond the longer list; none or negative for any |
| `room_waste` | `PVB_ROOM_WASTE` | 0.25 | 0 | Share of a joined face that may be closed |
| `room_views` | `PVB_ROOM_VIEWS` | 0 | 0 | Sample positions whose rays guide the joining |
| `room_cost` | `PVB_ROOM_COST` | 1 | 1 | Needless draws accepted for each cell saved |

## Unknown

- How much a change of any setting moves frame time, tome size or build time, or how many visible targets
  it hides or brings back, is unknown from the code: the directions given here follow from what each stage
  does.
- Whether raising `cap` over 80 makes the game's query run out of working memory in some scene is unknown.
- Whether raising `crumb` hides a small space a player can see into is unknown.
- Whether `sink` or a lower `sight_limit` hides a target that can be seen is unknown.
- Whether `gap` under 8 or `crack` above 2 brings back anything a player can see is unknown.
