<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: CC-BY-NC-SA-4.0
-->

# .uvd (Umbra tome) format notes

Derived only from sample files (2846 tomes: vanilla, DLC, PRP, ELFX). All integers little-endian.
Status tags: **confirmed** = held on every sample, **hypothesis** = plausible, unproven.

## Header (0x00..0x14F)

| Offset | Type | Meaning | Status |
| --- | --- | --- | --- |
| 0x00 | u32 | `0xD6000012` magic/version | confirmed |
| 0x04 | u32 | CRC-32C of bytes `[8:]` | confirmed (2846/2846) |
| 0x08 | u32 | total file size | confirmed |
| 0x0C | f32 | 512.0, equals `T` in the settings string (tile size) | confirmed constant |
| 0x10 | f32 | 0.0 | confirmed constant |
| 0x14 | 6 x f32 | AABB min xyz, max xyz (12288 wide in X/Y) | confirmed on 3 samples |
| 0x2C | u32 | equals `u32@0x38 * 32` | confirmed |
| 0x30 | u32 | offset of first section, always 0x150 | confirmed |
| 0x38 | u32 | count N; `u32@0x90 == N` | confirmed |
| 0xBC | ASCII | NUL-terminated builder settings, see below | confirmed |

### Checksum at 0x04 (confirmed)

`u32@0x04` is CRC-32C (Castagnoli, polynomial 0x1EDC6F41 reflected as 0x82F63B78, initial value
0xFFFFFFFF, final xor 0xFFFFFFFF) over every byte from offset 8 to the end of the file. It matches
in 2846 of 2846 samples. Found by trying common hash functions over start and end offset pairs on two
small tomes. Whether the game rejects a bad checksum is untested.

### Determinism (confirmed on one cell)

CK 1.10.162 under CKPE rebuilt interior cell 000179F4 (`PlayerHomeInterior`) from a seed plugin and
produced a tome of the same size as the vanilla one. Only 6 bytes differ: the 0x04 word and the two
version digits in the settings string (17 vs 22). The builder is deterministic, so the CK works as an
oracle for controlled variants.

### Controlled variant: one reference moved (observed, one cell)

Same cell (000179F4), one of nine overridden references moved 64 units along X, everything else
identical. File size 5200 -> 5600. The object count (0x40 = 16) and the per-item count (0x38 = 1) are
unchanged. Section 0x58 grew 16 -> 32 bytes as `u32@0x5C` went 15 -> 22; section 0xA0 grew by 384
bytes; 0x44 kept its length but 236 of its bytes changed (AABBs recomputed); the other sections kept
their length. 0x58 is not simply 2 x `u32@0x5C` here (it is in some large files), so its length rule
is still open.

### Controlled variants, cell 000179F4 (observed)

Baseline plus the same seed with reference N moved along X, rebuilt by the CK each time:

| Variant | Size | 0x54 | 0x5C | len 0x58 | len 0xA0 |
| --- | --- | --- | --- | --- | --- |
| baseline | 5200 | 68 | 15 | 16 | 3824 |
| ref 0 moved 1 | 5376 | 68 | 15 | 16 | 4000 |
| ref 0 moved 64 | 5600 | 68 | 22 | 32 | 4208 |
| ref 0 moved 128 | 5584 | 100 | 18 | 16 | 4208 |
| ref 3 moved 64 | 6832 | 68 | 20 | 16 | 5456 |

Every other section length (0x30, 0x3C, 0x44, 0x50, 0x80, 0x88, 0x98, 0x9C, 0xA4, 0xA8), the
object count 0x40 (16) and the counts 0x38 and 0x7C stay fixed. Even a 1 unit move changes 0xA0 by 176
bytes, so 0xA0 is variable-length data that tracks geometry, not a count x stride array. The size
change is not monotonic in the distance moved and depends on which reference moves.

`len(0x58)` does not follow `u32@0x5C` times a fixed byte or bit width across 716 sampled tomes
(bytes per entry spread from about 1 to 2.5; 16 bits fits only 30%), so 0x58 is likely
variable-length coded.

### Seed size does not matter (confirmed on one cell)

Overriding 1, 2 or all 9 static references of 000179F4 gave byte-identical tomes (0x04 included)
when nothing moved, and the 1-reference seed with one reference moved 64 units matched the
9-reference seed with the same move exactly. A tome is a pure function of the cell's resulting
geometry, so overriding references only selects the cell for rebuild and does not remove objects.
Removing objects needs a deleted or disabled reference.

### Deleting references (observed, cell 000179F4, 9 static references)

| Deleted | Size | 0x54 | 0x5C | len 0x58 | len 0xA0 | len 0xA8 | Precombined meshes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 0 | 5200 | 68 | 15 | 16 | 3824 | 448 | 4 |
| 1 | 5888 | 100 | 21 | 32 | 4496 | 448 | 4 |
| 5 | 7616 | 100 | 16 | 16 | 6208 | 480 | 2 |
| 8 | 7136 | 100 | 13 | 16 | 5744 | 464 | not recorded |
| 9 | no tome | | | | | | none: 8 byte .psg, no .cdx, previs wrote nothing |

The object count (0x40) stays 16 and every other section keeps its length. Fewer live objects makes
the tome larger, not smaller, and not monotonically. A cell with no live static references cannot
be built by the CK: BuildCDX writes no file and GeneratePreVisData exits without a tome or PreVis.esp.

### Umbra's own working files (observed)

Each CK previs run leaves four files in the CK's working folder, overwritten per cell:

- `log.txt`: the Umbra log. For the 7136 byte tome of 000179F4 (8 references deleted) it says
  `Umbra 3 Optimizer version 3.3.22`, `T: 512 O: 128 H: 16 B: 100` (the settings string),
  `Tile grid 8x8x4 ... 4 tiles`, `39/39 cells reachable`, `collapsed leaf tiles 4 => 1`,
  `object list: 12 B, cluster list: 0 B` and `created tome with 1 tiles, 16 targets and 0 gates`.
- `output.tome`: byte-identical to the `.uvd` the CK writes.
- `input.scene`: the scene given to Umbra, 86516 bytes here, starting `FE CA EF BE` (0xBEEFCAFE),
  then 0x0F, 6, 0x15.
- `input.scene.json`: the run settings.

`u32@0x40` is the target count (confirmed: the scene's object count equals it in both pairs, and
section 0x44 holds the world AABB of each target, see `umbra-scene.md`). `u32@0x38` (1) is
probably the tile count ("1 tiles"; hypothesis). Large tomes would then have hundreds of tiles and
thousands of targets, consistent with the exterior samples.

### Cloned cells in one CK run (observed)

A plugin holding four copies of cell 000179F4 as new cells (placed objects only, no lights or NPCs)
built four tomes in one CK run, written as `Vis/<plugin>/<cell id without plugin index>.uvd`. They are
not equivalent to the original cell's tomes:

| Variant | Original size | Clone size | Targets 0x40 (orig / clone) |
| --- | --- | --- | --- |
| unchanged | 5200 | 5504 | 16 / 25 |
| 1 deleted | 5888 | 6128 | 16 / 24 |
| 5 deleted | 7616 | 7904 | not recorded |
| ref 0 moved 64 | 5600 | 5888 | not recorded |

The AABB (0x14) and the fixed sections 0x30, 0x3C, 0x80, 0x88, 0x98, 0x9C and 0xA4 are the same
for the unchanged, 1-deleted and moved variants. Section 0xA0 has the same length but different bytes,
and 0x44, 0x50 and 0x58 are larger in the clone. Use clones to compare variants with each other, not
with the original cell.

### Settings string (0xBC)

`T 512.0 SO 128.0 SH 16.000 BF 100 F 0 CS 0.0 - 3.3.<ver> F 1 0 OG 0`

Identical in all files except `<ver>`: `17` for vanilla and DLC, `22` for PRP and ELFX.
Key meanings are not decoded.

## Section directory

Header slots holding section offsets are 16-byte aligned and inside the file. Mandatory in every
sample: 0x30, 0x3C, 0x44, 0x50, 0x58, 0x80, 0x88, 0x98, 0x9C, 0xA0, 0xA4, 0xA8. Optional (omitted
when zero): 0x48, 0x60, 0x84, 0x6C, 0x70, 0x78.

Sections are contiguous and no two offsets coincide. The file order of present sections is always a
subsequence of:

`0x30, 0x3C, 0x98, 0x9C, 0x88, 0x58, 0x60, 0x80, 0x84, 0x70, 0x78, 0x44, 0x48, 0x50, 0xA0, 0x6C, 0xA4, 0xA8`

A section's length is the next offset minus its own (the last runs to end of file).

### Length = count x stride (rounded up to 16)

