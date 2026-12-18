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
