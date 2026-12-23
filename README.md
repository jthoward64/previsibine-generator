<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# previsibine-generator

Precombine and previs generation for Fallout 4 cells: placed references and the game's archives in, precombined
meshes and Umbra tomes (`.uvd`) out.

| crate | what |
|---|---|
| `previsibine` | the generator library |
| `previsibine-ffi` | its C API |
| `uvd`, `uvd-dump` | reader, writer and dumper for tome files |
| `pvb-harness` | test harness: builds, an emulator of the game's query, checks against pixel truth |

Format and runtime notes are in `docs/`; the working log is `TODO.md`.

## Results against vanilla (2026-12-23, `5f0510d`)

In game at 3440x1440, all nine loaded tomes and their meshes ours, mean of four headings per site. "On less off" is
frame time with previs on minus off within one launch; frame times of different launches differ by 3 to 10%, so that
column is the one to compare.

| site | | frame ms, previs on | on less off, ms | draws |
|---|---|---|---|---|
| Sanctuary | vanilla | 6.43 | +0.10 | 5,597 |
| | ours | 6.15 | -0.15 | 5,470 |
| Trinity Tower | vanilla | 11.91 | -6.12 | 9,049 |
| | ours | 11.56 | -6.69 | 8,724 |
| Far Harbor | vanilla | 6.80 | -0.74 | 5,027 |
| | ours | 6.10 | -1.28 | 4,617 |
| wilderness, north west | vanilla | 6.59 | +0.01 | 4,470 |
| | ours | 6.49 | -0.10 | 4,185 |

One pass, not yet repeated. Draws are 2 to 8% under vanilla.

Offline, on the emulator (camera tome ours, the rest vanilla's; 1,330 sample views and 174 known bad ones):

| | sample: drawn | visible px not drawn | trouble: drawn | visible px not drawn |
|---|---|---|---|---|
| vanilla | 489,895 | 114,732 | 101,037 | 20,910 |
| ours | 486,367 | 72,398 | 89,438 | 46,242 |

Generation: the test set (62 exterior clusters and 249 interiors) takes 38.5 to 40.3 s on 8 CPUs.

Known gaps: at Far Harbor one heading misses 6 small targets (1,555 px at 1080p) that pixel truth shows; the trouble

- From inside a Sanctuary house looking out of a window, 41 targets (40,570 px at 3440x1440, mostly trees) are not
  drawn; with `PVB_OPEN_NEAR=48` or more they are, for more draws elsewhere (not the default yet).
views lose more visible pixels than vanilla's.
