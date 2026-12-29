<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-harness

A command-line harness that runs the generator on real game cells and measures the tomes: it builds them,
emulates the game's visibility query, and compares that with a picture of what is visible.

    pvb-harness build cell.tsv derive out.uvd "Fallout4 - Meshes.ba2" "Fallout4 - Materials.ba2"
    pvb-harness previs out.uvd 0,0,120,90
    pvb-harness pixels cell.tsv out.uvd 0,0,120,90 "Fallout4 - Meshes.ba2" "Fallout4 - Materials.ba2"

`cell.tsv` is a dump of a game cell's references. Archives come last. Without arguments, the harness lists its
commands. Settings are overridden by environment variables: `PVB_X` for exteriors, which also need
`PVB_CLUSTER=x,y`, and `PVB_INT_X` for interiors.

- [Testing.md](../../docs/Testing.md): the commands, and what each can and cannot show
- [Settings.md](../../docs/Settings.md): the settings and their variables