| Section slot | Count word | Stride |
| --- | --- | --- |
| 0x3C, 0x88, 0x9C | 0x38 | 4 |
| 0xA4 | 0x38 | 8 |
| 0x44 | 0x40 | 24 |
| 0x48 | 0x40 | 32 |
| 0x50 | 0x40 | 4 |
| 0x80 | 0x7C | 20 |
| 0x70 | 0x74 | 12 |
| 0x6C, 0x78 | 0x68 | 4 |

Held on a one-in-six sample (about 475 files). Stride-4 on 0x3C/0x88/0x9C is ambiguous with
0x8C (stride 8) and 0x90 (stride 4).

### Section 0x44: object AABBs (confirmed)

`0x40` records of 6 x f32: min xyz, max xyz, with min <= max on every axis in every sample.

### Section 0x48: padded AABBs (hypothesis)

`0x40` records of 8 x f32: min xyz, 0.0, max xyz, then usually `0x7F7FFFFF` (FLT_MAX). Equal to the
matching 0x44 record in about 99.93% of 69193 records compared. The rest have Y and Z of the min
swapped, a different max, and `16777216.0` in the last word. Absent from 608 of 2846 files.

### Section 0x80: range table into 0x84 (confirmed)

`0x7C` records of 5 x u32. Words 0 and 1 are (start, count): in every file each start equals the sum
of the counts before it. Words 2 to 4 are packed data, not decoded.

### Section 0x84: 16-byte records (confirmed layout size)

Length is exactly 16 x (sum of the 0x80 counts) in all 2490 files that have it; the 356 files
without it have a zero total. Record contents not decoded.

### Per-item arrays of count 0x38 (hypothesis, from one file)

Sections 0x3C, 0x88, 0x9C (4 bytes each) and 0xA4 (8 bytes) all have `u32@0x38` entries.
In one 45-entry sample: 0x3C holds f32 values that are multiples of 512 (4608, 3584, 2560, 1536,
so tile-size multiples), 0x9C holds f32 values, mostly -1.0, 0x88 holds small u32 values, mostly 0.
0xA4 reads as alternating (value, value) pairs.

### Section 0x84 bit packing (hypothesis, from one file)

The top 3 bits of word 0 vary (0, 2, 4, 6 seen) and the remaining words are dominated by repeating
3-bit patterns (0x9248, 0x4924, 0xB6DA), so the payload looks bit-packed in 3-bit units.

### Not yet explained

Variable-length with no simple function of the header words found: 0x30, 0x58, 0x60, 0x98,
0xA0 (by far the largest), 0xA8. Unexplained header words: 0x34, 0x54, 0x5C, 0x64, 0x8C, 0x94.

## Full-corpus checks (all 2846 samples)

Section length is the distance to the next present section offset in the fixed file order.

- 0x3C, 0x88, 0x9C, 0xA4 and 0x80 fit their count x stride (rounded up to 16) in 2846/2846 files.
  `len(0x3C) == 16 * (N / 4 + 1)` with N = `u32@0x38` (integer division).
- 0x44 and 0x50 fit in 2843/2843; the 3 files without them (size 1056) have 0x40 = 0. 0x48 fits in
  2235/2235 and is absent in 611 files.
- 0x6C and 0x70 fit in 835/835. 0x6C, 0x70 and 0x78 are absent together in 2011 files, where
  0x34, 0x68 and 0x74 are 0.
- 0x78 fits in 815/835. The other 20 are 16 bytes longer than expected (18 files) or 48 longer (2).
  No pattern by version or source.
- `u32@0x8C == ceil(N / 2)`, so `len(0xA4) == 16 * u32@0x8C`.
- `u32@0x64 == 0` iff section 0x60 is absent. `u32@0x5C == 0` iff section 0x58 is absent.
  `u32@0x94 == 1` iff N == 1. `u32@0x34` is 0 in every file.
- 3.3.17 and 3.3.22 tomes share the same section order and always-zero header words. Only slot
  presence frequency differs. No structural difference was found.
