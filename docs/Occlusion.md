<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Runtime occlusion

This document describes how Fallout 4 uses previs at runtime: how it finds the cell the camera is
in, walks from cell to cell through portals, decides which targets are drawn, and joins the tomes of
neighbouring exterior clusters. The terms and the file format are defined in [Previs.md](Previs.md).

## Overview

Once a frame the game runs one query for the camera. The query has two results:

- the set of targets to draw, and
- a depth grid of 64 x 64 squares that covers the view.

The first result decides only whether targets are drawn. Everything else is tested against the depth
grid.

| Object                                                        | Drawn when                                           |
| ------------------------------------------------------------- | ---------------------------------------------------- |
| combined shape, reference in [XPRI](Records.md#xpri), terrain | a walked cell lists it and it passes the tests below |
| the same, but in no list of a walked cell                     | never                                                |
| reference in XPRI that the tome does not have                 | never                                                |
| actors, loose objects and other references, distant LOD       | its box is nearer than the depth grid where it lands |

The table is about the main view. Shadow passes also draw the shapes made for shadows alone, which
no cell lists, see [Precombine.md](Precombine.md#shaders-and-materials).

The console command `tpc` toggles the whole system. The query uses the view of the world camera, with
its field of view.

## The query

The view is split into four quadrants of 32 x 32 squares. Each is a job that walks the tome on its
own, with its own memory. The results are joined: a target is drawn when any job draws it, and the
depth grid keeps the largest depth. When one job fails, the query fails, and nothing previs handles
is drawn in that frame.

A job does the following:

1. It marks the tiles the walk may enter.
2. It finds the cells that hold the eye and gives them full coverage. *Coverage* is the set of
   squares through which a cell is seen.
3. It walks the marked tiles from front to back. In each it takes cells with coverage and projects
   their portals, which gives coverage to the cells behind.
4. It tests the targets of each finished cell against the cell's coverage and writes the cell's
   depth.

### Tiles

Starting at the root of the tile tree:

- A leaf tile is marked when it holds the eye or when its box crosses the job's part of the frustum.
- An internal item without a coarse block is always opened.
- An internal item with a coarse block is skipped when its box is out of the frustum. When it is
  farther from the eye than its scale (section 0x9C) times the accurate occlusion threshold, it is
  marked and walked as one unit, and nothing below it is opened. Otherwise it is opened. An item
  that holds the eye is always opened.

The frustum test grows a box by the portal growth of its block plus the camera growth, which is 0 by
default.

The accurate occlusion threshold (`fAccurateOcclusionThreshold`) is 768 units by default. A higher
threshold walks more tiles in full detail. The regions of the game cell the player is in can raise it.
The game takes the largest of 768 and the occlusion accuracy distance (`ANAM`) of each region in the
cell's list (`XCLR`) that

- is not deleted,
- has an area, whether or not the player is in that area, and
- belongs to the cell's worldspace, or to none.

The base game and its DLC have 41 regions with such a distance, of 2048 or 4096 units. They raise it in
619 exterior cells.

### Start cells

The eye has to be inside the tome's box. The start cells are all cells whose part of the locator
holds the eye, sides included, so an eye exactly on a split has several. When there is none, because
the eye is outside the box or in solid space, the query fails.

### Portals

For each portal of a cell the walk skips:

- a portal whose face does not look away from the eye, within a tolerance of the growth plus one
  quantisation step,
- a portal into a tile that is not marked,
- a gate with a closed door.

The rest is grown on every axis by the portal growth plus the camera growth, which makes it a box.
The outline of that box is drawn into the squares, always taking in a square that is only partly
covered. The neighbour gains the squares that are both in the outline and in the coverage of the
cell the walk comes from. If the neighbour gains nothing, it is not walked.

Because of the growth and the size of a square, the walk sees more than a real line of sight does. A
square is more than a degree wide, so a thin band past the edge of each occluder counts as visible.

A cell that is already finished and gains more squares is walked again. To avoid this, the walk
checks whether a waiting cell lies between the eye and the front cell of its queue, and moves such a
cell ahead. It finds one by reading the front cell's portals in order, and stops at the first that
leads out of the tile. A cell whose portals out of the tile come first is therefore walked again more
often.

A boundary face gives its squares to an accumulator for everything outside the tomes. That view has
the largest depth, so nothing seen through it is hidden by depth.

### Targets

When a cell is finished, each target in its list that is not settled yet is tested in this order:

1. **Draw limit.** A target outside its near and far distances is not drawn.
2. **Frustum.** The box is tested against the planes of the job that the cell's tile crosses. A tile
   that crosses no plane lies inside the view, and its targets pass untested, including those that
   lie elsewhere.
3. **Coverage.** The target is drawn when the rectangle of its box on the screen touches a covered
   square of the cell.

A target that is drawn, out of its draw limit or out of the frustum is settled for the job. A target
that only failed the coverage test can still be drawn by another cell that lists it.

The test uses the target's box alone. A large target, such as a combined shape that spans a game
cell, is drawn as soon as any square of its rectangle is covered. A target list holds what is in a
cell, not what is visible from it.

### Depth

Each finished cell writes the depth of its far corner into the squares it covers. Actors, loose
objects and distant LOD are tested against that. A portal that is missing in the tome therefore also
hides objects no tome lists, because no cell behind it writes a depth.

An object is tested node by node, down to its shapes. The box of a node or shape is the cube around its
bounding sphere, grown by the camera growth and cut to the sides of the view. It is drawn when the depth
of its near corner is no larger than the largest depth in the squares its rectangle touches, or when that
corner is behind the near plane. There is no other margin. When a node fails, nothing below it is tested.

## Doors

A gate is open when all doors it names are open. A door is matched by the low 24 bits of its form
id.

- The state of a door when its game cell loads decides whether its gates are open.
- A door that starts to open opens its gates, and they stay open until the game cell is loaded
  again. Closing the door does not close them.
- A door id that matches no door leaves the gate open.

## Several tomes

Outdoors several tomes are loaded at once. The game merges them:

- One tile tree covers the box around all tomes. Space in it that belongs to no tome becomes a tile
  with one empty cell, which is walked through and lists nothing.
- Targets with the same id in several tomes become one, with a box around all of theirs and the
  widest draw limit.
- Portals between tomes are made from the face trees of both sides. For each pair of cells that
  touch across the border there is one portal, the rectangle around what they share. Where either
  side is closed there is none.
- Coarse blocks get the same portals through the maps from leaf cells to coarse cells. Rectangles
  that touch are joined.

A shape near the border of two clusters needs to be a target of both tomes, because either can hold
the cell that sees it.

## Memory limits of a job

| Limit                   | Value                         | When it runs out                                                               |
| ----------------------- | ----------------------------- | ------------------------------------------------------------------------------ |
| cells held at once      | 1,023                         | the cell finished last in the tile is tested, written and dropped to make room |
| cells dropped in a tile | twice the number of its cells | the query fails                                                                |
| coverage memory         | 32 KB, in units of 32 bytes   | the cell counts as covered everywhere inside the rectangle around its squares  |

One of the held cells is the accumulator of the boundary faces. A dropped cell that is reached again
starts over and is walked again. When there is no finished cell to drop, the portal that needed the
room is ignored, which hides what lies behind it.

## Cost

The time of a query grows with

- the number of cells walked, counting a cell each time it is walked,
- the number of portals of those cells, skipped ones included, since each is read,
- the squares each portal covers,
- the number of tiles walked, and
- the lengths of the target lists of the walked cells.

The size of the tome alone adds no cost: cells out of view or behind closed portals cost nothing.
The frame then pays for each target drawn. Shadow passes draw the combined shapes as well.

## Unknown

- How many exterior tomes the game holds at once in every case. Nine, the 3 x 3 clusters around the
  camera, is a size that occurs.
- Whether a query runs out of slots for the tiles of all loaded tomes, see
  [Previs.md](Previs.md#unknown).
- Whether the camera growth is 18 units in power armor.
- What the game hides by other means while the system is off.
- Whether distant LOD is subject to more than the depth test.
