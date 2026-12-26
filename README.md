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

## Defaults

Exteriors (`Join::exterior`, `Settings::exterior`):

- Meshes: shapes of one material in a cell are joined across references. Shadows of solid and alpha tested shapes are
  cast by stand-in shapes that only shadow passes draw, with slim vertices and instances grouped by place. Blended
  shapes and decals are not joined.
- Tomes: thin cover and small occluders are solid, narrow gaps are not sealed, and no exit is closed for being passed by
  few rays. A closed face opens for 16 lost eye and target pairs (64 before); rays that leave by a tome's sides count
  as pairs too, and pairs of eyes against a wall count for more. Targets up to 102.4 units long are not drawn from 8192
  units away (4096 before).

Interiors (`Join::interior`, `Settings::interior`): meshes are not joined. Small enclosed holes stay free, and an exit
closed by the exit rule is given back for 4 lost pairs; the targets of fewer are listed before it.

`pvb-harness` reads overrides from the environment: `PVB_X` for exteriors, `PVB_INT_X` for interiors
(`crates/pvb-harness/src/settings.rs`).

## Results against vanilla (2026-12-25, `b5f49f5`)

In game at 3440x1440, previs on, other jobs frozen, a frozen scene: vanilla's shipped meshes and tomes against ours, four
headings per site, averaged, one launch a side. Launches differ by up to 0.5 ms; this launch of ours ran 0.2 to 0.5 ms
slow at most sites with previs off too, where tomes play no part.

| site | vanilla ms | ours ms | vanilla draws | ours draws |
|---|---|---|---|---|
| Sanctuary | 5.88 | 5.75 | 5,620 | 4,353 |
| Trinity Tower | 12.18 | 8.18 | 9,047 | 4,212 |
| Far Harbor | 6.71 | 5.88 | 5,036 | 3,520 |
| Back Bay | 8.95 | 7.66 | 6,323 | 4,152 |
| Corvega plant, outside | 8.69 | 6.40 | 6,104 | 3,119 |
| Lexington | 7.90 | 6.00 | 5,722 | 3,180 |
| wilderness, north west | 6.52 | 4.72 | 4,537 | 3,248 |
| wilderness, south west | 6.64 | 5.67 | 2,622 | 1,524 |
| Institute concourse | 5.63 | 5.63 | 3,050 | 3,071 |
| Corvega plant, inside | 3.20 | 3.31 | 1,064 | 1,104 |
| Mechanist's Lair | 4.91 | 5.26 | 610 | 523 |
| Concord museum | 3.04 | 3.05 | 1,542 | 1,588 |

Previsibines Repair Pack 74.31 measured the same way is within launch noise of vanilla at all twelve sites.

### Holes

Offline: the visible pixels (3440x1440) of targets that an emulation of the game's walk does not draw, per camera pose;
a pose is bad over 2,000 px. Only poses where someone could stand count (`pvb-harness footing`: a floor or navmesh under
the eye, headroom, room about a body); about half the earlier test poses were not such places, so earlier figures here
are withdrawn. Interiors are scored with load doors drawn (`PVB_PIXEL_PLACED=1`).

| | poses | vanilla bad | Repair Pack bad | ours bad |
|---|---|---|---|---|
| 28 exterior clusters, the defaults before | 7,360 | 87 | 87 | 6 |
| 75 exterior clusters | 19,760 | not scored | not scored | 8 |
| 248 interiors | 13,884 | 168 | not rescored | 17 |

The 28-cluster row is for the defaults before 2026-12-25 (13 bad on the 75 where the present ones have 8). The exterior
scorer has not been checked for the missing doors the interior one had.

In the game, previs on against off (NVIDIA FLIP, share of the frame visibly different) at the poses scored worst: ours
is at or under vanilla at all thirteen shot. Worst of ours: a rubble yard in Commonwealth 0_-3, 1.14% (vanilla 8.24%),
and GwinnettBrewery01, 1.97% (vanilla 2.28%). The offline scorer still reports losses at a few poses where the game
shows none.

### Size and generation time

Tomes: 75 exteriors 184 MB (vanilla 129), 250 interiors 209 MB (vanilla 110).

All 325 tomes, meshes already built: 178 s on 24 threads of the development machine, a process a tome (80 s exteriors,
98 s interiors). Peak memory is 7.3 GB for the largest interior; six heavy jobs at once ran out of 18 GB.

## Known gaps

- Holes are not zero, see above. Two interior poses at the edge of where someone can stand (GwinnettBrewery01,
  ShawHighSchool01) lose something in vanilla and in ours.
- Interiors are level with vanilla, not faster: within 0.35 ms at the four checked.
- The previs query costs about 5% more CPU than with the defaults before, and more than vanilla's indoors.
- The largest tiles are within a few dozen nodes of the locator limit (57,344).
- One launch in several hangs loading InstituteConcourse, with vanilla's tomes and with ours; not shown to be unrelated
  to ours.
- 37 of 75 exterior clusters have no pixel truth of their own.
- Spot and point light shadows, the local map and bullet decals are unchecked with stand-in shapes.
- A full-set build can lose tomes to GPU out-of-memory when other programs use the card.