- Rejected: 0x38 is not the grid cell count (the AABB is 24 tiles wide in X and Y in every file
  while N ranges 1 to 1565). `u32@0x54` does not relate to any other count (a few values repeat
  across many files, so it may be a world constant). `u32@0x94` grows with N roughly like a log but
  is not bit_length or ceil(log2) of N (it is the tile tree's depth + 1, see "Multi-tile tomes").

## Section 0xA0 (partly decoded)

Starts with a table of N absolute file offsets (N = `u32@0x38`, zero-padded to a multiple of 4), one
per item. A zero entry means the item has no block. The non-zero entries are strictly increasing in
300/300 sampled files, so blocks are stored in table order.

Each block starts at its table offset B and begins with an AABB of 6 x f32. Offsets inside a block
header are relative to B, not to the section. Observed on two small tomes (one block each); the
field meanings are hypotheses.

| Block offset | Value in 000179F4 | Notes |
| --- | --- | --- |
| +0x00 | 6 x f32 | block AABB (1536,1536,0)-(2560,2560,512) |
| +0x18 | 0x1626 | low 4 bits: leaf width; above: 2 × block tree nodes, the bit length of the codes (190745 of 190745 blocks) |
| +0x1C | 0xE40 | end of the record array |
| +0x20 | 0xE90 | offset of region C (see below) |
| +0x24 | 3 | float count of region B (hypothesis, 3 here) |
| +0x28 | 0xE80 | offset of region B |
| +0x2C | 0xEE001 | `(block length << 8) \| flag`, see below |
| +0x30 | 16.0 | equals `SH` in the settings string |
| +0x34 | 0x10015 | low 16 bits = node count (0x15 = 21), high 16 bits unknown |
| +0x38 | 0x50 | offset of the node table |
| +0x3C | 0x350 | offset of the record array |

Node table (at B+0x50): 21 nodes of 9 words, 36 bytes each:
`[first_record, record_count, a, b, 0, 0, w1, w2, w3]`. `first_record` is the running sum of the
previous `record_count` values, and the sum of all counts equals the number of records. Words
w1..w3 are packed 16-bit values whose low bits are fill (for example 0x1FFF, 0x7FFF, 0xE7FF), which
looks like quantised bounds on a coarse grid.

Record array (at B+0x350): 16-byte records, 175 of them here, ending exactly at B+0xE40. Each record is
`u32 flags` (top bits vary: 0xA0, 0x20, 0x60, 0x80, 0x93/0x13/0x53/0xB3/0x73/0x33 followed by
0xFFFFFF) then a `u16 index, u16 0x7FFF`-style word and two words of quantised 16-bit values. After the
records come a short non-aligned blob, then a bit-packed tail.

### Block length and layout (confirmed on multi-block tomes)

- **Block length** is `u32@B+0x2C >> 8`. It equals the distance to the next block, or to the end of
  the section for the last one, in 43763 of 43763 blocks (400 tomes). The low byte is a flag, 0 or 1.
- **Node table** starts at `B+0x50` in every block (19785/19785) and the record array follows at
  `B + 0x50 + ceil16(36 * nodes)` (19785/19785), so `u32@B+0x38` and `u32@B+0x3C` are derivable.
- Node `first_record` and `record_count` chain correctly (running sum equals the record count) in
  19616 of 19785 blocks. The remainder are not understood.
- **Flag 0** blocks (about 42%) have no regions A, B or C: header, node table, then records to the end
  of the block, `u32@B+0x34 >> 16` is 0 and the node count is small.
- **Flag 1** blocks have records up to `u32@B+0x1C`, then three regions up to the block end:
  - **A**, `[+0x1C, +0x28)`: the point-location tree's codes and rank directory. See "Flag 1 blocks: point-location tree".
  - **B**, `[+0x28, +0x20)`: an f32 table of `u32@B+0x24` values (many repeated). It fits
    `ceil16(4 * count)` in 10270 of 11516 blocks. The values look like world coordinates
    (for example 3456.0, 1408.0, 384.0).
  - **C**, `[+0x20, length)`: bit-packed array with a short repeating bit pattern (0x04104104 is a
    6-bit period, 0x08421084 a 5-bit period), so fixed-width entries of 5 or 6 bits followed by zero
    padding. Width is probably set by `u32@B+0x18`.
- `u32@B+0x34 >> 16` (flag 1) is a small count with a decaying distribution (1 most common, up to
  43). Meaning unknown.

### Records (16 bytes, observed over 6.6 million)

Four u32 words. Observations only, no field is proven.

- Word 0, top 3 bits: values 0 to 5 in almost all records (some 7), which looks like a face or
  direction code. The next bits are flags: 0x04 in flag 0 blocks, 0x13/0x33/0x53/0x73/0x93/0xB3 in
  both. The low 24 bits are an id-like value or 0xFFFFFF (none).
- Word 1: high 16 bits are a small index (0 is the most common, decaying), not bounded by the target
  count. Low 16 bits are a quantised coordinate or 0xFFFF.
- Words 2 and 3: four more 16-bit values. The common values are 0x0000, 0x1FFF, 0x3FFF, 0x5FFF,
  0x7FFF, 0x9FFF, 0xBFFF, 0xDFFF and 0xFFFF, so a coordinate quantised to eighths of the 512 unit tile
  (64 unit cells), with the low 13 bits filled. Five such coordinates per record, so each record
  looks like a box plus an index and a face code.

### Node fields (observed, 440757 nodes in 80 tomes)

A node is nine u32 words: `first_record, record_count, a, b, c, d, w6, w7, w8`. Words 6 to 8 hold six
u16 values `u0..u5` (low half first). In every node, `u0 <= u5`, `u1 <= u2` and `u3 <= u4`, so the six
values are three (min, max) pairs in the order `A = (u0, u5)`, `B = (u1, u2)`, `C = (u3, u4)`.
They are quantised against the block AABB (0 to 0xFFFF). A single-node block spanning its tile
has `w6..w8 = 0, 0x0000FFFF, 0xFFFFFFFF`, which decodes to the full range on all three axes.
Which of A, B, C is x, y or z is not yet known. The node boxes of one block overlap and do not tile
the block, so they are not a partition of it. `c` and `d` are 0 or small; `a` and `b` are small
integers whose meaning is unknown.

A one-node block (tome 000016d9, one target) has six records, one per box face: word 0 is
`(face * 2 + 1) << 28 | 0x03FFFFFF` for face 0 to 5, word 1 low half is 0 for the min side and
0xFFFF for the max side, and words 2 and 3 are `(0, 0xFFFF)` extents. So a record whose word 0 has
bit 28 set describes a face of the node box, and the face index is `word0 >> 29`. Records with bit
28 clear carry an index in the high half of word 1 and a coarser rectangle.

## Section 0x58 (partly decoded)

`u32@0x5C` values packed LSB-first into a bit array of fixed width `w`, zero padded to a multiple of 16
bytes. The values are target runs; see "0x58 values are target runs" below, which supersedes the value hypothesis that
stood here. `w` is not stored: it is `k + bit_length(longest run)` (2843 of 2843), i.e. the bit length of the largest
value, and of the widths the section length allows exactly one gives valid runs in every tome (2843 of 2843).

`u32@0x54 & 15` is `k`, the bit width of the start field. It is `bit_length(T - 1)` in only 2661 of 2843, so it is
stored, not derived. Bits 5 to 9 are `w - k`, the bit width of the length field, so the reader knows `w` (2843 of 2843; bit 4
is always clear). A value that disagrees with the packed width makes the game misread every run: a re-encode of 00149cd2 whose
longest run needs 6 bits froze the game while 0x54 still said 3. Bits 10 and up are not explained; they are 0 in one-tile tomes.

### Cell and portal model for 0xA0 (hypothesis, about 97% fit)

Checked on 1521017 records from 40 tomes.

**Axes.** The node bounds `(u0..u5)` are three (min, max) pairs in the order `Y = (u0, u5)`,
`X = (u1, u2)`, `Z = (u3, u4)`, each quantised over the block AABB. The earlier "A, B, C" names are
Y, X, Z. Z is confirmed against one tome whose flat target lies at the top of the tile and whose
node boxes leave a gap exactly at that plane. X and Y are inferred from the fit below and are
not independently confirmed.

**Nodes are free-space boxes.** In tome 00058955 (one flat target) the six node boxes do not cover
the target's plane: there is a quantised gap between the nodes below and above it. So a node is a
box of empty space (a cell), and the cells of one block tile the space not occupied by geometry.

**Records are the faces of a cell.** For a record in a node's range:

| Field | Meaning |
| --- | --- |
| word 0 bits 31..29 | face index `f`: axis `f >> 1` (0 = X, 1 = Y, 2 = Z), side `f & 1` (0 = min, 1 = max) |
| word 0 bit 28 | set on the six faces that lie on the block boundary, whose word 0 is then `(f * 2 + 1) << 28 \| 0x03FFFFFF` and whose neighbour index is 0 |
| word 1 high 16 | neighbour node index across the face (0 for boundary faces) |
| word 1 low 16 | position of the face plane along its axis, equal to the node bound on that side in 66% of records and within 0x1000 in 97% |
| word 2 | `(min << 16) \| max` of the face rectangle along axis `(f_axis + 1) % 3` |
| word 3 | `(min << 16) \| max` of the face rectangle along axis `(f_axis + 2) % 3` |

The rectangle lies inside the node's range on those axes in 97% of records and is equal to it in
about 11%, so a face is often split into several portal rectangles toward different neighbours.
Records whose word 0 low 28 bits are non-zero and the top bits are 0 (for example 0x0C000001) are a
second type and do not fit this model.

So the tome is a free-space cell graph with axis-aligned portals, which is consistent with the
"cells reachable" and "gates" in the Umbra log. Section 0x58 then most likely lists cell and target
pairs (which targets are visible from or belong to which cells).

## Per-target sections 0x44, 0x48, 0x50 (confirmed on two scene/tome pairs)

For target `i` (0 to `u32@0x40` - 1):

- 0x44, 24 bytes: AABB min xyz, max xyz. Equal to the scene object's local mesh bounds plus its
  translation (see `umbra-scene.md`).
- 0x50, 4 bytes: the scene object id (`0xFD0000NN` for a precombined mesh or a placed reference's
  FormID). The set of ids equals the set of scene object ids, and per target the id and the bounds
  agree with the same scene object, in 16 of 16 and 25 of 25 targets. The tome orders targets
  differently from the scene.
- 0x48, 32 bytes (absent in about 21% of tomes): eight f32, `min x, min y, min z, 0, max x, max y,
  max z, w`. The bounds equal the 0x44 box in the sample checked. `w` is 0x7F7FFFFF (FLT_MAX) or
  0x4B800000 (16777216.0) in samples; the meaning is unknown.

#### Evidence that nodes are free-space cells (cell 000179F4, 16 flat or thin targets)

Scaling each node's `u16` bounds over the block AABB (`min + extent * u / 65535`) gives world boxes. In
the baseline tome none of the 21 boxes overlaps (by more than 0.5 units) any of the 16 target AABBs.
Swapping Z with X or Y gives 5 or 6 overlapping boxes, so Z is confirmed. X and Y cannot be told apart
here because the cell is symmetric under that swap, so the X/Y labels come only from the face-plane fit.
In moved or deleted variants 1 to 4 boxes overlap a target, which is probably quantisation of thin
geometry (coordinates are rounded to 1/65536 of the block extent).

The tome's target order (sections 0x44, 0x48, 0x50) is a spatial grouping, not the scene order and not
sorted by id or by any single coordinate. In the clone scene the tome starts with several cloned
references and then groups the precombined meshes by position, which looks like the leaf order of a
spatial tree.

## Per-item arrays and remaining sections (survey of all 2846 files)

N is `u32@0x38`. Item `i` corresponds to entry `i` of the 0xA0 table. "Absent" means that entry is 0.
Items marked (verified) were re-checked on a separate one-in-six sample (475 files).

- **0x88** (verified): exclusive prefix sum of node counts. `88[0] = 0`, `88[i + 1] - 88[i]` is the
  node count of block `i` (low 16 bits of `u32@B+0x34`), 0 for absent items, and `88[N]` is the total.
  Holds for 328367 of 328367 present blocks.
- **0x9C** (verified): f32 per item, exactly -1.0 for absent items. Present values are positive and fall
  on discrete steps of roughly 2^(k/3) (20.97, 16.98, 10.08, 8.0, 6.35, 5.04, 4.0, 3.17, 2.52 and so on).
  In a one-tile tome it is `cbrt(V / T^3)`, V the tome AABB's volume and T the settings' tile size, bit for bit in
  367 of 367; every multi-tile tome holds -1.0 here (2479 of 2479). 00149cd2: 4096 x 3584 x 2560 / 512^3 = 280.
- **0x3C** (verified): f32 per item, FLT_MAX (0x7F7FFFFF) exactly when the block's flag byte is 1. Other
  present items hold a finite value, a multiple of 512 in 77% of them. Not decoded further.
- **0x98**: per-item tile tree paths, decoded under "Multi-tile tomes" below.
- **0x30**: `len <= 16 * ceil(N / 48)`, equality in 2555 of 2846. Looks bit-packed or hashed.
- **0x60**: present iff `u32@0x64 != 0` (2846 of 2846). Variable-length coded.
- **0x6C**: list of `0xFE......` ids, distinct in 835 of 835 files that have it. They are gates: each is
  `0xFE000000 | (FormID & 0xFFFFFF)` of a DOOR reference in the cell (32 of 32 ids over AndrewStation01,
  GoodneighborTheThirdRail, LaytonTowers01, MassFusion02, Vault114). Load doors are never gates (persistent ones can be:
  zVitalePumphouse01's 21A47F is one);
  of the remaining doors some are and some are not, including references of the same base (Goodneighbor lists 1 of 5
  bathroom stall doors), so the choice is per placement (a geometric rule is the working hypothesis). Cells with no
  eligible door have no 0x6C, 0x70 or 0x78.
- **0x78**: index array into the 0x6C list. The first `u32@0x68` entries are a permutation in 801 of
  835 files. The other 34 carry extra words with duplicate indices, which explains the 20 tomes whose 0x78
  is longer than `ceil16(4 * count)`.
- **0x70**: `u32@0x74` records of three f32 (positions, finite in all 835 files). They lie inside the
  header AABB (within 1 unit) in only 276 of 835.
- **0x80**: records of five u32. Words 0 and 1 are (start, count) into 0x84. Words 2 to 4 hold six u16 with
  `u0 <= u5`, `u1 <= u2`, `u3 <= u4` in every record, the same packing as a 0xA0 node box, so each
  record is a quantised AABB plus a range of 0x84 entries. Common values 0x5555, 0xAAAA and 0x2AAA
  suggest a grid in thirds.
- **0x84**: 16-byte records. Word 0 has a face-like value 0 to 5 in the top 3 bits. Words 2 and 3
  have equal counts in each record pair, as do words 4 and 5, in 2490 of 2490 files. The low 29
  bits of word 0 are not a target index (below the target count in only 1296 of 2490 files). Words 1
  to 3 do not follow the six-u16 packing. Not decoded.

### Gates (decoded from the corpus, 835 tomes with gates)

Details, scripts and counts: the gate report in the scratch data (`data/gates/REPORT.md`).

- **Gate portals are the "second type" face records** of 0xA0 blocks (2767502 records; present in 835 of 835 gate
  tomes). Word 0 is `0x08000000 | tile` in flag 1 blocks and `0x0C000000 | tile` in flag 0 blocks, the low 24 bits always
  the record's own tile. Word 1 is `neighbour << 16`, a cell of the same block. Word 2 is `(start << 12) | count`, a range
  of 0x78 entries naming the gates (count 1 in 2754870, 2 in 12374, 3 in 258). Word 3 is `(pool start << 12) | 2`, one
  min/max box in 0x70. 2762494 records have a twin in the neighbour cell with equal words 2 and 3.
- Only 7365 of 50610 gate-linked cell pairs also have an ordinary portal, so a closed gate cuts the cell graph there.
- **0x78** lists gate indices for the word 2 ranges; entries past the gate count are combinations used by multi-gate
  records. **0x70** holds the boxes first, then polygons (`centre, unit normal, (d, h1, max radius)`, then vertices;
  377644 of 377644). A gate's boxes together are the door's geometry, within 1 to 4 units of the placed OBND for solid
  doors. Doors are never targets (0 of 96).
- 0x84 records with bit 27 set point at door polygons in 0x70 (`(start << 12) | n`, 655 of 835 gate tomes).
- **Which doors.** Gates are non-load doors whose base DOOR record header has flag 0x10 clear (36 of 36; a base with it set
  is named `PaintedWoodDoorD01NonOccluder`). Of 444 DOOR bases in the base game and DLC masters, 0x10 is set on see-through
  ones: greenhouse (GreenHsDoorSm01/02), jail and cell doors (JailDoor01, JailDoorSwing01, InsCellDoor01), glass doors,
  window doors (PaintedWoodDoorWin*), chain-link and fence gates, grates and mesh doors; it is clear on vault doors and
  hatches, and also on Nuka-World's zoo cage doors and on workshop_MetalMeshDoorSm01, a mesh door whose non-workshop
  base MetalMeshDoorSm01 has it set. So the flag is authored per base and can be missing on see-through doors. The condition is not sufficient: 16 doors meet it and are not gates, among
  them two of six identical WarehouseBathrooms stall doors. Open.
- **In game (Vault114 door 05CA26, edited copies of CK's tome, draws at one pose closed at load / opened):** unchanged
  383 / 1066; 05CA26's 0x6C id replaced by one matching no reference 1070 / 1070, so the runtime binds a gate to its door
  by 0x6C; its records' 0x70 boxes made zero-sized 385 / 1061, so closing does not depend on the box extents; its
  records' 0x78 ranges pointed at 13B85B's gate 1073 / 1073, so the records follow 0x78 (13B85B's state at load was not
  recorded).
- Open: record order within a node, 0x6C order, how door geometry is cut into boxes, whether a multi-gate record opens on
  any or all of its gates, what else reads the boxes.

### Multi-tile tomes (decoded from the corpus, every 8th tome)

Details, scripts and counts: the multi-tile report in the scratch data (`data/multitile/REPORT.md`).

- **Cross-tile links are ordinary 0xA0 face records.** Word 0 bits 0-25 are the neighbour's tile item (the block's own item
  for faces inside a tile) and word 1's high half the neighbour cell in that item's block. Bit 26 marks a neighbour in a
  flag 0 block, bit 27 a gate link, and bit 28 the tome boundary with bits 0-25 all set (596 of 596 on Vault114).
  Cross-tile faces lie on the tile boundary and leaf-to-leaf ones are mirrored. Walking the cell graph needs no 0x80,
  0x84 or 0xA8.
- **Clusters.** A tile's clusters are the connected components of its own non-gate faces; `B+0x34 >> 16` is their count
  (120 of 120 leaf blocks on Vault114), so it is 1 only when a tile's cells are connected. In leaf blocks, node word c is
  a global cluster index. 0x80 has one record per cluster: a range into 0x84 and the union of its cells' boxes, quantised
  over the tome box. 0x84 holds each cluster's portals in face record form; how Umbra merges their rects is open. In flag
  0 nodes (c, d) is cluster c when d is 0, else a 0x60 run from c adding up to d clusters. 0x60 is bit-packed runs whose
  widths are in 0x54 bits 10-14 and 15 up. What the runtime uses clusters for is unknown.
- **Flag 0 blocks are LOD cell graphs** with their own target lists (304 of 310 multi-tile tomes have them; every target
  they list is listed by some leaf too). Boundary faces link to the neighbouring leaf and to each ancestor with a block.
  The game walks them: on Vault114 a leaf-only walk misses 6.3% of drawn targets, mostly in views far down corridors.
  Fitted, not proven: an opening uses the coarsest tile level whose region is farther from the eye than about 1.5 times
  `0x9C x tile size`.
- 0x9C is the cube root of (region volume / tile size cubed) for items with a block, else -1. 0xA4 word 0 per leaf is
  (first 0xA8 record << 3 | count), or 0 when the leaf has no tome-boundary face. `B+0x30` (portal growth) is applied per
  face from the block that holds it.
- **0x94 and 0x98** (2846 of 2846; details and scripts in `data/multitile/DECODE-2.md` in the scratch data). `u32@0x94`
  is W, the tile tree's depth + 1 (root at depth 0). 0x98 holds a W-bit field per item at bit `W * i`, LSB first,
  padded to 16 bytes: `((path << 1) | 1) << (W - 1 - depth)`, where bit j of `path` is set when step j + 1 from the
  root went to the low child. Both depend only on the tree shape.
- **0xA4 words 1-3 and the per-leaf map** (190378 of 190378 leaves). For a leaf with a tome-boundary face, w (word 3)
  is the number of its ancestors that have a block; otherwise 0. The map holds, for each cell i of the leaf and each
  level j < w nearest first, a z-bit value at bit `z * (w * i + j)`: the cell of the j-th nearest ancestor block holding
  cell i. z (word 2) is the bit length of its largest value, and y (word 1) its file offset, 0 when z is 0. Maps sit in
  0xA8 after their leaf's face tree data. With no flag 0 blocks, words 1-3 are 0 and there are no maps. Which coarse
  cell is stored is not derivable from boxes alone (a generator emitting LOD blocks knows its own merge map). Runtime
  use untested.

### Section 0xA8 (layout from survey, partly verified)

- `u32@0xAC` is the record count K (6 to 341; K = 6 in 367 files, all with N = 1). This header
  word lies inside the header slot area and is not a section offset.
- The section starts with K records of 20 bytes `{flags, a, b, cnt, c}`, padded to `ceil16(20 * K)`.
  After the table come the blocks of the non-zero records in address order, each laid out as
  `A | C | B`. The blocks tile the section exactly.
- `a`, `b`, `c` are absolute file offsets with `a < c <= b`; `c` is 0 when `cnt` is 0, and
  `b - c == ceil16(4 * cnt)` in 150246 of 150246 records with `cnt > 0`. So region C is an array of `cnt`
  u32 values.
- Bit 5 of `flags` is set in every record. The size of region A is a function of `flags >> 6`
  (222660 of 222660, 877 distinct keys), roughly 16 * (1 + m / 23.5). The size of region B is not a function
  of flags.
- Every non-zero 0xA4 record read as (x, y, z, w) has `y` equal to a 16-aligned absolute offset inside a
  B region (133812 of 133812). x and y are strictly increasing among non-zero entries and `w < u32@0x94`.
- K is now explained, see "0xA8: boundary face maps" below.
- Not found: a closed form for the length of 0xA8; `u32@0x94` and `u32@0x54` have no exact relation
  to the length or K.

## Visibility lists (hypothesis, strong evidence on one cell and statistics over the corpus)

**Node fields `a` and `b`.** Word 2 (`a`) and word 3 (`b`) of a node are a (start, count) range into the
section 0x58 value array, which is shared by the whole tome. (Corrected: `b` counts targets, not values; the cell takes
values from `a` until their run lengths add up to `b`. See "0x58 values are target runs". That is why the largest `a + b`
only came within 1 or 2 of `u32@0x5C` in some tomes.) Nodes that see the same targets
share one range, so `a` repeats (about 3 distinct ranges per 4 nodes). Words 4 and 5 (`c`, `d`) are 0 in
most nodes and 1 in a few.

**0x58 entries.** Each value is `x * M + t` (see the 0x58 section above), with `t` a target index. In tome
000179F4 (16 targets, 21 cells) the target set of each cell was compared with the targets whose box
touches the cell box:

- Small cells that sit directly on a floor list exactly the touching targets (cells 0, 1, 7, 8, 15, 16,
  19 and 20 agree exactly).
- Large open cells list targets that do not touch the cell box (12 for the central cell). Over all 2846 tomes, though,
  every listed target lies within 64 units of its cell's box (11691782 of 11691782 non-empty cells; 11691738 within
  32), so a list is the cell's contents with some margin, not a visible set (see `f4-runs.md`, run 4).
- `x` is 1 for most entries and larger for a few. Among entries with `x = 1`, 29 of 51 touch the cell;
  among `x = 2`, 3 of 18 do. So `x` looks like a visibility rank or hop count, 1 being the nearest.

**One tome is the exception seen so far.** A tome with 9 targets, 1 cell and `u32@0x5C` = 1 has
`b = 9` for its only cell, so a range can name more targets than `0x5C` holds. A cell that sees every
target may be stored with `b = T` and no explicit entries.

**Flag 1 block, regions A and C.** Superseded: see "Flag 1 blocks: point-location tree". The ascending byte table at the end of
region A is the rank directory and the 2-bit symbols before it are the tree codes.

**Flag 1 block, region B.** The floats are all multiples of 64 and are not target bounds (only 1 to 4
of 12 target coordinates appear). In one four-block tome the palette has 43, 19, 18 and 18 distinct
values for 1011, 169, 167 and 167 entries, so it is a table of lattice coordinates with many repeats.
Meaning not established.

## Log line cross-check

The log line `N/N cells reachable` is larger than the node count (28 cells for 24 nodes, 39 for 31), so a
node is not one cell of the log. The two runs seen differ by 4 and 8.

## Tile tree (sections 0x30 and 0x3C, confirmed)

The N items of a tome are the nodes of a binary kd-tree over the tome AABB (`f32 x 6 @0x14`), stored in
breadth-first order. Confirmed on 300 tomes: the region of every item that has a 0xA0 block equals the
block's own AABB in 35219 of 35219 blocks.

- **0x30**: a 2-bit code per item, item `i` in bits `2i..2i+1` of the section read as a little-endian
  integer. Code 3 is a leaf (always so for flag 1 blocks, 34263 of 34263). Codes 0, 1, 2 mean an
  internal node split along X, Y or Z. Bits past `2N` are not always zero and are not understood (the
  section is `ceil16` of something near `N / 4` bytes, up to `16 * ceil(N / 48)`).
- **0x3C**: f32 per item. For an internal node it is the split coordinate along its axis. For a leaf it is
  FLT_MAX (0x7F7FFFFF).
- **Child order.** Item 0 is the root with the whole tome AABB. Walk the items in order with a queue.
  Each internal node takes the next two unused items as its children: the first is the low side
  (the box with `max[axis] = split`) and the second is the high side (`min[axis] = split`). The
  children are queued in that order. Every item is consumed exactly once in all 300 tomes
  (leaf count is `(N + 1) / 2`).
- **Blocks.** A leaf has a flag 1 block. An internal node has either no block (0xA0 entry 0 and
  `0x9C = -1.0`) or a flag 0 block, which is a coarse version covering its region.
  So the flag 0 blocks are the coarser tiles that the Umbra log calls LOD tiles.
- **0x9C**: f32 per item, `-1.0` for internal nodes without a block. Blocks have positive values that sit on
  steps of about `2^(k/3)` (3.91, 3.30, 2.88, 2.29 ...), probably a per-tile scale or LOD distance.
- **0x98**: `u32` list, whose first word is not a count (0x3EB4 and 0x1AB4 in two tomes) and whose last
  word in a 5 item tome is `0xBF800000` (-1.0). Not decoded.

## Small tome reference (one quad, CK-built)

A tome with 1 item, 1 target and 7 cells (`data/oracle-runs/cell058955`, 2128 bytes) shows the minimum
shape of each section:

| Section | Bytes | Content |
| --- | --- | --- |
| 0x30 | 16 | `03 00 00 00 ...` (one leaf code) |
| 0x3C | 16 | `0x7F7FFFFF` (leaf) |
| 0x98 | 16 | `01 00 00 00` then zeros |
| 0x9C | 16 | one f32, 1.2598 (`2^(1/3)`) |
| 0x88 | 16 | `00 00 00 00`, `07 00 00 00` (prefix sum, 7 nodes) |
| 0x58 | 16 | one value, 2 (target 0 with `x = 1` when `M = 2`) |
| 0x80 | 32 | words `0, 0, 0, 0xFFFF, 0xFFFFFFFF, 0, 0, 0` |
| 0x44, 0x50 | 32, 16 | the target AABB and id `0xFD000000` |
| 0xA0 | 1216 | one flag 1 block (7 nodes, 51 records, 1 float, 32 region C symbols of width 4) |
| 0xA4 | 16 | `06 00 00 00` then zeros |
| 0xA8 | 384 | K = 6 records |

- `u32@0x54` is 33 and `u32@0x94` is 1 here. For the quad, `0x9C` is `2^(1/3)`, so the f32 per leaf
  is probably a scale or a per-tile quality step.
- 0xA8 records 0 to 3 have flags 0x123, 0x123, 0x0E3 and 0x523 with `cnt = 1`, `C = [0.0]` and A blocks of
  16 bytes: `FA DE 03 00`, `FA DE 03 00`, `FA 3E 00 00`, and `FA 0E AC EE 8E 2A FF FF BB FE 03 00 0A 11 00 00`.
  Records 4 and 5 are empty (`03 00 00 00` ...). So the first byte `FA` is shared and the next bytes
  look like a prefix-code bit stream, ending in `03 00` as in the larger tomes.
- Region C of the 0xA0 block holds the 12 symbols `6 0 0 1 2 5 3 3 3 4 3 4` and 20 zeros, width 4.
  Nodes number 7, so each symbol is below the node count. The first symbol is the last node (6, the cell
  above everything), which suggests a traversal that starts from the open air cell.

## Flag 1 regions A and C are paired (superseded)

The "one 4-bit code per C symbol plus checkpoint table" reading here was wrong. Region A holds one 2-bit code per tree node
(about two per leaf) and a rank directory over internal nodes; see "Flag 1 blocks: point-location tree".

## 0x58 values are target runs (confirmed on real scenes, 379/382 tomes)

Each 0x58 value is `len * M + start`, with `M = 2^k` and `k = u32@0x54 & 15`. (An earlier version of this section said `M` is the
smallest power of two at least `T`. That held for 93% of tomes by coincidence and is wrong. The `0x54` rule holds for all of them.)
It names the run of consecutive targets `start .. start + len - 1` in tome target order. The
earlier `x * M + b` split is this: `x` is the run length and `b` the first target.

- On 382 random tomes with more than one value, every value is a run inside `[0, T)` (379) and the union of all
  runs covers every target (379). The 3 others were not tiny tomes: they used a different `M` than the old
  rule predicted. With `k = u32@0x54 & 15` all 2843 tomes with values (2846 minus 3 with an empty 0x58) have valid runs that
  cover every target, with no exceptions.
- In game a value with length 0 takes targets from `start` on until the cell's target count is reached (run 4, B2: a
  cell with count 3 whose first run is length 0 at 44 drew 44, 45 and 46 only, and never 47 to 88 or 0 to 2, each of which
  was in view with culling off). Run 3 saw `start` to `T - 1` because its cells' counts reached past `T - 1`. Umbra itself
  never writes length 0 (2843 of 2843 tomes with runs have every run of length 1 or more inside `[0, T)`), so a writer has no need
  for it.
