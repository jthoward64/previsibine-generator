<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Umbra builder stages (from its log and the resulting tomes)

Source: the log the CK's Umbra builder writes next to each run (`log.txt`), plus the scene and tome of
the same run. Observed on 000179F4 variants and a clone scene. This documents behaviour only.

## Stages in the log, in order

| Log line | Meaning (hypothesis unless stated) |
| --- | --- |
| `T: 512 O: 128 H: 16 B: 100` | Settings. `T` is the tile size, equal to `f32@0x0C` and the `T` in the tome's settings string. `O` is the smallest occluder (JSON `smallest occluder` 128, settings string `SO`). `H` is the smallest hole (JSON `smallest hole` 16, settings `SH`, and `f32@B+0x30` of every 0xA0 block). `B` is the backface limit (100, settings `BF`). |
| `Tile grid 8x8x4 (at 12,12,0) created for scene: 4 tiles (0 empties not included)` | The scene is cut into tiles of `T` units on a grid. Only tiles that contain geometry are computed. The grid size is the extent in some smaller unit (here 1536 to 2560 on X and Y, which is 12 to 20 in units of 128). |
| `Using 4 threads to compute 4 tiles` | Tiles are processed independently, so the work is parallel by tile. |
| `N/N cells reachable after global analysis` | Free-space cells found in the tiles, all of which were reachable. The tome's node count is smaller than this number: 24 nodes for 28 cells, 31 for 39. |
| `collapsed leaf tiles 4 => 1` | Neighbouring tiles that need no separate treatment are merged. The tome then has one 0xA0 block for the merged region (`u32@0x38` is 1). |
| `Generating LOD tiles`, `Connecting LOD tiles` | Coarser tiles are generated and connected, which is probably where the per-block `0x9C` float steps (about 2^(k/3)) come from. |
| `Compressing lists`, `Average index range size: 16.92` | The index lists are compressed. The average range size is a statistic of the data stored in 0x58 and 0xA8. |
| `object list: 48 B, cluster list: 0 B` | Sizes of two lists in the output. |
| `created tome with 1 tiles, 25 targets and 0 gates` | Final counts: tiles = `u32@0x38`, targets = `u32@0x40`. Gates were 0 in every run seen. |

## Findings

- Tile count in the tome (`u32@0x38`, hypothesis in the older notes) is the number of tiles after
  collapse, confirmed by the log in both runs where 4 tiles collapsed to 1.
- Targets in the tome equal the number of scene objects, so the 9 cloned references and 16
  precombined meshes of one cell give 25 targets.
- Each run sets `output tome match: true` in the scene JSON. Other JSON fields (`world size` 0,
  `cluster size` 0, `hierarchy detail` 1, `object group cost` 0, `minimum accurate distance` 0) are
  constant across all runs so far, so their effect is unmeasured.
- The builder is deterministic: identical scene and settings give identical tome bytes.

## Worked example: one flat quad (cell 058955, CK-built)

The scene holds one object, a 256 x 256 quad (9 vertices, 8 triangles, `z = 0` locally) translated to
world `(-368..-112, -256..0, z = -32)`. Tile grid `4x4x8 (at -4,-4,-4)`, 2 tiles collapsed to 1, 7 cells
reachable, tome of 1 tile, 1 target. The tome AABB is `(-512, -512, -512)` to `(0, 0, 512)`.

Decoded cells (node boxes scaled over the block AABB, in world units):

| Cell | X | Y | Z | Where |
| --- | --- | --- | --- | --- |
| 0 | -512..0 | -512..0 | -512..-128 | below everything |
| 1 | -512..0 | -512..-256 | -128..0 | beside the quad |
| 2 | -512..-384 | -256..0 | -128..0 | beside the quad |
| 3 | -384..-128 | -256..0 | -128..-48 | directly under the quad |
| 4 | -384..-128 | -256..0 | -16..0 | directly over the quad |
| 5 | -128..0 | -256..0 | -128..0 | beside the quad |
| 6 | -512..0 | -512..0 | 0..512 | above |

Observations:

- Cells are axis-aligned boxes whose edges fall on multiples of 128, the smallest-occluder size `SO`.
  The quad covers x from -368 to -112, but the cells that sit against it span -384 to -128, i.e. whole
  128 voxels. The voxel `-128..0` is covered only 16 of 128 along X and is treated as open, so the quad
  is rounded to the voxels it mostly covers.
- Vertically the quad (a plane at z = -32) becomes a slab from -48 to -16. The cells stop 16 below and
  16 above the plane, the smallest-hole size `SH`. So geometry is thickened by `SH` on each side.
- The solid slab itself (cells 3 and 4 do not include it) is not part of any cell.
- Tile 0xA0 records give the adjacency: the top face of cell 0 lists neighbours 1, 2, 3 and 5.
- The scene tail has extra records beyond the 13 word tail seen earlier: three entries of the form
  `type, count, point(s), -1, 1, 1, 1, -1, -1` with points at about `(-197.9, -96.0, 86.0)`,
  `(-273.7, -156.7, 86.0)` and `(-384, -256, -32)`. The log line `Filtered 0/1 inside clusters` suggests
  they are view or cluster seed points. Not understood.
- CK output for this cell is 2128 bytes while the vanilla tome of the same cell is 1872 bytes, so a
  rebuild does not always reproduce the shipped file (the earlier test cell did).
