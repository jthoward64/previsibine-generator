<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Previs format

This document describes the previs files of Fallout 4 (`.uvd`): which file belongs to which game
cell, the layout of the file, and the limits a writer has to respect. [Occlusion.md](Occlusion.md)
describes how the game queries a file at runtime, and [Algorithm.md](Algorithm.md) how the generator
fills one.

## Terms

| Term             | Meaning                                                                                                                      |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| tome             | One previs file. It holds a box of space, the free space in it cut into cells, and the targets each cell can show.           |
| target           | An object a tome can hide or show as a unit: one shape of a combined mesh, one placed reference, or one game cell's terrain. |
| game cell        | A CELL record of a plugin: an interior, or a 4096 x 4096 unit square of an exterior worldspace.                              |
| exterior cluster | 3 x 3 exterior game cells that share one tome.                                                                               |
| tile             | A box of the tome's space. Tiles form a binary tree, the tile tree. Its nodes are items, and its leaves are leaf tiles.      |
| block            | The data of one tile: its cells, their portals and, for a leaf tile, its locator.                                            |
| coarse block     | A block on an internal item. Its cells stand for the cells of the leaf tiles below it, merged into fewer.                    |
| cell             | An axis-aligned box of free space inside a tile. "Cell" alone always means this, never a game cell.                          |
| portal           | A rectangle on a cell's face through which another cell is seen.                                                             |
| gate             | A portal bound to one or more doors. It is passable only while they are open.                                                |
| boundary face    | A portal on the outside of the tome's box. It leads out of the tome.                                                         |
| target list      | The targets a cell can show.                                                                                                 |
| locator          | The tree of a leaf tile that names the cell at a point.                                                                      |
| solid            | Space that is in no cell.                                                                                                    |
| draw limit       | The distances between which a target is drawn.                                                                               |
| component        | Cells of one leaf tile that are connected through portals other than gates.                                                  |

## Files

A tome is `vis\<plugin>\<id>.uvd`. `<plugin>` is the lower case file name of the plugin that the
game cell belongs to, with its extension, and `<id>` is the low 24 bits of a form id as eight lower
case hexadecimal digits.

| Place    | `<id>`                                              |
| -------- | --------------------------------------------------- |
| interior | the game cell itself                                |
| exterior | the game cell at the centre of the exterior cluster |

The centre of the cluster of the game cell at grid position `(x, y)` is
`(floor((x + 1) / 3) * 3, floor((y + 1) / 3) * 3)`. The game cell at (2, -2) is in the cluster of
(3, -3). The cluster covers `(centre - 1) * 4096` to `(centre + 2) * 4096` on x and y.