- In game, a cell's runs are its contents: the game draws the contents of the cells it reaches from the camera's cell, not
  the camera cell's list alone (run 4: emptying every list but one neighbour's draws that neighbour's targets when the
  faces between are in view, and a camera cell listing every target still has some hidden). Runs 1 to 3 changed the
  camera cell's region, which is why their results read as "a cell's runs are what it draws". Umbra's lists often leave touching targets out: over all 2846 tomes, 9302427 of 11970713 cells whose box touches
  a target box (1 unit tolerance) omit at least one, and 348244 such cells have an empty set (cell sets by the target count
  rule below). Hypothesis: the game adds the
  camera cell's touching targets itself; where it gets them is open.
- A cell's node words `(a, b)` are a first run and a **target count**: the cell takes runs from `a` until their lengths add
  up to `b`. This holds for 12263041 of 12263041 cells (all 2846 tomes); the runs a cell takes never overlap (its `b` equals
  its number of distinct targets, 11691782 of 11691782 non-empty cells), and every run is taken by some cell (2843 of 2843).
  An earlier version said `b` counts runs. That agreed wherever runs have length 1, but put 1616 cells past the end of the
  array (731 tomes) and left runs unused in 627 tomes; the target count reading has no misses.
- 571259 cells (4.7%) have `b = 0` and draw nothing from 0x58.
- Length 0 is "the rest of the cell's count" (above). Run 4's B could not tell, because neighbouring cells' contents were
  drawn too; B2 emptied every other cell. Umbra never writes length 0, so this only matters for hand-edited tomes.
