<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Algorithm

This document describes what the generator does, stage by stage, with its default settings: how placed
references become combined meshes, and how the same references become a tome. It gives the reason each
stage exists. The file formats are described in [Precombine.md](Precombine.md) and
[Previs.md](Previs.md), the game's use of a tome in [Occlusion.md](Occlusion.md), and every setting
named here in [Settings.md](Settings.md).

The terms tome, tile, cell, portal, target, cluster and locator are defined in
[Previs.md](Previs.md). "Cell" alone means a cell of a tome; a cell of the game world is called a game
cell. Lengths are in game units. These terms are specific to this document:

| Term | Meaning |
|---|---|
| voxel | A cube of 16 units, either solid or free |
| cube | A block of 8x8x8 voxels, 128 units a side |
| piece | Free voxels of one cube that are connected through shared voxel faces |
| occluder | A reference, or the terrain, whose surfaces can make voxels solid |
| shut space | Free voxels of an exterior not connected to the top layer of the grid |

## Inputs and outputs

A run takes game cells and a source of game files.

| Input | Used for |
|---|---|
| Placed references: base kind, model, material swap, placement, bounds, flags | Combined meshes, occluders, targets |
| Room and portal markers of an interior | Keys of combined meshes |
| Terrain heights of an exterior game cell | Occluder, target, and the lowest height used by keys |
| Existing combined mesh keys (XCRI) and physics references (XPRI) | Targets of game cells that are read but not rebuilt |
| Models, materials, textures, combined meshes and shared geometry files | Geometry and transparency |

Navmeshes are not an input.

| Output | Contents |
|---|---|
| `meshes\precombined\..._oc.nif` | One combined mesh for each key of a game cell |
| `meshes\precombined\..._physics.nif` | Collision of the game cell's combined references |
| `<plugin> - geometry.csg` | Geometry shared by the plugin's combined meshes |
| `vis\<plugin>\<form id>.uvd` | One tome for each interior and each exterior cluster |
| `<plugin>.cdx` | Index of the combined meshes and tomes |
| Record data | What each game cell's record has to list; see [Records.md](Records.md) |

Combined meshes are made first. Tomes read the files the run has just made in place of the installed
ones, because each combined shape is a target and its box has to match the mesh that is drawn.
Rebuilding a game cell's combined meshes therefore always rebuilds the tome it belongs to.

## Combined meshes

### Choosing references

A reference is combined whole or not at all. Only statics and static collections are considered. A
reference stays apart when something can move, hide or change it, since a combined mesh cannot follow:

- it is deleted, initially disabled, persistent, scripted, or a marker;
- it has an enable parent, an attach reference, emittance, a location reference type, or a linked
  reference with a keyword other than `00195411`;
- it can be scrapped in a workshop;
- its model has controllers, particles, lights, ragdolls, or switch, level of detail, damage stage or
  billboard nodes;
- one of its shapes has no inline geometry or no shader.

The run reports each reference left out together with the reason.

### Keys

Each combined reference gets a 32-bit key, and references that share a key share a file.

- **Exterior:** a hash of the 2048x2048x1024 boxes, measured from the game cell's lowest terrain, that
  the reference's bound touches. Bit 30 is set for references whose bound radius is under 100 units, and
  bit 31 for references whose base is marked as no occluder.
- **Interior:** the room marker that holds the centre of the reference's bound, or a hash of its 512
  unit cube when no room does.

### Joining shapes

Within a key, shapes with the same material state, leaf values and vertex format form one chunk of at
most 65,535 vertices. A chunk is one draw and one target.

In exteriors, alike chunks are also joined across the keys of a game cell. Without this, one material
used in many places costs a draw for each key. Joining stops at a limit on triangles times longest side,
because a chunk that is both large and wide is drawn whole when any part of it is in view. Blended shapes
and decals are not joined.

Exteriors also get stand-in shapes that only shadow passes draw. Shadow passes need no material, so
shapes of different materials can share one draw there. Stand-ins have vertices that hold only what
shadow passes read, and their instances are grouped by place, weighing triangles against draws.

In interiors nothing is joined across keys, so each room's geometry can be culled on its own.

The static collision of the combined references goes to the game cell's `_physics.nif`; see
[Physics.md](Physics.md).

## Scene of a tome

### Region

An interior's tome covers the boxes of its targets, rounded outward. An exterior tome covers one
cluster, 3x3 game cells of 4096 units, named by its centre cell. Game cells around the cluster are read as
well, so that a reference placed in one cell and reaching into another still occludes. The centre cell has
to be given.

### Targets

The targets of a tome are:

- each shape of each combined mesh;
- each physics reference, by its form id;
- the terrain of each exterior game cell.

