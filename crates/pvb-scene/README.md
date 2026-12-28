<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-scene

What [`pvb-harness`](../pvb-harness/README.md) and [`pvb-viewer`](../pvb-viewer/README.md) share. It reads no environment variables: settings
are passed as values.

| Module | Holds |
|---|---|
| `archives`, `ba2` | Game files from archives and data folders |
| `cells` | Game cells from dumps of `bt probe cell-refs` |
| `previs` | The emulated visibility query |
| `scene` | The drawn geometry of game cells, tagged with the targets of a tome |
| `render` | That geometry drawn into a picture of target IDs, and the pixels of each target |
| `show` | The same as a shaded picture with a colour per target, lines, and what is at a pixel |

`render` uses wgpu 30, the version egui draws with, and the generator a later one. The crate exports its own as
`pvb_scene::wgpu`.
