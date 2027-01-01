<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-scene

The code that [`pvb-harness`](../pvb-harness/README.md) and [`pvb-gui`](../pvb-gui/README.md) share. It reads no
environment variables of its own: settings are passed as values.

| Module | Holds |
|---|---|
| `archives`, `ba2` | Game files from archives and data folders |
| `cells` | Game cells from dumps of `bt probe cell-refs` |
| `previs` | The emulated visibility query |
| `scene` | The drawn geometry of game cells, tagged with the targets of a tome |
| `render` | That geometry drawn into a picture of target IDs, and the pixels of each target |
| `show` | The same geometry drawn as a shaded picture with a colour per target, lines, and a lookup of what is at a pixel |

`render` uses wgpu 30, the version egui draws with. The generator uses a later one. This crate exports wgpu 30 as
`pvb_scene::wgpu`.