A target is the unit the game culls, so anything drawn without a target is not culled by the tome. In a
cluster, target boxes are clipped to the region plus 32 units. A shape whose vertices match the source
shapes it was combined from is *fixed*: its triangles are known and are used to list it. Other targets are
listed by box.

### Occluders

Occluders are statics and static collections that cannot move or disappear, and the terrain. A target
behind something that can be disabled would vanish once that thing is gone, so such references are left
out. The following do not occlude either:

- bases marked as no occluder;
- models under `effects\` and models whose path starts with `marker`;
- references whose second-largest extent is under 32 units, as they hide little;
- shapes that can be seen through: blended ones, and alpha tested ones whose texture has over 5% of its
  texels below the test value.

## Voxels

The grid is snapped outward to steps of 512 units, which is also the smallest tile.

### Rasterising

Each voxel an occluder triangle touches is solid. Triangle corners are first rounded to 1/64 unit, so a
triangle on a voxel boundary does not reach the next voxel through rounding error.

### Flush

A floor on a voxel boundary touches the voxels on both sides, and would take 16 units off the room above
it. A triangle that faces nearly along an axis, with every corner within 1.5 units of a voxel side, is
moved to just behind that side, so it occupies only the voxel behind its surface.

### Gap

An opening narrower than two voxels can lie across the grid so that surfaces touch every voxel in it. The
opening is then lost and everything behind it is hidden. The gap stage looks at runs of one to six solid
voxels between two free ones along an axis. Where a square of side `gap` passes through the run without
meeting a surface, the run is freed. The side is 8 units in exteriors and 16 in interiors. A run whose ends
are already joined through neighbouring free voxels is left alone.

### Ground

In exteriors, the four voxels under the terrain surface are made solid in each column. This closes
steps in the voxelised terrain through which a view could otherwise continue underground.

### Sealed and sealed-under

Exteriors contain space no camera reaches: the insides of closed objects and hollows under the terrain.
Left free, it costs cells and portals. A shut space can also be a real room whose only opening was too
small for the voxels, and filling that would hide the room's contents.

For each shut space the generator casts 256 lines from points within it. The space is made solid when
either rule holds:

| Rule | Condition | What it recognises |
|---|---|---|
| sealed | At least 25% of the lines end on the back of a one-sided surface or meet nothing | The inside of an object, whose surfaces face outward |
| sealed-under | At least 50% of the space's voxels lie below the terrain | Hollows under the land |

Targets that lie in or face a filled space are listed in the free pieces near it. Interiors have no
open sky to tell inside from outside, so neither rule runs there.

### Crumbs

A connected free region of fewer than 64 voxels is made solid. A camera does not fit in most of them, and
each would cost a cell.

### Cubes and pieces

The free voxels of each cube are divided into pieces. Where pieces of adjacent cubes touch across the
shared cube face, the touching voxel faces are recorded. These contacts are the source of all portals.

## Target lists

A cell lists the targets the game draws when it walks the cell. A target that is visible from a cell on
the walk but listed in none of the walked cells is not drawn, so each target has to be listed in the free
space it can be seen from.

- A fixed target is listed in each piece whose free voxels its triangles touch.
- Where its triangles lie in solid voxels, it is listed in the free voxels in front of the triangle,
  within `near` voxels: 2 in exteriors, 1 in interiors. If there are none, the search widens to 3.
- Any other target is listed in each piece within one voxel of its box. The margin widens until a piece
  is found.

A larger `near` draws more; a smaller one risks leaving out a target that is visible.

## Tiles and cells

### Joining pieces into cells

One cell for each piece would give an exact but very large tome. Pieces are joined where parting them
hides little.

The tile tree halves the region along its longest side down to 512 units. Within each leaf, neighbours are
joined greedily, cheapest first. The cost of joining two neighbours is

    lesser of the two areas of their ways out x share of lines between those ways that are blocked

with 48 lines sampled. This approximates the area that would be seen through solid matter after the join.
Neighbours are joined while the cost is at most 8192 square units, and past that while the tile holds
more than 80 cells. A join that would leave a cell with more than 120 portals is made only while the tile
is over 80 cells, because the game draws nothing from some views of cells with hundreds of portals.

### Tile and locator budgets

Small tiles repeat work at each tile plane, so sibling tiles are made one from the bottom of the tree
upward. Two siblings become one when all of these hold:

| Budget | Exterior | Interior | Reason |
|---|---|---|---|
| Longest side | 2048 | 8192 | A coarse block stands in only for whole tiles, so a large tile is walked in full from afar |
| Cells after joining | 80 | 80 | The game's walk has a fixed amount of working memory for each query |
| Estimated locator nodes | 57,344 | 57,344 | A locator in the file can hold at most 65,536 |

Cells of the two siblings are joined at a stricter cost of 2048 square units. A tile that exceeds the
format's locator limit once encoded is parted again.

A tile with no free voxel holds one empty cell.

The tome stores a cell as the box around its pieces, and the tile's locator names the voxels that belong to
it.

### Portals

The contacts between two cells on one cube plane are covered with rectangles. Rectangles are fused while
at most half of the fused rectangle is closed. Fewer portals make the walk cheaper; the closed part of a
fused portal lets the walk see more than it should, which costs draws and never hides anything. A cell
with more than 120 portals has its rectangles fused regardless of how much is closed.

The game grows each portal by a distance stored in the tome, one voxel by default. This gives back what
rasterising takes off an opening when a surface only partly fills a voxel.

Faces on the sides of an exterior tome have no neighbour in the file. The game matches them to those of
the tomes beside it. Cells on the sides are numbered first in their tile, because the face trees that name
them have 7 bits for a cell.

### Locators and skins

A locator maps a camera position to the cell it is in. Its splits lie at halves where possible, as the
format can then leave the position out.

A camera can be inside a solid voxel, since a surface needs to touch only part of it. A solid voxel near
free ones is therefore given the name of a neighbouring cell. Between two cells with no opening there, the
choice would show only one side of the wall. *Skins* are up to 8 extra cells for each tile that hold such
voxels and list the targets of both sides.

### Cracks

In interiors, a crack narrower than a voxel can remain solid after the gap stage because it is not square,
or does not run along an axis. The crack stage looks at pairs of free voxels in different cells with at
most two solid voxels between them, along the axes and diagonals, where the portals do not already lead
from one to the other. It casts 64 lines between them over a square of one voxel. When at least 8 run
clear, the two cells get a portal to each other.

Space between the outer shells of rooms is excluded: a voxel from which more than 25% of the lines meet
the back of a surface or nothing takes no part.

The stage is off in exteriors.

## Draw limits

A target can carry a distance from which it is not drawn, even when the walk reaches it.

- **Exterior:** by size. A target no longer than 102.4 units on any side is not drawn from 8192 units on.
  Targets up to 256 units long get a proportionally longer distance.
- **Interior:** by sight, called the sight limit. The generator samples positions where someone could
  stand and casts lines from them, and also aims lines at each target. The limit is 1.5 times the farthest
  distance the target is seen from plus 256 units, and at least 1024. A target that moves, has no
  triangles, or is met by no line has no limit.

The limits remove draws that the walk lets through because cells and portals are coarser than the
geometry.

## Coarse blocks

Walking every small tile out to the horizon is expensive. A coarse block belongs to an internal node of
the tile tree and stands in for the tiles below it when they are far away.

The cells below the node are joined along their widest openings, while the joined box stays within the
size of the tile and lists at most 4 targets more than the longer of the two lists. A block is written
when it holds no more cells than those below it and no more than 95. The root never gets one.

A coarse cell lists every target of the cells it stands for, so a coarse block draws more and hides
nothing extra. The game chooses the block by distance, scaled by a threshold of its own; see
[Occlusion.md](Occlusion.md).

## Encoding

Locators are rewritten to the smallest equivalent tree found, then the tiles, target boxes, draw limits
and coarse blocks are written as a tome. Encoding fails rather than write a file that exceeds a limit of
the format.

## Exteriors and interiors

| | Exterior | Interior |
|---|---|---|
| A tome covers | A cluster of 3x3 game cells | One game cell |
| Combined meshes | Joined across keys, with shadow stand-ins | One set for each room |
| Narrowest opening kept by the gap stage | 8 | 16 |
| Terrain | Occluder and target | None |
| Shut space | Filled by the sealed rules | Kept |
| Cracks | Off | Up to two solid voxels |
| `near` | 2 voxels | 1 voxel |
| Longest tile side | 2048 | 8192 |
| Draw limit | By size | By sight |

## Use of the GPU

A GPU with hardware ray queries, reached through Vulkan, is required to build with the default settings. A
run that builds meshes or tomes fails without one. It is used for:

- rasterising triangles to voxels;
- the lines of the gap, sealed and crack stages;
- the lines behind the interior sight limit.

Joining pieces, portals, lists, locators, coarse blocks, encoding and combined meshes run on the CPU,
across all threads.

## Unknown

- Whether an opening that is lost to the voxels in an exterior, and is too irregular for the gap stage,
  hides anything a player can see is not determined by the build. The generator does not check a finished
  tome for hidden targets with the default settings.
- Whether a query runs out of the game's working memory for a given tome is not checked by the generator.
