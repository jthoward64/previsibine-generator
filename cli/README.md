<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb

A command-line host of the generator in C#. It reads the plugins and files of a data folder, builds combined
meshes and tomes for the game cells chosen, and writes them with a patch plugin to a folder of their own.

    cargo build --release -p previsibine-ffi
    dotnet build cli -c Release
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --out out --cell ConcordMuseum01

It needs the .NET SDK, version 10 or later. Without a choice of game cells it builds all that have combined
meshes or previs. `--dry-run` prints what would be built, `--list-options` the settings, and `--help` the
arguments.

- [CLI.md](../docs/CLI.md): arguments, config file, load order, output
- [Settings.md](../docs/Settings.md): the settings `--set` takes
- [C-API.md](../docs/C-API.md): the interface it uses
