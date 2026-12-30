<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# What the repair pack fixes

The *Previsibines Repair Pack* (PRP) edits the game's references and models until the Creation Kit makes combined meshes and
previs without holes from them, and ships the result. This document says which of the faults it repairs `pvb` does not make in
the first place, without PRP's edits. The terms are defined in [Previs.md](Previs.md)
and [Precombine.md](Precombine.md).

The 2,871 lines of PRP's tracker and change logs were sorted by what each fixes. Most entries give the symptom only, so the sorting is
by the references named, their records and their models.

| Kind | Entries | What `pvb` does |
| --- | --- | --- |
| Level design: misplaced or doubled objects, seams, scripts, navmesh | 2,746 | nothing: it draws what the plugins place |
| Previs that hides what is in sight | 58 | see [Holes](#holes) |
| Previs and combined meshes lost because a DLC overrides a cell | 5 | builds both for every cell; checked for all 32 cells of the base game that a DLC leaves without |
| References kept out of combined meshes | 46 | see [References left apart](#references-left-apart) |
| Models and materials that hide too much or too little | 34 | see [Models](#models) |
| Limits of the Creation Kit or the engine | 5 | nothing |

## Holes

PRP moves, turns or rounds the position of a reference, or keeps it out of the combined meshes, until the Creation Kit's
previs has no hole there. At 67 places, poses a player can stand at were taken around the references named: on the
navmesh or on a floor with room above it, outdoors on ground they can walk to. At each pose the game's visibility query was run on the
tome, with every door that can be opened open, and the picture it leaves was compared with a complete one, as [Testing.md](Testing.md)
describes. A pose counts as bad when more than 2,000 of its pixels are missing.

`pvb` was scored twice: once built from the files of the game and its DLC alone, and once as the whole game with Creation Club content,
`PPF.esm` (the plugin and models PRP is built on) and the *Unofficial Patch*. Neither read `prp.esp`.

The 67 places have 10,392 poses:

| Files | Pixels missing | Bad poses |
| --- | --- | --- |
| shipped with the game | 7,015,613 | 184 |
| PRP | 6,646,169 | 144 |
| `pvb`, game and DLC alone | 975,465 | 5 |
| `pvb`, whole game with `PPF.esm` | 978,545 | 5 |

Each is compared with the complete picture of its own references, as PRP moves some. From the game and DLC alone, only the clusters of
the places were built, at four places those around them too: see [Building a part](CLI.md#building-a-part).

The 5 bad poses of `pvb` are the same in both builds and at two places, at eyes nobody can stand at: below or above the ground beside the rubble at -9,-15 in
the Commonwealth, and on collision in `ListeningPostBravo01` that does not hold the player. `USSConstitution01` has no previs: the
game marks the cell as one without, PRP takes the mark away, and `pvb` follows the record.

A fault can come from a place nobody took a pose at. Entries that name no reference are not tested.

## References left apart

- A link without a keyword to plain scenery no longer keeps a reference apart. That is what 25 entries repair, by deleting the link
  or adding its keyword, and it adds 595 references in the plugins of the base game and its DLC. No other record names any of
  them. `PPF.esm` corrects nearly all of these links itself, so with it loaded the rule adds only a few.
  Of the 28 references the entries name, `pvb` combines every one that PRP does.
- A reference with an enable parent stays apart, whatever its link: quests switch it on and off. So do bases that are no
  statics. PRP adds the enable parent or changes the base in some places, and `pvb` follows the record.
- A static with a controller in its model stays apart, unless the controller has no keys and sets nothing. PRP gives one desk
  another model; the controller of the game's own has keys, so `pvb` leaves it apart.

## Models

`pvb` judges what hides something by the triangles and the alpha the game draws. The flag that marks a base as no occluder and the
flags in a model's file do not matter to it. A wire net, a grating or a window needs no correction, and a corrected model
changes the picture and what hides alike.

The models the entries name were each looked at from 14 to 99 of the poses, and none of these loses 2,000 pixels. At most of the
places the shipped previs loses nothing either, so there this proves little. Nothing at all is known of `RelayTowerInt12`, which has no
navmesh to stand on.

A reference can have an alpha test threshold of its own (`XALP`), which combined meshes of the Creation Kit lose. PRP keeps such
references apart. `pvb` combines them and writes the threshold into the shape, which then has no material name: with
one, the game would load the material's threshold over it. 256 references of the base game and its DLC are combined and have a
threshold that differs from their material's where the material lets them set it.

## With the repair pack's plugin

The plugin of PRP (`PPF.esm`) and its models can be loaded when `pvb` runs. They add references to the combined meshes that `pvb`
leaves apart in the game's own files: about 1,700 whose enable parent the plugin removes, nearly all in Nuka-World, and 1,100 whose
model it replaces by one without animation. The plugin is then a master of the patch.
