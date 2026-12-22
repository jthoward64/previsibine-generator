<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Draw calls against vanilla (2026-12-22)

Branch `draw-calls`. Numbers come from the offline emulator and pixel oracle, as asked.

## Result

At `91ac44f`. Not game-tested at this commit; see "Open in game".

| set | drawn against vanilla | visible px hidden, ours / vanilla | cells walked, ours / vanilla |
|---|---|---|---|
| trouble, 13 sites, 174 views | -3.7% per site, -2.4% in total | 33,847 / 115,380 | 217,786 / 96,947 |
| sample, 58 of 60 sites | -3.3% per site (95% -5.8% to -0.6%) | 5,766,563 / not totalled | not totalled |
| sample, all 60 sites | -1.8% in total (481,118 / 489,895) | see below | 897,123 / 417,060 |

Two sample sites ran out of GPU memory beside another session's job and were benched on their own afterwards: they draw
+3.4% and -0.6% and hide 0 px. So the per site figure is over 58 sites until the set is run whole. Hidden px are over the
views whose camera is outside geometry; 5 of the sample's hide over 0.1% of the frame. Standing bodies hidden 79,427
against vanilla's 93,305 over the same 1,250 views; rays whose depth is short by over 512 units 50,185 against 72,643.
With every loaded tome ours the last run is from `fa22b0f` (-5.3%, 95% -10.5% to +0.2%), before most of this.

### Solid layers in open cells

Three Nuka World sites held all of the excess at `fdb7c9a`. In the worst view (ours 2,649 drawn, vanilla 938) a strip of a
cell stood across a thin diagonal wall: 52 of its 72 voxels were solid, and its free ones were all behind the wall. Faces
opened into its solid front layer for rays that skim the wall, and the walk then left by the exits behind the wall.

- Peel: an open cell is cut down to the box of its free voxels.
- Join: a cell carved out of solid for a sight line is one tome cell with the cell of its tile it shares the most open
  area with. Without it the peel makes 2.3 times the cells, most of them single voxels.

| six worst exterior sites | drawn | leaf tiles | cells walked |
|---|---|---|---|
| neither, 64 cells a tile | +4.8% | 2,520 | 179,891 |
| peel | -0.8% | 5,067 | 250,232 |
| peel and join, 64 | +2.8% | not kept | 151,726 |
| peel and join, 128 | +0.8% | 2,396 | not kept |
| peel and join, 256 (used) | -0.3% | 1,164 | 161,776 |
| peel and join, 400 | -0.8% | 703 | not kept |

Vanilla has 633 tiles there and walks 74,322. Joining free neighbour cells, even ones with identical lists, costs draws
and was dropped. All of this is for exterior clusters only: in interiors peel and join draw more (+3.0% against -1.9%).

### Tile limit

The game's query fails when the loaded tomes hold more than about 4,000 leaf tiles (hypothesis: 4,096), so 4,000 is the
limit over any 3 by 3 clusters. `fa22b0f` broke it in 25 of 278 windows. Exterior tiles now hold up to 256 cells: 4,559
tiles against vanilla's 4,104 on 39 sample tomes, most 336 in one. Vanilla's largest leaf block has 95 cells, which is its
builder's cap and not the game's: 190 loads and answers in game. Ours now reach 282, which has not been tried.

How the sample got from -1.0% (`4e92f57`) to -2.3% (`fdb7c9a`):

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

- Trinity Tower (Commonwealth 0_-6) drew almost nothing with this branch at `4e92f57` and `90350a0`. The cause is the tile
  limit: one of our tomes among main's neighbours works. `91ac44f` should pass with room, to be confirmed.
- Leaf blocks of up to 282 cells, the peel and the join have not been in the game.
- Skin cells work in game (Concord 0 px hidden against main's 90,121, Beacon Hill 0 against 205,053).
- Four views were worse than main at `90350a0` and are not explained yet: two at Corvega, one in Mechanist's Lair, one
  in the south west wilderness.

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

Runs behind the Result table: `dc-s-v12`, `dc-2-v12` (the two sites), `dc-t-v12`, `dc-st-v6`; before the peel `dc-s-v11`,
`dc-t-v11`; the steps `dc-s-v8`, `dc-s-k16`, and the count
alone `dc-s-m10` to `dc-s-m50`, `dc-t-m30`. Earlier: `dc-s-v5`, `dc-t-v5` (`dc_score.py RUN`, `dc_reach.py RUN` the dead cells),
and `dc-s-v3p1x8`, `dc-s-v3p2`, `dc-s-v3p4`, `dc-s-v3` for the
thresholds, under `$S/data/bench/runs`.
