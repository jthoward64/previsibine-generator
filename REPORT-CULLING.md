<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Overculling, overdraw and speed (night of 2026-12-20/21)

Corrected on 2026-12-21. The first version said overculling was close to zero. In game it was not: screenshots with previs
on and off showed missing roads, ground and building fronts, and the benchmark shared the mistakes that caused them. All
numbers in the table are scored after fixing both, at `4cef954`. They come from the emulator (73 sites, 90 tomes), not the
game.

Corrected again later that day, twice. Hand-checked screenshots showed holes the whole-collection check could not see:
tomes built in the wrong order and swaps to missing materials (fixed at `9553f4a`, confirmed in game), then a street that
vanished behind broken window glass, because the generator and every check left out vertex alpha (fixed at `e12a61b`, not yet
tested in game). Numbers below use the corrected rule and the merged precombine generator (`b5e84be`).

## Result

The benchmark, 73 sites and 90 tomes. Both columns of ours are scored by the corrected rule:

| | before vertex alpha | now | vanilla |
|---|---|---|---|
| visible pixels hidden, sample sites | 52,779 | 31,734 | 114,732 |
| visible pixels hidden, trouble sites | 5,334 | 5,469 | not compared |
| drawn against vanilla, sample sites | +6.2% | +7.0% | - |
| cells walked against vanilla, sample sites | 2.7x | 2.7x | - |
| generating all 90 tomes | 59 s | 59 s | - |

The first version hid 1,222,137 pixels over all sites, by a rule that still left out vertex alpha.

Whole collections, every loaded tome of ours drawn and emulated together, at 17 outdoor spots visited in game. Only objects
in cells the game had loaded count:

| | last set tested in game (`seam2`) | new set (`merge`) |
|---|---|---|
| visible pixels hidden, of about 130 million | about 90,800 (16 spots) | 5,779 (0.004%) |
| of those at lexington.1 heading 0 | about 89,000 | under 100 |
| combined shapes no tome lists | 12 | 11 |

62 clusters, all meshes and tomes, take 109 s to build. The set before `seam2` hid about 3 million pixels.

Earlier versions of this report gave 13,982 pixels for the set before `seam2` and 5,445 for `seam2` itself. The first check
ignored whatever a target showed past its own tome's edge, the second took broken glass for a wall. The 11 shapes left are all in
cells beside clusters we did not build. Vanilla's tomes are in use there and name vanilla's shapes, so these can still go
missing.

Before this work the bench showed 1,174,415 hidden pixels, 4.4x the cells walked and 299 s, by the old scoring.

Vault 114, previs generation only, 12 pinned threads: CK 96.67 s (one run, timed earlier), ours before 2.07 s, ours 0.95 s
(not timed again since the corrections).

## What was wrong

- **Vertex alpha.** The game multiplies a texture's alpha by the mesh's vertex alpha before its alpha test
  (`docs/game-side.md`). We compared the texture alone, so window panes with vertex alpha 25 of 255 counted as walls, for the
  generator and for the check. The share of a shape that is cut away was also taken over the whole texture instead of the part
  the shape uses. Both are now decided per shape.
- **Build order.** A tome also lists shapes that reach in from the cells around it, by a number that depends on the combined
  meshes of those cells. Ours were built while the neighbours still had vanilla's meshes, so shapes across a border were
  listed under the wrong number or nowhere. Now all meshes are built first, then all tomes (`util/build_set.sh`). Anyone
  shipping meshes and tomes for only part of a map has the same problem at its edge.
- **Purple sidewalks.** Not previs: they were purple with it off too. Swap `036146` in Fallout4.esm puts
  `grassdried01.bgsm` in place of the sidewalk material, and no archive has that file. Our combined meshes named it anyway.
  In the 149 vanilla meshes checked, none holds such a missing name. Now the original stays. In game the purple is gone
  (280,419 pixels to 0 in the views photographed).
- **Walls that are not there.** References with an enable parent, initially disabled, on marker bases, scripted, attached or
  owned by a workshop counted as solid. The game may not draw them, so buildings behind them vanished (Boston Common). Now
  only references that are always drawn hide anything.
- **Missing terrain.** The in-game tomes were built from dumps older than a fix for cells a Creation Club or DLC plugin
  overrides, so about 42 installed clusters listed no terrain for some cells. The game never draws what no tome lists. The
  harness now refuses such dumps. The bench used good dumps.
- **Terrain from a parent worldspace.** Goodneighbor, NukaWorldAmphitheater and NukaWorldMarket take their ground from the
  parent. The dumps left it out; now it is listed under the cell's own form ID, as vanilla does. Not checked in game: none of
  the installed tomes are in those worldspaces.
