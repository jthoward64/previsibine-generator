<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# Umbra input scene (`input.scene`) notes

The CK leaves the scene it hands to Umbra in its working folder beside `output.tome`, `input.scene.json`
and `log.txt`. Derived from two scene and tome pairs only (cell 000179F4 with 8 references deleted:
86516 bytes, 16 targets; a cloned variant: 141056 bytes, 25 targets). All integers little-endian.
Status: **confirmed** = held on both pairs.

## Layout

| Offset | Content |
| --- | --- |
| 0x00 | `0xBEEFCAFE` magic, then u32 `0x0F`, `6`, `0x15` (meaning unknown) |
| 0x10..0x5F | zeros |
| 0x60 | mesh records, repeated, then the object block |

### Mesh record (confirmed)

`u32 0, u32 0, u32 vertexCount, u32 1, u32 12 (stride), vertexCount x (f32 x, y, z), u32 triangleCount,
triangleCount x (u32 a, b, c)`. Vertices are in the mesh's local space, centred on the origin (walls
are about +-81 x +-221 x +-2.3; floors and ceilings are flat quads such as +-128 x +-256). Every
index is below the vertex count. Meshes end where the next one begins: a record is recognised by
`u32 1, u32 12` at +12 and +16.

### Object block (confirmed)

After the last mesh, `u32 0, u32 1`, then one 104 byte record per target, then a 52 byte tail. The
number of objects is therefore `(bytes after the last mesh - 60) / 104`, and equals the tome's
target count (`u32@0x40`).

Object record (26 words):

| Word | Content |
| --- | --- |
| 0 | id: `0xFD0000NN` for a precombined mesh (NN the ordinal), or the placed reference's FormID |
| 1 | index of the mesh it uses (several objects may share a mesh) |
| 2..13 | 3 x 4 row-major transform, rotation then translation in the fourth column (x, y, z in world units); all rotations seen were identity |
| 14 | `5` in every record seen |
| 15..17 | zeros |
| 18..24 | f32 -1.0, FLT_MAX x3, -FLT_MAX x3 (an unset AABB) |
| 25 | `1`, or `4` on the last object of the first pair |

Tail (13 words): `u32 1`, AABB min xyz, AABB max xyz as f32, then `-1.0, 1.0, 1.0, 1.0, -1.0, 0`. The
AABB is the bounds of all objects (1664, 1664, 256) to (2432, 2432, 512) in the first pair.

## Link to the tome

- **Target AABBs (confirmed, 16/16 and 25/25).** For each object, the mesh's local bounds shifted
  by the translation equals one record of tome section 0x44 (min xyz, max xyz). The tome orders
  the targets differently from the scene.
- **Header AABB (0x14..0x28).** The scene bounds rounded out to the 512 unit tile grid:
  (1664, 1664, 256)-(2432, 2432, 512) becomes (1536, 1536, 0)-(2560, 2560, 512).
- **Target count (0x40)** is the number of objects (16 and 25 here).
- **Clone difference.** A cloned cell's scene holds the cell's 16 precombined objects (`0xFD…` ids)
  plus its 9 cloned references as individual objects (FormID ids), hence 25 targets against the
  original cell's 16.

## Target ids and boxes from the cell (checked against vanilla tomes)

- **Precombined targets.** Number the shapes (NiShape blocks, one `BSPackedCombinedSharedGeomDataExtra` each) of the cell's
  combined meshes `meshes\precombined\<cell>_<hash>_oc.nif` in file name order, which is the order of the cell's XCRI hash
  list, and in block order within a file. Target `0xFD0000NN` is shape NN: its 0x44 box lies inside the union of shape NN's
  instance bounding spheres for 8456 of 8456 `0xFD` targets (QuincyPD01, SouthBostonPoliceDepartment01, LaytonTowers01,
  MassFusion02, Vault114). Numbering is not compacted: MassFusion02 and Vault114 each have 8 shapes with no target, spread
  through the order, inside the tome box and of ordinary size. Why they are left out is open.
- **Reference targets (XPRI).** The FormID targets are exactly the cell's XPRI list (7 of 7 interiors, 750 references). The box is the reference's base object bounds (OBND) placed with the reference's
  transform, as the AABB of its 8 corners, for ACTI, CONT, MSTT, TERM and STAT bases (336 of 341 exact, 2 within 1.5
  units). Furniture (FURN) uses the bounds of the model's triangles instead (43 of 64 exact, 18 within 1.5 units of the
  placed OBND). About 10 of 470 fit neither rule.
- **Tome AABB (interiors).** The header AABB is the union of the target boxes rounded out to the tile grid (multiples of
  `f32@0x0C`, 512) in 249 of 249 interior tomes. Exterior tomes do not follow it (cluster bounds).
- **Combined shape boxes.** A shape's box is the AABB of its objects' vertices, each instance placed with its stored
  transform (`R * v * scale + t`, rotation rows as stored). An object's geometry is the source model shape with the same
  vertex count and triangle count, where the triangle count is the sum of the object's three LOD ranges (geometry may sit
  in any slot), with the shape's node transforms applied (SCOL parts differ only by these). The source is the reference
  at the instance's translation; where several candidates fit, the one whose placed box centre is nearest the instance's
  bounding sphere centre. With the loose source meshes this reproduces 72-100% of interior shape boxes exactly
  (Quincy 74 of 77); most others come out larger than vanilla's, consistent with source meshes that changed after the
  combined geometry in `Fallout4 - Geometry.csg` was built (a hypothesis; the CSG is chunk-compressed and not read).
- **B+0x30 in game.** QuincyPD01 with 16, 32 and 256 loads and draws within 1.2% at 24 views (totals 10565, 10611,
  10691); smaller values cull slightly more. A hint, not a correctness field.
- **Derived targets in game.** Tomes built from references alone (targets derived, no vanilla input) against CK at
  the same poses: QuincyPD01 (24 views) draws 445 targets to CK's 444, 20 drawn by CK only and 21 by ours only;
  Vault114 (44 views at marker positions and headings) draws 6967 to 6969, 6 and 4. Against the ray oracle, Vault114
  culls 107 visible targets to CK's 105 and draws the same 2793 hidden ones.
- **B+0x34 >> 16 in game.** QuincyPD01 with 1, 8 and 40 draws the same, within one draw, at 23 of 24 views; the 24th
  varies without order (569, 485, 605), which is settle noise. No visible effect; the writer uses 1.
