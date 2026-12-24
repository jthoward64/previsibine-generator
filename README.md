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

## Results against vanilla (2026-12-24, `3a52cb9`)

In game at 3440x1440 on a quiet machine, previs on, vanilla's shipped meshes and tomes against ours: 200 frames at
each of four headings per site, averaged. Frame times of different launches differ by 3 to 10%; compare within a row, as
both sides come from one pass.

| site | vanilla ms | ours ms | vanilla draws | ours draws |
|---|---|---|---|---|
| Sanctuary | 6.39 | 5.73 | 5,597 | 4,262 |
| Trinity Tower | 12.07 | 8.79 | 9,056 | 4,721 |
| Far Harbor | 6.77 | 6.55 | 5,029 | 4,004 |
| Back Bay | 8.77 | 7.51 | 6,259 | 4,103 |
| Corvega plant, outside | 8.85 | 6.57 | 6,087 | 3,135 |
| Lexington | 8.03 | 6.21 | 5,691 | 3,296 |
| Dunwich Borers, outside | 4.21 | 4.08 | 2,971 | 2,972 |
| wilderness, north | 6.41 | 5.43 | 4,650 | 3,308 |
| wilderness, north east | 4.22 | 3.50 | 3,023 | 1,914 |
| wilderness, north west | 6.55 | 4.67 | 4,470 | 3,133 |
| wilderness, south west | 6.65 | 5.64 | 2,617 | 1,457 |

Dunwich Borers is not among the 75 rebuilt clusters, so its row shows the noise between launches. All nine loaded tomes
are ours at Sanctuary, Trinity Tower, Far Harbor and the wilderness north west and south west; at the other sites some
are vanilla's. At the ten sites with our data draws are 20 to 49% under vanilla. Far Harbor's 0.22 ms is within what
launches differ by.

### Holes

Offline, over all 75 exterior clusters, at camera poses other than those the settings were tuned on (the last choice
between candidates did use this check): the visible pixels (3440x1440) of the camera cluster's targets that an emulation
of the game's walk does not draw, summed per pose. A pose counts only if vanilla loses at most 2,000 px there, so
vanilla has none by construction.

| valid poses | over 2,000 px lost | over 20,000 px lost |
|---|---|---|
| 22,850 | 19 | 6 |

This is not a check in the game. It leaves out cameras within 32 units of an occluder, targets of neighbouring clusters,
and targets cut off where no neighbouring cluster was built. Causes found on an earlier set of tomes, not all fixed:
closed faces with few sampled pairs and eyes in solid cells. Decals lying on a wall, which no ray credited, are fixed.

### Interiors

Tested offline only, on 17 interiors (9 of them used for tuning) and 4,856 poses, with vanilla's meshes: 26 poses lose
over 2,000 px (48 with the defaults before). 7% fewer targets are drawn than with
vanilla's tomes, and about 3 times as many cells are walked.

### Generation time

55.8 s on 8 CPUs of the development machine, quiet: 10.5 s for the meshes of 75 exterior clusters, 45.3 s for 324 tomes
(the 75 clusters and 249 interiors).

## Known gaps

- Holes are not zero, see above.
- Previs on costs more than it saves at open sites: +0.38 ms at Sanctuary and +0.55 ms at Far Harbor against previs off
  (vanilla +0.08 and -0.59). It also does at Back Bay (+0.10) and in the wilderness north (+0.21). Total
  frame time is still below vanilla's.
- Joined shapes draw more indices than vanilla at Sanctuary (18.6M against 16.1M) and Far Harbor (14.3M against 13.8M).
- Spot and point light shadows, the local map and bullet decals are unchecked with stand-in shapes.
- Interiors are slower than vanilla in the game at five of seven checked (vanilla's meshes on both sides, previs on):
  Institute concourse 6.68 ms against 5.33, Corvega plant 3.10 against 2.93, Dunwich Borers 3.02 against 2.91,
  Institute tunnel 2.33 against 2.28, Mechanist's Lair 4.53 against 4.50; Concord museum 2.73 against 2.91 and
  Vault 114 3.38 against 4.03 are faster. Draws are about equal: the cost is the longer walk.
- InstituteTunnel01 draws 38% more targets than vanilla.
- A full-set build can lose tomes to GPU out-of-memory when other programs use the card.
