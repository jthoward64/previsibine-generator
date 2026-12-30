<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Precombined meshes

This document describes the precombined meshes of Fallout 4: their files, which references can be
combined, and how the game uses the result. [Physics.md](Physics.md) covers collision,
[Records.md](Records.md) the plugin fields, and [Algorithm.md](Algorithm.md) how the generator groups
and joins shapes. The terms "game cell", "target" and "tome" are defined in
[Previs.md](Previs.md#terms).

## Overview

A combined mesh holds the shapes of many placed references of one game cell, sorted into few draws
by how they look. The [XCRI field](Records.md#xcri) of the game cell lists its combined meshes and
the references in each. The game loads the meshes with the game cell and neither draws nor collides
with the listed references themselves. A combined mesh must therefore hold all of a listed
reference: whatever it leaves out does not exist in the game.

## Files

| File | Content |
| --- | --- |
| `Meshes\Precombined\<cell>_<key>_OC.nif` | one combined mesh |
| `Meshes\Precombined\<cell>_Physics.nif` | merged static collision of the game cell |
| `<plugin name> - Geometry.csg` | geometry shared by the plugin's combined meshes |
| `<plugin name>.cdx` | index of the files each game cell needs |

`<cell>` is the low 24 bits of the game cell's form id and `<key>` the mesh's key, both as eight
hexadecimal digits. For a game cell that belongs to a plugin other than `Fallout4.esm`, the two mesh
files are in a folder named for that plugin with its extension:
`Meshes\Precombined\DLCNukaWorld.esm\00003151_1F475F65_OC.nif`. `<plugin name>` has no extension.

## Keys

The key of a combined mesh is a u32 that says where in the game cell its references are. The
generator follows the grouping of the shipped data.

| Place of the reference | Key |
| --- | --- |
| exterior | hash of the boxes its bounding sphere touches; the boxes divide the game cell in 2 x 2 x 4, each 2048 x 2048 x 1024 units, starting at the lowest terrain of the game cell |
| interior, its record names a room (XMBR) | form id of that room, or of the master room it is linked to |
| interior, in a room or portal marker | form id of the marker, or of the master room its room is linked to |
| interior, elsewhere | hash of the 512 unit cube its bounding sphere's centre is in |

Two high bits carry flags:

| Bit | Meaning |
| --- | --- |
| `0x80000000` | the base object is flagged as no occluder (record flag `0x10`) |
| `0x40000000` | exterior reference with a bounding sphere of a radius under 100 units |

The hash is the engine's CRC-32 (reflected polynomial `0xEDB88320`, no inversion before or after),
shifted right by 2. For an exterior key it runs over five u32: one per layer of boxes, with bit
`3 * x + y` set for each box the sphere touches, and a zero. For an interior key it runs over the
low corner of the cube as three f32, where a negative coordinate wraps as an unsigned 32-bit number
before the conversion.

## The mesh file

A combined mesh is a NIF of version 20.2.0.7 with user version 12 and stream version 130:

```
NiNode "<cell>_<key>_OC"
  BSXFlags "BSX" = 2                          only with collision
  NiNode ""
    BSTriShape or BSMeshLODTriShape           one per draw
      BSPackedCombinedSharedGeomDataExtra     or BSPackedCombinedGeomDataExtra
      BSLightingShaderProperty or BSEffectShaderProperty
        BSShaderTextureSet
      NiAlphaProperty
  NiNode "HavokRoot"                          only with collision, see Physics.md
```

Each shape is one target of the game cell's tome.

### Shapes

The shape block has no geometry of its own. Its fields describe the whole draw:

- The translation is the centre of the combined geometry's box, in world units. The rotation is none
  and the scale is 1. The bounding sphere has its centre at 0.
- The vertex and triangle counts are those of all instances together. The data size is 0.
- The vertex descriptor is the stored one with positions widened to full precision.
- `BSMeshLODTriShape` is for shapes with levels of detail and has three triangle counts after the
  data size.

A shape can have at most 65,535 vertices over all instances.

### Packed geometry

The extra data block of a shape, named `PCD`, holds the geometry as *objects* and their *instances*.
An object is one piece of source geometry. An instance is one placement of it.

| Type | Field |
| --- | --- |
| u32 | name |
| u64 | vertex descriptor, positions in full precision |
| u32 | vertices over all instances |
| u32 | triangles over all instances |
| 2 f32 | leaf amplitude and leaf frequency, 0 for a shape that does not sway |
| u32 | number of objects |
| 2 u32 per object | file id and offset of the geometry; only in the shared block |
| | the objects |

An object:

| Type | Field |
| --- | --- |
| u32 | vertices |
| u32 | number of levels of detail, 3 |
| 3 x 2 u32 | triangles and first index of each level |
| u32 | number of instances |
| 72 bytes each | the instances |
| u64 | vertex descriptor of the stored vertices |
| | vertices, then u16 indices; only in the block that is not shared |

An instance:

| Type | Field |
| --- | --- |
| f32 | greyscale to palette scale |
| 9 f32 | rotation by rows |
| 3 f32 | translation in world units |
| f32 | scale |
| 4 f32 | bounding sphere in world units, centre and radius |

A vertex `v` lands at `translation + scale * rotation * v`.

The game draws a shape with hardware instances when it has at least 64 vertices and 96 triangles
over all instances, and some object in it has more than one instance.

### Vertices

The low four bits of a vertex descriptor are the size of a vertex in units of 4 bytes, and the next
hexadecimal digits are the offsets of the attributes in the same unit. The attributes are flags from
bit 44:

| Flag | Attribute |
| --- | --- |
| `0x001` | position |
| `0x002` | texture coordinates |
| `0x008` | normal |
| `0x010` | tangent |
| `0x020` | colour |
| `0x400` | positions in full precision |

The generator combines shapes with these attributes only. It stores positions in half precision and
converts source shapes in full precision.

## The .csg file

| Type | Field |
| --- | --- |
| 4 bytes | `bcsg` |
| u32 | number of records |
| u32 | number of chunks |
| 2 u32 per chunk | compressed size and file offset |
| 20 bytes per record | the records |
| | the chunks |

Each chunk is a zlib stream of 64 KiB of the uncompressed geometry, and the last may be shorter. A
record is u32 offset in the uncompressed geometry, u64 vertex descriptor, u32 vertices and u32
indices. Records are sorted by offset. A piece of geometry is its vertices followed by its u16
indices. It may cross chunks.

A packed object names a piece by file id and offset. The file id is the CRC-32 above over the lower
case file name without its extension, for example `fallout4 - geometry`. The uncompressed geometry
of one file cannot exceed 4 GiB, since offsets are u32.

Files without shared geometry are valid: the block `BSPackedCombinedGeomDataExtra` holds everything
in the mesh.

## The .cdx file

A `.cdx` file is an index of the files that belong to each game cell.

The file is `bcdx`, a u32 number of rows, and the rows in ascending order, each a u64 key and a u64
value.

| Bits of the key | Interior | Exterior |
| --- | --- | --- |
| 32 to 63 | form id of the game cell | form id of the worldspace |
| 20 to 31 | 0 | grid x, 12 bits |
| 8 to 19 | 0 | grid y, 12 bits |
| 7 | 1 | 0 |
| 0 to 6 | kind of row | kind of row |

| Kind | Row | Value |
| --- | --- | --- |
| 0 | piece of shared geometry | `file id of the .csg << 32 \| offset of the record` |
| 1 | lighting material, `.bgsm` | `hash of the folder << 32 \| hash of the name` |
| 2 | effect material, `.bgem` | the same |
| 3 | normal or specular texture, `_n` or `_s` | the same |
| 4 | diffuse, environment or gradient texture, `_d`, `_e` or `_lgrad` | the same |
| 6 | combined mesh | `cell form id << 32 \| key` |
| 7 | tome | `hash of the folder << 32 \| hash of the name` |
| 8 | no tome | `hash of the folder << 32` |

The tome's folder is hashed as `vis\<plugin>` and its name as eight digits without an extension,
both in lower case, with the CRC-32 above.

In the shipped indexes every interior with rows of kind 6 has one of kind 7 or 8, never both. The folder of
kind 8 is hashed as `vis` alone. No exterior has a row of kind 8.

Form ids are numbered as in the records of the plugin the file is for. The top byte is the place of the
form's plugin in that plugin's list of masters, or the number of masters for a form of the plugin itself.
An index can therefore name game cells and worldspaces of any of its plugin's masters.

| Index | Masters of its plugin | Top bytes in its keys |
| --- | --- | --- |
| `DLCCoast.cdx` | 1 | 0, 1 |
| `AGNISNikaCola01.cdx` | 7 | 0, 7 |
| `prp.cdx` | 9 | 0, 1, 3, 5, 6 |
| `DiamondCity-PreVis.cdx` | 16 | 0, 10, 11 |

The generator writes rows of kinds 6, 7 and, for interiors, 8. The game loads and draws combined meshes with shared
geometry from such an index.

## Loading

The game opens `<plugin name> - Geometry.csg` and `<plugin name>.cdx` for each plugin it loads, by the
plugin's name, with no entry in an `.ini` file. The files of `Fallout4.esm` are the exception: the
settings `SGeometryPackageList` and `SCellResourceIndexFileList` name them. It opens neither file for a
plugin that is in the data folder but not loaded.

A packed object whose piece is in no opened `.csg` gets a zeroed stand-in with room for two bytes of
indices per triangle, but the game then reads six bytes per triangle. The read runs past the stand-in,
and the game can crash when the cell loads. Combined meshes with shared geometry therefore need their
plugin loaded. A combined mesh with an unchanged key has the same name as the mesh it replaces, so the
records of other plugins load a loose mesh even when its own plugin is not loaded.

With the setting `bUseCombinedObjects:General` off, the game loads no combined meshes in any game cell and
draws the references individually. This was read from the code of `Fallout4.exe` 1.10.163 and has not
been tested in the game.

## What can be combined

### References

The generator combines a reference only when all of this holds:

- Its base is a static (STAT) or static collection (SCOL). The base game combines no others.
- It is not deleted (`0x20`), persistent (`0x400`) or initially disabled (`0x800`), and does not
  have the flag `0x400000`.
- Its base is not a marker (`0x800000`) and does not have the flag `0x400000`.
- It has no enable parent, attach reference, emittance, location reference type or script.
- It has no linked reference, except one with the keyword `00195411`. That one leads to the distant model of a building,
  whose parts are linked to it. Some parts of the base game lack the keyword, so `pvb` passes over a link without one
  when it leads to such a model or to another plain static, which has no script, enable parent, location reference type or
  link of its own and is not disabled. The Creation Kit leaves these parts apart.
- It is not something a settlement workshop can scrap: a recipe makes its base, or a list the base is in, and it stands
  in a build area of the workshop, or within 5,000 units of a workshop without one. Areas that start disabled count,
  as those of Vault 88 that open later.

### Models

A model stays apart when it has:

- a controller, a particle system or a light. A transform controller does not count when it has no keys and sets nothing its
  node does not have already; the Creation Kit combines such a model only when the controller is on the root node,
- `NiSwitchNode`, `NiLODNode`, `BSDamageStage` or `NiBillboardNode`,
- ragdoll flags (`0x48` in `BSXFlags`),
- a drawn shape other than `BSTriShape`, `BSMeshLODTriShape` or `BSSubIndexTriShape`, or one without
  a shader or with other vertex attributes than those above,
- collision that cannot be scaled to the reference, see [Physics.md](Physics.md#scale).

A static collection has a model file merged from its parts. Some collections of the base game have none in any archive, 57 of
them in Automatron, and are shipped only in combined meshes. `pvb` makes these of their parts, which then have to pass the list
above. What is left loose for want of a file is listed at the end of a build.

### Placement

A reference at position `p` with the stored rotation `(rx, ry, rz)` in radians and scale `s` places
a model's point `v` at

```
p + s * Rx(-rx) * Ry(-ry) * Rz(-rz) * v
```

where `Ra(t)` is the right-handed rotation by `t` about axis `a`. A positive `rz` turns the object
clockwise seen from above. The game ignores the translation and rotation of the model's root node
and keeps its scale.

## Shaders and materials

The shader block of a combined shape carries the values of the material file. A source model often
has only a stand-in that names the file, so the generator fills in the shader, the texture set and
the alpha property from the BGSM or BGEM file. Material swaps are applied before that. A swap to a
file that does not exist keeps the shape's own material.

Two shapes can share a draw when their shader values, texture sets, alpha properties, vertex
descriptors and leaf values are equal. The material's name does not matter, and neither does the
greyscale to palette scale, because each instance has its own.

These shader flags have a special meaning for combined shapes:

| Flag | Meaning |
| --- | --- |
| second word, bit 7 | combined shape; set on all of them |
| second word, bit 18 | hidden on the local map |
| first word, bit 20 | drawn by shadow passes and the local map alone |
| first word, bit 9 | casts shadows |

A shape with bit 20 of the first word and bit 18 of the second, and no material name, is drawn for
shadows only. Its vertices must have texture coordinates, a normal and a tangent, or its sun shadows are
missing in the game. The values need not be right unless the shape is alpha tested: the generator points
all three at the same four bytes, and gives alpha tested shapes texture coordinates of their own.

### Alpha test

With the alpha test on, a pixel is a hole when the texture's alpha times the vertex alpha is below
`(reference + 1) / 255`, or below `6 / 255` when the reference is 4. An equal value is solid.

- The reference of the material file replaces that of the alpha property. The game does not read the file for a shape without a
  material name. Of what the file sets on a shape, the shader block, texture set and alpha property hold all but two things: the
  name of the root material, whose wetness the block has, and the mark of a non-occluder, for which only the console command
  `HideNonOccluders` was found to look.
- Where the material lets references set it, the first byte of a placed reference's XALP field takes its place. With 255
  nothing of the shape is drawn. Combined meshes of the Creation Kit do not have this value. The generator writes it to the
  alpha property and leaves out the material name, so shapes of one material with different values do not share a draw.
- The vertex alpha is 1 for a mesh without vertex colours.
- A material that is animated as a tree ignores vertex alpha.

## Unknown

- What the game does with rows of kinds 0 to 4 in a `.cdx` file.
- Whether the game loads a combined mesh that has no row in a `.cdx` file, in an interior or an
  exterior, and whether it adds up the rows of all plugins.
- Whether the game reads the top byte of a form id in a `.cdx` file by the plugin's list of masters,
  as the files are written.
- Whether the game draws world objects whose BGSM or BGEM file holds JSON text in place of the
  binary format. The generator treats such materials as see-through.
- Whether the game attaches a mesh whose key names a room to that room and hides it with the room.
- Whether the game reads the material file of a shape without a material name after the mesh is loaded.
- Whether a material name on a shape for shadows only makes the game take its flags from the file.
- Whether the game stops drawing a mesh with the key bit `0x40000000` at a distance while previs is
  off.
- Whether a change to a combined reference has any effect in the game when its date does not make the
  game [drop the combined meshes](Records.md#how-the-game-loads-these-fields).
