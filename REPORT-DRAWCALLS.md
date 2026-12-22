<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Draw calls against vanilla (2026-12-22)

Branch `draw-calls` at `6c8a9c0`, built on main `289a290`. Every number comes from the offline emulator and pixel
oracle, as asked. None of it is checked in the game at this commit.

## Result

"Drawn" is targets the emulated query draws, summed over views, compared per site with vanilla's own tome.

| set | drawn against vanilla | visible px hidden, ours / vanilla | standing bodies hidden, ours / vanilla |
|---|---|---|---|
| sample, 60 sites, 1330 views | -1.1% (95% -4.4% to +2.4%) | 52,241 / 114,732 | 87,619 / 96,102 |
| trouble, 13 sites, 174 views | -1.9% | 4,552 / 20,910 | 16,810 / 19,227 |

The first runs of this work, on the defaults of the time, gave +6.6% on the sample (`dc-s-def`) and +28.3% on the
trouble set (`dc-t-base`). Main was merged in three times since, so not all of the difference is this branch's.

Read it with these limits:

- The sample's interval spans zero. The lead is real on the totals (485,472 against 489,895) but small per site.
- Exteriors carry it: about -2.9% over 41 sites, against +6.5% over 19 interiors.
- Six trouble sites still draw more than vanilla: farharbor +21.5%, nukaworld_gate +19.0%, trinity_tower +10.3%,
  downtown +7.8%, sanctuary +7.2%, boston_common +6.1%.
- The query walks more cells than vanilla's: +65% on the sample (706,377 against 417,060) and +49% on the trouble
  set, with +72% and +34% portal records. That is CPU time in the game, which the emulator does not price.
- Rays that end beyond the depth the query wrote number 709,082 against vanilla's 138,721 on the sample. The body
  count above is the part of that which would hide someone standing there; the rest is depth written short by less
  than a body.

## How correctness is scored

- Visible px hidden: pixels of targets the oracle renders that the query leaves out. The bench sets aside 32 sample
  views where vanilla itself hides over 1% of the frame.
- Standing bodies hidden: `pvb-harness depth` casts view rays to permanent occluders and compares with the depth the
  query writes, which is what hides actors and loose objects no tome lists. A ray counts when a box 64 wide and 128
  high in front of its surface has nothing written as far as its near side. New in this branch, with counts of rays
  short by over 32, 128 and 512 units.

## What changed

1. A closed face opens only when at least 10 lost eye and target pairs need it; behind fewer, the targets are listed
   in the cell before it (`min_pairs`). Solid cells a sight line crosses are cut to the voxels it passes instead of
   being opened whole. A surface up to 4 voxels past a closed face is listed on the near side.
2. An exterior cube is left as one cell only when no line of voxels through it has solid between free. Before, a
   wall with a window sat inside one cell and ended no sight. One Lexington view went from 2,559 drawn to 14; the
   trouble set went from +7.9% to -3.5% at the pair threshold then in use.
3. Coarse cells merge only while the merged list has at most 4 targets more than the longer of the two.
4. An exit is kept at most 8 units past the rays that take it (`exit_margin`).
5. A cell lists a target only where it has a free voxel near the triangle. A one voxel slab of wall or ceiling used to
   list everything along its whole box. Interiors went from +9.1% to +6.5% with no change to the cells.

The pair threshold is the dial between draws and depth. At 24 the sample drew 1.8% less than vanilla before change 5
but hid 128,452 bodies against vanilla's 96,102. 10 is the highest value tried that stays under vanilla on bodies.

## Tried and not kept

- Finer voxels, smaller or larger cubes, stricter voxel cover, lists from rays alone, counting pairs over patches of
  faces, extra eyes in front of closed faces: all drew more or hid more.
- Cube cells for interiors: +9.1% against +6.5% for the layers.
- Always opening the faces of the cell an eye stands in: +2 points of draws.

## Next lever: interior cell size

Vanilla cuts large rooms into pieces, so the far end of a room is reached through a narrow part of the screen. Ours
leaves a room as one cell. Halving open cells over a cap, at a plane whose two sides are alike, gives on the sample:

| cap, voxels | interiors | exteriors | cells walked | visible px hidden |
|---|---|---|---|---|
| none | +6.5% | -2.9% | 706,377 | 52,241 |
| 16 | +2.4% | -2.5% | 849,815 | 375,749 |
| 8 | -1.5% | -1.6% | 1,174,392 | 233,828 |

At cap 8 two exterior views also fail outright, with no cell to start from.

Not merged, for two reasons. It should apply to interiors only, where it would still walk 2.6 to 5 times vanilla's
cells. And one view breaks: DBTechHighSchool02 at 8438,-393,323 heading 4 hides 363,942 px at cap 16. The camera
there is 3 units from a wall, inside a voxel that counts as solid, in a thin cell whose only exits are off to the
side. The cap does not create that cell; it shifts the tile layout so that the ordinary partition does. The same
weakness exists today wherever a camera spot lands in such a cell, and the default hides 1,126 px at this one.
Fixing it needs wall voxels a camera can stand in to lead into the free space beside them, which exits per cell
cannot express without giving those voxels cells of their own.

The patch and notes are in `~/Projects/Scratch/previsibine-generator/misc/draw-calls-cap`.

## Reproducing

    S=~/Projects/Scratch/previsibine-generator
    sh $S/util/dc_bench.sh sample TAG          # also: trouble
    python3 $S/util/dc_depth.py TAG && python3 $S/util/dc_depth_sum.py TAG
    python3 $S/util/dc_cmp.py TAG OTHER --sites 12

Runs behind the table: `dc-s-free2` and `dc-t-free2` under `$S/data/bench/runs`.
