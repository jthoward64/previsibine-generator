<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Fallout 4 runs

Experiments that need the game itself. Setup for all runs: the plain Amethyst profile (base game, DLC, F4SE AE,
Address Library, Addictol, Creation Club files, no mod that provides `.uvd` or precombine files). The variants are one loose-file
mod folder (`Data/vis/fallout4.esm/<cell id>.uvd`).

## Run 1: does the engine read a loose tome, and what does it check

Each variant edits a real vanilla tome in place (same size, valid CRC unless stated). Each cell has exactly one tome, so each
variant uses a different cell. Cells were chosen for being interior, having previs and a small static reference count.

| Cell (console `coc` name) | File | Variant | What it tests |
| --- | --- | --- | --- |
| SanctuaryRosaHouse | 0001f398 | control, no loose file | baseline behaviour of a vanilla cell |
| PlayerHomeInterior | 000179f4 | identical loose copy | a loose tome is accepted and behaves like the archive one |
| InstituteRobotics | 00153796 | bad CRC only | whether the game checks the CRC |
| WarehouseWorkbenches | 00157f63 | magic number zero, CRC valid | whether the header is validated |
| WarehouseMusic | 0020f124 | section 0xA8 zeroed | whether the six 0xA8 trees are needed for culling |
| ThicketExcavations01 | 000336e8 | section 0xA0 zeroed | whether the cell blocks (cells, portals, tree) are needed |
| zWaystation | 0014a0ee | every 0x58 run is target 0 | whether the 0x58 lists decide what is drawn |
| WarehouseClutter | 001a66b4 | section 0x58 zeroed | what a missing visible list does |
| WarehouseBathrooms | 000815a5 | truncated to 60 percent | what a damaged file does (may crash the game) |

### Procedure per cell (about 2 minutes each)

1. Console: `coc <name>` and wait for the load.
2. Note: did the cell load, did the game crash or hang.
3. Console: `tpc` and note any message. (The modder guide says `tpc` reports when previs was turned off by the game; this is the
   first thing to check on the control cell.) Toggle it back if it changed anything.
4. Stand still, turn a full circle slowly, then walk a few metres into the room and turn again. Note: objects missing,
   flicker, voids in walls or floor, anything that pops in and out.
5. `screenshot` once from the start position and once looking at the busiest view. Name them with the cell.
6. If anything looks wrong, toggle `tpc` and note whether it goes away.

Record per cell: loaded / crashed, `tpc` message, what was wrong (if anything), screenshot names.

### Expected, to be compared against the observation

- Control and identical copy: no difference.
- Everything else is unknown. The point of the run is to find out which of these the engine ignores (then we need not generate it)
  and which it rejects or draws wrongly.

## Results

### Run 1

How to read `tpc`: it toggles pre-culling and prints the new state. If the first `tpc` in a cell prints "Pre-culling now
disabled" then pre-culling was on (the game accepted the cell's previs). A first `tpc` that prints "now enabled", or refuses, means
it was already off for that cell.

| Cell | Loaded | First `tpc` | Observation |
| --- | --- | --- | --- |
| SanctuaryRosaHouse (control) | yes | "Pre-culling now disabled" then "now enabled" on the second | previs on in the vanilla cell. Start point is an entry door, black beyond the frame. |


Observations on the variant cells (by eye): WarehouseClutter, zWaystation and WarehouseWorkbenches showed nothing
unusual, and `tpc` changed only reflections in glass. These are not evidence about the variants, because:

**Loose tomes were never opened.** An inotify watch on the mod's staging folder (which the deployed `Data/vis` symlinks point
into; a read through the symlink was shown to trigger it) ran from before game launch through `coc` into zWaystation,
PlayerHomeInterior, InstituteRobotics, ThicketExcavations01 and WarehouseMusic. It logged no open. A second watch on the
deployed `Data`, `Data/vis` and `Data/vis/fallout4.esm` directories logged no access either. The game process was confirmed to
run from this install and to have files open through other Amethyst staging symlinks. The vanilla tomes are in
`Fallout4 - MeshesExtra.ba2` under the same path (`vis/fallout4.esm/<id>.uvd`). Why the loose copies are not read is open.