- This is why the tome's target order is a spatial grouping: targets that are seen together are placed
  together so that sets collapse into few runs (Umbra's log line "Average index range size: 1.00").
- Worked example (cell 08A13D, five targets, 9 cells, 0x58 holds `(2,0) (2,2) (1,4)`): targets 0 and 1 have
  the same box, as do targets 2 and 3, so the runs are `{0,1}`, `{2,3}`, `{4}`. The two cells under and over the
  object see runs `(2,0)` and `(2,2)` only, and the cells beside it see all three.
- In 02F295 (six targets) the cell outside the room (y 1536 to 2048) sees only target 0, which sits there.
  Floor level cells see their own object group and the one touching them, not the ones higher up.

The T=9 single cell tome with `a = 0, b = 9` against `u32@0x5C = 1` is the target count rule: one run of 9 targets.

## Cells reachable versus tome nodes (real scenes)

| Cell | reachable | tome nodes | targets |
| --- | --- | --- | --- |
| 058955 (quad) | 7 | 7 | 1 |
| 08A13D | 10 | 9 | 5 |
| 02F295 | 11 | 10 | 6 |
| 199630 | 41 | 25 | 6 |

The tome has fewer nodes than the log's reachable cells, by 0, 1, 1 and 16, so cells are merged or dropped in
the tome (the 199630 scene is a larger room set with 27 tiles). Which are merged is not decoded.

## Flag 1 regions on the small real scenes

Block 0 of 08A13D (9 cells, 5 targets) and 02F295 (10 cells, 6 targets):

| | 08A13D | 02F295 | quad 058955 |
| --- | --- | --- | --- |
| collapsed tiles in the log | 2 | 3 | 2 |
| region B floats | `[512]` | `[2048, 0, 512]` | `[0]` |
| region C symbols (width 5, 5, 4) | 28 | 29 | 12 |
| region A stream bytes | 14 | 14 | 4 |
| A table | `0d 13 19` | `0d 12 19` | |

- Region A: the nibble reading first recorded here was wrong (see "Flag 1 blocks: point-location tree").
- **Region B is probably a palette of split planes.** Each value sits on a boundary of the collapsed tile
  grid (512 is the middle of the 0 to 1024 height in both rooms, 0.0 is the bottom edge of the quad tome, 2048 is
  a 512 multiple on an edge of 02F295's tome box). A tome that collapsed more tiles has more floats (21 for
  the 27 tile cell 199630).
- **Region C is not a neighbour list.** Symbols repeat in runs (`5 5 5 5 5 7 5 7` in 08A13D, `6 6 6 6 6 8 6 8`
  in 02F295, the same shape with the cell that sits over the object) and consecutive symbols are often not
  adjacent cells (`0 4`, `1 6`). They are leaves of a point-location tree (confirmed below).

## Region C as a leaf list (supporting evidence)

- In 16736 of 16740 flag 1 blocks (300 random tomes, blocks with 2 or more cells) every cell appears at least once in region C.
  The 4 others and the 6 blocks seen in an earlier 150 tome sample (one cell missing in most) are unexplained; an earlier
  version of this line wrongly called them a trimming artefact.
- The number of C symbols owned by a cell is 1 for 69606 cells, 2 for 45334, 3 for 15743, 4 for 16086 and then decays
  slowly, so large or irregular cells own many. In the real scenes the cell that sits over the object and spans the whole
  room owns 7, a cell with the object in a corner 4, small corner cells 1 or 2.
- In the one-quad tome the leading symbol is the cell above everything (z 0 to 512) and region B holds exactly the
  middle plane z = 0, so the first split of a tree walked in depth first order is the first B value.
- Reading, now confirmed: C is the leaf list of a point-location kd-tree (in breadth-first order, not depth first), B holds
  its split positions and A its shape. See "Flag 1 blocks: point-location tree".

## Flag 1 blocks: point-location tree (confirmed)

Regions A, B and C of a flag 1 block are one kd-tree over the block AABB that maps a point to the cell it lies in. It uses the
same encoding as the 0xA8 face trees, in 3D. Header offsets `+0x1C`, `+0x20`, `+0x28` are relative to the block start.

- **Region A** (`+0x1C`): the code stream, one 2-bit code per node, least significant bits first, breadth-first, packed in u32
  words (`ceil(nodes / 16)` words). Codes 0, 1, 2 split along X, Y, Z and 3 is a leaf; each internal node takes the next two
  unused nodes as children, low side first. The stream is self-delimiting (it ends when every node is consumed).
  After it comes a **rank directory** over internal nodes (codes 0 to 2):
  - one u16 per 256 codes, the number of internal nodes before code `256k` (k = 1, 2, ...);
  - padding to 4 bytes, then one u8 per 16 codes that does not start a 256-code superblock: the number of internal nodes
    from the superblock's start to that code;
  - padding to 16 bytes ends region A.
  With it the children of node `i` (at `2 * rank(i) + 1`) are found without scanning the stream. Region A's length is
  exactly this layout in 611 of 611 blocks checked (every 97th vanilla tome); the code count alone does not fix the
  padding, the rank tables do.
- **Region B** (`+0x28`, `u32@+0x24` floats): the split palette, indexed by breadth-first node position, leaves included.
  The split of node `i` is `palette[i]` when `i < count`, else the midpoint of the node's region on its axis. Blocks with
  no region B (count 0) use midpoints throughout.
- **Region C** (`+0x20`): one value per leaf, width `w = u32@+0x18 & 15`, least significant bits first, padded to 16 bytes.
  A value is a cell (node) index of the block, or `2^w - 1` for solid. Blocks whose values go past the cell count carry a
  second structure after the leaves (see below).

**Checks** (every 4th tome of all samples, 48968 flag 1 blocks, 66.7 million leaves):

| Check | Holds |
| --- | --- |
| stream ends inside region A | 48968 of 48968 |
| palette is 0.0 at every leaf position | 48968 of 48968 |
| palette ends at an internal node | 43541 of 43541 (blocks with a palette) |
| region C is exactly `ceil16(leaves * w / 8)` and every value is a cell or the sentinel | 48186 of 48968 |
| leaf box overlaps the box of the cell it names | 66741479 of 66741486 |
| leaf box lies inside that cell's box (1 unit tolerance) | 60231926 of 66741486 (90.2%) |
| every cell is named by some leaf | 48739 of 48968 |

The split rule was chosen against alternatives on 17 tomes (1.36 million leaves): position-indexed palette gives 100% overlap,
palette consumed in internal-node order 32.7%, all midpoints 96.7%.

Misses:

- **782 blocks** (1.6%) fail the region C length and value checks together; all 7 overlap misses are in them. These are the
  blocks with a plane BSP after the leaves (next section); with it they parse completely.
- **Leaf boxes that overshoot their cell box (9.8%)** overshoot by 4 to 512 units while still overlapping it. Cells are not
  boxes in general and a coarse leaf can reach into solid space or into a neighbour's corner. Hypothesis: a leaf names the
  cell that holds most of its free space. Not tested; it needs the cells' real shapes.
- **Cells no leaf names.** The 229 blocks counted here were wrong: the script took "width larger than `bit_length(2n - 1)`"
  to mean "has a BSP", but a small BSP fits under the existing width (for example 6 nodes in a 5-cell block). Reading the
  BSP from the header and following it, only 16 blocks of the whole corpus leave a cell unnamed (below).

**Full corpus** (Rust reader, `uvd-dump`, all 2846 tomes, 190745 flag 1 blocks, 263 million cell-valued leaves):

| Check | Holds |
| --- | --- |
| tree decodes; rank directory equals the one recomputed from the codes; region A is exactly codes + directory | 190745 of 190745 |
| region C = leaves padded to 16, then BSP nodes (at `+0x40`), then zeros | 190745 of 190745 |
| leaf values are cells, the sentinel, or BSP roots below `+0x44` | 190745 of 190745 |
| width = `max(bit_length(2n - 1), bit_length(R) + 1)` | 190745 of 190745 |
| palette 0.0 at leaves; ends at an internal node | 190745 of 190745; 168655 of 168655 |
| BSP references in range, acyclic, unit normals | 3054 of 3054 BSP blocks |
| leaf box overlaps its cell box | 262917715 of 262917754 |
| leaf box inside its cell box (1 unit) | 238000265 of 262917754 (90.5%) |
| every cell named by a leaf or reachable through the BSP | 190729 of 190745 |
| walking the tree to each leaf's centre finds that leaf | 190743 of 190745 |

Misses: the 2 walk misses are the PRP tome `0000e0d4` (coordinates beyond f32 resolution). The 39 overlap misses are small
leaves (16 to 32 units) lying 16 to 64 units from the cell they name, not touching it; open. The 16 unnamed-cell blocks each lose one cell, in 8 distinct tomes (several tomes appear in more
than one sample source). Node boxes must be dequantised in f64 and rounded outward to f32 for these counts; plain f32
arithmetic shrinks a box by a few ulps and turns about 300000 touching leaves into false overlap misses.

### Plane BSP for unresolved leaves (confirmed)

Where the kd-tree stops at a leaf that several cells share (seen at 32 x 16 x 32 unit leaves against a diagonal or
off-grid wall), the leaf value points into a small BSP over arbitrary planes. 782 of 48968 flag 1 blocks (1.6%) have one (3054 of 190745 over the full corpus);
the other 48186 have `+0x40..+0x4C` all zero.

| Header | Meaning | Holds |
| --- | --- | --- |
| `+0x40` | offset of the BSP node array: region C start + `ceil16(leaf bytes)` | 782 of 782 |
| `+0x44` | number of BSP nodes R; the rest of region C after them is zero | 782 of 782 |
| `+0x48` | offset of the plane table, which ends exactly at region A (`+0x48 + 16 * +0x4C = +0x1C`) | 782 of 782 |
| `+0x4C` | number of planes | 782 of 782 |

- **Plane**: 4 x f32 `(nx, ny, nz, d)` with a unit normal (782 of 782 blocks), the plane being `n . p + d = 0`. Planes
  include oblique ones (for example `(0.707, -0.707, 0, 6074.75)`), so cells are not boxes.
  The plane table sits between the face records and region A, so the earlier "records up to `+0x1C`" included it.
- **Node**: 4 x u16 `{plane, flags, left, right}`. `plane < +0x4C` and every plane index is used (782 of 782). Only flag
  bits 14 and 15 occur: bit 14 means `left` is a cell index, bit 15 means `right` is, and otherwise the child is another node
  index. Every reference is in range and the graph is acyclic (782 of 782), but children often point backwards (712 blocks),
  so subtrees are shared: a DAG.
- **Leaf values**: a region C value `v` with `n <= v < 2^w - 1` names BSP node `v - 2^(w-1)` as the root (all in range,
  782 of 782). The width is `bit_length(max value + 1)` (782 of 782), which is `max(bit_length(2n - 1), bit_length(R) + 1)`;
  the `+ 1` keeps the sentinel `2^w - 1` above every root.
- **Side** (confirmed): `n . p + d < 0` goes left. Checked against the 0xA8 face maps, which Umbra builds independently:
  at face points whose block leaf is a BSP root, the cell reached matches the cell 0xA8 names in 855 of 873 points; the
  reverse convention matches 124. The 18 misses are open (precision near a plane is the likely cause, untested). An earlier
  box-based test gave only 81%, because cells are not boxes and a correct answer can lie outside the cell's box.

## Point location (confirmed)

A point inside the tome AABB is located in three steps: the tile tree (0x30, 0x3C) down to a leaf tile; that tile's flag 1
block tree (regions A, B, C) down to a leaf; and, when the leaf value is a BSP root, the block's plane BSP down to a cell.
Flag 0 blocks belong to internal tiles and are never on this path. The result is a cell of that tile, or solid.

Checks (Rust reader, `Locator`, all 2846 tomes): each leaf tile's centre locates to that tile (2846 of 2846 tomes); each block
leaf's centre locates to that leaf's value (190743 of 190745 blocks, the misses are the PRP tome `0000e0d4`). In game, moving
block leaves moved the camera's cell (run 3, `f4-runs.md`).

## 0xA8: boundary face maps (confirmed)

Section 0xA8 maps the outer surface of the tome to the cells just inside it. For each leaf tile and each of its faces that lies
on the tome's bounding box, one record holds a 2D kd-tree over that face whose leaves name the cell of that tile behind each
part of the face. In game, zeroing 0xA8 left a tome's own contents drawn but made the neighbouring tome invisible from inside it
and made it invisible from the neighbour (see `f4-runs.md`, run 2), so this is how a view crosses from one tome into the next.

**Record order and count.** Walk the tiles in index order; for each leaf tile (0x30 code 3), take its faces in the order
-X, +X, -Y, +Y, -Z, +Z and keep those whose plane equals the tome bounding box's plane on that side. One record per kept face, in
that order. `K = u32@0xAC` equals the number of kept faces in 2846 of 2846 tomes. A one-tile tome has the six records of its box.

**Record fields.** `{flags, a, b, cnt, c}`:

- `flags >> 6` is the number of internal tree nodes I. Bit 5 is set on every non-empty record. The low 3 bits are the leaf
  symbol width w.
- `a` is the code stream: `2I + 1` 2-bit codes, least significant bits first, in breadth-first node order. Codes 0, 1, 2 split
  along X, Y, Z and code 3 is a leaf. This is the same encoding as the tile tree in 0x30: each internal node takes the next two
  unused nodes as children, low side first. What was read earlier as "data nibbles then a terminator nibble 3" is these codes.
- `c` is the split palette: `cnt` f32 values indexed by breadth-first node position, leaves included. The split of node `i` is
  `palette[i]` when `i < cnt`, otherwise the midpoint of the node's region along its axis. Leaf positions hold 0.0 (222660 of
  222660 records) and the palette ends at an internal node (222660 of 222660), so it is cut after the last node whose split is
  not a midpoint.
