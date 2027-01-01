<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# uvd-dump

A command-line tool that prints the structure of tomes (`.uvd` files) and checks that they are well formed.

    cargo run --release -p uvd-dump -- 00001234.uvd

| Command | Does |
|---|---|
| `uvd-dump [-v] <tome or @list>...` | Prints and checks each tome; `@list` is a file of paths |
| `uvd-dump --lint <tome>...` | Reports largest counts, and faults in cells and faces of one-tile tomes |
| `uvd-dump --graph <tome>...` | Prints how cells are linked |
| `uvd-dump --at x,y,z <tome>...` | Prints the cells at a point |

It exits with an error when a tome cannot be read or, without `--lint`, a check fails.

- [Testing.md](../../docs/Testing.md): what is checked
- [Previs.md](../../docs/Previs.md): the format