- **Material swaps.** Whether something can be seen through was read from the model, not from the material a swap puts on
  it. Correct now, but it moved the bench by only about 100 px.

## What changed

- **Ray checks.** The GPU looks around from 16,384 spots per tome, 1,024 rays each. Where a ray sees a target the tome
  would hide, the generator opens the voxel faces in the way or lists the target in the cell. This is what fixed the
  overculling the first benchmark could see. The generator now requires a GPU with ray queries.
- **Exits only where rays go.** An exit from a cell shrinks to the part rays use, and closes when rays reach for it and
  none gets through. Exits can now be one-way inside a tome; tome borders are never touched.
- **Defaults.** 32 unit voxels (was 16), portals no longer padded or merged. The ray checks made the padding pointless.
- **Coarse blocks (`a926a1b`).** Exterior tomes now carry a coarse block on each internal tile, as vanilla's do: the
  cells below it merged along their widest openings, which the game walks in place of the tiles from afar. Without
  them the game walked every distant tile at full detail (at ten sites, 534 to 8,635 cells beyond 4,096 units against
  vanilla's 46 to 190). On 60 sites and 1,330 views the query walks 39% fewer cells and reads 29% fewer portal records
  for 4.1% more targets drawn; nothing visible is lost on the nine wall-leak sites. In game (three rounds, previs on
  less off, ms a frame, before and after): wild_nw +3.28 to -0.04, wild_n +3.27 to +0.44, wild_ne +2.68 to -0.08,
  sanctuary +3.93 to +2.99, farharbor +2.92 to +2.04, back_bay +1.71 to +1.40. Interiors do not get them yet: none
  was tried in game.
- **Cubes and fill, exteriors.** Cells used to be cut at the plane with the most solid, which wraps every surface in
  one-voxel layers and turns sloping ground into a stack of them: 84% of our cells at Far Harbor had a side of 64
  units or less (vanilla 20%), with 2.8 portal records a neighbour (vanilla 1.15). Exterior cells are now cut at
  surfaces and into cubes of at most 512 units, and free space the sky cannot reach (under the terrain shell, inside
  closed meshes) is made solid first. Interiors keep the layers: cubes score worse there. On 60 sites and 1,330 views,
  against vanilla, before and after: drawn +12.1% to +6.6%, cells walked +84.7% to +47.0%, portal records +255% to
  +107%. In game (one pass, previs on less off, ms a frame, measured before the cell cap below): farharbor +1.89 to
  +1.11, wild_nw and trinity_tower unchanged within noise; the game's walk time fell 45% at farharbor and 61% at
  wild_nw.
- **Cell cap.** The sight check opens cells after the 64 a tile is refined to, and nothing counted them: leaf blocks
  reached 131 cells. No leaf block in the 966 base game tomes or Far Harbor's holds more than 95, so tiles over 95
  are now split after each round of the check.
- **A camera in a solid cell** (`d99684e`) starts from the open cell beside it; with cubes it started nowhere and the
  view drew nothing (6 of 1,330 views).
- **Speed.** Tiles refine on their own and keep their budget, each `.csg` chunk is inflated once (was about 10 times),
  and rays are followed in an order that suits the cache.

## Limits

Measured on the first version, before the corrections.

- Fresh spots that had no part in a build still lose up to 0.38% of the rays that land on targets (9 tomes, 8,192 spots
  each). That is an upper bound: it needs one exact ray to get through, the game does not. Without closing exits it is
  0.35%, so nearly all of it is openings no ray happened to sample.
- Four times the spots halves that, but takes 277 s instead of 126 s and draws +8.5% instead of +5.5%, with no gain on
  the bench. `PVB_EYES=65536` turns it on.
- Overdraw varies by site. Worst: NukaWorldAmphitheater 0,-6 (+69%), DBTechHighSchool02 (+47%).

## Tried and dropped

Measured on earlier emulator versions and before the corrections, so treat the numbers as relative.

| idea | why |
|---|---|
| take targets off lists when no ray sees them | hid 189k px |
| list margin under one voxel | hid 33k px, saved nothing |
| half the spots or half the rays | hid 49k and 62k px |
| 3,000 cell budget | walks 1.9x instead of 2.8x, but draws +8.9% |

## Still open

- Against vanilla in game (one pass, three sites, cubes): even in open country, about 2.3 ms a frame behind at
  farharbor and 2.4 ms at trinity_tower. The frame waits for the walk, so walk time over the frame rate is frame time:
  about 0.7 and 0.4 ms of those gaps. The rest follows draws, 15 to 22% more than vanilla at those two sites, twice
  the gap the bench shows.
- The exterior default in game (all 62 exterior clusters of the test set, 100 paired views at 10 sites, previs off, off
  and on): every tome loads and no geometry is missing; the largest changed regions are sky, cloud shadow and water.
  Boston Common, Diamond City and Nuka-World took no views, and interiors were not re-checked in game.
- Draws by pass. Shadow casters are most of a frame's draws (trinity_tower heading 0: main pass 1,192 of 9,393) and
  ours are within 5% of vanilla's, so frame totals hid the main pass: over 12 views at three sites ours draws 33% more
  than vanilla there (35,772 against 26,964), five times the bench's gap.
- Most of that is sight through buildings at range. At farharbor 54405.6,33237.6,920 heading 0 the cell two north,
  behind a shop with open doors, draws 196 meshes with our tome and 4 with previs off, none of them on screen (main
  pass 3,767 ours, 2,890 off, 2,909 vanilla). "Previs off" is not a no-culling reference: the same cell draws 172
  meshes from 3,000 units up, so the game hides it by other means, and our tome overrides that.
- Vanilla limits 7.8% of its targets to 4,096 units, nearly all those with every side under 100 units. Copying the
  rule cut 1.4% of main-pass draws and hid a poster on a far wall at trinity_tower that the game draws with previs
  off, so it was not taken: part of vanilla's lower draw count is visible loss.
- Merging portals into bounding rects cuts records but opens walls (`PVB_MERGE_GAP`, `PVB_MERGE_WASTE`: 43% fewer
  records for 10% more drawn; `PVB_PORTAL_SQUARE` 8: 34% fewer for 11% more), so both stay off. In game the squares
  cut walk time as much as cubes and gained no frame time.
- Fill without cubes (`PVB_CUBE=0`) did not load in game: a leaf block of 433 cells, before the cap. Not retried.

- **In game.** On `seam2` the emulator matched the game's lists of drawn objects at all 16 spots compared, and the holes
  marked by hand at Boston Common and Diamond City are gone. lexington.1 heading 0 got a new one (23,243 changed pixels at
  960x540, vanilla 134): the vertex alpha mistake. **The new set, with that fix and the merged precombine generator, has not
  been in the game yet.** Mod folder: `build/ours_mod_alpha`.
- **Windows that appear only with previs on** (Boston Common heading 90) are normal: vanilla does the same.
- **Trinity Tower heading 270** changes 856 pixels against vanilla's 555, mostly at the same places. The rest is unexplained,
  as are small changes at lexington.0 and nukaworld.1 heading 0.
- **Slits.** What is left in the benchmark is mostly a few single views. The largest, DBTechHighSchool02 (10,133 pixels),
  looks through a slit about 10 units high that no sampling ray went through. Which ones get missed varies between builds.
- **Freezes.** After a jump at Back Bay the game once stopped responding for up to three minutes. Repeating the moves did not
  freeze it. Loading took 14 to 17 s on our tomes and 19 to 39 s on vanilla's, in different launches, so not a clean comparison.
- **A hang, probably older tomes.** The game hung or crashed once while loading Nuka-World's main gate with nine tomes built
  before this work (4,073 tiles, 56 MB together; vanilla's nine have 1,288 and 11 MB). The current ones load.
- **Left out of the culled counts:** 40 views from 18 spots where vanilla itself hides over 1% of the frame. Ours hides
  7.27 million px there, vanilla 9.38 million. `util/walled.py` shows many are behind one sided walls. Others are not:
  the camera is within about 10 units of a surface (ConcordFactory) or inside a model, and there both hide a lot.
- Distant LOD is tested against the depth our cells write, and nothing scores that.
- Nearly all sample views look level from standing height. Crouching, jumping and jetpacks are not scored.
- The game's query has room for 4,096 tile slots over all loaded tomes, and the emulator does not check that limit.

## Reproduce

In `~/Projects/Scratch/previsibine-generator`: runs `ord2-solid` (first version), `swap1-alpha` (before vertex
alpha, scored with it) and `merge2` (now) under `data/bench/runs`.
`util/bench.py --tag X --bin PATH` runs the bench, `util/held_out.py` the fresh spots check,
`util/holes_all.sh` whole collections, `util/holes_loaded.py` the part in loaded cells, `util/unlisted.py` shapes no tome
lists, `util/pairdiff.py` changed regions in screenshots. The final tomes are `data/merge`, the mod folder is
`build/ours_mod_alpha`. `PVB_GAME=$PWD/data/game` uses a copy of the archives, so mod swaps do not disturb a run.