- `b` is the leaf array: one w-bit value per leaf (`I + 1` leaves), least significant bits first, in breadth-first leaf order.
  A value is a cell (node) index of that tile's 0xA0 block, or `2^w - 1` for a part of the face with no cell behind it (solid).
  w equals `bit_length(max cell index + 1)` (222660 of 222660 non-empty records), so the sentinel is always above every cell.
  Flags bits 3 and 4 are clear in every record, so w is at most 7 and a face can name cells 0 to 126 only. Of the 229 blocks
  with more than 127 cells (2846 tomes), none belongs to a tile with a record here: Umbra keeps such tiles off the tome
  boundary.
- The root region is the leaf tile's region (from the tile tree), and splits only use the two axes in the face's plane.

**Check** (Rust reader, `uvd-dump`, all 2846 tomes). Walking each record's tree from the root to every leaf's centre finds
that leaf in 222654 of 222660 records (the 6 others are one tile of the PRP tome `0000e0d4`, whose coordinates near 4.3e9 are
beyond f32 resolution). Width, palette and leaf value rules hold on all 222660. Every leaf that names a cell lies inside that
cell's box on the face's two in-plane axes, 1 unit tolerance (11416152 of 11416152 leaves, 222660 of 222660 records).

Against point location (tile tree, block tree, BSP; see "Point location"), a point 0.25 units inside the tome from each leaf's
centre lands in the cell the leaf names for 11416010 of 11416152 cell leaves. The 142 others land in another cell, never in
solid; open (BSP side or precision). Sentinel leaves are not solid space: the point inside lands in a cell for 6277427 of
6277756 of them. So the sentinel marks face area that is closed to visibility, not area with no cell behind it; what closes
it (geometry on the boundary) is a hypothesis.

