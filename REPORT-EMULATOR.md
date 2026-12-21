<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Is the previs emulator reliable? (2026-12-21)

`pvb-harness previs` against Fallout 4 1.11.240: the same tomes, camera matrix, door states and draw settings go into
both, and the lists of visible objects are compared one by one.

**Yes, for which objects get drawn.** It has never been off by more than one or two objects in a view, and at one of
those views the game itself gives two different answers. Two gaps remain: the Previsibines Repair Pack is untested, and
distant scenery (LOD) is not in the lists at all, so only pictures can check it.

## Results

| tomes | spots that match exactly | views |
|---|---|---|
| vanilla, all listed locations (camera matrix rebuilt, not read from the game) | 39 of 42 | 140 |
| vanilla, wider set, exact camera matrix | 52 of 56 | 188 |
| vanilla, more places and repeats | 20 of 22 | 76 |
| vanilla, game at 4K | 8 of 8 | 48 |
| ours, oldest set (Sanctuary, Vault 114) | 6 of 6 | 20 |
| ours, set `mod4` | 27 of 29 | 98 |
| ours, set `solid` | 23 of 23 | 78 |
| ours, set `seam` (stopped early) | 3 of 3 | 10 |
| ours, set `seam2` | 16 of 16 | 56 |
| Repair Pack | not tested | - |

Many spots repeat between rows. The first row has wholly vanilla tomes and misses at Vault 114 0 and wilderness north 0
and 2; the views that missed all matched in one of the next two rows, with the matrix the game used. Nine spots of those
rows (Concord, Nuka-World bottling plant and Galactic Zone) had one tome from "previsibine test" loaded, not only
vanilla ones; the comparison is still valid.

Not measured with our tomes: Concord, the third Back Bay spot, and the north, northwest and southwest wilderness. Home
Plate and the Sanctuary bunker have no previs: the game loads no tome there. In Saugus the game reports previs disabled
for the area.

"Vault 114" here is the cell `Vault11402` (0007BEF3). The cell `Vault114` (000428E4) was not measured: `PvbTest.esp` in
"previsibine test" gives it its own 645 combined meshes.

Correction: I said earlier that Third Rail, Acadia and a northern wilderness spot were probably disabled too. They are
not; they were measured, and match.

## The mismatches

| spot | extra in the emulator | missing from it |
|---|---|---|
| Lexington 0, north | 1 | 0 |
| Concord 1, south | 0 | 1 |
| Dunwich 2, south | 1 | 1 |
| Far Harbor 0, `mod4` only | 1 | 0 |
| wilderness north 0, camera bobbing, matched when repeated | 0 | 1 |

- **Lexington: the game varies.** Two passes left the object out, a later launch drew it, with the same tomes and doors.
  Two depth pixels changed too. The game joins the loaded tomes slightly differently from one load to the next, and the
  emulator matches the later launch.
- **Concord, Dunwich and Far Harbor are unexplained.** The same cause would fit, but the game has not been seen to give
  a second answer there.
- **Not rounding.** Moving the camera by up to 3 float steps on each axis (342 moves) flips none of the Lexington,
  Concord or Dunwich objects. Copying the game's exact rasterizer steps and link rounding changed nothing either.

## Pictures with previs on and off

The emulator cannot tell that a tome is wrong, only what the game will do with it. Pictures found what the lists could
not:

- missing road, ground and building fronts in `mod4`, fixed in `solid`;
- shapes across tome edges, fixed in `seam2` at 3 of 4 views, better at the fourth (Boston Common 0, east);
- a new hole in `seam2`: at Lexington 1, north, the street behind a broken window disappears (23,243 changed pixels,
  vanilla 134). The emulator predicts it. Not fixed yet.

The offline pixel tools (`pixels`, `clusters`, `losses`) turn models whose root node is rotated, which the game does not.
The object lists are not affected: they read only the tomes. Fixed in 0db53da on `own-precombines`, not on `main` yet.

At Boston Common 0 east and Trinity Tower 0 west, vanilla changes in nearly the same places as our tomes.

## Stability

- **Freezes:** one of at most 3 minutes at Back Bay on `mod4`, which recovered. Not reproduced: 3 rounds each on `solid`
  and vanilla and 1 on `mod4` were clean. A second, on `seam2`, came during a stress test of the test tools, the likely
  but unproven cause.
- **Exit while loading Nuka-World** with an outdated set of our tomes. Happened once, not retried. Later sets load fine.

## Test tools

- Checks take about a quarter of the time: one client stays connected to the game instead of starting for every request
  (Corvega: 1 minute instead of 4, same 5,270 objects).
- Every script now uses god mode with AI off. The player was killed once before that; that result was discarded.
- 4K works with `bBorderless=1` (a normal window is shrunk to the monitor), is not cropped, and gives the same lists as
  1080p in 24 views, apart from the Lexington object above. The sky shows red and black patches there with the sky
  switched off; sort that out before scoring 4K pictures.

## Left to do

1. Repair Pack.
2. The three wilderness locations, Concord and Back Bay 2 with our tomes.
3. The old Nuka-World set once more, to see if it ends the game again.
4. Pictures outside the city with the newest tomes, and Lexington 1 once it is fixed.

Data, scripts and pictures: `~/Projects/Scratch/previsibine-generator` (`build/locsweep`, `build/pairs_*`, `util`).
