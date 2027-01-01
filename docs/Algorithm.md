<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# Algorithm

This document describes, stage by stage, how the generator turns placed references into combined meshes and a tome
with its default settings. [Precombine.md](Precombine.md) and [Previs.md](Previs.md) describe the file formats,
[Occlusion.md](Occlusion.md) how the game uses a tome, and [Settings.md](Settings.md) every setting named here.

The terms tome, tile, cell, portal, target, exterior cluster and locator are defined in
[Previs.md](Previs.md). "Cell" alone means a cell of a tome; a cell of the game world is called a game
cell. Lengths are in game units. These terms are specific to this document:

| Term       | Meaning                                                               |
| ---------- | --------------------------------------------------------------------- |
| voxel      | A cube of 16 units, either solid or free                              |
| cube       | A block of 8x8x8 voxels, 128 units a side                             |
| piece      | Free voxels of one cube that are connected through shared voxel faces |
| occluder   | A reference, or the terrain, whose surfaces can make voxels solid     |
| shut space | Free voxels of an exterior not connected to the top layer of the grid |
| spot       | A position where someone could stand, from which lines are cast       |

## Inputs and outputs

A run takes game cells, a source of game files and settings.

| Input                                                                        | Used for                                             |
| ---------------------------------------------------------------------------- | ---------------------------------------------------- |
| Placed references: base kind, model, material swap, placement, bounds, flags | Combined meshes, occluders, targets                  |
| Room and portal markers of an interior                                       | Keys of combined meshes                              |
| Terrain heights of an exterior game cell                                     | Occluder, target, and the lowest height used by keys |
| Existing combined mesh keys (XCRI) and physics references (XPRI)             | Targets of game cells that are read but not rebuilt  |
| Models, materials, textures, combined meshes and shared geometry files       | Geometry and transparency                            |

Navmeshes are not an input.

| Output                               | Contents                                                               |
| ------------------------------------ | ---------------------------------------------------------------------- |
| `meshes\precombined\..._oc.nif`      | One combined mesh for each key of a game cell                          |
| `meshes\precombined\..._physics.nif` | Collision of the game cell's combined references                       |
| `<plugin> - Geometry.csg`            | Geometry shared by the plugin's combined meshes                        |
| `vis\<plugin>\<form id>.uvd`         | One tome for each interior and each exterior cluster                   |
| `<plugin>.cdx`                       | Index of the combined meshes and tomes                                 |
| Record data                          | What each game cell's record has to list; see [Records.md](Records.md) |

Combined meshes are made first. Tomes read the files the run has just made in place of the installed
ones, because each combined shape is a target and its box has to match the mesh that is drawn.
A tome therefore fits only the combined meshes it was built with. Meshes and tome are requested separately for
each game cell. A game cell for which only meshes are requested gets no tome, and the tome it had does not fit the
new meshes.

## Combined meshes

### Choosing references

A reference is combined whole or not at all. Only statics and static collections are considered. A
reference stays apart when something can move, hide or change it, since a combined mesh cannot follow:

