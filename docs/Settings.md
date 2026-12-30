<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Settings

This document lists every setting of the generator, with its option name, its environment variable in the harness,
and its defaults. [Algorithm.md](Algorithm.md) describes the stages the settings belong to, and
[Previs.md](Previs.md) defines the terms tome, tile, cell, portal, target and locator.

## How settings are given

### By option name

An option is one setting for one kind of place. Its name is the path of the field in the library's
`Options` struct:

    exterior.tome.fine.gap
    interior.join.side

| Part                       | Meaning                                                                                |
| -------------------------- | -------------------------------------------------------------------------------------- |
| `exterior.` or `interior.` | What the setting applies to: exterior clusters and their game cells, or interiors      |
| `tome.`                    | `previs::Settings`: occluders, targets, draw limits, coarse blocks                     |
| `tome.fine.`               | `fine::Fine`: voxels, cells, portals, lists and tiles                                  |
| `tome.told.`               | `previs::Diagnostics`: what a build reports of itself; see [Diagnostics](#diagnostics) |
| `join.`                    | `precombine::Join`: how shapes of combined meshes are joined                           |

One option belongs to the whole run and not to a kind of place: `at_once`, the most tomes built at once. Its
default, 0, stands for half as many as the processor has threads. When it is set, it is also the most cells whose
meshes are combined at once. Otherwise that is one for each thread.

Fewer tomes are built at once when memory is short. The generator estimates how much system and GPU memory a tome
needs from its references and, in an interior, from the space they are in. It starts with the largest tome, and
starts another while the estimates of all tomes under way fit within these limits:

- the system memory that is free;
- five sixths of the GPU memory that is free;
- 800 MiB of system memory times the most tomes built at once.

When a tome does not fit, smaller ones go first. At least one tome is always under way. If tomes run out of GPU memory
all the same, the last one begun stops, and is built again with fewer beside it. None of this changes the tomes.

The tables give the name without its first part, and the text uses the last part alone. Every name exists
for both kinds of place, even if it has an effect in only one.

| Taken by                      | As                                                                                                |
| ----------------------------- | ------------------------------------------------------------------------------------------------- |
| The Rust library              | `Options::set(name, value)`, or the fields themselves; `Options::list` gives every name and value |
| The [C API](C-API.md#options) | `PvbOption` entries of `pvb_run`; `pvb_options` lists every name and default                      |
| The [`pvb` tool](CLI.md)      | `--set name=value`, or `set` in a config file; `--list-options` prints every name and default     |

A value is JSON. Text that is not JSON is taken as a string:

| In the tables | Value                                                                                                                      |
| ------------- | -------------------------------------------------------------------------------------------------------------------------- |
| on, off       | `true`, `false`                                                                                                            |
| none          | `null`                                                                                                                     |
| A number      | The number without separators. A setting that counts things takes no decimal point: `16.0` is an error for `tome.fine.cap` |
| `[a, b]`      | A list with all its values                                                                                                 |

- `null` turns off a setting that can be off. [Settings that can be off](#settings-that-can-be-off) lists them.
- A group of settings that is off is one option with the value `null`. It is turned on by an object with
  all its fields, and each field then has a name of its own.
- A name that does not exist, a value of the wrong type and a number too large for its field are errors.
  So is 0 or less for `tome.tile`, `tome.voxel`, `tome.fine.tile` and `tome.fine.voxel`.

### By variable in the harness

The library reads no environment variables. The harness reads them and sets the fields
(`crates/pvb-harness/src/settings.rs`), in every command that builds, `job` included. `PVB_X` applies to
exteriors only and `PVB_INT_X` to interiors only. The tables give the exterior name; the interior name has
`PVB_INT_` in place of `PVB_`. An override that is not a number is ignored. A switch is on for a value
above 0; `PVB_NON_OCCLUDERS` and `PVB_BASE_NON_OCCLUDERS` are on for any value but 0. `PVB_DETAIL` and
`PVB_VERIFY_AT` take text.

    PVB_FINE_GAP=12 pvb-harness build ...        # an exterior
    PVB_INT_FINE_CRACK=2 pvb-harness build ...   # an interior

### Settings that can be off

| Option                                                                  | Variable that turns it off          | Off                                          |
| ----------------------------------------------------------------------- | ----------------------------------- | -------------------------------------------- |
| `tome.fine`                                                             | `PVB_FINE`, 0 or less               | The layered construction is used             |
| `tome.small`, `tome.sight_limit`                                        | `PVB_SMALL`, `PVB_LIMIT`, 0 or less | No draw limit of that kind                   |
| `tome.coarse_side`                                                      | `PVB_COARSE_SIDE`, 0 or less        | No coarse blocks                             |
| `tome.detail`                                                           |                                     | Every occluder is in the voxels              |
| `tome.pair_cells`, `tome.knit`, `tome.meld`, `tome.boxes`, `tome.paths` | 0 or less, but for `PVB_PAIR_CELLS` | The step is left out                         |
| `tome.cube`                                                             | `PVB_CUBE`, 0 or less               | Cells are cut into layers                    |
| `tome.max_side`                                                         | `PVB_MAX_SIDE`, 0 or less           | Long cells are left whole                    |
| `tome.sight_cut`                                                        | `PVB_SIGHT_CUT`, under 0            | No cuts by lines                             |
| `tome.merge_gap`                                                        | `PVB_MERGE_GAP`, under 0            | Openings are kept apart                      |
| `tome.portal_square`                                                    | `PVB_PORTAL_SQUARE`, 1 or less      | Openings do not grow                         |
| `tome.room_side`                                                        | `PVB_ROOM_SIDE`, 0 or less          | No cells are joined into rooms               |
| `tome.room_extra`                                                       | `PVB_ROOM_EXTRA`, under 0           | No limit                                     |
| `tome.block_scale`                                                      |                                     | The growth stays as the build starts with it |
| `tome.told.voxels`, `tome.told.limit_list`                              | Not set                             | No file is written                           |

These numbers turn a setting off only when given in variables. By option name they are numbers like any other: 0
for `tome.coarse_side` joins no coarse cells but does not turn the setting off, and a negative count is an error.

## Two constructions

The library has two ways to build cells. `tome.fine` selects between them:

- **Set, the default:** cells are built from 16-unit voxels as [Algorithm.md](Algorithm.md) describes.
- **Off** (`null`, or `PVB_FINE=0`): the *layered construction*, which builds cells from coarser voxels and
  opens or closes portals by what sample positions see.

With `fine` set, most other settings of `tome` have no effect. The tables before [Layered
construction](#layered-construction) list the settings that are still read. Some of those have no effect at
their defaults. Their descriptions say so.

## Values with an unexpected meaning

| Setting                                     | Value                                                           | Meaning                                                                                                                                                      |
| ------------------------------------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `tome.fine.cover`                           | 0                                                               | Any touch makes a voxel solid, where `thin` is 0: the strictest value, not the loosest                                                                       |
| `tome.fine.sealed`                          | 0                                                               | Every shut space is filled when `fill_enclosed` is on: the most filling, not none                                                                            |
| `tome.fine.sealed_under`                    | 0                                                               | The rule is off                                                                                                                                              |
| `tome.fine.sealed_block`                    | 0                                                               | Each space is judged as a whole                                                                                                                              |
| `tome.fine.tile_join`                       | 0                                                               | No limit                                                                                                                                                     |
| `tome.fine.back`                            | 1                                                               | The rule is off                                                                                                                                              |
| `tome.fine.void`                            | 1 or more                                                       | Nothing is excluded                                                                                                                                          |
| `tome.fine.loose`                           | under 0                                                         | One voxel; 0 is no margin at all                                                                                                                             |
| `tome.fine.grow`                            | 0                                                               | One voxel                                                                                                                                                    |
| `tome.fine.sink`                            | on                                                              | Targets of filled spaces are listed **nowhere**                                                                                                              |
| `tome.tile`                                 |                                                                 | The rounding of the tome's box and the unit of coarse block distance, not the largest tile; that is `tome.fine.tile`                                         |
| `tome.eyes`                                 | 0                                                               | Targets are listed by box, and every shut space is filled. When it is 0 for both kinds of place, a run uses no GPU and leaves out every stage that needs one |
| `tome.min_closed_occluder`, `tome.max_open` | `min_closed_occluder` at or above `min_occluder`, as by default | Neither has an effect                                                                                                                                        |
| `tome.pair_cells`                           | `false`, or `PVB_PAIR_CELLS=0`                                  | On, for any pair; `null`, or no variable, is off                                                                                                             |
| `join.side`                                 | 0                                                               | Nothing is joined across keys                                                                                                                                |
| `join.load`                                 | 0                                                               | No limit                                                                                                                                                     |
| `join.shadows`                              | 0                                                               | No shadow stand-ins                                                                                                                                          |

## Occluders

| Option                     | Variable                  | Exterior | Interior | Unit                       |
| -------------------------- | ------------------------- | -------- | -------- | -------------------------- |
| `tome.min_occluder`        | `PVB_MIN_OCCLUDER`        | 32       | 32       | units                      |
| `tome.min_closed_occluder` | `PVB_MIN_CLOSED_OCCLUDER` | 128      | 128      | units                      |
| `tome.max_open`            | `PVB_MAX_OPEN`            | 0.15     | 0.15     | share of area              |
| `tome.max_cut`             | `PVB_MAX_CUT`             | 0.05     | 0.05     | share of a shape's surface |
| `tome.backed`              | `PVB_BACKED`              | on       | off      | switch                     |
| `tome.non_occluders`       | `PVB_NON_OCCLUDERS`       | off      | off      | switch                     |
| `tome.base_non_occluders`  | `PVB_BASE_NON_OCCLUDERS`  | on       | on       | switch                     |
| `tome.ground_depth`        | `PVB_GROUND_DEPTH`        | 4        | 0        | voxels                     |
| `tome.detail`              | `PVB_DETAIL`              | none     | none     | model paths                |

- **`min_occluder`**: least second-largest extent of an occluder. Higher leaves out more objects.
- **`min_closed_occluder`**, **`max_open`**: an occluder under `min_occluder` still counts when its
  second-largest extent is at least `min_closed_occluder`, it has no see-through shape, and at most
  `max_open` of its outline is open. **At the defaults neither has any effect:** nothing under 32 units is
  at least 128. They matter only when `min_closed_occluder` is below `min_occluder`.
- **`max_cut`**: a shape is see-through when the alpha test cuts away more than this share of its surface,
  by the texture's alpha times the vertex alpha at up to 2048 points spread over it. Higher takes more
  alpha tested shapes as solid.
- **`backed`**: a shape that `max_cut` finds see-through is solid all the same when solid surfaces of its model lie
  within 16 units behind its holes, facing the same way, so that looking straight in or 45 degrees to any of
  four sides no more than `max_cut` of it stays open. Not for shapes drawn from both sides. Off in interiors,
  where broken plaster has such surfaces behind it but holes to look through too.
- **`non_occluders`**: leave out shapes whose material is marked as no occluder.
- **`base_non_occluders`**: leave out references whose base is marked as no occluder.
- **`ground_depth`**: voxels under the terrain made solid in each column. 0 leaves the voxelised surface
  as it is.
- **`detail`**: occluders left out of the voxels, by the starts of their model paths separated by commas,
  or all of them. By name it is a group of four, given as one object:

  | Option              | Variable           | Without the variable | Meaning                                                                                   |
  | ------------------- | ------------------ | -------------------- | ----------------------------------------------------------------------------------------- |
  | `tome.detail.paths` | `PVB_DETAIL`       |                      | The starts, in lower case. Empty for all models, `all` in the variable                    |
  | `tome.detail.large` | `PVB_DETAIL_LARGE` | no limit             | Models of at least this second-largest extent occlude all the same                        |
  | `tome.detail.tall`  | `PVB_DETAIL_TALL`  | no limit             | The same by height                                                                        |
  | `tome.detail.join`  | `PVB_DETAIL_JOIN`  | off                  | They stay in the voxels and are ignored only when the cost of joining cells is worked out |

  JSON has no infinite number, so no limit is a large one such as `1e30`.

## Voxels

| Option            | Variable         | Exterior | Interior | Unit            |
| ----------------- | ---------------- | -------- | -------- | --------------- |
| `tome.fine.voxel` | `PVB_FINE`       | 16       | 16       | units           |
| `tome.fine.cover` | `PVB_FINE_COVER` | 0        | 0        | share of a face |
| `tome.fine.flush` | `PVB_FINE_FLUSH` | 0        | 0        | units           |
| `tome.fine.gap`   | `PVB_FINE_GAP`   | 0        | 0        | units           |
| `tome.fine.crumb` | `PVB_FINE_CRUMB` | 64       | 64       | voxels          |
| `tome.fine.thin`  | `PVB_FINE_THIN`  | 0.5      | 0.5      | units           |
| `tome.fine.sides` | `PVB_FINE_SIDES` | off      | off      | switch          |

- **`voxel`**: edge of a voxel. Smaller keeps smaller openings and takes more voxels for the same space.
  The smallest tile is 32 voxels, and the box of the tome is snapped to that size.
- **`cover`**: share of a voxel face that must be covered for the voxel to be solid. Higher leaves more
  voxels free. While `thin` is above 0 it has an effect only with `tome.detail.join`, on the voxels by which
  the cost of joining cells is worked out.
- **`flush`**: how far a surface along a voxel side may be off it and still occupy only the voxel behind
  it. 0 turns this off.
- **`gap`**: side of the smallest square hole that stays open however it lies across the grid. Smaller
  opens narrower slits. The side is rounded to a multiple of a quarter voxel, 4 units, and kept between 4
  units and two voxels, 32. 0 turns the stage off.
- **`sides`**: a surface exactly on the side between two voxels, seen from the front from both, makes the voxel
  behind it solid. When off, the lower one is made solid, even in front of the surface. It has no effect while
  `thin` is 0.
- **`crumb`**: connected free regions with fewer voxels are made solid. Higher fills more of them.
- **`thin`**: makes one layer of solid voxels behind each surface instead of every voxel touched, where a
  surface comes this near the line between two voxel middles. 0 turns this off.

## Shut space

The `sealed` settings apply to exteriors only.

| Option                   | Variable                | Exterior | Interior | Unit            |
| ------------------------ | ----------------------- | -------- | -------- | --------------- |
| `tome.fill_enclosed`     | `PVB_FILL_ENCLOSED`     | on       | off      | switch          |
| `tome.fine.sealed`       | `PVB_FINE_SEALED`       | 0.25     | 0        | share of lines  |
| `tome.fine.sealed_under` | `PVB_FINE_SEALED_UNDER` | 0.5      | 0        | share of voxels |
| `tome.fine.sealed_room`  | `PVB_FINE_SEALED_ROOM`  | 0        | 0        | voxels          |
| `tome.fine.sealed_block` | `PVB_FINE_SEALED_BLOCK` | 0        | 0        | voxels          |
| `tome.fine.sealed_why`   | `PVB_FINE_SEALED_WHY`   | off      | off      | switch          |
| `tome.fine.sink`         | `PVB_FINE_SINK`         | off      | off      | switch          |
| `tome.fine.back`         | `PVB_FINE_BACK`         | 1        | 1        | share of lines  |

- **`fill_enclosed`**: whether to look for shut spaces at all. When it is off, no `sealed` setting has an effect.
  A shut space is one not connected to the top layer of the grid, which in an interior is every room that
  does not reach that layer.
- **`sealed`**: a shut space is made solid when at least this share of its lines ends on the back of a
  one-sided surface or on nothing. Higher keeps more spaces. 0 fills every shut space, and the other
  `sealed` settings then have no effect.
- **`sealed_under`**: a shut space with at least this share of its voxels below the terrain is made solid
  wherever its lines end. Lower fills more. 0 turns the rule off.
- **`sealed_room`**: a shut space that holds no free cube of this side is made solid wherever its lines
  end. One that holds such a cube is still judged by its lines. 0 turns the rule off.
- **`sealed_block`**: side of the blocks a space is judged in, each by its own lines. 0 judges the space
  as a whole.
- **`sealed_why`**: prints the figures behind each decision. It does not change the tome.
- **`sink`**: when off, targets that lie in or face a filled space are listed in the free pieces near it. When on,
  they are not. Either way, such a target is still listed in other free pieces it lies at.
- **`back`**: interiors only; a free piece from which at least this share of 64 lines meets backs or
  nothing is made solid. 1 turns the rule off.

## Cells

| Option                | Variable             | Exterior | Interior | Unit         |
| --------------------- | -------------------- | -------- | -------- | ------------ |
| `tome.fine.hides`     | `PVB_FINE_HIDES`     | 8192     | 8192     | square units |
| `tome.fine.hides_far` | `PVB_FINE_HIDES_FAR` | 2048     | 2048     | square units |
| `tome.fine.cap`       | `PVB_FINE_CAP`       | 80       | 80       | cells        |
| `tome.fine.list`      | `PVB_FINE_LIST`      | 0        | 0        | square units |
| `tome.fine.gain`      | `PVB_FINE_GAIN`      | off      | off      | switch       |
| `tome.fine.skins`     | `PVB_FINE_SKINS`     | 8        | 8        | cells        |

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

| Option                | Variable             | Exterior | Interior | Unit   |
| --------------------- | -------------------- | -------- | -------- | ------ |
| `tome.fine.tile`      | `PVB_FINE_TILE`      | 2048     | 8192     | units  |
| `tome.fine.tile_join` | `PVB_FINE_TILE_JOIN` | 0        | 0        | units  |
| `tome.fine.nodes`     | `PVB_FINE_NODES`     | 57344    | 57344    | nodes  |
| `tome.fine.halves`    | `PVB_FINE_HALVES`    | on       | on       | switch |
| `tome.tile`           | none                 | 512      | 512      | units  |

- **`tile`**: longest side of a tile. Larger gives fewer tiles, and fewer planes between tiles where cells
  end. Coarse blocks stand in only for whole tiles, two or more at once.
- **`tile_join`**: longest side of a tile whose two halves have their cells joined with each other. 0 is any
  size.
- **`nodes`**: estimated locator nodes a tile made of two may have. One that has more once its locator is
  compacted is parted again. The format's limit is 65,536, and a tome over it cannot be written.
- **`halves`**: locator splits lie at powers of two, whose positions need not be written.
- **`tome.tile`**: the tome's box is rounded outward to multiples of this, and it is written to the
  tome as the tile size, by which the distance of coarse blocks is scaled.

## Portals

| Option                 | Variable              | Exterior | Interior | Unit          |
| ---------------------- | --------------------- | -------- | -------- | ------------- |
| `tome.fine.waste`      | `PVB_FINE_WASTE`      | 0.5      | 0.5      | share of area |
| `tome.fine.grow`       | `PVB_FINE_GROW`       | 8        | 8        | units         |
| `tome.fine.open_sides` | `PVB_FINE_OPEN_SIDES` | on       | on       | switch        |

- **`waste`**: how much of a fused portal may be closed. Higher gives fewer portals that let more through.
- **`grow`**: the portal growth written to the tome. Larger widens every portal further when the game
  walks it. 0 is one voxel.
- **`open_sides`**: a view from a tome beside this one enters a cell only through the portals the cell has on the border.
  When off, a cell with any such portal lets the view in over its whole side, solid voxels included.

## Target lists

| Option            | Variable         | Exterior | Interior | Unit   |
| ----------------- | ---------------- | -------- | -------- | ------ |
| `tome.fine.near`  | `PVB_FINE_NEAR`  | 2        | 1        | voxels |
| `tome.fine.reach` | `PVB_FINE_REACH` | 3        | 3        | voxels |
| `tome.fine.loose` | `PVB_FINE_LOOSE` | -1       | -1       | units  |
| `tome.fine.face`  | `PVB_FINE_FACE`  | off      | off      | switch |
| `tome.still`      | `PVB_STILL`      | off      | off      | switch |

- **`near`**: how far from a target in solid voxels free ones are searched to list it in. Higher lists
  targets in more cells.
- **`reach`**: how far the search goes when nothing is found within `near`.
- **`loose`**: margin round the box of a target that is listed by box. Under 0 is one voxel.
- **`face`**: lists a target in the free voxels that share a side with its solid voxel, and elsewhere only
  when there are none.
- **`still`**: a physics reference that can occlude is listed by its triangles, as a fixed target is, and gets no sight limit.
  Off, it is listed by box, and one voxel of margin can end in the solid voxels its own surface makes.

## Cracks and further views

| Option               | Variable            | Exterior | Interior | Unit           |
| -------------------- | ------------------- | -------- | -------- | -------------- |
| `tome.fine.crack`    | `PVB_FINE_CRACK`    | 0        | 0        | voxels         |
| `tome.fine.agree`    | `PVB_FINE_AGREE`    | 1        | 8        | lines          |
| `tome.fine.void`     | `PVB_FINE_VOID`     | 1        | 0.25     | share of lines |
| `tome.fine.through`  | `PVB_FINE_THROUGH`  | 0        | 0        | lines a voxel  |
| `tome.fine.spots`    | `PVB_FINE_SPOTS`    | 16000    | 16000    | positions      |
| `tome.fine.each`     | `PVB_FINE_EACH`     | 0        | 0        | positions      |
| `tome.fine.seed`     | `PVB_FINE_SEED`     | 1        | 1        |                |
| `tome.fine.fill`     | `PVB_FINE_FILL`     | 1        | 1        | lines          |
| `tome.fine.veils`    | `PVB_FINE_VEILS`    | off      | on       | switch         |
| `tome.fine.slits`    | `PVB_FINE_SLITS`    | on       | on       | switch         |
| `tome.fine.past`     | `PVB_FINE_PAST`     | 65536    | 65536    | lines          |
| `tome.fine.far`      | `PVB_FINE_FAR`      | off      | on       | switch         |
| `tome.fine.unlisted` | `PVB_FINE_UNLISTED` | off      | on       | switch         |
| `tome.fine.worth`    | `PVB_FINE_WORTH`    | 1.4      | 1.4      | square degrees |
| `tome.fine.behind`   | `PVB_FINE_BEHIND`   | 0        | 0        | voxels         |

- **`crack`**: most solid voxels in a row across which two cells get a portal when lines run clear between
  them. Higher tries more pairs of voxels and gives more portals. 0 turns it off.
- **`agree`**: lines of 64 that must run clear for a crack. Higher ignores narrower cracks. It is also the
  count of lines `through` needs to list a target. It has no effect while both are off.
- **`void`**: voxels from which more than this share of lines meets a back, or nothing in an interior,
  take no part in `crack` and `through`. Lower excludes more. It has no effect while both are off.
- **`through`**: lines cast from each free voxel at a solid one beside it. What they show beyond it, and no
  portal leads to, is listed in the last cell on the way. 0 turns it off.
- **`spots`**: most standing positions from which lines are cast all round, to list what they show in the same way.
  Higher lists more and takes longer. 0 turns it off.
- **`each`**: standing positions tried for each cell until it has that many, 16 units apart at least, on top of
  `spots`, which gives a small cell few or none. 0 turns it off. It has no effect while `spots` is 0.
- **`seed`**: which positions are taken. Any is as good as another.
- **`fill`**: lines of the 4096 of a spot that must show a target for it to be listed. It has no effect
  while `spots` is 0.
- **`veils`**: a line from `spots` meets every see-through surface and decal before its end, up to 31 targets, and
  those laid on the surface it ends at. When off, it meets the first 8 at least 0.05 units apart. It has no effect
  while `spots` is 0.
- **`slits`**: repairs portals with the lines from `spots`. A portal that a line misses by under a voxel is widened to
  the line. An opening without a portal gets one, to a new cell that lists what is seen through it. `sight_limit` then
  also counts how far away these lines see a target. It has no effect while `spots` is 0.
- **`past`**: lines cast from each place a new cell of `slits` is seen from, a multiple of 64. What they meet is what
  the cell lists. Over 20 interiors, 65536 lines left 499 visible targets hidden where 4096 left 553 and 1048576 left
  484, and drew 1.5% more than 4096. It has no effect while `slits` is off.
- **`far`**: `sight_limit` counts how far off every line from `spots` sees a target, not only the lines of `slits`.
  Targets are drawn from as far or farther. It has no effect while `spots` is 0, and none on exteriors.
- **`unlisted`**: gives solid references that no target draws, such as furniture, cells that reach them where the game
  would hide them behind an opening. No more targets are drawn. It has no effect while `spots` is 0.
- **`worth`**: how much of the view such a reference must fill along the lines that get to it, for each line that does
  not. Higher makes fewer cells, so more references stay hidden and fewer are drawn unseen. It has no effect while
  `unlisted` is off.
- **`behind`**: most solid voxels in a row across which a cell gets a portal through a surface seen from
  its back. It has no effect while `thin` is 0. 0 turns it off.

## Draw limits

| Option             | Variable                                         | Exterior           | Interior   |
| ------------------ | ------------------------------------------------ | ------------------ | ---------- |
| `tome.small`       | `PVB_SMALL`, `PVB_SMALL_RANGE`, `PVB_SMALL_MOST` | [102.4, 8192, 256] | none       |
| `tome.sight_limit` | `PVB_LIMIT`, `PVB_LIMIT_PLUS`                    | none               | [1.5, 256] |

- **`small`** [length, range, most]: a target no longer than *length* on any side is not drawn from
  *range* on. One up to *most* long gets a proportionally longer range. A larger length limits more
  targets, and a smaller range limits them nearer the camera. `PVB_SMALL_RANGE` and `PVB_SMALL_MOST` are
  read only when `PVB_SMALL` is set, and then default to 4096 and 0; 0 for *most* gives no proportional
  range.
- **`sight_limit`** [times, plus]: a target is not drawn from farther than *times* the farthest distance
  it is seen from, plus *plus* units, and that limit is never under 1024. Lower brings the limits nearer
  the camera. It has no effect on exteriors. `PVB_LIMIT_PLUS` is read only when `PVB_LIMIT` is set.
  With the limit off, its lines are not cast.

## Coarse blocks

| Option              | Variable           | Exterior | Interior | Unit               |
| ------------------- | ------------------ | -------- | -------- | ------------------ |
| `tome.coarse_side`  | `PVB_COARSE_SIDE`  | 1        | 1        | share of tile size |
| `tome.coarse_extra` | `PVB_COARSE_EXTRA` | 4        | 4        | targets            |
| `tome.coarse_fill`  | `PVB_COARSE_FILL`  | 0        | 0        | share of volume    |
| `tome.coarse_gain`  | `PVB_COARSE_GAIN`  | 1        | 1        | share of cells     |
| `tome.coarse_near`  | `PVB_COARSE_NEAR`  | 0.5      | 0.5      | share of distance  |
| `tome.coarse_from`  | `PVB_COARSE_FROM`  | 2        | 2        | game thresholds    |
| `tome.coarse_units` | `PVB_COARSE_UNITS` | 8192     | 0        | units              |
| `tome.threshold`    | `PVB_THRESHOLD`    | 768      | 768      | units              |
| `tome.cell_cap`     | `PVB_CELL_CAP`     | 95       | 95       | cells              |

- **`coarse_side`**: longest side of a coarse cell over the cube root of its tile's volume. `null`
  writes no coarse blocks.
- **`coarse_extra`**: targets a coarse cell may list beyond the longer list of the two it joins. Higher
  gives fewer cells with longer lists.
- **`coarse_fill`**: least share of the joined box that the two cells fill. Higher joins less.
- **`coarse_gain`**: most cells a coarse block may hold, as a share of the cells below it. Lower writes
  fewer blocks.
- **`coarse_near`**: a block is used from this share of the distance its size alone would give. Lower uses
  blocks nearer the camera.
- **`coarse_from`**: no block is used from nearer than this many times the game's distance threshold.
- **`coarse_units`**: no block is used from nearer than this many units. Where the game's threshold is
  low, `coarse_from` alone gives a short distance, and this raises the distances of all blocks of the
  tome alike. 0 leaves it to `coarse_from` and `coarse_near`, as does a build that is not told the
  threshold of each cell.
- **`threshold`**: the game's distance threshold, its setting `fAccurateOcclusionThreshold:General`.
  Regions can raise it for the player's cell; where they do, the highest value among the cells the tome
  is built from counts, so that no camera in them walks more cells than `coarse_units` asks for.
- **`cell_cap`**: most cells of a coarse block.

## Combined meshes

| Option              | Variable                | Exterior    | Interior | Unit              |
| ------------------- | ----------------------- | ----------- | -------- | ----------------- |
| `join.side`         | `PVB_JOIN`              | 9999        | 0        | units             |
| `join.load`         | `PVB_JOIN_LOAD`         | 8,000,000   | 0        | triangles x units |
| `join.free`         | `PVB_JOIN_FREE`         | 1024        | 0        | units             |
| `join.small`        | `PVB_JOIN_SMALL`        | on          | off      | switch            |
| `join.layered`      | `PVB_JOIN_LAYERED`      | off         | off      | switch            |
| `join.loose`        | `PVB_JOIN_LOOSE`        | on          | off      | switch            |
| `join.colour`       | `PVB_JOIN_COLOUR`       | on          | off      | switch            |
| `join.split`        | `PVB_JOIN_SPLIT`        | 0           | 0        | units             |
| `join.compact_main` | `PVB_JOIN_COMPACT_MAIN` | 0           | 0        | triangles         |
| `join.shadows`      | `PVB_JOIN_SHADOWS`      | 100,000,000 | 0        | triangles x units |
| `join.tested`       | `PVB_JOIN_TESTED`       | off         | off      | switch            |
| `join.slim`         | `PVB_JOIN_SLIM`         | on          | off      | switch            |
| `join.compact`      | `PVB_JOIN_COMPACT`      | 6000        | 0        | triangles         |
| `join.shared`       | `PVB_JOIN_SHARED`       | on          | on       | switch            |
| `join.ps4`          | `PVB_JOIN_PS4`          | off         | off      | switch            |

- **`side`**: longest side of a joined chunk. Larger gives fewer and larger chunks, each one draw and one
  target. At 0 nothing is joined or grouped, and `compact` and `compact_main` have no effect.
- **`load`**: most triangles times longest side of a joined chunk once its side is over `free`. Higher
  gives fewer and larger chunks.
- **`free`**: chunks up to this long are joined whatever their load, by `load` or by `shadows`. It has no
  effect on a limit that is 0.
- **`small`**: chunks of keys for small references join the others.
- **`layered`**: blended shapes and decals are joined too.
- **`loose`**: chunks that differ only in values no pass shows count as alike.
- **`colour`**: chunks without vertex colours get white ones if that lets them join.
- **`split`**: longest side of a chunk before its instances are taken apart and joined anew. 0 leaves
  chunks whole.
- **`compact_main`**: triangles one draw is worth when shapes of the main view are grouped by place. 0
  joins them by `load` instead. Above 0, `side`, `load` and `free` set no limit for those shapes.
- **`shadows`**: `load` for shapes that only shadow passes draw. 0 makes no such shapes. While `compact`
  is above 0, as in exteriors by default, only whether `shadows` is above 0 matters.
- **`tested`**: those shapes also stand in for alpha tested shapes, joined by texture. The game does not cut
  the holes of such stand-ins, so their shadows come out solid.
- **`slim`**: their vertices hold only what shadow passes need.
- **`compact`**: triangles one draw is worth when their instances are grouped by place. Higher gives fewer
  and larger groups. 0 joins them by `shadows` instead.
- **`shared`**: geometry goes in the plugin's `.csg` file, and each mesh names its pieces there. When off, each
  mesh holds its own geometry and no `.csg` is written. The game opens a plugin's `.csg` only while that
  plugin is loaded: a mesh that names a piece of a file the game has not opened can crash the game when
  its cell loads.
- **`ps4`**: each mesh is also made [for the PS4](CLI.md#playstation-4), with its own geometry and
  [its layout of collision](Physics.md#ps4). References whose collision cannot be laid out so are in neither. In
  `pvb` it is set by `--ps4`. Not tested on a console.

## Steps after the build

These steps run on a finished set of cells and are all off by default. With `fine` set there are no sample
positions, which limits them:

- `paths` does nothing;
- `knit` and `meld` run without sample views to weigh;
- `boxes` cuts no tiles. It only fuses portals by `waste` and joins tiles up to `max_cells` cells, and its `most`,
  `step`, `blocked` and `clear` have no effect.

| Option            | Variable         | Meaning                                                                                                               |
| ----------------- | ---------------- | --------------------------------------------------------------------------------------------------------------------- |
| `tome.pair_cells` | `PVB_PAIR_CELLS` | Joins pairs of neighbouring cells: `false` or 0 joins any pair, `true` or above 0 only those whose union is not a box |
| `tome.knit`       | `PVB_KNIT`       | Joins cells into rooms, also across tiles, up to this longest side                                                    |
| `tome.meld`       | `PVB_MELD`       | Joins cells and portals where sample views walk the tome more cheaply; the number of views                            |
| `tome.boxes`      | `PVB_BOX`        | Cuts tiles into boxes up to this longest side and makes one cell of each connected piece                              |
| `tome.paths`      | `PVB_PATHS`      | Copies cells by the way into them, from the lines of this many positions                                              |

`knit`, `meld` and `boxes` are groups. `paths` is a list, `[positions, {"more": 1, "few": 64, "least": 1,
"beyond": 1, "cap": 95}]`, and is set only as a whole. By name each value has to be given. A variable that
is not set stands for the value in the third column, and is read only when the variable of the step is set:

| Option                   | Variable           | Without the variable | Meaning                                                                 |
| ------------------------ | ------------------ | -------------------- | ----------------------------------------------------------------------- |
| `tome.knit.side`         | `PVB_KNIT`         |                      | Longest side of a joined cell                                           |
| `tome.knit.draw`         | `PVB_KNIT_DRAW`    | 1                    | Cost of a target drawn for nothing, in cells walked                     |
| `tome.knit.leak`         | `PVB_KNIT_LEAK`    | 0.5                  | Cost of a cell a view is led on to for nothing, in cells walked         |
| `tome.knit.waste`        | `PVB_KNIT_WASTE`   | 0.25                 | Share of a joined face that may be closed                               |
| `tome.knit.cap`          | `PVB_KNIT_CAP`     | 95                   | Most cells of a tile made of two                                        |
| `tome.knit.face`         | `PVB_KNIT_FACE`    | 0                    | Cost of a face between two cells to a view across both, in cells walked |
| `tome.meld.views`        | `PVB_MELD`         |                      | Number of sample views                                                  |
| `tome.meld.draw`         | `PVB_MELD_DRAW`    | 2500                 | Cost of a target drawn, in nanoseconds of query                         |
| `tome.meld.side`         | `PVB_MELD_SIDE`    | 4096                 | Longest side of a joined cell                                           |
| `tome.meld.cap`          | `PVB_MELD_CAP`     | 95                   | Most cells of a tile made of two                                        |
| `tome.meld.rounds`       | `PVB_MELD_ROUNDS`  | 24                   | Rounds of joining                                                       |
| `tome.meld.whole`        | `PVB_MELD_WHOLE`   | off                  | First tries what is connected within a tile as one cell                 |
| `tome.meld.far`          | `PVB_MELD_FAR`     | off                  | Coarse blocks are joined by sample views too                            |
| `tome.boxes.most`        | `PVB_BOX`          |                      | Longest side of a box                                                   |
| `tome.boxes.step`        | `PVB_BOX_STEP`     | 128                  | Cuts lie at multiples of this many units                                |
| `tome.boxes.blocked`     | `PVB_BOX_BLOCKED`  | 0.1                  | Share of lines within a connected piece that may be blocked             |
| `tome.boxes.clear`       | `PVB_BOX_CLEAR`    | 0.25                 | Weight of a clear line a cut parts against a blocked one                |
| `tome.boxes.waste`       | `PVB_BOX_WASTE`    | 1                    | Share of a joined portal that may be closed                             |
| `more` of `tome.paths`   | `PVB_PATHS_MORE`   | 1                    | Most cells added, as a share of those there are                         |
| `few` of `tome.paths`    | `PVB_PATHS_FEW`    | 64                   | A way in that fewer rays take leads to every way out                    |
| `least` of `tome.paths`  | `PVB_PATHS_LEAST`  | 1                    | Rays from a way in to a way out for one to lead to the other            |
| `beyond` of `tome.paths` | `PVB_PATHS_BEYOND` | 1                    | Units past the first way out within which others are taken too          |
| `cap` of `tome.paths`    | `PVB_PATHS_CAP`    | 95                   | Most cells of a tile afterwards                                         |

The harness has one step of its own: `PVB_MERGE=<views>` joins cells where its emulated walk gets cheaper,
with a drawn target worth `PVB_MERGE_DRAW` (30) portal records.

## Layered construction

These settings apply only when `tome.fine` is off, with two exceptions. With `fine` set, whether
`eyes` is above 0 still matters, and `max_cells` still limits the tiles that `boxes` joins.

### Voxels and cells

| Option                                | Variable                            | Exterior  | Interior | Meaning                                                                                                              |
| ------------------------------------- | ----------------------------------- | --------- | -------- | -------------------------------------------------------------------------------------------------------------------- |
| `tome.voxel`                          | `PVB_VOXEL`                         | 32        | 32       | Voxel edge, the smallest hole that stays open                                                                        |
| `tome.min_cover`                      | `PVB_MIN_COVER`                     | 0.05      | 0.5      | Share of a voxel face that must be covered for it to be solid                                                        |
| `tome.speck`                          | `PVB_SPECK`                         | 4         | 4        | Solid voxels a cell may hold and still be open                                                                       |
| `tome.fill_holes`                     | `PVB_FILL_HOLES`                    | 16        | 0        | Enclosed free parts of at most this many voxels are made solid, in cells at most two voxels thick; 0 keeps them      |
| `tome.seal`                           | `PVB_SEAL`                          | 0         | 0        | Free space thinner than one more than this many voxels is made solid; 0 keeps it                                     |
| `tome.walkable`                       | `PVB_WALKABLE`                      | on        | off      | Free voxels someone can stand in are not sealed. No effect while `seal` is 0 and `walk_cover` is at most `min_cover` |
| `tome.walk_cover`                     | `PVB_WALK_COVER`                    | 0         | 0.5      | `min_cover` for those voxels, when higher                                                                            |
| `tome.cube`                           | `PVB_CUBE`                          | 16        | none     | Cuts cells into cubes of this many voxels; none cuts layers                                                          |
| `tome.standing`                       | `PVB_STANDING`                      | 0.25      | 0        | Share of a cube's lines that may be blocked before it is cut                                                         |
| `tome.max_side`                       | `PVB_MAX_SIDE`                      | none      | 24       | Longer cells are halved, in voxels                                                                                   |
| `tome.sight_cut`                      | `PVB_SIGHT_CUT`                     | none      | none     | Cuts cells while more than this share of lines through them is blocked; none leaves them whole                       |
| `tome.cross_cut`, `tome.cross_rounds` | `PVB_CROSS_CUT`, `PVB_CROSS_ROUNDS` | 0, 4      | 0, 4     | Cuts cells at a surface this many rays cross, in this many rounds; 0 for none                                        |
| `tome.max_cells`                      | `PVB_MAX_CELLS`                     | 64        | 64       | Open cells of a tile                                                                                                 |
| `tome.max_total_cells`                | `PVB_MAX_TOTAL_CELLS`               | 1,000,000 | 7600     | Open cells of a tome; voxels are coarsened until it fits                                                             |
| `tome.skins`                          | `PVB_SKINS`                         | off       | on       | Gives solid voxels beside another cell a cell of their own                                                           |
| `tome.peel`                           | `PVB_PEEL`                          | off       | off      | Cuts solid layers off the sides of open cells                                                                        |
| `tome.list_margin`                    | `PVB_LIST_MARGIN`                   | 16        | 16       | Distance from a cell within which a target's box is listed in it, at least one voxel                                 |

### Portals

| Option               | Variable            | Exterior | Interior | Meaning                                                                            |
| -------------------- | ------------------- | -------- | -------- | ---------------------------------------------------------------------------------- |
| `tome.merge_gap`     | `PVB_MERGE_GAP`     | none     | none     | Voxels between two openings that are still made one; none keeps them apart         |
| `tome.merge_waste`   | `PVB_MERGE_WASTE`   | 1        | 1        | Share of a merged portal that may be closed                                        |
| `tome.portal_square` | `PVB_PORTAL_SQUARE` | none     | none     | Openings grow to their bounds within squares of this many voxels; none leaves them |
| `tome.portal_grow`   | `PVB_PORTAL_GROW`   | 0        | 0        | Units each portal is grown by in the file                                          |
| `tome.block_scale`   | `PVB_BLOCK_SCALE`   | 2        | 0        | Portal growth written to the tome, in units                                        |
| `tome.max_portals`   | `PVB_MAX_PORTALS`   | 128      | 128      | Cells with more portals are halved                                                 |
| `tome.gates`         | `PVB_GATES`         | off      | on       | Ways through doors are shut while the door is closed                               |

`PVB_GATES` is also read by the emulated query with other values; see [Testing.md](Testing.md).

### Sample positions

| Option            | Variable                       | Exterior  | Interior  | Meaning                                                                                         |
| ----------------- | ------------------------------ | --------- | --------- | ----------------------------------------------------------------------------------------------- |
| `tome.eyes`       | `PVB_EYES`                     | 262,144   | 262,144   | Positions sampled over the floors; 0 for no check and no GPU                                    |
| `tome.eye_rays`   | `PVB_EYE_RAYS`                 | 256       | 256       | Rays from each                                                                                  |
| `tome.eye_high`   | `PVB_EYE_HIGH`, `PVB_EYE_TOP`  | [0, 384]  | [0, 384]  | Share of positions up to a height over the floor, and that height                               |
| `tome.eye_back`   | `PVB_EYE_BACK`                 | 0.15      | 0.15      | Share of rays meeting backs above which a position is dropped                                   |
| `tome.aims`       | `PVB_AIMS`                     | 0         | 0         | Further rays aimed at what positions near it see                                                |
| `tome.aim_near`   | `PVB_AIM_EYES`, `PVB_AIM_NEAR` | [32, 128] | [32, 128] | How many near positions, and within what distance                                               |
| `tome.aim_rounds` | `PVB_AIM_ROUNDS`               | 1         | 1         | Rounds of aiming                                                                                |
| `tome.aim_size`   | `PVB_AIM_SIZE`                 | 0         | 0         | Least size over distance of a target aimed at                                                   |
| `tome.verify`     | `PVB_VERIFY`                   | 0         | 0         | Fresh positions that report what the finished tome hides                                        |
| `tome.verify_at`  | `PVB_VERIFY_AT`                | []        | []        | Positions `[[x, y, z], ...]` used in place of those; the variable names a file of `x,y,z` lines |

### Opening and closing portals

A *pair* is a sample position and a target it sees that the tome hides from it.

| Option             | Variable          | Exterior | Interior      | Meaning                                                                                              |
| ------------------ | ----------------- | -------- | ------------- | ---------------------------------------------------------------------------------------------------- |
| `tome.min_pairs`   | `PVB_MIN_PAIRS`   | 16       | 2             | Pairs lost behind a closed face that open it                                                         |
| `tome.open_near`   | `PVB_OPEN_NEAR`   | 0        | 0             | A face this near the position opens for one pair                                                     |
| `tome.outward`     | `PVB_OUTWARD`     | 8        | 0             | Rays leaving by the tome's sides count as pairs, by squares of this many voxels; 0 ignores them      |
| `tome.few_eyes`    | `PVB_FEW_EYES`    | 0        | 0             | Raises the weight of pairs in cells with few positions; 0 counts each once                           |
| `tome.rock_eyes`   | `PVB_ROCK_EYES`   | 8        | 0             | Weight of a pair whose position is in a solid voxel; 0 for one                                       |
| `tome.rock_cells`  | `PVB_ROCK_CELLS`  | on       | off           | Opens solid cells around positions in them                                                           |
| `tome.few_reach`   | `PVB_FEW_REACH`   | 64       | 3.4028235e+38 | Distance within which those two weights apply; the interior value is the largest number and no limit |
| `tome.exit_rays`   | `PVB_EXIT_RAYS`   | 0        | 30            | An exit that fewer rays pass can be closed                                                           |
| `tome.exit_share`  | `PVB_EXIT_SHARE`  | 0.95     | 0.5           | and under this share of the rays aimed at it                                                         |
| `tome.exit_sure`   | `PVB_EXIT_SURE`   | 0        | 0             | Standard errors under that share needed to close it                                                  |
| `tome.exit_few`    | `PVB_EXIT_FEW`    | 64       | 0             | An exit this many rays or fewer aim for is kept whole                                                |
| `tome.exit_need`   | `PVB_EXIT_NEED`   | 24       | 4             | Pairs lost behind a closed exit that give it back; 0 gives none back                                 |
| `tome.exit_list`   | `PVB_EXIT_LIST`   | on       | on            | Lists the targets behind closed exits in the cell before them                                        |
| `tome.exit_margin` | `PVB_EXIT_MARGIN` | 8        | 8             | Units an exit is kept beyond the rays that take it                                                   |

### Rooms

| Option            | Variable         | Exterior | Interior | Meaning                                                             |
| ----------------- | ---------------- | -------- | -------- | ------------------------------------------------------------------- |
| `tome.room_side`  | `PVB_ROOM_SIDE`  | 1024     | none     | Longest side of a joined cell; none joins none                      |
| `tome.room_open`  | `PVB_ROOM_OPEN`  | 0        | 0        | Least share of the shared area an opening must be                   |
| `tome.room_extra` | `PVB_ROOM_EXTRA` | 0        | none     | Targets a joined cell may list beyond the longer list; none for any |
| `tome.room_waste` | `PVB_ROOM_WASTE` | 0.25     | 0        | Share of a joined face that may be closed                           |
| `tome.room_views` | `PVB_ROOM_VIEWS` | 0        | 0        | Sample positions whose rays guide the joining                       |
| `tome.room_cost`  | `PVB_ROOM_COST`  | 1        | 1        | Needless draws accepted for each cell saved                         |

## Diagnostics

These settings make a build report on itself. None of them changes a tome, and all are off by default.
`told.limit_list` ends the run.

| Option                 | Variable         | Default | Reports                                                                                                                                                             |
| ---------------------- | ---------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tome.told.fine`       | `PVB_FINE_WHY`   | off     | Counts of the voxels, of the lines from `spots` and of the portals made by `behind`, and counts and times of the gap and crack stages, on the standard error stream |
| `tome.told.stage_cpu`  | `PVB_STAGE_CPU`  | off     | The stages of the default construction are timed by the CPU time of all threads of the process, where `/proc/self/stat` can be read                                 |
| `tome.told.voxels`     | `PVB_FINE_DUMP`  | none    | The voxels, in the file named                                                                                                                                       |
| `tome.told.limits`     | `PVB_LIMIT_WHY`  | off     | Times of the sight limit stage and the number of positions it uses, on the standard error stream                                                                    |
| `tome.told.limit_eyes` | `PVB_LIMIT_EYE`  | []      | For each position, the targets seen from it that are past their limit, on the standard error stream                                                                 |
| `tome.told.limit_ids`  | `PVB_LIMIT_IDS`  | []      | For each of these targets and each of those positions, what lies between them                                                                                       |
| `tome.told.limit_list` | `PVB_LIMIT_DUMP` | none    | The limit of each target, in the file named, in place of building the tome                                                                                          |

- The variables are the same for exteriors and interiors and have no `PVB_INT_` form. A switch is on when
  its variable is set, whatever its value.
- `limit_eyes` is a list `[[x, y, z], ...]`; the variable takes `x,y,z` joined by `;`. `limit_ids` is a list
  of form ids as numbers, which JSON has in decimal; the variable takes them in hexadecimal, joined by
  commas.
- The settings named `limit` need a sight limit, so they report on interiors only at the defaults.
- `stage_cpu` changes only the stage times that the harness prints for a tome. A run of the library, and so
  the C API and `pvb`, does not return stage times.
- **The file of `voxels`** has a line of text with the origin, the voxel side and the counts on each axis,
  then a byte for each voxel, with x varying fastest. The byte is a sum: 1 if the voxel is solid as rasterised, 2 if
  it is solid once gaps are opened, 4 if it is solid at the end, and 8 times the last step that changed it. Then
  comes the cell of each voxel in its tile, as two bytes, low first: 65535 for solid ones.

  | Step | Name       | The voxel is                                                               |
  | ---- | ---------- | -------------------------------------------------------------------------- |
  | 0    | `none`     | Free, and always was                                                       |
  | 1    | `cover`    | Solid: triangles cover enough of it (`cover`)                              |
  | 2    | `thin`     | Solid: in the layer behind a surface (`thin`)                              |
  | 3    | `gap`      | Free: a gap opened (`gap`)                                                 |
  | 4    | `past`     | Solid: past a wall beside such a gap                                       |
  | 5    | `back`     | Solid: outside the rooms (`back`)                                          |
  | 6    | `ground`   | Solid: under the terrain (`ground_depth`)                                  |
  | 7    | `sealed`   | Solid: in a space that is sealed (`sealed` and the settings that start so) |
  | 8    | `enclosed` | Solid: in a space that is enclosed (`fill_enclosed`)                       |
  | 9    | `crumb`    | Solid: in a free piece of too few voxels (`crumb`)                         |

  A build that writes it makes its voxels one step at a time, so its stage times are not those of other
  builds. The other construction (`tome.fine` off) writes none.
- **The harness** writes the file beside each tome with `PVB_VOXELS=1`, under the tome's name with the
  extension `.voxels`.
- **The file of `limit_list`** has a line for each target: its id in hexadecimal, a tab, and the bits of its
  limit as a whole number, 0 for none. The run then fails with the message `limits dumped`.
- A run that builds several tomes writes each to the same file, over the one before.

## Unknown

- The code does not show how much a change of any setting moves frame time, tome size or build time, or how many
  visible targets it hides or brings back. The directions given here follow from what each stage does.
- Whether raising `cap` over 80 makes the game's query run out of working memory in some scene is unknown.
- Whether raising `crumb` hides a small space a player can see into is unknown.
- Whether `sink` or a lower `sight_limit` hides a target that can be seen is unknown.
- Whether `gap` or `crack` above 0 brings back anything a player can see is unknown.