A previous version of this paragraph said 20118 records have leaves outside their cell. That was a bug in the check: a face
record's width is fit to its own largest cell, so its sentinel `2^w - 1` can be below the block's cell count, and the check
read sentinels as cell indices.

**Empty records.** 230 records are all zero (flags 0, no data), 214 vanilla Fallout 4, 14 PRP, 2 Far Harbor. Open: which faces
these are.

**Open.** What a face with no cell at all behind it looks like (beyond the empty records). Region A of flag 1 blocks uses the
same 2-bit encoding (see "Flag 1 blocks: point-location tree").

## Corrections and residuals (audit of earlier counts)

Checked after the claims above were first written. A count like "N of M" is only reported with its misses explained.

- **0x58 `M`:** corrected above (`k = u32@0x54 & 15`, 2843 of 2843). The old `T`-based rule failed on 3 of 382 sampled tomes and
  on about 7% of a larger sample.
- **Region C alphabet:** in 16476 of 16740 flag 1 blocks (98.4%) every symbol is either a cell index below the node count or
  the sentinel `2^w - 1` (all ones), seen in 8596 blocks. It marks a leaf that is no cell, probably solid space.
  So "a symbol is a node index" is wrong for half of all blocks.
- **The 264 blocks left (1.6%)** have large values mixed in. Decoded: they are BSP roots (`2^(w-1) + node`), and the symbols
  read after the leaves were the BSP node array. See "Plane BSP for unresolved leaves".
