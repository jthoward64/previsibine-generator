<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-gui

A window that shows a game cell with its combined meshes and previs, marks what the previs hides although it is in view, and
builds new meshes and previs with [`pvb`](../../cli/README.md). [GUI.md](../../docs/GUI.md) describes how to use it.

![The view at a pier in Far Harbor: the selected shape in yellow with its card, and the panel on the right](screenshot.png)

    cargo build --release -p pvb-gui
    target/release/pvb-gui

It runs `pvb` as a separate process, both to [read plugins](../../docs/CLI.md#for-a-viewer) and to build.

## Tests

Two tests drive the interface without opening a window and write pictures to `PVB_TEST_OUT`. They need the game's files, so
`cargo test` skips them by default. `PVB_TEST_ARGS` and `PVB_TEST_REFS` are lists separated by commas.

One test types in references:

    PVB_TEST_ARGS="--data,Fallout 4/Data" PVB_TEST_REFS=0001BAE5 PVB_TEST_OUT=/tmp \
        cargo test --release -p pvb-gui -- --ignored --nocapture a_typed_reference

The other builds a place, cancels, continues the build and compares the result:

    PVB_TEST_ARGS="--data,Fallout 4/Data,--cell,ConcordMuseum01" PVB_TEST_OUT=/tmp \
        cargo test --release -p pvb-gui -- --ignored --nocapture a_build
