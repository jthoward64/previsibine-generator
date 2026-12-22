<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Draw calls against vanilla (2026-12-22)

Branch `draw-calls`. Numbers come from the offline emulator and pixel oracle, as asked.

## Result

At `08d5daf` (main `ed6fe3e` merged), with depth written honestly:

| set | drawn against vanilla | visible px hidden, ours / vanilla | cells walked, ours / vanilla |
|---|---|---|---|
| sample, 60 sites, 1330 views | -1.0% (95% -4.2% to +2.3%) | 4,845 / 114,732 | 1,183,616 / 417,060 |
| trouble, 13 sites, 174 views | +3.5% | 292 / 20,910 | 299,668 / 96,947 |

Sample exteriors are at -1.3% and interiors at +2.1%. Standing bodies hidden, ours / vanilla: exteriors 11,447 /
94,509 in 95 / 115 views, interiors 46,484 / 1,593 in 24 / 19 views. The interior figure is as it was before these
changes and nobody has looked at those views.

Pixel and depth figures leave out the bench's set-aside views and ten more whose camera is within 12 units of an
occluder (`dc_eyes.py`). DBTechHighSchool02 at 8438,-393,323 is one: the camera is 7 units from the side of a
subway car and by its render inside the wall, and that single pose moved the hidden pixel total by up to 100,000 px from build to build.

### Dead cells

`pvb-harness reach` casts the real view rays under each walked cell's coverage and marks the cells none of them gets
as far as before a permanent occluder. Nothing in such a cell can be seen, listed or not. At `d504ab5` 29% of the
cells we walked were dead and 7.5% of our draws (38,265 of 508,933) came from dead cells only; vanilla 18% and 2.7%.
Three changes came out of following those:

1. Open cells are cut where lines between their openings pass through solid inside them (`sight_cut`, 0.05 of the
   lines). The walk takes a cell's box for empty, and thin slabs were kept whole even with a diagonal wall's voxels
   standing across them: one such chain drew 950 of a view's 1,062 targets. A cut never leaves a side one voxel
   thick with both solid and free in it, since a camera by a wall is inside the wall's voxels.
2. Coarse cells merge only when the two fill 90% of their merged box. A coarse cell is the bounding box of what it
   merges, so two cells joined around a wall became a box holding the wall. Worth 1.9 points on its own, and it is
   most of the added walk (exteriors 671,453 to 879,557).
3. An exit is kept at least 2 units past its rays. With many rays the gap shrank under a unit, and a camera 5 units
   from a face crossed 0.7 units outside it (ConcordFactory, 22,474 px).

Still dead after these: far cells seen through a row of screen squares along a silhouette. A square is 1.25 degrees
wide and passes as a whole, so each occluder's edge leaks a band; I have no generator-side answer to that yet.

### What the pair rule cost

An earlier state (`a286756`) drew 1.1% less than vanilla by leaving closed any face that fewer than 10 sampled eye
and target pairs needed. In the game that hid a rock wall and an object seen through a broken window in Mechanist's
Lair: nothing past a closed face is walked, so no depth is written there, and whatever no tome lists is culled. The
threshold is 1 for interiors and 2 for exteriors since `92f345a`, the highest exterior value no worse than vanilla
on every depth measure (4 gives 151 views with a hidden body against vanilla's 115; 10 gives 252).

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
- Holding only exits with 64 or more rays to the margin: interiors +4 points of draws, and no loss fixed.
- Coarse blocks off: 4% less drawn on the five worst sites for 64% more walked.

## Cameras against geometry

A camera within a few units of a wall is inside a voxel that counts as solid, and which cell that spot falls in
depends on the tile layout. Such poses are now left out of the pixel and depth figures (see Result). The cut and the
tiles should still never leave a cell made only of such voxels; the cut holds to that, the tile splits do not check.

## Reproducing

    S=~/Projects/Scratch/previsibine-generator
    sh $S/util/dc_bench.sh sample TAG          # also: trouble
    python3 $S/util/dc_depth.py TAG && python3 $S/util/dc_depth_sum.py TAG
    python3 $S/util/dc_cmp.py TAG OTHER --sites 12

    $S/util/dc_lair.sh HARNESS TAG mechanist_lair 'x,y,z,heading,pitch'   # build one interior, depth at poses

Runs behind the tables: `dc-s-v5`, `dc-t-v5` (`dc_score.py RUN` prints them, `dc_reach.py RUN` the dead cells),
and `dc-s-v3p1x8`, `dc-s-v3p2`, `dc-s-v3p4`, `dc-s-v3` for the
thresholds, under `$S/data/bench/runs`.
