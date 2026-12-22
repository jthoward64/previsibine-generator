<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Draw calls against vanilla (2026-12-22)

Branch `draw-calls`. Numbers come from the offline emulator and pixel oracle, as asked.

## Result

At `fdb7c9a` (main `170cfd8` merged). Not game-tested at this commit; see "Open in game".

| set | drawn against vanilla, per site | visible px hidden, ours / vanilla | cells walked, ours / vanilla |
|---|---|---|---|
| sample, 60 sites, 1330 views | -2.3% (95% -5.2% to +0.7%) | 5,767,887 / 6,302,876 | 918,766 / 417,060 |
| trouble, 13 sites, 174 views | +3.9% | 33,777 / 115,380 | 239,676 / 96,947 |
| sample with every loaded tome ours (`fa22b0f`, before the exit rule) | -5.3% (95% -10.5% to +0.2%) | not scored for neighbour tomes | 1,988,277 / 393,269 |

Hidden px are over the views whose camera is outside geometry (1,304 of the sample's, 170 of the trouble set's);
views over 0.1% of the frame: sample 5 against vanilla's 20, trouble 2 against 3. Sample exteriors draw 444,133
against 442,451 and interiors 45,879 against 47,444. Standing bodies hidden 80,989 against vanilla's 96,102; rays
whose depth is short by over 512 units 49,030 against 74,309.

How the sample got from -1.0% (`4e92f57`) to -2.3%:

| step | per site | note |
|---|---|---|
| merge of main (`max_side` 16) | -0.2% | main's choice: 16% less walk for more draws |
| a ray ending within 16 units past an exit is not through it | -0.7% | hidden px unchanged; interiors +4.4% to +2.7% |
| an exit under 30 rays and under half of those aimed is closed | -2.3% | trouble +8.4% to +3.8% |

### Exits few rays use

In the worst view (Commonwealth_0_0 2946,3466,819 heading 283: ours 1,653 drawn, vanilla 208) 1,474 of 2,163 walked
cells were dead, and one dead region of about 400 cells behind a ruined wall held about 840 of the draws. It was
entered through many openings of 5 to 15 screen squares each. `reach` now prints the rays aimed at and through each
exit of a cell: the cell behind the wall had exits used by 4 of 11, 3 of 5, 5 of 7 and 14 of 33 rays, out of about 54
million cast, and each kept a rect of up to 85 by 224 units. They are real sightlines, and almost nobody has them.

A count alone is not a safe test. With 30 as the only test the sample reaches -3.4%, but Vault 114's hall, where
sample eyes are thin, has real doorways crossed by 8 to 120 rays, and one trouble view there went from 8,232 to
362,460 hidden px. What does differ: at a real opening nearly every aimed ray passes (11 of 11, 120 of 120), at a
crack a minority. Requiring both costs 6,448 px over the sample's 1,290 standing views and 20,652 over the trouble
set's 162, all of the latter in that one vault view (28,305 px, where vanilla hides 90,333).

Also tried on four sites and dropped: the share alone (+10.2% to +7.1%, where the count alone reaches +1.8%),
counting per pair of cells instead of per door, and sparing exits that a nearby eye uses (both lost the vault view
the same). The evidence is thin everywhere: 256 rays per eye. Sampling aimed at found exits would make the rule
sound and let it go further.

### Cameras against walls

A camera 3.7 units from a corridor wall in ConcordFactory stood in the wall's own voxel layer, a cell with neither
the wall nor the corridor in it, and lost 635,992 px. Solid voxels beside another cell's free ones now go, through
extra locator leaves, to a cell of their own that nothing leads into: it leads one way into those cells and lists
what reaches its voxels. That view loses 0 px. These cells cost about 40% of a tome's bytes (their face records and
the locator leaves), so they are a setting, on for interiors and off for exterior clusters, where they fixed no
view: sample tomes 212 MB to 170 MB with the same draws and hidden px.

### Open in game

- Trinity Tower (Commonwealth 0_-6) draws almost nothing with this branch at `4e92f57` and `90350a0`: the query
  does not start. The cluster has 952 tiles against main's 499. Capping coarse blocks and skin cells at `cell_cap`
  (they had reached 577 and 265 cells) did not fix it. The culling session is isolating it.
- The exit rule and the interiors-only skin cells have not been in the game.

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

- Visible px hidden: pixels of targets the oracle renders that the query leaves out. A view counts when its camera
  is outside geometry: at most 15% of 256 rays from it pass a back face first, the rule the generator drops its own
  sample eyes by (`dc_eyes.py` writes `data/bench/eyes2.tsv`, `dc_px.py` totals). 26 sample views fail it, among them
  a camera inside a subway car's wall. "Standing" views also have a floor within 200 units under the eye.
- Standing bodies hidden: `pvb-harness depth` casts view rays to permanent occluders and compares with the depth the
  query writes, which is what hides actors and loose objects no tome lists. A ray counts when a box 64 wide and 128
  high in front of its surface has nothing written as far as its near side.
- The bench swaps only the camera's tome for ours. `bench.py --stitched` takes ours for every loaded tome of a
  sample exterior (297 tomes); 71% of an exterior view's draws come from neighbour tomes.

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

## Reproducing

    S=~/Projects/Scratch/previsibine-generator
    sh $S/util/dc_bench.sh sample TAG          # also: trouble
    python3 $S/util/dc_depth.py TAG && python3 $S/util/dc_depth_sum.py TAG
    python3 $S/util/dc_cmp.py TAG OTHER --sites 12

    $S/util/dc_lair.sh HARNESS TAG mechanist_lair 'x,y,z,heading,pitch'   # build one interior, depth at poses

    sh $S/util/dc_bench.sh sample TAG --stitched --jobs 2         # every loaded tome ours, own timeout needed
    PVB_BIN=HARNESS python3 $S/util/dc_eyes.py TAG && python3 $S/util/dc_px.py TAG --top 10
    DC_POSE=x,y,z,heading PVB_REACH_GRID=1 PVB_REACH_EYE=1 PVB_BIN=HARNESS python3 $S/util/dc_reach1.py TAG SITE POSE

Runs behind the Result table: `dc-s-v11`, `dc-t-v11`, `dc-st-v6`; the steps `dc-s-v8`, `dc-s-k16`, and the count
alone `dc-s-m10` to `dc-s-m50`, `dc-t-m30`. Earlier: `dc-s-v5`, `dc-t-v5` (`dc_score.py RUN`, `dc_reach.py RUN` the dead cells),
and `dc-s-v3p1x8`, `dc-s-v3p2`, `dc-s-v3p4`, `dc-s-v3` for the
thresholds, under `$S/data/bench/runs`.