The game reads a tome when it loads the game cell and keeps it while the game cell is buffered. The
base game's tomes are in `Fallout4 - MeshesExtra.ba2`. A loose tome replaces one in an archive when
loose files are enabled (`bInvalidateOlderFiles=1` and an empty `sResourceDataDirsFinal=` in
`[Archive]`). The plugin's `.cdx` file also names the tome of each game cell, see
[Precombine.md](Precombine.md#the-cdx-file).

## Conventions

- All numbers are little-endian. Offsets in hexadecimal are bytes.
- A *bit array* of width `w` holds value `i` in bits `w * i` to `w * i + w - 1`, counted from the
  lowest bit of the first byte.
- A coordinate `p` *quantised* over a range `lo..hi` is a u16 `(p - lo) * 65535 / (hi - lo)`. The
  low side of a box is rounded down and the high side up. All four edges of a portal's rectangle and
  its plane are rounded down.
- Faces are numbered `axis * 2 + side`: 0 is -X, 1 is +X, 2 is -Y, 3 is +Y, 4 is -Z, 5 is +Z.
- `N` is the number of items.

## Header

The header is 0x150 bytes long.

| Offset | Type  | Meaning                                                                                            |
| ------ | ----- | -------------------------------------------------------------------------------------------------- |
| 0x00   | u32   | magic, `0xD6000012`                                                                                |
| 0x04   | u32   | CRC-32C of the bytes from 0x08 to the end (reflected polynomial `0x82F63B78`, all ones in and out) |
| 0x08   | u32   | file size                                                                                          |
| 0x0C   | f32   | tile size, 512                                                                                     |
| 0x10   | f32   | 0                                                                                                  |
| 0x14   | 3 f32 | low corner of the tome's box                                                                       |
| 0x20   | 3 f32 | high corner of the tome's box                                                                      |
| 0x2C   | u32   | `32 * N`                                                                                           |
| 0x38   | u32   | `N`                                                                                                |
| 0x40   | u32   | number of targets                                                                                  |
| 0x54   | u32   | bit widths of the run arrays, see below                                                            |
| 0x5C   | u32   | number of target runs                                                                              |
| 0x64   | u32   | number of component runs                                                                           |
| 0x68   | u32   | number of doors                                                                                    |
| 0x74   | u32   | number of gate points                                                                              |
| 0x7C   | u32   | number of components                                                                               |
| 0x8C   | u32   | number of leaf tiles                                                                               |
| 0x90   | u32   | `N`                                                                                                |
| 0x94   | u32   | levels of the tile tree, one more than its greatest depth                                          |
| 0xAC   | u32   | number of face tree records                                                                        |
| 0xBC   | text  | settings string, NUL terminated, inside the header                                                 |

The settings string of the base game's tomes is
`T 512.0 SO 128.0 SH 16.000 BF 100 F 0 CS 0.0 - 3.3.17 F 1 0 OG 0`.

The widths at 0x54:

| Bits      | Meaning                                |
| --------- | -------------------------------------- |
| 0 to 3    | width of the start of a target run     |
| 4         | 0                                      |
| 5 to 9    | width of the length of a target run    |
| 10 to 14  | width of the start of a component run  |
| 15 and up | width of the length of a component run |

## Sections

These header fields hold the file offset of a section, or 0 for a section that is absent. The
sections follow the header without gaps in the order of this table, each padded to 16 bytes. A
section has no length field: it ends where the next one starts.

| Field | Content                                                                          | Entries     |
| ----- | -------------------------------------------------------------------------------- | ----------- |
| 0x30  | tile tree codes and rank directory; always at 0x150                              | `N`         |
| 0x3C  | f32 split position, `FLT_MAX` for a leaf                                         | `N`         |
| 0x98  | path from the root                                                               | `N`         |
| 0x9C  | f32 scale of the block                                                           | `N`         |
| 0x88  | u32 number of cells in the blocks before this item                               | `N + 1`     |
| 0x58  | target runs, a bit array                                                         | u32 at 0x5C |
| 0x60  | component runs, a bit array                                                      | u32 at 0x64 |
| 0x80  | components, 20 bytes each                                                        | u32 at 0x7C |
| 0x84  | component portals, 16 bytes each                                                 |             |
| 0x70  | gate points, 3 f32 each                                                          | u32 at 0x74 |
| 0x78  | u32 door indices                                                                 |             |
| 0x44  | target boxes, 24 bytes each                                                      | u32 at 0x40 |
| 0x48  | target draw limits, 32 bytes each                                                | u32 at 0x40 |
| 0x50  | u32 target ids                                                                   | u32 at 0x40 |
| 0xA0  | u32 file offset of each block, padded to 16 bytes, then the blocks in item order | `N`         |
| 0x6C  | u32 door ids                                                                     | u32 at 0x68 |
| 0xA4  | leaf tile boundary records, 16 bytes each                                        | u32 at 0x8C |
| 0xA8  | face tree records, 20 bytes each, then their data                                | u32 at 0xAC |

## Tile tree

### Tree codes

The tile tree, the locators and the face trees all store their shape as 2-bit codes, sixteen to a
u32, lowest bits first. Nodes are in breadth-first order.

| Code    | Node             |
| ------- | ---------------- |
| 0, 1, 2 | split on X, Y, Z |
| 3       | leaf             |

The two children of the `i`th internal node, counting from 0, are nodes `2i + 1` and `2i + 2`, low
side first. A rank directory follows the codes, so that `i` can be read without counting from the
start: a u16 with the number of internal nodes before each group of 256 codes after the first,
padded to 4 bytes, then a u8 with the number since the start of the group for each 16 codes that do
not start a group. The whole is padded to 16 bytes.

### Item values

- **0x98** holds a bit array whose width `W` is the u32 at 0x94. The value of an item at depth `d`
  is `((path << 1) | 1) << (W - 1 - d)`. Bit `j` of `path` is set when step `j + 1` from the root
  goes to the low child.
- **0x9C** holds -1 for an item without a block. For an item with one it holds the cube root of the
  volume of the item's box, in units of a cube of the tile size. On an internal item this is the
  distance scale of the coarse block. The generator multiplies it by a setting, see
  [Settings.md](Settings.md).

## Targets

A target has an id, a box and a draw limit.

| Target                                               | Id                                                    |
| ---------------------------------------------------- | ----------------------------------------------------- |
| shape `n` of an interior's combined meshes           | `0xFD000000 \| n`                                     |
| shape `n` of an exterior game cell's combined meshes | `0xFD000000 \| (x & 31) << 19 \| (y & 31) << 14 \| n` |
| placed reference                                     | its form id                                           |
| terrain of a game cell                               | the form id of its LAND record                        |

`n` counts the shapes of a game cell's combined meshes through all its files, in the order the
cell's [XCRI field](Records.md#xcri) lists them and in block order within each file. A shape that is
left out of the tome keeps its number. The numbers therefore depend on every combined mesh of the
game cell, and a tome is valid only for the exact meshes it was made with. This includes the meshes
of game cells around an exterior cluster, whose shapes the tome lists where they reach in.

A terrain target's box is the game cell's square by the height range of its terrain. Boxes of
exterior targets are clipped to the cluster's square grown by 32 units on x and y, in the generator's tomes
with an [exception](Algorithm.md#targets).

### Draw limits

Each 0x48 record is the box again with two squared distances:

| Offset | Type  | Meaning                                  |
| ------ | ----- | ---------------------------------------- |
| 0x00   | 3 f32 | low corner                               |
| 0x0C   | f32   | near distance squared, 0 for none        |
| 0x10   | 3 f32 | high corner                              |
| 0x1C   | f32   | far distance squared, `FLT_MAX` for none |

A target is drawn only while the squared distance `d2` from the eye to its box satisfies
`near <= d2 < far`. The limited targets of the base game have a far distance of 4096 units. Some of
the base game's tomes have no 0x48 section.

## Target lists

A cell's target list is a set of runs of consecutive target indices. Each value of the 0x58 array is
`length << k | start`, where `k` is the width of the start from the header. A cell names its first
run and its number of targets. It takes runs from there until their lengths add up to that number,
so two cells may share runs, and one cell's list may lie inside another's.

- A cell whose number of targets is 0 shows nothing. It is still walked through.
- A run of length 0 stands for the rest of the cell's targets. The base game's tomes have none.
- The width of an entry is not stored on its own. It is the sum of the two widths in the header, and
  a wrong length width makes the game misread every run.

## Blocks

Offsets inside a block are relative to its start.

| Offset | Type  | Meaning                                                                                                   |
| ------ | ----- | --------------------------------------------------------------------------------------------------------- |
| 0x00   | 6 f32 | the tile's box, low corner then high corner                                                               |
| 0x18   | u32   | bits 0 to 3 the width of a locator leaf; bits 4 and up the locator's code length in bits, twice its nodes |
| 0x1C   | u32   | offset of the locator codes                                                                               |
| 0x20   | u32   | offset of the locator leaves                                                                              |
| 0x24   | u32   | number of entries in the locator palette                                                                  |
| 0x28   | u32   | offset of the locator palette, 0 for none                                                                 |
| 0x2C   | u32   | block length `<< 8`, bit 0 set for a leaf tile and clear for a coarse block                               |
| 0x30   | f32   | portal growth, 16 in the base game                                                                        |
| 0x34   | u32   | number of cells, with the number of components `<< 16` for a leaf tile                                    |
| 0x38   | u32   | offset of the cells, 0x50                                                                                 |
| 0x3C   | u32   | offset of the portals                                                                                     |
| 0x40   | u32   | offset of the plane tree nodes                                                                            |
| 0x44   | u32   | number of plane tree nodes                                                                                |
| 0x48   | u32   | offset of the planes                                                                                      |
| 0x4C   | u32   | number of planes                                                                                          |

The cells, padded to 16 bytes, the portals, and the locator follow. A coarse block has no locator,
and its locator fields are 0. Portal growth is how far a portal is widened when it is walked, see
[Occlusion.md](Occlusion.md#portals).

### Cells

A cell is 36 bytes:

| Offset | Type  | Meaning                                                                             |
| ------ | ----- | ----------------------------------------------------------------------------------- |
| 0x00   | u32   | index of its first portal                                                           |
| 0x04   | u32   | number of portals                                                                   |
| 0x08   | u32   | index of its first target run                                                       |
| 0x0C   | u32   | number of targets                                                                   |
| 0x10   | u32   | its component; in a coarse block with several, the index of its first component run |
| 0x14   | u32   | 0; in a coarse block with several components, their number                          |
| 0x18   | 6 u16 | its box quantised over the tile: low y, low x, high x, low z, high z, high y        |

A component run is `length << s | start`, where `s` is the width of the start from the header.

### Portals

A portal is four u32:

| Word | Bits     | Portal                                                  | Gate                                               |
| ---- | -------- | ------------------------------------------------------- | -------------------------------------------------- |
| 0    | 29 to 31 | face number                                             | 0                                                  |
| 0    | 28       | set for a boundary face                                 | 0                                                  |
| 0    | 27       | 0                                                       | 1                                                  |
| 0    | 26       | set when the neighbour is in a coarse block             | same                                               |
| 0    | 0 to 25  | item of the neighbour, all ones for a boundary face     | same                                               |
| 1    | 16 to 31 | neighbour's cell index, 0 for a boundary face           | same                                               |
| 1    | 0 to 15  | position of the face, quantised                         | 0                                                  |
| 2    |          | rectangle on axis `(axis + 1) % 3`: `low << 16 \| high` | `start << 12 \| count` in the door indices at 0x78 |
| 3    |          | rectangle on axis `(axis + 2) % 3`: `low << 16 \| high` | `start << 12 \| 2` in the points at 0x70           |

A portal is one-way. Seeing in both directions takes a portal in each of the two cells. A gate gives
its box by two points, low and high corner. In the base game's tomes 0x70 also holds polygons, which
component portals with bit 27 of word 0 refer to and no gate does.

Each door id in 0x6C is `0xFE000000` with the low 24 bits of the door reference's form id. The index
list at 0x78 starts with one entry per door, which a gate of a single door refers to, and the sets
of gates with several doors follow.

### Locator

The locator's codes have the form of [tree codes](#tree-codes). Its split positions come from the
palette: a f32 per node in breadth-first order, 0 at a leaf, for as many nodes as the palette has. A
node past the end of the palette splits its box in the middle. A tree of middle splits alone
therefore needs no palette, and one other split costs an entry for each node before it.

The leaves are a bit array of width `w`, in the order of the leaf nodes:

| Value                  | Meaning                                  |
| ---------------------- | ---------------------------------------- |
| `2^w - 1`              | solid                                    |
| `2^(w-1)` to `2^w - 2` | root `value - 2^(w-1)` in the plane tree |
| below `2^(w-1)`        | cell index                               |

A plane tree cuts a leaf by planes that are not axis-aligned. A plane is 4 f32 `n, d`, and a point
with `n . p + d < 0` is on the left. A node is four u16: plane, flags, left, right. Flag bit 14
marks the left child as a cell and bit 15 the right. Nodes may be shared between trees. The
generator writes no plane trees.

## Components

A component is 5 u32: the first and the number of its records in 0x84, then the box of its cells
quantised over the tome as six u16, packed `low y | low x << 16`, `high x | low z << 16`,
`high z | high y << 16`.

A component portal is 4 u32: `face << 29 | destination component`, `0xFFFF << 16 | plane`, and two
rectangles as in a portal, quantised over the tome. The base game often has several for the
same face, component and plane. The generator writes one, around all the portals there. The game's portal query reads
none of the 0x60, 0x80 and 0x84 sections.

## Tome borders

The game joins the tomes of neighbouring exterior clusters through these two sections.

A 0xA4 record belongs to one leaf tile:

| Word | Meaning                                                                                         |
| ---- | ----------------------------------------------------------------------------------------------- |
| 0    | first face tree `<< 3 \|` number of face trees; 0 for a tile that does not touch the tome's box |
| 1    | file offset of the map onto coarse blocks, 0 for none                                           |
| 2    | bits per value of the map                                                                       |
| 3    | number of coarse blocks above the tile                                                          |

The map is a bit array. The value at `m * cell + j`, where `m` is word 3, is the cell that holds
`cell` in the `j`th coarse block above the tile, nearest first.

There is one 0xA8 record per side of a leaf tile that lies on the tome's box, tiles in item order
and sides in the order of the face numbers. Its tree divides that side among the cells behind it:

| Offset | Type | Meaning                                                                                |
| ------ | ---- | -------------------------------------------------------------------------------------- |
| 0x00   | u32  | bits 0 to 2 the width of a leaf, bit 5 set, bits 6 and up the number of internal nodes |
| 0x04   | u32  | file offset of the codes                                                               |
| 0x08   | u32  | file offset of the leaves                                                              |
| 0x0C   | u32  | number of palette entries                                                              |
| 0x10   | u32  | file offset of the palette, 0 for none                                                 |

A leaf holds a cell index, or all ones where the side is closed. A record of zeros is a side that is
closed everywhere.

## Limits

| Limit                            | Value     | When it is exceeded                                              |
| -------------------------------- | --------- | ---------------------------------------------------------------- |
| locator nodes in a leaf tile     | 65,536    | the generator's writer refuses it                                |
| cell a face tree can name        | 126       | the side in front of a higher cell can only be written as closed |
| doors of one gate                | 4,095     | the count does not fit its 12 bits                               |
| gate points, and entries of 0x78 | 1,048,576 | the start does not fit its 20 bits                               |
| cells in a coarse block          | 65,536    | the index does not fit its 16 bits                               |
| cells in a leaf tile             | 16,384    | the generator's writer refuses it                                |

**Locator nodes.** The generator stops at 57,344 nodes a tile. The base game's largest locator has
44,469.

**Cells.** The base game's leaf tiles have at most 95 cells.

**Portals.** The generator stops joining cells at 120 portals a cell.

## Rules for a writer

- Neither the checksum nor the file size protects against a damaged file: the game does not check the CRC.
- The game trusts every offset. A truncated file, or one whose block offsets are wrong, crashes it.
- When a tome has a wrong magic, every target of the game cell is hidden.
- The eye has to be in a cell, or nothing is drawn from previs. Space a camera can reach must not be
  solid.
- To be drawn, a combined shape or a reference in XPRI must be a target and be in the lists of the
  cells that see it. The game draws no combined shape, listed reference or terrain that
  no walked cell lists.
- A cell's portals into its own tile belong before all others. Another order is valid but makes the
  walk visit cells more often, see [Occlusion.md](Occlusion.md#portals).
- A gate leads to a cell of its own tile. The generator's writer refuses any other.
- The boxes of exterior tomes must not overlap: a plane that cuts no tome has to separate them. The
  box of an interior tome is that of its targets, rounded out to multiples of 512.
- A closed side in a face tree blocks the view in both directions across the border.

## Unknown

- What the f32 at 0x10 and bit 4 at 0x54 mean.
- Why the base game's tomes leave out a few shapes of combined meshes that lie inside the tome's
  box.
- The most cells a leaf tile can have before the game fails to load it. Tiles of about two thousand
  cells and more can fail.
- Whether the game reads wrong cells or crashes when a leaf tile has more than 65,536 locator nodes.
- Whether a query has 4,096 slots for the tiles of all loaded tomes, two for each internal item it
  opens, and fails when they run out.
- Whether a cell with hundreds of portals loses its view, and at which number.
- What, if anything, reads the component sections at 0x60, 0x80 and 0x84.
- How the polygons in 0x70 are to be read.