- it is deleted, initially disabled, persistent or scripted, or its base is a marker;
- it or its base has record flag `0x400000`;
- it has an enable parent, an attach reference, emittance, a location reference type, or a linked
  reference with no keyword or one other than `00195411` (`pvb` passes over some links without a keyword, see
  [Precombine.md](Precombine.md#references));
- it can be scrapped in a workshop;
- its model has controllers, particles, lights, ragdolls, or switch, level of detail, damage stage or
  billboard nodes;
- one of its shapes has no inline geometry or no shader, or a type or vertex attributes the generator does
  not combine.

The run reports each reference left out together with the reason.

### Keys

Each combined reference gets a 32-bit key, and references that share a key share a file.

- **Exterior:** a hash of the 2048x2048x1024 boxes, measured from the game cell's lowest terrain, that the
  reference's bound touches. Bit 30 is set for references whose bound radius is under 100 units.
- **Interior:** the room the reference's record names (XMBR), else the room or portal marker that holds the centre of
  its bound, else a hash of its 512 unit cube. A room stands for the nearest master room its links lead to.

Bit 31 is set in both for references whose base is marked as no occluder.

### Static collections

The model of a static collection is its parts merged into one file. The generator combines the parts
instead, each as an instance of the static's own shapes, so that geometry is stored once however many
collections use it. Collision and bounds still come from the merged model.

The parts are used only if they draw what the merged model draws: for each material state, as many triangles, in the
same box, about the same centre and with the same mean vertex colour. Otherwise the merged model is combined, as when a
mod has replaced it, or when a part or its model is missing or would itself have to stay apart. Some merged models of
the base game have a palette scale baked into their vertex colours that the parts lack, and are kept for that reason.
The tome's geometry is chosen in the same way, by triangles, box and centre.

### Joining shapes

Within a key, shapes with the same material state, leaf values and vertex format form one chunk of at
most 65,535 vertices. A chunk is one draw and one target.

In exteriors, alike chunks are also joined across the keys of a game cell, so that one material used under
several keys takes fewer draws. Joining stops at a limit on triangles times longest side, as a chunk is
one target and is drawn whole or not at all. Blended shapes and decals are not joined.

Exteriors also get stand-in shapes that only shadow passes draw. Solid shapes of different materials share
stand-ins, with vertices that hold only what shadow passes need, and their instances are grouped by place,
weighing triangles against draws. Alpha tested shapes cast their own shadows, since the game does not cut
the holes of a stand-in.

In interiors nothing is joined across keys, so each key's shapes are targets of their own.

The static collision of the combined references goes to the game cell's `_physics.nif`; see
[Physics.md](Physics.md).

## Scene of a tome

### Region

An interior's tome covers the boxes of its targets, rounded outward. A box that reaches past those of the targets no
wider than four game cells, plus 32 units, is clipped to them, so that a shell such as a sky does not stretch the tome.
An exterior tome covers one exterior cluster and is named after its centre game cell, which must be part of the input.
The generator also reads the ring of game cells around the exterior cluster, 25 game cells in all, so that a reference
that reaches from one game cell into another still occludes. It does not read game cells farther away.

### Targets

The targets of a tome are:

- each shape of each combined mesh;
- each physics reference, by its form id;
- the terrain of each game cell of the exterior cluster itself, not of the game cells around it.

A target is the unit the game culls, so anything drawn without a target is not culled by the tome. Shapes
that only shadow passes draw are targets too, but are listed in no cell. In an exterior cluster, target
boxes are clipped to the region plus 32 units. What lies past a side is left to the tome of the cluster
there, which reads one ring of cells around its own and so has the shapes of the cells next to the side.
For a target of a cell farther in, the box is written whole past that side: the game tests the box against
the view, and no other tome has the target. A shape whose vertices match the source shapes it was
combined from is *fixed*: its triangles are known and are used to list it. Other targets are listed by
box. Vertices of a combined mesh that match no source shape, or one that another shape matches too, count as
see-through surfaces of their target.

### Occluders

Occluders are statics and static collections that cannot move or disappear, and the terrain. A target
behind something that can be disabled would vanish once that thing is gone, so such references are left
out. The following do not occlude either:

- bases marked as no occluder;
- decals;
- models under `effects\` and models whose path starts with `marker`;
- references whose second-largest extent is under 32 units;
- shapes that can be seen through: blended ones, those with an effect material or a material alpha under
  0.99, and alpha tested ones where the test cuts away over 5% of the shape's surface. That share is taken
  from up to 2048 points spread over the surface, by the texture's alpha and the vertex alpha. Outdoors a shape
  drawn from one side occludes all the same when solid surfaces of its model close the holes within 16 units.

## Voxels

The grid is snapped outward to steps of 512 units, which is also the smallest tile. The stages below run
in the order given.

### Rasterising

Each surface becomes one layer of solid voxels behind it. Not every voxel that a triangle touches is solid.
Triangle corners are first rounded to 1/64 unit. A one-sided surface faces one way, and a two-sided one is taken
as two surfaces, one facing each way.

The generator looks at the line between the middles of each two voxels that share a face. Surfaces that
cross the line, or come within 0.5 units of it, separate the two voxels:

| What the line meets                        | Solid                                                                       |
| ------------------------------------------ | --------------------------------------------------------------------------- |
| First from a middle, the back of a surface | The voxel of that middle, for either end                                    |
| From both middles, a front first           | The one of the two voxels that the surface nearest the lower middle lies in |

Where a front and a back lie at the same place, the front counts.

- No path through shared faces of free voxels crosses a surface.
- A surface on a voxel boundary makes only the voxel behind it solid.
- A line that passes through an opening over 0.5 units from its sides separates nothing there.
- The side of an opening in the voxels lies within half a voxel of its true place.
- An opening that no such line passes through is lost to the voxels. [Lines from spots](#lines-from-spots)
  can find it later.

### Ground

In exteriors, the four voxels under the terrain surface are made solid in each column, so the terrain is
at least four voxels thick everywhere.

### Sealed and sealed-under

A shut space of an exterior can be the inside of a closed object or a hollow under the terrain. It can
also be a room whose only opening was too small for the voxels. If it stays free, it takes up cells and portals.

For each shut space the generator casts 256 lines from points within it. The space is made solid when
either rule holds:

| Rule         | Condition                                                                        | What it recognises                                   |
| ------------ | -------------------------------------------------------------------------------- | ---------------------------------------------------- |
| sealed       | At least 25% of the lines end on the back of a one-sided surface or meet nothing | The inside of an object, whose surfaces face outward |
| sealed-under | At least 50% of the space's voxels lie below the terrain                         | Hollows under the land                               |

Targets that lie in or face a filled space are listed in the free pieces near it. Neither rule runs in
interiors, where every room that does not reach the top layer of the grid would count as shut.

### Crumbs

A connected free region of fewer than 64 voxels is made solid. Otherwise each would take a cell of its own.

### Cubes and pieces

The free voxels of each cube are divided into pieces. Where pieces of adjacent cubes touch across the
shared cube face, the touching voxel faces are recorded. These contacts are the source of all portals.

## Target lists

A cell lists the targets the game draws when it walks the cell. A target that is visible from a cell on
the walk but listed in none of the walked cells is not drawn, so each target has to be listed in the free
space it can be seen from.

- A fixed target is listed in each piece with a free voxel that one of its triangles touches, where the
  middle of the voxel is not behind the triangle.
- Where a triangle touches a solid voxel, or a free one whose middle is behind it, the target is listed in the
  free voxels whose middles are in front of the triangle, within `near` voxels: 2 in exteriors, 1 in
  interiors. If there are none, the search widens to 3.
- Any other target, and a fixed one these rules list nowhere, is listed in each piece within one voxel of its
  box. The margin widens until a piece is found.

A larger `near` lists targets in more cells. [Lines from spots](#lines-from-spots) add to the lists of some
cells.

## Tiles and cells

### Joining pieces into cells

Pieces are joined into cells where keeping them apart would hide little.

The tile tree halves the region along its longest side down to 512 units. Within each leaf, neighbours are
joined greedily, cheapest first. The cost of joining two neighbours is

    lesser of the two areas of their ways out x share of lines between those ways that are blocked

with 48 lines sampled. A line is blocked by a solid voxel on it. It is also blocked where it passes between two free
voxels that are not connected there through shared faces of free voxels. The cost approximates the area that would be
seen through solid matter after the join. Neighbours are joined while the cost is at most 8192 square units,
and past that while the tile holds more than 80 cells. Once a join leaves a cell with contacts on more than
120 planes, no further joins are offered from that cell while the tile holds at most 80 cells.

### Tile and locator budgets

Cells end at the planes between tiles, so sibling tiles are made one from the bottom of the tree upward.
Two siblings become one when all of these hold:

| Budget                  | Exterior | Interior | Reason                                                              |
| ----------------------- | -------- | -------- | ------------------------------------------------------------------- |
| Longest side            | 2048     | 8192     | A coarse block stands in only for whole tiles, two or more at once  |
| Cells after joining     | 80       | 80       | The game's walk has a fixed amount of working memory for each query |
| Estimated locator nodes | 57,344   | 57,344   | A locator in the file can hold at most 65,536                       |

Cells of the two siblings are joined at a stricter cost of 2048 square units. If the locator of the new tile still
has over 57,344 nodes once compacted, the tile is split again.

A tile with no free voxel holds one empty cell.

The tome stores a cell as the box around its pieces, and the tile's locator names the voxels that belong to
it.

### Portals

The contacts between two cells on one cube plane are covered with rectangles. Rectangles are fused while
at most half of the fused rectangle is closed. The closed part of a fused portal lets the walk see more
than it should and hides nothing. A cell with more than 120 portals has its rectangles fused regardless of
how much is closed.

The portal growth written to the tome is 8 units, half a voxel. This gives back what rasterising can take off
the side of an opening.

Faces on the sides of an exterior tome have no neighbour in the file. The game matches them to those of
the tomes beside it. Cells on the sides are numbered first in their tile, because the face trees that name
them have 7 bits for a cell.

The face trees let a view from the tomes beside this one enter only through the portals of each cell on the side. The
rest of the side is closed, even where the locator assigns solid voxels to the cell.

### Locators and skins

A locator maps a camera position to the cell it is in. Its splits lie at halves where possible, because the
format can then leave their positions out. The axis of each split is the one that leads to the fewest nodes, found by
trying all three for every box that halving leads to. The face trees at the sides of an exterior tome keep splits along
the longest axis: they come from the same tree, and how they are split changes the portals the game makes across tomes.

A camera can be inside a solid voxel, since part of it can lie in front of the surface. A solid voxel near
free ones is therefore assigned to a neighbouring cell. If the voxel lies between two cells with no opening there,
either choice would show only one side of the wall. *Skins* are up to 8 extra cells for each tile that hold such
voxels and list the targets of both sides.

### Lines from spots

Once the cells are made, the generator checks them with lines from *spots*, positions where someone could
stand. There are at most 16,000 for each tome, spread evenly over the area of its floors:

- a floor is a surface that faces up, with a slope of at most about 53 degrees and at least 90 units of room
  over it;
- a quarter of the spots are 160 to 250 units over the floor and the others 80 to 160, lower under a low
  ceiling;
- a spot is dropped when more than a quarter of 256 lines from it first meet the back of a surface. In
  interiors, lines that meet nothing count as well.

Each spot casts 4096 lines all round. A line ends at the first surface facing it that blocks sight. Before that it can
meet up to 8 surfaces that do not block sight: see-through ones, decals, and those of references that can move or
disappear. In interiors it meets every see-through surface and decal, up to 31 targets. The backs of one-sided
surfaces do not stop it.

If lines of a spot meet a target that the spot's cell does not list, up to 4 of the lines are followed through the
portals, which are grown as the game grows them. A line is *short* when none of the cells it leads to lists the
target.

### Slits

Short lines repair the portals. Each is followed again to the last cell on it that the portals lead to, and
from there to the next cell on it:

| Between the two cells                     | What is done                                                              |
| ----------------------------------------- | ------------------------------------------------------------------------- |
| The line misses a portal by under a voxel | The nearest portal is widened to the line, which is then followed further |
| There is no portal that near              | The first cell gets portals to a new cell                                 |
| There is no next cell                     | The target is listed in the last cell the portals lead to                 |

A new cell stands for what is seen through the openings of one cell. It has no portals of its own, so the walk ends in
it, and the locator never names it. Each cell gets at most one, in its own tile and not counted in the tile's budget
of 80.

The new cell lists the targets of the short lines that end there, and the targets that further lines meet. These
start on the short lines, half a unit before the end of the first cell, with 65,536 from one place in each voxel. Only
lines within a right angle of the short line count, and only those that pass through no portal of the first cell.

The portals to a new cell lie between the two free stretches of the lines, on as few planes as all the lines need.
Each is no larger than the lines through it need. Two are joined while at most half of the joined rectangle, grown as
the game grows it, is closed.

### What no tome lists

Furniture, items, actors and whatever else no tome lists the game hides behind the far corners of the cells it has
walked. A walk to a target ends in the first cell that lists it, which can be well before the target. What stands in
the room behind an opening can then be hidden while its walls are drawn.

In interiors the generator therefore casts lines from the spots at each solid shape of a reference that no target draws,
at most one from each spot: every spot within the shape's own size casts one, farther spots less likely the farther off,
and none beyond 20 times its size. The lines from the spots of one cell to one shape are used only where the shape fills
enough of the view along those that get there for the number that do not.

Each such line is followed through the portals. If none of the cells it leads to has a box that reaches the ball around
the shape, the last of them gets portals to a new cell, one for each shape. The new cell's box is around the places
where the lines enter the ball, and its portals are no larger than the lines need. It lists nothing and leads nowhere,
so no more targets are drawn.

## Draw limits

A target can carry a distance from which it is not drawn, even when the walk reaches it.

- **Exterior:** by size. A target no longer than 102.4 units on any side is not drawn from 8192 units on.
  Targets up to 256 units long get a proportionally longer distance.
- **Interior:** by sight, called the sight limit. The generator samples positions where someone could stand and casts
  lines all round from them. It also runs lines from points on each target to such positions. The limit is 1.5 times the
  farthest distance the target is seen from plus 256 units, and at least 1024. A target that is not fixed, or that no
  line from a position meets, has no limit. Every [line from a spot](#lines-from-spots) that meets a target with a limit
  counts as well, by its distance from the spot (`tome.fine.far`, on in interiors).

Limits by size are set when the targets are made, and limits by sight after the cells are.

## Coarse blocks

A coarse block belongs to an internal node of the tile tree and stands in for the tiles below it when they
are far away.

The cells below the node are joined along their widest openings. Two cells are joined while no side of the joined box
is longer than the cube root of the tile's volume, and the joined list has at most 4 targets more than the longer of
the two lists.
A block is written when it holds no more cells than the nearest blocks below it and no more than 95. The
root never gets one.

The new cells that list nothing join the cell that leads to them. They change neither which others are joined nor
the box.

A coarse cell lists every target of the cells it stands for. The game chooses the block by distance,
scaled by a threshold of its own; see [Occlusion.md](Occlusion.md).

## Encoding

Locators are rewritten to the smallest equivalent tree found. Targets that share many cells are numbered one after
another, because a target list is stored as runs of consecutive numbers. Then the tiles, target boxes, draw limits
and coarse blocks are written as a tome. If the file would exceed a limit of the format, encoding fails.

## Exteriors and interiors

|                                                 | Exterior                                  | Interior               |
| ----------------------------------------------- | ----------------------------------------- | ---------------------- |
| A tome covers                                   | An exterior cluster                       | One game cell          |
| Combined meshes                                 | Joined across keys, with shadow stand-ins | Not joined across keys |
| Terrain                                         | Occluder and target                       | None                   |
| Shut space                                      | Filled by the sealed rules                | Kept                   |
| Lines that meet nothing, when spots are dropped | Not counted                               | Counted                |
| `near`                                          | 2 voxels                                  | 1 voxel                |
| Longest tile side                               | 2048                                      | 8192                   |
| Draw limit                                      | By size                                   | By sight               |

## Use of the GPU

A GPU with hardware ray queries, reached through Vulkan, is required to build tomes with the default settings.
A run that builds a tome fails without one, and a run that builds only combined meshes does not use it. It is
used for:

- the voxels, from rasterising to crumbs, with the lines of the sealed stage, and the pieces and their
  contacts;
- the target lists of fixed targets;
- the assignment of solid voxels near free ones to cells;
- the lines from spots, and following them through the portals;
- the lines behind the interior sight limit.

Joining pieces, making and repairing portals, locators, coarse blocks, encoding and combined meshes run on
the CPU, across all threads.
