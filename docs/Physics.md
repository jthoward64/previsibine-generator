<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Collision in precombined meshes

This document describes the collision data of [precombined meshes](Precombine.md), and which Havok
structures the generator can read and write.

## Where collision is

The game does not collide with a combined reference itself, so its collision has to be in the game
cell's combined files. There are two places:

| Place                      | Content                                                                               |
| -------------------------- | ------------------------------------------------------------------------------------- |
| `<cell>_Physics.nif`       | the plain static collision of all combined references, merged into one physics system |
| `HavokRoot` in a `_OC.nif` | a copy of each collision object that is not merged                                    |

The generator writes a `_Physics.nif` for every game cell it combines. When there is nothing to merge,
the file has only a root node.

## Blocks

A `bhkNPCollisionObject` ties a node to a body:

| Type | Field                           |
| ---- | ------------------------------- |
| u32  | the node                        |
| u16  | flags, `0x80` for active        |
| u32  | the `bhkPhysicsSystem` block    |
| u32  | index of the body in the system |

A `bhkPhysicsSystem` is a u32 size and a Havok packfile: version 11, 64-bit, little-endian, contents
version `hk_2014.1.0-r1`. One Havok unit is 69.99125 game units.

A file with collision has a `BSXFlags` block named `BSX` with the value 2 on its root.

## Merged collision

A physics system is merged when it has no motions and no constraints, and each body has the
collision filter 1 (plain static) and one of these shapes:

- `hknpCompressedMeshShape`, `hknpConvexPolytopeShape`, `hknpConvexShape`, `hknpCapsuleShape` or
  `hknpSphereShape`,
- `hknpStaticCompoundShape` or `hknpDynamicCompoundShape` made of those, with all instances enabled
  and scaled evenly.

The result is one `hknpPhysicsSystemData` with one material and one static body. Its shape is a
`hknpDynamicCompoundShape`, which has

- an instance per placed shape, with rotation, translation, scale and shape. Equal shapes are stored
  once.
- a bounding volume tree over the instances, in `hknpDynamicCompoundShapeData`. Node 0 is unused,
  node 1 is the root, and the last node starts the list of free nodes.

The origin of the system is the centre of the box around it. The root node of the file is placed
there.

| Limit                   | Value                                                                                      |
| ----------------------- | ------------------------------------------------------------------------------------------ |
| instances in a compound | 32,767                                                                                     |
| bits of a shape key     | the longest key among the shapes plus the bits of the instance count have to stay under 32 |

A system that does not fit stays a copy.

## Copied collision

`HavokRoot` has a child node per copied collision object, named `CLONE <name of the source node>`
and placed where the reference puts that node. The node has its own `bhkNPCollisionObject`. Each
reference has its own copy of the `bhkPhysicsSystem`. Collision objects of one reference that use
the same system share the copy.

A copied system has no motions: its list of motions is empty and every body has the motion id
`0x7FFFFFFF`, whatever the model has. A body left on a motion makes a character's walk over it
uneven, as on the helper body of a staircase.

## Scale

The scale of a copied system is written into its Havok data. The generator scales these classes
evenly about the system's origin:

- `hknpPhysicsSystemData` (motions and bodies),
- `hknpCompressedMeshShape`, `hknpConvexShape`, `hknpConvexPolytopeShape`, `hknpSphereShape`,
  `hknpCapsuleShape`,
- `hknpScaledConvexShape`, `hknpStaticCompoundShape`, `hknpDynamicCompoundShape`,
- the data and mass properties that belong to them.

A reference whose scale is not 1 is left out of the combined meshes when a system of its model has
constraints or another class. The centre of mass and inertia are not scaled.

A model is left out as well when one of its collision objects is not on a node or drawn shape under its root.

## PS4

A packfile holds objects as they are in memory, and the compiler of the PS4 places fields differently. The four bytes at
`0x10` of the packfile tell the layout:

| Bytes | Platform | Pointers | A class starts |
| --- | --- | --- | --- |
| `08 01 00 01` | PC | 8 bytes | after the padding of its parent |
| `08 01 01 01` | PS4 | 8 bytes | after the last field of its parent |
| `04 01 00 01` | the Creation Kit without Creation Kit Platform Extended | 4 bytes | after the padding of its parent |

With the setting [`join.ps4`](Settings.md#combined-meshes) the generator lays out finished systems anew. These move:

| Class | Size on the PC | On the PS4 | Fields that move |
| --- | --- | --- | --- |
| `hknpConvexShape`, `hknpSphereShape` | `0x40` | `0x30` | vertices to `0x28` |
| `hknpConvexPolytopeShape` | `0x50` | `0x40` | also planes to `0x2C`, faces to `0x30`, indices to `0x34` |
| `hknpCapsuleShape` | `0x70` | `0x60` | also the ends to `0x40` and `0x50` |
| `hknpScaledConvexShape` | `0x70` | `0x70` | core shape to `0x28`, its size to `0x30` |
| `hknpCompressedMeshShape` | `0xA0` | `0xA0` | all from `0x30` on, 8 bytes down |
| `hknpStaticCompoundShape`, `hknpDynamicCompoundShape` | `0xD0` | `0xC0` | welding map to `0x28`, tag codec to `0x50`, tree to `0xB8` |
| `hknpDynamicCompoundShapeData` | `0x38` | `0x30` | leaf count, path and root, 4 bytes down |
| `hknpBSMaterial` | `0x18` | `0x18` | both fields, 4 bytes down |

The flags of a shape stay at `0x10`, as the class aligns them to 16 bytes. The distances from the fields of a convex shape
to its vertices, planes, faces and indices change with its size. The sizes of shapes in the instances of a compound are
left as on the PC. For meshes the Creation Kit writes the same ones for pointers of 4 and of 8 bytes.

A reference stays out of the combined meshes when a system of its model has constraints or another class than those under
[Scale](#scale).

The same code with pointers of 4 bytes gives what the Creation Kit writes. The PS4 layout itself follows from its rule and
from the class reflection, and has not been compared with a file of the PS4 game or loaded on a console.

## Unknown

- Whether the PS4 game takes the generator's collision, and whether anything else in its combined meshes is different.
- Which size an instance of a compound has on the PS4 for a convex shape, whose object is 16 bytes smaller there.
- Whether the game needs a `_Physics.nif` for a game cell without merged collision.
- Whether several references can share one `bhkPhysicsSystem`.
- Whether the centre of mass and inertia have any effect on a body that does not move.
- What effect the material of the merged body has, given that the shapes keep their own.