- **0xA8 records, 24 misses:** empty records (see above), no counterexamples. The nibble reading itself was wrong; see the 2-bit
  codes in "0xA8: boundary face maps".
- **Cell portals mirrored (70%):** the unmirrored 30% is unexplained.
- **Region A table parse (67 blocks):** superseded. The table is the rank directory, which matches in 611 of 611 blocks.

### Face record fit (audit, 80 tomes, 2.55 million internal faces)

- **Plane position:** for a face on side `s` of axis `a`, the stored plane equals the node's own bound on that axis for 95.3%
  (2431060). On the low side it is equal. On the high side it is **1 below** the bound in 58% of cases (707486 of 1215186) and
  equal in 42%, so the stored plane is an inclusive coordinate and the bound sometimes already is.
- **The other 4.7% (119824 faces, 25806 of 270200 nodes):** the plane is not near the node's own bound. About half (56829)
  lie inside the node's box range (consistent with a cell that is not a box, such as a merge of boxes) and half (62995) lie
  outside it, which a box cell cannot explain. No relation to node words `c` or `d`, and none to the face side. Open.
- **Rectangle:** the face rectangle lies inside the node's extent on the other two axes for 96.9% (2472705); the rest do not even with a
  tolerance of 2 units, so they are real exceptions and not rounding. Open.
- **Record kinds:** the word0 top nibble only takes the values 0 to 11 (face 0 to 5, bit 28 = on the block boundary), so the
  "second record type" in earlier notes is not a different kind of record, it is these misfit faces.

### Region C width (audit, 16740 flag 1 blocks from 300 tomes)

- `w18 & 15 == bit_length(2 * nodes - 1)` in 16568 blocks (99.0%). This replaces the earlier "bit_length(nodes) + 1 in 84%" rule
  (the two differ when `nodes` is a power of two: 593 blocks).
- The other 172 blocks are BSP blocks, where the width is `max(bit_length(2n - 1), bit_length(R) + 1)` with R the BSP node
  count (782 of 782 BSP blocks in the larger sample).
- One rule covers both: cell indices lie below `2^(w-1)` and BSP roots in `2^(w-1) .. 2^w - 2`, with `2^w - 1` the sentinel, and
  `w` is the smallest width where both fit. `bit_length(2n - 1)` is the smallest `w` with `2^(w-1) >= n`, and with R roots the
  upper half also needs `R + 1` values. Values from `n` to `2^(w-1) - 1` are never used.

### Node record chain and extra records (audit, 150 tomes)

- **Chain:** `node.first_record` of each node equals the previous node's `first + count` in 17670 of 17670 blocks. (An earlier note said
  99.1%; the measure used then could not be reconstructed and is replaced by this one.)
- **Total:** in flag 1 blocks the node counts sum to the header's record total in 10083 of 10289 blocks (98.0%).
- **The other 206 blocks (2.0%) have extra records after the last node's records**, 2 to 491 of them. They are not face records:
  they are four 32-bit floats each, for example `-0.70710 -0.70710 ~0 9152.6` and `0.70710 0.70710 -3e-6 -9155.2`. Decoded: this is
  the plane table of the block's BSP (`+0x48`, `+0x4C` planes), used by the leaves the kd-tree cannot resolve. See "Plane BSP for
  unresolved leaves".
- These extra records are what the "second record type" in earlier notes referred to (together with the face misfits above, which
  are separate).

## Writer (uvd::encode, one-tile tomes)

Findings from writing tomes and re-encoding the 207 one-tile vanilla tomes that have no plane BSP (each decodes to the same
description after a round trip; 00149cd2 section by section).

- **Quantisation.** Face record plane and rectangle coordinates are `floor(65535 * (v - lo) / (hi - lo))` over the block AABB; node
  bounds are the same with floor for the min side and ceil for the max side. All 561 face records and the node bounds of 00149cd2 are
  reproduced bit for bit this way.
- **0xA8 face trees** are the block's point-location tree sliced at the face (the low child at splits along the face's own axis for
  a min face, the high child for a max face), each leaf split at its cell's box edges in the face plane with the part outside
  closed, and sibling leaves of equal value merged. In 00149cd2 five of six faces match exactly (codes, palette values,
  leaves); the sixth has a 16 unit closed patch where cell 4's box ends short of its locator leaf, which the clip gives. Whether
  its split order matches Umbra's there is unchecked.
- **Palette length.** A palette that stops after the last split that is not its region's midpoint reads identically, but Umbra
  usually writes more entries (44 against 15 in 00149cd2), and the cut is not derivable from the tree; the writer uses the minimum.
- **0x58 runs** within a cell may be in any order, and Umbra shares them between cells as windows of the array (cells 15 and 16 of
  00149cd2 start with the same two runs). The writer shares exact windows and tails, giving 247 values against Umbra's 211.
- **`u32@B+0x18 >> 4` is 2 × the block tree's node count**, the bit length of its 2-bit codes (190745 of 190745 blocks). A
  wrong value loads but misplaces points: slab tomes with it too large froze the game with the camera in some cells and not
  others, and a re-encode of 00149cd2 with it at 7418 drew 385 instead of 649 at one pose. With it derived, all slab tomes load
  and the freezes are gone. `u32@B+0x2C` is `(block length / 16) << 12 | 1`.
- **Not derived.** `u32@0x54 >> 10`, `f32@B+0x30`, `u32@B+0x34 >> 16` and the last word of 0x48 records
  (FLT_MAX or 2^24) are not functions of anything found; the writer takes them as parameters. The 0x9C float is derived (above).
- **One-tile layout.** 0x30, 0x3C, 0x98, 0xA4 are constant; 0x88 is `0, nodes`; 0x80 is one record of five words (`0, 0, 0, 0x0000FFFF | z << 16, 0xFFFFFFFF`
  in the one-record tomes without 0x84: z is 0x7F in 163, 0 in 79, other values in 4). 0x60 is absent in all 367; 0x84, 0x6C, 0x70 and
  0x78 occur in 20 of them; the writer writes the last three (Gates, below) and no 0x84 for one tile.

### Gates

Written (`TomeSpec::doors`, `TomeSpec::gates`, `FaceSpec::gate`); reading and re-encoding the 837 sample tomes with gates gives back
the same 0x6C list, clusters and gate records with the same doors and boxes:

- 0x68 and 0x6C: the doors, `0xFE000000 | (FormID & 0xFFFFFF)`.
- 0x78: each door's own index, then the runs of records with several doors. The bytes match Umbra's in 136 of the 255 fallout4.esm
  tomes with gates; the others hold extra entries or another order and resolve to the same doors.
- 0x70 and 0x74: one min/max box per distinct gate, no polygons.
- 0xA0: records `bit 27 | (bit 26 in a flag 0 block) | own item`, `neighbour << 16`, `(0x78 start << 12) | count`,
  `(0x70 start << 12) | 2`. A gate cannot lead to another tile.
- Clusters: the cells joined by faces that are not gates.

Not written: **0x84 records of gates (bit 27) and their polygons in 0x70.** A shipped tome has them exactly when a gate joins two
clusters (all 837, no exception either way), so a tome of ours with such a gate differs from every shipped one there. The `h1` word of
the polygons and how Umbra merges a gate's faces into them are not decoded. The game's visibility query is not known to read 0x80 or
0x84; what else does is open. No tome with gates of ours has been loaded by the game.

The generator (`Settings::gates`, off by default) puts each door on the voxel plane nearest its middle, as one flat box per opening. It
skips doors more than 20 units off a plane or at an angle to the grid; both limits are ours, not Umbra's.
