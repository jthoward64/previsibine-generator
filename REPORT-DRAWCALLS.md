<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Draw calls against vanilla (2026-12-22)

Branch `draw-calls`, built on main `289a290`. Numbers come from the offline emulator and pixel oracle, as asked. The
one game result is the culling session's pass on `a286756`, which is why this report was rewritten.

## Result

With depth written honestly, this branch does not beat vanilla on draws. It hides far less than vanilla does.

| set | drawn against vanilla | visible px hidden, ours / vanilla | standing bodies hidden, ours / vanilla |
|---|---|---|---|
| sample, 60 sites, 1330 views | +1.9% (95% -1.6% to +5.4%) | 11,004 / 114,732 | 59,229 / 96,102 |
| trouble, 13 sites, 174 views | +7.8% | 292 / 20,910 | 11,132 / 19,227 |

Exteriors are at +1.6% and interiors at +5.3% on the sample. The query walks about twice vanilla's cells (841,878
against 417,060).

An earlier state of this branch (`a286756`) drew 1.1% less than vanilla on the sample, and with the interior cell cap
3.5% less. Both relied on leaving closed any face that fewer than 10 sampled eye and target pairs needed, with the
targets listed on the near side. In the game that hid things: in Mechanist's Lair at -4720,7968,1817.2 a rock wall and
an object on a table seen through a broken window vanished. Nothing past a closed face is walked, so no depth is
written there, and whatever no tome lists is culled against the nearer depth. Offline the same view had 21% of its
rays end beyond the written depth; with every needed face open, none by more than 128 units.

My depth score had this and I misread it. Summed over the sample the branch hid fewer bodies than vanilla, but
vanilla's total is nearly all exterior. In interiors vanilla hides 1,593 over 19 views and the pair rule hid 81,912
over 75. Scores must be read per kind and per view.

The threshold is now 1 for interiors (every face a pair needs is opened) and 2 for exteriors, the highest value no
worse than vanilla on every depth measure:

| exterior threshold | drawn against vanilla | views with a hidden body, of 958 | rays over 128 short |
|---|---|---|---|
| vanilla | | 115 | 111,748 |
| 1 | +3.9% | 66 | 57,273 |
| 2 | +1.6% | 94 | 83,726 |
| 4 | -0.4% | 151 | 124,428 |
| 10 | -2.9% | 252 | 198,063 |

The pair rule is worth about 7 points of draws. Getting them back needs a way to walk the cells behind a pinhole
without drawing their whole lists, which the runtime's rule (a walked cell draws what it lists under its coverage)
does not offer as it stands.

Interiors still hide 48,102 bodies over 22 views with the rule off, against vanilla's 1,593 over 19. I have not
dissected those views.

## How correctness is scored

- Visible px hidden: pixels of targets the oracle renders that the query leaves out. The bench sets aside 32 sample
  views where vanilla itself hides over 1% of the frame.
- Standing bodies hidden: `pvb-harness depth` casts view rays to permanent occluders and compares with the depth the
  query writes, which is what hides actors and loose objects no tome lists. A ray counts when a box 64 wide and 128
  high in front of its surface has nothing written as far as its near side. New in this branch, with counts of rays
  short by over 32, 128 and 512 units.

## What changed

1. Solid cells a sight line crosses are cut to the voxels it passes instead of being opened whole. A surface up to 4
   voxels past a closed face is listed on the near side.
2. An exterior cube is left as one cell only when no line of voxels through it has solid between free. Before, a
   wall with a window sat inside one cell and ended no sight. One Lexington view went from 2,559 drawn to 14.
3. Coarse cells merge only while the merged list has at most 4 targets more than the longer of the two.
4. An exit is kept at most 8 units past the rays that take it (`exit_margin`).
5. A cell lists a target only where it has a free voxel near the triangle. A one voxel slab of wall or ceiling used to
   list everything along its whole box.
6. In interiors, open cells that hold solid voxels and are over 8 voxels long are halved at a plane whose two sides
   are alike (`max_side`), after the partition is settled, so the far part of a room is reached through less of the
   screen. Worth about 9 points in interiors, measured at the old threshold. It costs cells: Mechanist's Lair has
   59,888 against main's 6,583 and
   a 15 MB tome with both changes. `PVB_MAX_SIDE=16` gave under half the cells for about 4 points, also at the old
   threshold.
7. `min_pairs` exists as a setting, at 1 and 2 as above.

## Tried and not kept

- Finer voxels, smaller or larger cubes, stricter voxel cover, lists from rays alone, counting pairs over patches of
  faces, extra eyes in front of closed faces: all drew more or hid more.
- Cube cells for interiors: +9.1% against +6.5% for the layers.
- Always opening the faces of the cell an eye stands in: +2 points of draws.

## Known weak spot

A camera within a few units of a wall can be inside a voxel that counts as solid, in a thin cell whose exits are off
to one side. DBTechHighSchool02 at 8438,-393,323 heading 4 is the example: which cell that spot falls in depends on the
tile layout, and some layouts hide over 100,000 px there. Fixing it needs wall voxels a camera can stand in to lead
into the free space beside them, which exits per cell cannot express without giving those voxels cells of their own.

## Reproducing

    S=~/Projects/Scratch/previsibine-generator
    sh $S/util/dc_bench.sh sample TAG          # also: trouble
    python3 $S/util/dc_depth.py TAG && python3 $S/util/dc_depth_sum.py TAG
    python3 $S/util/dc_cmp.py TAG OTHER --sites 12

    $S/util/dc_lair.sh HARNESS TAG mechanist_lair 'x,y,z,heading,pitch'   # build one interior, depth at poses

Runs behind the tables: `dc-s-v4`, `dc-t-v4`, and `dc-s-v3p1x8`, `dc-s-v3p2`, `dc-s-v3p4`, `dc-s-v3` for the
thresholds, under `$S/data/bench/runs`.
