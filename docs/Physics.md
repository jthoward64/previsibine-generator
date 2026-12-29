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

A model is left out as well when one of its collision objects is not on a node under its root.

## Unknown

- Whether the game needs a `_Physics.nif` for a game cell without merged collision.
- Whether several references can share one `bhkPhysicsSystem`.
- Whether the centre of mass and inertia have any effect on a body that does not move.
- What effect the material of the merged body has, given that the shapes keep their own.
