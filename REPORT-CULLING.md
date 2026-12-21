<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Overculling, overdraw and speed (night of 2026-12-20/21)

Corrected on 2026-12-21. The first version said overculling was close to zero. In game it was not: screenshots with previs
on and off showed missing roads, ground and building fronts, and the benchmark shared the mistakes that caused them. All
numbers in the table are scored after fixing both, at `4cef954`. They come from the emulator (73 sites, 90 tomes), not the
game.

Corrected again later that day: the hand-checked screenshots showed more holes, and the check of whole collections could not
see them. Two more causes are fixed, at `9553f4a`: tomes built in the wrong order, and swaps to materials that do not exist.
Neither fix has been confirmed by new screenshots yet.

## Result

| | first version, scored correctly | now | vanilla |
|---|---|---|---|
| visible pixels hidden | 1,222,137 | 25,763 | 144,852 |
| drawn against vanilla, sample sites | +6.4% | +6.2% | - |
| drawn against vanilla, trouble sites | +6.5% | +11.6% | - |
| cells walked against vanilla, sample sites | 2.7x | 2.7x | - |
| generating all 90 tomes | 105 s | 59 s | - |

The first column was scored one step earlier (vanilla 145,563 then), without material swaps. The two times are from
different runs under different load, so they are no proof of a speedup.

Whole collections, every loaded tome of ours drawn and emulated together, at 17 outdoor spots visited in game. Only objects
in cells the game had loaded count:

| | set installed before | final set |
|---|---|---|
| visible pixels hidden, of 132 million | 3,023,415 | 5,445 (0.004%) |
| largest single miss | 978,667 | 424 |
| combined shapes no tome lists | 89 | 12 |

An earlier version of this report gave 13,982 of 161.8 million pixels for the older set. That check ignored whatever a
target showed past its own tome's edge, so it was blind to the first cause below. The 12 shapes left are all in cells beside
clusters we did not build. Vanilla's tomes are in use there and name vanilla's shapes, so these 12 can still go missing.

Before this work the bench showed 1,174,415 hidden pixels, 4.4x the cells walked and 299 s, by the old scoring.

Vault 114, previs generation only, 12 pinned threads: CK 96.67 s (one run, timed earlier), ours before 2.07 s, ours 0.95 s
(not timed again since the corrections).

## What was wrong

- **Build order.** A tome also lists shapes that reach in from the cells around it, by a number that depends on the combined
  meshes of those cells. Ours were built while the neighbours still had vanilla's meshes, so shapes across a border were
  listed under the wrong number or nowhere. Now all meshes are built first, then all tomes (`util/build_set.sh`). Anyone
  shipping meshes and tomes for only part of a map has the same problem at its edge.
- **Purple sidewalks.** Not previs: they were purple with it off too. Swap `036146` in Fallout4.esm puts
  `grassdried01.bgsm` in place of the sidewalk material, and no archive has that file. Our combined meshes named it anyway.
  In the 149 vanilla meshes checked, none holds such a missing name. Now the original stays.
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

- **In game (run by the emulator session).** The emulator matches the game's lists of drawn objects at all 23 spots compared
  on the set before last. That proves the emulator, not the tomes: an object no tome lists is missing from both. Only
  screenshots with previs on and off show it. The final set is installed and being photographed.
- **Changes the fixes do not explain.** Most are small and fall on objects the game did list. In the crops looked at
  (Boston Common heading 90, Trinity Tower heading 270, lexington.1 heading 0) distant windows, a sign and specks behind
  the broken bus window appear only with previs *on*, so nothing is missing there. Whether vanilla does the same is being
  photographed. At nukaworld.1 heading 0 part of a distant building front does look different with previs on; cause unknown.
  The box on the lamp post at Trinity Tower is complete in both pictures and only changes tint, probably from the fire.
- **Freezes.** After a jump at Back Bay the game stopped responding for up to three minutes, then recovered. Repeating the
  moves did not freeze it. The cause is unknown; the same moves are being timed on our tomes and on vanilla.
- **A hang, probably older tomes.** The game hung or crashed once while loading Nuka-World's main gate with nine tomes built
  before this work (4,073 tiles, 56 MB together; vanilla's nine have 1,288 and 11 MB). The current ones load.
- **Left out of the culled counts:** 40 views from 18 spots where vanilla itself hides over 1% of the frame. Ours hides
  7.27 million px there, vanilla 9.38 million. `util/walled.py` shows many are behind one sided walls. Others are not:
  the camera is within about 10 units of a surface (ConcordFactory) or inside a model, and there both hide a lot.
- Distant LOD is tested against the depth our cells write, and nothing scores that.
- Nearly all sample views look level from standing height. Crouching, jumping and jetpacks are not scored.
- Swap records with wildcards (`rockslab*_nf.bgsm`) are not applied.
- The game's query has room for 4,096 tile slots over all loaded tomes, and the emulator does not check that limit.
- Walking 2.7x vanilla's cells costs CPU time in game that has not been measured.

## Reproduce

In `~/Projects/Scratch/previsibine-generator`: runs `ord2-solid` (first version) and `swap1` (now) under
`data/bench/runs`.
`util/bench.py --tag X --bin PATH` runs the bench, `util/held_out.py` the fresh spots check,
`util/holes_all.sh` whole collections, `util/holes_loaded.py` the part in loaded cells, `util/unlisted.py` shapes no tome
lists, `util/pairdiff.py` changed regions in screenshots. The final tomes are `data/seam2`, the mod folder is
`build/ours_mod_seam2`.