**Cause and correction.** The runs above used the Steam launch (Proton prefix of app 377160), whose INIs had
`sResourceDataDirsFinal=STRINGS\` and no `bInvalidateOlderFiles`. With `[Archive] bInvalidateOlderFiles=1` and
`sResourceDataDirsFinal=` added to that prefix's `Fallout4Custom.ini`, the game opened the loose tome on demand at cell load
(`coc zWaystation` opened `0014a0ee.uvd` and no other tome). All variant observations before this change are void. The
Amethyst launch for this profile started a different install (a Wabbajack stock game) and is not used.

| Cell | Variant | Loose tome opened | Observation |
| --- | --- | --- | --- |
| zWaystation | every 0x58 run is target 0 | yes, at cell load | most of the room invisible; `tpc` (pre-culling off) brings it back, so the missing pieces are culled by previs |
| InstituteRobotics | bad CRC only | yes | looks normal (first `tpc` message pending) |
| WarehouseWorkbenches | magic zero, CRC valid | yes | every target invisible; `tpc` restores. A tome the game cannot use culls everything rather than falling back to drawing everything |
| WarehouseMusic | 0xA8 zeroed | yes | looks normal |
| ThicketExcavations01 | 0xA0 zeroed | yes | game crashed at cell load (access violation reading near address zero, in the culling code, per the crash logger's exception line) |
| WarehouseClutter | 0x58 zeroed (every run length 0) | yes | looks normal: everything drawn. Open: an empty run list may mean "no visibility data, draw everything" |
| PlayerHomeInterior | identical loose copy | yes | normal |
| WarehouseBathrooms | truncated to 60 percent, size and CRC fixed | yes | game crashed at cell load (access violation at a wild address): offsets are not checked against the file size |

### Run 1 conclusions

- Loose tomes are used only with `[Archive] bInvalidateOlderFiles=1` and `sResourceDataDirsFinal=`; the game opens a cell's
  tome on demand at cell load.
- 0x58 runs decide what each cell draws (all runs set to target 0 hid most of a room; `tpc` restored it).
- A zero magic number culls every target. A bad CRC alone looks normal, which does not yet separate "CRC not checked" from
  "rejected, archive copy used"; run 2 combines a bad CRC with the target-0 change.
- 0xA0 is required (zeroed table crashes). Offsets are trusted (truncation crashes).
- 0xA8 zeroed shows nothing in an interior; exteriors untested.
- A zeroed 0x58 draws everything (unexplained).

## Run 2: CRC, empty lists, exteriors

Same setup as the end of run 1 (Steam launch, loose-file INI settings). Built by `util/make_run2.py` in the scratch area.
Every file keeps the vanilla 0x58 packing width.

| Where | File | Variant | What it tests |
| --- | --- | --- | --- |
| `coc zWaystation` | 0014a0ee | bad CRC plus every 0x58 run = target 0 | room vanishes: CRC not checked. Room normal: a bad CRC makes the game reject the loose tome |
| `coc WarehouseClutter` | 001a66b4 | every node's run range empty (b = 0), 0x58 intact | what an empty visible list means (vanilla has a few empty ranges) |
| `coc WarehouseWorkbenches` | 00157f63 | every 0x58 value length 0 with start 1 | whether a raw value of 0 is special or length 0 is |
| `coc WarehouseBathrooms` | 000815a5 | run range empty for even-numbered nodes only | empty lists in some cells: does the room change as you walk |
| `cow Commonwealth 0 -6` (Trinity Tower) | 0000e4c6 | every 0x58 run = target 0 | 0x58 in a multi-tile exterior tome |
| `cow Commonwealth 3 -6` (Combat Zone) | 0000e0d7 | 0xA8 zeroed | 0xA8 in an exterior; look into the neighbouring clusters and back from them |
| `cow Commonwealth 6 0` (Pickman Gallery) | 0000e01a | identical loose copy | loose exterior tomes are used and behave like the archive copy |

Unmodified neighbour for comparison: `cow Commonwealth 3 -3` (Vault-Tec office, 0000e07a).

### Run 2 results

Game version 1.11.240.

| Where | Variant | Observation |
| --- | --- | --- |
| zWaystation | bad CRC plus target-0 runs | room vanishes: the CRC is not checked |
| WarehouseClutter | every node run range empty | room vanishes: an empty range means "sees nothing" |
| WarehouseWorkbenches | every run length 0, start 1 | normal (everything drawn), as with run 1's zeroed 0x58 |
| WarehouseBathrooms | empty ranges on even nodes | pieces pop in and out as the camera moves or turns |
| Trinity Tower (0, -6) | target-0 runs | terrain visible through the city; a few distant statics and some interactable objects remain |
| Combat Zone (3, -6) | 0xA8 zeroed | own cluster looks normal; from (14895, -16750, 496), in cell (3, -5) just inside the tome's north edge (y = -16384), the area to the north is invisible |
| Pickman Gallery (6, 0) | identical copy | normal |
| Vault-Tec office (3, -3) | unmodified | normal when standing in it |

### Run 2 conclusions

- The CRC at 0x04 is not checked by the game.
- A node's run range selects its visible set; an empty range (b = 0) draws nothing. A run of length 0 draws everything
  (two observations: all values zero, and length 0 with start 1). Hypothesis: a length-0 run is "no restriction".
- The camera's node is found per position (half the nodes empty makes pieces pop as the camera moves), so the point-location
  data in 0xA0 is used at run time.
- 0x58 behaves the same in a multi-tile exterior tome.
- 0xA8 matters for looking out of a tome: with it zeroed, the neighbouring cluster seen from inside the tome vanished while the
  tome's own contents were normal. Zeroed in an interior it showed nothing. Confirmed by the observer: it was the neighbouring
  cluster's buildings that were missing, nearby buildings of the tome itself were drawn, and the neighbour reappeared on
  crossing into it (its own, unmodified tome then governs). Distant buildings stayed visible, probably LOD, which previs does
  not cull. So the camera's tome uses its 0xA8 data to decide what of the neighbouring tomes it can see.

### Run 2 cross-boundary checks

- Combat Zone (0xA8 zeroed) seen from inside the unmodified Vault-Tec cluster after walking north across the boundary:
  Combat Zone invisible. Together with the earlier check, the link between the two tomes is broken in both directions when
  one of them has no 0xA8 data.
- Trinity Tower (target-0 runs) seen from the unmodified cluster to its west (past the Boston Public Library): Trinity looks
  the same as from inside it, mostly invisible. So a tome's 0x58 lists decide what of it is drawn even when the camera is in
  a neighbouring tome.
- Hypothesis (untested): 0xA8 is the boundary link between neighbouring tomes, and once the view crosses it, the far tome's
  own cells and their 0x58 lists decide what is drawn there.
- From inside Trinity (target-0 runs) near its west edge, looking out: due west the west cluster was drawn normally. Towards
  SSW/S and NNW/N, objects started to disappear. Around NW/NNW nothing was drawn at all, not even the distant LOD of
  Cambridge: only the terrain of the region and one activator. So the culling result can also suppress distant LOD in some
  directions. Unexplained; the direction dependence is a lead for 0xA8.
- One measured sightline for the NW/NNW case: camera at (-3296, -20566, 1306) on a roof in Trinity cell (-1, -6), heading
  339 degrees (`player.getangle z`, 0 = north, clockwise). The line crosses Trinity (`0000e4c6`), clips the corner of the
  west neighbour (-3, -6) (`0000e4c9`) at about 2.2 km, enters (-3, -3) (`0000e466`) at about 4.5 km, then (-3, 0)
  (`0000e403`, towards Cambridge) at about 17.7 km and (-3, 3) (`0000dfa1`) at about 31 km. Everything along it was missing,
  LOD included. Due west, which stays in the west neighbour, drew normally. Pitch also changes what is drawn.
  Hypothesis (untested): views into tomes that are not direct neighbours across a face are resolved through the camera
  tome's own data. Note: other worldspaces reuse the same grid, so cluster coordinates alone do not identify a tome; the
  Commonwealth clusters are the `0000d...`/`0000e...` cell FormIDs.
- At that spot, pitching up makes parts of the building in front appear; looking straight ahead, shadows of the invisible
  buildings fall on the terrain, and most of them go as the view tilts down. So what is drawn depends on the view frustum, not
  only the camera position, and the shadow pass does not apply the same culling as the main view (compare the glass
  reflections in run 1).

## Run 3: face direction, point location, length-0 runs

Built by `make_run3.py` from vanilla 1.11.240 tomes; only the named section changes, CRC refreshed (not needed, see run 2).
Same setup as run 2: loose files, launched from Steam.

| Tome | Where | Change | Prediction |
| --- | --- | --- | --- |
| `0014a0ee` | zWaystation | every node's run range empty | positive control: the room vanishes |
| `0000e0d7` | Combat Zone cluster (3, -6) | the 20 0xA8 records of +Y (north) faces: every leaf set to the solid sentinel; record headers and the other 195 records unchanged | from inside, the Vault-Tec cluster to the north is invisible; east, west and south neighbours drawn; own contents drawn |
| `00157f63` | WarehouseWorkbenches | every 0x58 value = length 0, start 19 (T = 39) | "no restriction": all drawn as in run 2. "start to end": targets 0 to 18 hidden, about half of the room |
| `001a66b4` | WarehouseClutter | point-location tree: the 220 leaves wholly south of y = 3072 name cell 26 (a 16 unit sliver at the north end), whose range is emptied | room invisible while the camera is at y < 3072, normal at y > 3072, switching at that line |

Questions each answers: whether a face record governs only views through its own face (and whether the neighbour still
sees in through its own -Y records); whether the leaf boxes decoded from region A/B/C are where the game locates the camera;
what a length-0 run means.

### Run 3 results

- zWaystation (control): the room vanished, so the loose tomes were read.
- Combat Zone (+Y faces solid): from inside Combat Zone the Vault-Tec cluster to the north was not drawn. From inside the
  Vault-Tec cluster, whose own tome is unchanged, Combat Zone was not drawn either.
- Fixed viewpoints (bat files, noclip at z = 1500, facing the edge, about 1.5 km inside it): north (14336, -18000) broken,
  Vault-Tec facing south (14336, -14800) broken, west (9700, -22528) and south (14336, -27000) normal.
- East (19000, -22528) also looked broken, though only the 20 +Y records differ from vanilla (the 34 +X records at
  x = 20480 are byte-identical, checked). In the screenshot the near geometry is full detail but the mid-distance buildings
  to the east look like flat, untextured block models (LOD-like), not missing. Not yet compared with vanilla at the same spot,
  so whether this comes from the change at all is open.
- Same east viewpoint with `tpc` (pre-culling off): the nearest buildings appear, a red brick building straight ahead, a tall
  billboard block on the left and a panel right in front of the camera. With culling on these were absent and the LOD-like
  models further back showed through them. At x = 19000 these buildings are inside Combat Zone's own tome, 1.5 km short of the
  east edge, so the loss is of the tome's own contents, not (only) the east neighbour. Two readings, not yet separated: the +Y
  change reaches views inside the tome, or this floating camera point (z = 1500) culls badly in vanilla too.
- Resolved: the east viewpoint was inside a building. Out of it, looking east was normal. So the camera was in solid space,
  where culling is not meaningful, and the east observation is not evidence about 0xA8. With that, run 3 shows only views
  across the changed (north) boundary fail, from both sides.
- Reading: a view crossing a tome boundary goes through the boundary face records of both tomes, the one it leaves (to find
  where the view exits) and the one it enters (to find the cell behind the face). A solid face stops it from both sides, and only
  the faces changed are affected. This matches the decode: records are per face, and the leaves name the cell behind each part.
- WarehouseWorkbenches (every 0x58 value = length 0, start 19, T = 39): about half the room missing. Visible: a square of floor
  with a small extension to the west, and the workstations. The target boxes (0x44) of targets 19 to 38 are exactly that: the
  floor pieces at z = 256 cover x 0 to 768, y 1952 to 2720 (targets 23, 25, 30, 32) plus x -512 to 0 on the north strip
  (target 20), and the small workstation boxes (21, 29, 35, 37, 38) are all in this half. Targets 0 to 18 hold the south strip and
  the west block of floor. So a length-0 run draws from `start` to the last target. (Equivalently, length M; since M >= T the two
  cannot be told apart.) Run 2's start 1 hid only target 0, which went unnoticed.
- WarehouseClutter (point location: the 220 leaves wholly south of y = 3072 name cell 26, whose range is empty): at
  `pg_wc_s` (0, 2600, 400) and at the `coc` spawn the room is gone except one floor, wall and ceiling segment floating in the
  distance; at `pg_wc_n` (0, 3600, 400) the room is normal. So the game locates the camera with the region A/B/C tree as
  decoded: moving leaves by their decoded boxes moved the camera's cell exactly as predicted. The one segment drawn while
  the camera's cell draws nothing is the last wall segment to the north-west. That is where the donor cell 26 is (x -768 to
  -752, y 4096 to 4224), and exactly one target touches its box: target 59, the wall plane at x = -752, y 4000 to 4256. The
  camera was at y = 2600, far from it. Hypothesis: the game draws the camera cell's 0x58 list plus the targets touching that
  cell. Supporting data: in vanilla (every 40th tome) 49685 of 63710 cells that touch a target leave some touching target out of
  their list, and 2339 cells touch targets but have an empty list, so without such a rule walls beside the camera would vanish in
  vanilla. Box-based test only (cells are not boxes). Where the touching set comes from (runtime box test or stored, for example
  the 0xA0 records with an index in word 1) is open. The exact switching line was not walked.

### Run 3 conclusions

- 0xA8 face records are per face and used from both sides of a tome boundary (exit and entry); unchanged faces are unaffected.
- A camera inside solid geometry gives meaningless culling; viewpoints must be in free space.
- A length-0 0x58 run draws from `start` to the last target.
- The flag 1 point-location tree decode is what the game uses to find the camera's cell.
- Hypothesis from the one leftover segment: the camera cell's touching targets are drawn in addition to its 0x58 list.

## Run 4: touching targets, length 0, undecoded sections, far tomes

Built by `make_run4.py` from vanilla 1.11.240 tomes; each file differs from vanilla only in the named section (and the CRC).
98 neighbour tomes around Combat Zone are byte-identical loose copies. Measurement: DXVK HUD for draw calls and frame time
(Steam launch option `DXVK_HUD=fps,frametimes,drawcalls %command%`, read with Steam's F12 screenshot), and an `inotifywait`
log of every open of a loose tome. No probe DLL this run.

| Tag | Tome | Where | Change | Prediction |
| --- | --- | --- | --- | --- |
| A1 | `00051947` | WarehouseAmbushes | leaves south of y = -2048 (block root split, 147 of 552) name cell 16, which touches no target; its target count set to 0 | at `pg4_a1` nothing drawn at all |
| A2 | `0015b547` | BigJohnsSalvage01 | leaves south of y = 1536 (418 of 917) name cell 34, a 16 unit cell touching targets 0, 9, 12, 14, 34; its target count set to 0 | at `pg4_a2` only those five drawn |
| A3 | `001a66b4` | WarehouseClutter | run 3's split (south of y = 3072 names cell 26, emptied) plus target 59's 0x44 box moved 32 units east, off cell 26 | at `pg4_a3` (facing the segment): segment gone = the touching set comes from target boxes at runtime; segment stays = it is stored elsewhere |
| B | `00149cd2` | QuincyPD01 | leaves west of x = 2048 (14 of 547) name cell 0; cell 0 takes runs from 0 with target count 3; run 0 = length 0 at start 44, run 1 = length 3 at start 0 (T = 89) | at `pg4_b`: targets 44 to 88 = "to the last target"; 44 to 46 = "rest of the count"; 0 to 2 = "length 0 adds nothing, keep taking runs" |
| C60 | `0002b954` | zUnusedCave | 0x60 zeroed (16 bytes) | crash, changed culling, or no change: whether the game reads the section |
| C6C | `0001f398` | SanctuaryRosaHouse | 0x6C zeroed (16 bytes) | as C60 |
| C70 | `000815a5` | WarehouseBathrooms | 0x70 zeroed (3696 bytes) | as C60 |
| C78 | `0019eea8` | InstituteFEVlab | 0x78 zeroed (64 bytes) | as C60 |
| C84 | `000a007a` | zUnusedTheaterLaundromat | 0x84 zeroed (704 bytes) | as C60 |
| C80 | `0020f124` | WarehouseMusic | 0x80 zeroed (48 bytes) | as C60 |
| C98 | `0008a13d` | MS13HoldingCell | 0x98 zeroed (16 bytes) | as C60 |
| F | 98 tomes | 7 x 7 tomes around Combat Zone (`0000e0d7`) | identical copies | the open log shows which tomes the game reads, when, and how far out |

Order (C last, since a zeroed section may crash): A3 (also walk from `pg_wc_s` to `pg_wc_n` across y = 3072), A1, A2, B,
F, then the seven C cells. At A1, A2, A3 and B: F12 with culling on, `tpc`, F12 again, `tpc` back; the two draw counts bound
what culling removed. For F: `cow Commonwealth 3 -6`, fly out in one direction with `tcl` and note the clock time at each
crossing; the open log carries times. Camera points are the centres of cell-valued leaves, so in free space, but chosen from
the tree, not by eye: if a bat lands inside geometry, move a little and say where.

### Run 4 results

- A3 (WarehouseClutter, target 59's 0x44 box moved 32 units east, off donor cell 26): the floating north-west wall segment is
  still drawn. So the game does not decide "touching the camera cell" from the 0x44 boxes at runtime. Remaining readings: the
  touching set is stored elsewhere (candidate: 0xA0 records), the game tests against other bounds (mesh bounds, 0x48 is absent
  here), or the segment is not culled by previs at all (not target 59, or always drawn). Run 2's every-cell-empty
  WarehouseClutter would separate the last reading if the segment was noted there; it was not recorded.
- A3 walk: the room came back with the player at (-231, 3072.75, 400). At that x the redirected leaves end exactly at
  y = 3072 (leaf (-512, 2560)..(0, 3072) names cell 26; the next leaf north names cell 3, as in vanilla), so the switch is
  on the predicted line to within a unit. The camera's horizontal position is the player position here (first person).

### Run 4, probe DLL measurements

From here on the game was driven from outside, without screenshots, through F4Exec (the fo4-mcp console plugin) with
added D3D11 hooks: per-frame draw counts, and on request a readback of every drawn mesh (index range, vertex range, the
first bound vertex shader constant buffer). Positions are float3 for vertex strides of 28 and up, half3 below; the first
constant buffer is the mesh's world matrix (3 x 4). A drawn mesh counts as a target when its world bounds equal a 0x44 box to
within 2 units. At the WarehouseWorkbenches landing point 18 meshes matched 0x44 boxes exactly; the rest were workshop
furniture, tools and lights (identified by position from `bt probe cell-refs`), which are not targets. Every matched draw
was in the main pass (6 render targets, 1920 wide) except exterior shadow passes. Each reading: menus off, collision off,
pose by `setpos`/`setangle`, then three consecutive 10-frame windows with one constant draw count (1.2 to 2.8 s).
Scripts: `util/run4_targets.py`, `util/run4_ext.py`; data `data/f4-run4-targets*.json`, `data/f4-run4-ext.json`.

- **Pre-culling only removes targets.** In vanilla WarehouseWorkbenches, at 8 headings, the targets drawn with culling on
  are a subset of those drawn with it off (8 of 8). Over all interior readings of this run, 5 of 176 had one target drawn
  on and not off (A2 `a2n` at 45 and 180, B at 135 in both passes, C78 at 270); B's target 22 is 0 to 19 degrees from the
  view centre, so these are not all edge effects. Unexplained. The exterior had more (13 tome-heading pairs, 1 to 8
  targets each). Raw draw counts are higher with culling on almost everywhere; the extra draws are not targets.
- **The camera cell's list is not what is drawn.** WarehouseWorkbenches' camera cell (3) lists all 39 targets, yet at
  heading 0 culling hides 9 targets that are in view with it off.
- **A1b** (WarehouseAmbushes, every cell's target count 0 except cell 36; the camera at `a1` is in cell 16, 780 units from
  cell 36, which meets it across 6 faces at x = 1024 and y = -2048): facing 0, 45 and 90 degrees the game draws targets
  {25, 27, 28, 30, 34 to 42}, all in cell 36's list and nothing else; facing 135 to 315 it draws no target. At `a1e` and
  `a1n` (in cell 32) it draws no target at any heading.
- **A3b** (WarehouseClutter, every cell's target count 0): no target drawn at any heading (8 of 8); 23 to 38 with culling off.
- **A2** (BigJohnsSalvage01, 418 leaves renamed to the 16 unit cell 34, emptied): from `a2` only target 101 is drawn, at
  every heading; with culling off up to 76.
- **B** (QuincyPD01, length-0 run): targets 56 and 64 (heading 0), and others in 44 to 88 at every heading, are in view with
  culling off and hidden with it on, so "length 0 runs to the last target" is ruled out only if the camera cell is
  reached; since a cell's list does not decide by itself what is drawn (above), this is weak. Every target drawn with culling
  on also lies outside both remaining readings (44 to 46 and 0 to 2) and comes from neighbouring cells.
- **B2** (`util/make_run4c.py`: B with every count 0 except camera cell 31, installed over B after the game had already
  visited QuincyPD01, then visited again in the same session): with culling on the game draws {} at 0, {45} at 45,
  {44, 45} at 90, {44, 45, 46} at 135, {46} at 180 and {} at 225 to 315. Never 47 to 88 or 0 to 2, though 47 (heading 0),
  0 (225) and 1 (90, 135) are in view with culling off. So length 0 is "the rest of the count". Target 46 is in view with
  culling off at 90 but not drawn with it on, so even the camera cell's own list is culled further.
- **Tomes are re-read within a session.** B2 took effect on the second visit without a restart. The earlier reading of this run (from the open log) that a
  tome is read once per session is wrong; what holds is that the game reads only files deployed in Data (Amethyst links
  each file, so a new file needs a redeploy, while overwriting a deployed file works at once).
- **C cells** (one section zeroed each): no crash in 7 of 7, and culling still active in 6 of 7 (14 to 905 targets hidden
  over 8 headings). In C98 (MS13HoldingCell, 5 targets) culling hid nothing at the landing point, so C98 says nothing about
  0x98. So 0x60, 0x6C, 0x70, 0x78, 0x80 and 0x84 are not needed for culling at these points.
- **Exterior, Commonwealth -18, 15** (vanilla tomes; camera at the `cow` landing point, eye z 6552, in tome 0000de24,
  tile 110, cell 25, whose list holds 2 targets): with culling on the game draws 56 to 186 targets of 0000de24 per heading
  (455 distinct over 8 headings) and targets of up to 4 neighbouring tomes. Every free-air cell within 1000 units of the
  camera lists 1 to 6 targets.
- The inotify open log cannot tell the game's reads from the scripts' own reads of the installed tomes once
  `run4_targets.py` started reading target boxes from the mod folder (from 21:27); entries after that are not evidence.

### Run 4, walk experiments (WarehouseAmbushes, one session)

Each variant was copied over the deployed `00051947.uvd`, then the driver visited QASmoke, ran `pcb` (purge cell buffer)
and returned (`util/run4_variant.py`). Without the purge a revisit kept the previous tome (E2's first try drew E1's cell 60
list): the tome lives with the cell while it is buffered. A beacon (one target in the camera cell's list, in view at some
heading) shows each variant was read. Paths come from the face records (`uvd-dump --graph`), not from touching leaves:
cells 36 (z -128 to -16) and 38 (z 0 to 256) touch as leaf boxes but have no face record between them (the floor slab), and
nothing of 36 was drawn from cell 40 through 38 (E2 to E4), as a walk over face records predicts.

- **E1** (A1 geometry, camera in cell 16 under the floor, only cell 60 kept): nothing drawn at 8 headings, though cell 60's
  targets are in view with culling off. No face path in view.
- **E5** (vanilla geometry, camera at (192.5, -191.5, 192.5) in cell 59 whose list is only target 21, every other count 0
  except cell 65, two faces away through the emptied cell 62): at headings 315 to 90 the game draws cell 65's targets
  (44, 45 at 0 and 14; 41, 42, 44, 45, 46 at 45; 41, 42, 45, 46 at 90), at 180 and 270 only the beacon. So the walk goes
  past a neighbour, and an empty cell does not stop it.
- At heading 14, targets 41, 42 and 46 (53 to 101 degrees right of the view) are drawn with culling off and not on; at 45
  (22 to 29 degrees for 46) they are drawn on. So culling on tests target boxes against a view about 45 to 53 degrees each
  side, tighter than the engine's own test with culling off. This accounts for most "drawn off, not on" targets. Not all:
  B2's target 46 at heading 90 looks inside the view by this estimate.

### Run 4, per-target test (QuincyPD01, one session)

Variants of vanilla QuincyPD01 with every count 0 except cell 62 (13 targets), plus target 12 in the camera cell 31 as a
beacon; camera at (2850, 2100, 650). To remove noise all 143 placed refs of the cell were disabled after each visit
(precombined targets stay drawn; the draw floor drops to about 90), and only colour passes were matched: before that,
depth-only passes of a flickering shadow-casting light added a different stray target on some frames (28, 35, 48, 50).

- **N1:** with culling on the game draws 27, 42, 52, 61, 62, 77, 86 of cell 62's list at headings 30 to 90, never 41, 63
  or 84 to 88; 84 (a doorway piece) and 88 (a ceiling light fixture) are in view with culling off at 30 to 90.
- **N2a** (N1 with target boxes edited in 0x44 only: 84 and 88 grown by 256 units on each side, 42 shrunk to a 4 unit box
  at its centre): 84 and 88 are drawn at 30 to 90, 42 is not drawn at any heading. Nothing else changed.
- **N2b** (the same edits in 0x48 only): identical to N1.

So after the walk the game tests each listed target's 0x44 box, not its mesh and not 0x48, and the test can fail for a box
that is in the frustum. Which test it is (the view narrowed by the faces crossed, or something else) is open.

### Run 4, coverage maps (QuincyPD01, probe DLL)

Same setup as above, but with one listing cell at a time and the probe targets' 0x44 boxes moved to 4 unit boxes at chosen
points (`probe_map.py`). A probe passes when its mesh is drawn with culling on. The camera position and rotation were read
from the game (eye 120.5 above the feet).

- **Frustum.** With only the camera's cell listing, the pass region is exactly a 16:9 frustum with an 80 degree
  horizontal FOV: the horizontal edge lies between 40.0 (pass) and 40.5 degrees (fail), the vertical edge between 25.5
  and 26.0 (25.27 predicted).
- **Screen space.** The pass band for cell 62 is the same at 700 and 1200 units (57.0 to 66.0 degrees), so the test has
  no depth term at those distances.
- **Tile grid.** Maps of cells 62, 55 and 33 (bearing -40 to 20 by 1 degree, elevation -26 to 26 by 2, at 700 units):
  every edge of every region, bracketed by the screen rects of its last passing and first failing probe, contains a
  multiple of 1/32 in NDC x and of 1/18 in NDC y, and no coarser grid fits all of them (for example cell 55's left edge
  at -25/32, its stepped bottom-left at -11/32, -15/32, -21/32, -23/32, cell 33's right edges at 8/32 and 4/32). So the
  runtime keeps per-cell coverage on a 64 x 36 grid of square tiles and a target passes when its box's screen rect
  touches a covered tile of a cell that lists it.
- **Coverage is not a rectangle.** Cell 55's region has a stepped diagonal edge and cell 33's right edge is at 8/32 below
  about 10 degrees and 4/32 above.
- **Coverage is wider than the decoded faces allow.** Every route from the camera's cell to cell 62 crosses face
  33->55 (screen x <= -0.046) and then face 55->62 (x >= 0.027), and no straight line from the eye passes both openings,
  yet cell 62's targets pass over x -1/16 to 5/32. Cell 33's only face from the camera's cell is a 192 x 32 strip at
  x <= -0.45, yet cell 33 covers up to x 8/32. Box-rect and face-rect models score 434 and over 1500 wrong of 4941 probes;
  no eye or heading offset brings the box model under 365.
- **Faces drive coverage anyway.** With face 31->33 collapsed to a point (bearing by 2 degrees), cell 33 keeps its lower
  band (elevation 10 and below, bearing up to 12) but loses the region above a sloped line from (4, 12) to (-30, 22),
  so the lower band arrives by another route. With the face widened to the whole shared side of cells 31 and 33
  (x 2720 to 3072, z 640 to 720), cell 33 covers the whole map out to bearing 20 except a cut at the lower right,
  although no part of that face projects right of bearing 11.1. So the coverage a face gives is much wider than its
  projection; the rule is open. Swapping the two rect axes of the decode gives faces far outside their cells, so the
  decode stands.
- **Coverage follows the route.** With face 31->33 widened, cell 62's region is unchanged (bearing -2 to 6, elevation 8
  to 24), so a face changes the coverage of the cells it leads to and not cells reached by other routes. The right
  edges nest along the only route to cell 62: at elevations of 12 and above cells 33, 55 and 62 all end at x 4/32.
- **One face isolated.** With faces 30->33, 36->33 and 55->33 collapsed, so that cell 33 is entered only from the camera's
  cell through face 31->33 (bearing by 2 degrees):
  - vanilla face (x 2720 to 2912, z 640 to 672, projecting left of bearing -20.8): cell 33 covers a plain rectangle,
    the whole frustum left of bearing 6 (x 4/32), about 18 tiles right of the projection;
  - face set to x 3000 to 3060, z 680 to 710 (projecting to about bearing 3 to 10, elevation 10 to 15): coverage from
    bearing -12 to past 20 and from elevation -2 to the frustum top, about 8 to 10 tiles beyond the projection;
  - face set to x 2780 to 2840, z 650 to 680 (straddling the eye's plane, projecting to the left screen edge): a strip
    left of bearing -34;
  - both small faces also leave a block at bearing -40 to -12, elevation -16 to 6, so one route into cell 33 was not
    cut off.

  So a face's coverage contains its projection grown by many tiles, more for the face nearest the eye; the rule is
  open. Coverage was never smaller than the projection, so faces matching the true openings cannot over-cull.

### Run 4 conclusions

- A cell's list is the cell's contents, not what is visible from it. Over all 2846 tomes, every listed target of every
  non-empty cell (11691782 of 11691782) lies within 64 units of the cell's box, 11691738 within 32 (44 cells have a target
  32 to 64 units out); 9283217 have every target touching the box (1 unit).
- What is drawn is decided at runtime: the game walks from the camera's cell through face records (0xA0) that are in view,
  over any number of cells, empty ones included (E5), and draws the contents of each cell it reaches, each target tested
  against the view. Consistent with A1b, A2, A3b, V, E1 to E5 and the exterior. Not yet confirmed: whether faces narrow
  the view as they are crossed, and how the walk crosses tomes (run 2: zeroing 0xA8 cut the neighbouring tome off).

## Generated tomes: header hints, size limits (2026-12)

- **Two header words must be derived.** `u32@B+0x18 >> 4` (2 x block tree nodes) and `u32@0x54` bits 5 to 9 (the run
  length width). With either copied from another tome the game misplaces points or misreads runs: freezes at some camera
  positions and 385 draws instead of 649 at one QuincyPD01 pose. With both derived, a re-encode of vanilla 00149cd2 draws
  exactly vanilla's count.
- **One tile can span a whole large interior.** A one-tile, one-cell tome for Vault114 (000428e4, all 5272 targets
  listed) loads in a freshly started game and culls nothing (2572 draws against vanilla's 226 at the same view).
  Vanilla's tome for the cell has 239 tiles, and its largest one-tile tome is 24 x 24 x 27 tiles. Earlier runs of a
  1173-cell one-tile tome matched vanilla within 2 draws, but they came late in a session that had stopped reloading
  this cell's tome after `pcb` (a no-culling tome drew vanilla's counts there too), so they measured vanilla twice.
- **QuincyPD01 culling parity.** Over 24 views scored against a ray oracle (target boxes sampled, static triangles
  occluding), a generated tome culls the same visible target CK culls (1 target, 2 views) and draws 456 targets to CK's
  444. Lattice meshes (jail bars) must stay open: voxels count as solid only where the triangles inside cover half a face
  along some axis.
- **A block holds fewer than about 2048 cells.** One-tile AndrewStation01 (00074d28) tomes differing only in cell count
  (portal cap varied, at most 34 faces per cell), each in a freshly started game: 1990 and 2028 cells load, 2058, 2106
  and 2151 cells never finish loading the cell (`coc` waits past 180 s, then the game is gone). At 2028 cells one of six
  views draws nothing (40 draws) where 1990 draws 862, so the usable bound may sit a little below 2048. Bigger tomes
  fail differently: 2363 and 4790 cells load but draw nothing at some views, 4829 cells hang, and a 4608-cell Vault114
  tome crashes at its third view. Faces per cell is not the cause: capping it at 128 left the 4642-cell Vault114 tome
  crashing at the same view.
- **The culling frustum is the world FOV.** Console `fov <pipboy> <world>` (one argument changes nothing visible).
  With only QuincyPD01's camera cell listing (camera 2850, 2100, eye 650.5, heading 60), the horizontal pass edge is
  half the world FOV at 70, 80 and 100 (35.0/35.5, 40.0/40.5, 50.0/50.5 pass/fail). The vertical edge sits about 0.5
  degrees beyond a 16:9 frustum's (22.0/22.5 for 21.5, 25.5/26.0 for 25.3, 34.5/35.0 for 33.8), part of it the probe
  boxes' 0.4 degree half size. The rendered horizontal FOV, from the shift of a distant feature over a 3 degree turn,
  is 69, 78.5 and 98 (about 1.5 degrees per pixel of error), so culling covers what is drawn and no more. The game
  ran at world FOV 80 although `getinisetting fDefaultWorldFOV:Display` reported 70.
- **Door gates close only on cell load.** Vault114 (000428e4), vanilla tome, NPCs disabled, collision on (with `tcl`
  off, doors never finish animating: activate leaves them opening or closing and the mesh does not move). Both doors
  tried are in the tome's 0x6C list. At door 13B85B, camera 300 units south: entering the cell with the door closed,
  culling draws 184; opening it raises that to 479 within a fraction of a second; closing it again leaves 482, and so
  does reopening. Closing during play never brought the count back down; leaving the cell and returning with the door
  closed did (477 before, 182 to 185 after). At door 05CA26 the same: 389 when the cell loads with it closed, 1072 to
  1074 as soon as it is opening, before the mesh moves. So the runtime treats a gate as closed only from the door's state
  when the cell loads, and opens it for good once the door starts to open.

## Queue 12: alpha shapes out of occluders, thin cell splitting (GoodneighborTheThirdRail, 88 held-out views)

Fresh game per tome with a no-culling control (both passed), scored against a ray oracle that ignores editor markers and
lets rays through alpha tested and blended shapes (4795 visible without markers, 5086 also without alpha shapes).

| Tome | Drawn | Visible culled | Hidden drawn |
| --- | --- | --- | --- |
| CK | 7471 | 38 to 39 | 2424 |
| Alpha shapes not occluding | 7465 | 20 | 2399 |
| Plus thin cells split to 1900 cells, small holes filled | 7078 | 21 | 2014 |

Against the same oracle, the previous default (alpha shapes occluding, queue 11) culled 60 visible targets to CK's 41.

## Queue 13: queue 12's settings on QuincyPD01 (48 views)

Fresh game per tome, control passed, scored against the alpha-aware ray oracle (299 visible).

| Tome | Drawn | Visible culled | Hidden drawn |
| --- | --- | --- | --- |
| CK | 435 | 3 | 139 |
| Alpha shapes not occluding | 399 | 5 | 105 |
| Plus thin cells split | 396 | 6 | 103 |

Splitting thin cells takes this cell from 98 to 684 cells for 3 fewer draws.

## Material alpha (oracle rescore of queue 12)

NIF alpha flags miss shapes whose BGSM alpha tests (wrought iron, signage, plywood) or blends. With the oracle reading
materials, and treating an alpha tested material as see-through when more than 5% of its diffuse texels fall below the
test reference, queue 12's in-game draws score:

| Tome | Visible culled | Hidden drawn |
| --- | --- | --- |
| CK | 39 to 40 | 2310 |
| Alpha shapes not occluding | 81 | 2345 |
| Plus thin cells split | 118 | 1996 |

CK's count does not move between the two oracles, so CK's occluders leave these materials out too.

## Queue 14: materials read (GoodneighborTheThirdRail, 88 views)

Shapes are see-through by their BGSM/BGEM (blended, effect, or alpha tested with more than 5% of the diffuse below the
reference). Fresh game per tome, controls passed, scored against the material-aware oracle (5200 visible).

| Tome | Drawn | Visible culled | Hidden drawn |
| --- | --- | --- | --- |
| CK | 7471 | 40 to 42 | 2311 |
| Materials read, non occluder flag ignored | 7119 | 24 | 1943 |
| Materials read, non occluder flag honoured | 7360 | 25 | 2183 |

Honouring the BGSM non occluder flag (mostly subway pipe runs) saves no visible culls in game and draws 240 more hidden
targets.
