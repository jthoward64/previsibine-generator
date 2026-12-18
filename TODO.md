<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# TODO

## Unknowns to resolve

Findings go into `docs/` as they land. Methods are black-box only: samples and CK oracle experiments.

### Tome (.uvd) format

- [ ] 0x04 checksum: algorithm and input range. Also whether the game rejects a bad one (flip bytes in a vanilla tome and load it).
- [ ] 0xA0 (about 80% of each file): structure, relation to tiles and targets, why a 1-unit move changes it by about 176 bytes.
- [ ] 0x58: encoding (probably variable-length), and what it indexes.
- [ ] 0x30, 0x60, 0x98, 0xA8: purpose and layout.
- [ ] Header words 0x34, 0x38, 0x54, 0x5C, 0x64, 0x8C, 0x94: meaning (0x38 is probably the tile count).
- [ ] Per-item arrays 0x3C, 0x88, 0x9C, 0xA4, 0x48, 0x50, 0x6C, 0x70, 0x78: what each element means, beyond its stride.
- [ ] Strides: confirm on all 2846 samples, not the one-in-six fit.
- [ ] Exterior and large tomes: tile count and target count scaling, and any fields that only appear there.
- [ ] Differences between Umbra 3.3.17 (vanilla, DLC) and 3.3.22 (PRP, ELFX, CK) beyond the version digits.

### Umbra input scene

- [ ] Header words after the magic (0x0F, 6, 0x15) and object record words 14 and 25.
- [ ] Scene tail (13 words): meaning of each.
- [ ] Rotated or scaled objects, and any other object types (all seen so far are identity transforms and type 5).
- [ ] Exterior cell scenes.
- [ ] What determines the 0xFD0000NN ids versus FormID ids, and the target ordering in the tome.

### Umbra algorithm and settings

- [ ] How the scene becomes tiles, targets, gates and the visibility data (the log gives only counts).
- [ ] Effect of each setting (T, SO, SH, BF, CS) on the tome.
- [ ] What "cells reachable" and gates are, and how they map to the tome.

### Game side

- [ ] What the game reads from the plugin: PCMB, XCRI, VISI, RVIS, XPRI. What breaks if they are wrong or missing.
- [ ] Precombined mesh format and how combined meshes map to the 0xFD ids.
- [ ] CompressPSG, BuildCDX, `.csg` and `.cdx` formats: what they contain and whether each step is needed for culling to work.
- [ ] Which references the CK includes in precombines and previs, and why (static, filtering, and the deleted-reference results).
- [ ] Why deleting references makes a tome larger (del1 5888, del5 7616, del8 7136 bytes).

### Quality and speed

- [ ] CK baseline: generation time per cell and for a full plugin.
- [ ] In-game culling baseline: how to measure FPS and draw calls for a CK-built tome.
- [ ] Where Umbra spends its time, so we know what to speed up.

## To build

- [ ] Cargo workspace with the .uvd reader and dumper.
- [ ] Umbra scene reader and writer.
- [ ] Plugin seeding and writing (replaces the Mutagen probes).
- [ ] Tome writer.
- [ ] Precombine generator.
- [ ] Previs generator.
- [ ] CLI.
- [ ] Test harness comparing our output against CK oracle output.
- [ ] In-game verification and benchmark setup.
