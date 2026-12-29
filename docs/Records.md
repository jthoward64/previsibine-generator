<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Records

This document describes the fields of plugin records that precombined meshes and previs depend on, and
what the generator reads and returns. [Precombine.md](Precombine.md) and [Previs.md](Previs.md) describe
the files these fields refer to and define the terms.

## Fields of a game cell

| Field                  | Content                                              |
| ---------------------- | ---------------------------------------------------- |
| [PCMB](#pcmb-and-visi) | date of the combined meshes                          |
| [XCRI](#xcri)          | the combined meshes and the references in them       |
| [VISI](#pcmb-and-visi) | date of the tome                                     |
| [RVIS](#rvis)          | the game cell whose tome an exterior game cell is in |
| [XPRI](#xpri)          | the references the tome shows or hides one by one    |

For each game cell it builds, the generator returns the content of XCRI, XPRI and RVIS, and says which
of these and VISI to write; see [C-API.md](C-API.md). The library writes no plugins and chooses no
dates. The tool `pvb` does both; see [CLI.md](CLI.md#the-patch-plugin).

### PCMB and VISI

Each is a u16 date:

| Bits    | Meaning         |
| ------- | --------------- |
| 0 to 4  | day             |
| 5 to 8  | month           |
| 9 to 15 | year since 2000 |

`0x1F24` is 4 September 2015. The low u16 of the version control field in a record's header has the
same form. In the base game no combined reference has a version control date later than the PCMB of
its game cell. VISI and PCMB are often equal, but either can be the later one.

### XCRI

| Type                | Field                                                      |
| ------------------- | ---------------------------------------------------------- |
| u32                 | number of meshes `m`                                       |
| u32                 | number of u32 in the pairs, twice the number of references |
| `m` u32             | the keys of the combined meshes                            |
| 2 u32 per reference | form id of the reference, key of the mesh it is in         |

- The order of the keys numbers the shapes of the meshes for the tome, see
  [Previs.md](Previs.md#targets). The shipped plugins have them in ascending order with rare
  exceptions.
- A pair can name a key that is not in the list of meshes. No mesh of the game cell holds that
  reference.
- The field can be longer than 65,535 bytes. As for any field, a XXXX field with the real size then
  precedes it.

The game does not draw or collide with a reference that XCRI lists.

### XPRI

XPRI is an array of u32 form ids. Its references are not in a combined mesh and are targets of their
own. The shipped plugins never list a reference of a game cell in both fields. The bases in the base
game are of these types: ACTI, CONT, FLOR, FURN, MSTT, SCOL, STAT, TACT and TERM.

- The game draws a listed reference only where the tome shows it. One that the tome does not have is
  never drawn, so the generator returns only references the tome has.
- A reference that is combined has to leave the list.
- A listed reference can be placed in another game cell. The generator gives it no target and takes
  it off the list.

A reference in neither field is drawn individually. Only the [depth grid](Occlusion.md#depth) can hide
it.

### RVIS

RVIS is the u32 form id of the centre of the [exterior cluster](Previs.md#files). Only exterior game
cells have it. In the base game it always names the game cell at the centre position.

### Flags

Bit `0x80` in the record flags of an interior game cell marks it as without previs. The interiors of
the base game that have the flag have no VISI field, although most of them have combined meshes.

## Fields of references

These decide whether a reference is combined and whether it can hide others. The rules are in
[Precombine.md](Precombine.md#what-can-be-combined).

| Flag of the reference | Meaning                                  |
| --------------------- | ---------------------------------------- |
| `0x20`                | deleted                                  |
| `0x200`               | hidden from the local map                |
| `0x400`               | persistent                               |
| `0x800`               | initially disabled                       |
| `0x400000`            | keeps a reference out of combined meshes |

| Flag of the base | Meaning                                     |
| ---------------- | ------------------------------------------- |
| `0x10`           | static that is no occluder                  |
| `0x200`          | hidden from the local map                   |
| `0x400000`       | keeps its references out of combined meshes |
| `0x800000`       | marker                                      |

The generator's box of an XPRI target holds the object bounds of the base (OBND) and the triangles
of its model, as the reference places them. For furniture it holds the triangles alone, or OBND when
the model has none.

### Rooms

Room and portal markers of an interior decide the [keys](Precombine.md#keys) of its combined meshes.

| Field | Content                                                                               |
| ----- | ------------------------------------------------------------------------------------- |
| XRMR  | 4 bytes on a room marker. Bit 0 of the third byte marks a master room                 |
| XLRM  | u32 form id of a linked room                                                          |
| XMBR  | On any placed reference: u32 form id of the room it belongs to, whatever its position |
| XPOD  | On a portal marker: u32 form ids of the two rooms it joins                            |

## Terrain

The VHGT field of a LAND record is 1,096 bytes: a f32 offset, 33 x 33 signed bytes, and 3 more
bytes. The signed bytes are differences, with x varying fastest. The first of each row adds to the first
of the row before, and the others add to their left neighbour. The height of a point is 8 times the sum of the
offset and these differences. The points are 128 units apart.

A game cell's terrain is a target of its own, named by the form id of the LAND record.

## Load order

The library does not read plugins. The host passes it the records as the load order resolves them, with
form ids numbered as in the written plugin and the tome. How the tool `pvb` resolves a load
order is described in [CLI.md](CLI.md#load-order).

Tomes and combined meshes are named after the plugin that the game cell belongs to and its form id
without the load order byte. A game cell has one set of files, whichever plugins override it.

## How the game loads these fields

This was read from the code of `Fallout4.exe` 1.10.163 and has not been tested in the game. It holds
while the setting `bAllowPluginPreCalcDataWipe:General` is on, as it is by default. With it off, the
game reads PCMB, VISI, XCRI and XPRI from masters only. A master here is a plugin with the master flag.

The game loads the overrides of a game cell in load order:

- Each override first clears PCMB and VISI, so a blank date replaces an earlier one.
- XCRI, XPRI and RVIS stay until an override has the field, so a blank one leaves the earlier one in
  force.
- Each override replaces the record flags, `0x80` among them.
- An override with the partial form flag (`0x4000`) changes none of these fields or flags. The game still
  reads its references.
- An XCRI or XPRI of zero length counts as a blank one. An XCRI that lists 0 meshes does replace an
  earlier one.
- The form ids of the references in XCRI are translated through the load order. Those in XPRI and RVIS
  are kept as they are written.

The game looks a reference up in XPRI by its form id in the running load order. An entry therefore works
only when the plugin of the reference has the same place in the masters of the patch as in the load
order. The game treats a reference that it does not find as one in neither field. Even the entries of
Far Harbor and Nuka-World for their own references do not match when the other DLCs are loaded. Version
1.11.240 has the same code.

The cost is small. With ids that match, the game made about 1% fewer draw calls at 20 views of exteriors
of these two DLCs, and about 2% fewer at 128 views of eight of their interiors with 125 to 493 entries
each.

The game drops the combined meshes of a game cell, draws its references individually and clears PCMB
and VISI in two cases:

- It loads a LAND record of the game cell, or a reference that XCRI lists, whose version control date is
  later than PCMB or blank. The reference counts only when the top bytes of its form id and the game
  cell's are the same, so all light plugins count as one. It need not be an override. Nothing happens
  when PCMB is blank.
- PCMB is blank and the last plugin that overrides the game cell is not a master. When that plugin is a
  master, the combined meshes of an earlier XCRI stay.

The references of a plugin that is not a master are checked as that plugin loads. A later override of
the game cell with its own PCMB and XCRI therefore brings the combined meshes back. A patch that has the
master flag loads before all plugins that do not, and any of them that touches its game cells can
replace its fields or have them dropped.

The temporary references of masters are read when the game cell loads. For an exterior the game then reads
its overrides again, plugin by plugin, so a later one brings the combined meshes back here too. For an
interior the overrides have all been read by then, and combined meshes that a reference of a master drops
stay dropped. Only another date on that reference helps: the last version of it is the one checked.

An override of a temporary reference in a master is read only when the ONAM field of that master's header
lists it.

The tome of a game cell is `Data\Vis\<plugin>\<id>.uvd`. `<plugin>` is the plugin that the game cell
belongs to. `<id>` is RVIS without its top byte, or the form id of the game cell when no override has
RVIS. The game does not work out the centre of the cluster for this. A game cell with the flag `0x80`
gets no tome, and VISI is cleared when it has that flag or the file cannot be loaded. A blank VISI does
not keep the tome from loading.

Only the top byte of the form id is left out of the names of combined meshes and tomes. For a game cell of
a light plugin, the name therefore still has the plugin's light slot. That slot differs from one load
order to the next, so no files can work in all of them.

In each frame the game uses previs only when VISI of the game cell that the camera is in is not blank.
A game cell that loses its combined meshes has a blank VISI, so previs is off while the camera is in it.
The VISI of the other game cells in view does not matter.

## Unknown

- Whether HAZD and PROJ bases are allowed in XPRI. The base game lists none.
- Whether the location reference type `BlockPreVis` keeps a reference out of previs.
- The meaning of the other bits of XRMR and of the last 3 bytes of VHGT.
