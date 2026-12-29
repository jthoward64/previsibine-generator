<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# previsibine-generator

Precombine and previs generation for Fallout 4: placed references and the game's files in, precombined meshes,
collision, previs tomes (`.uvd`) and their index out.

| Crate | Use |
|---|---|
| [`previsibine`](crates/previsibine/README.md) | the generator library |
| [`previsibine-ffi`](crates/previsibine-ffi/README.md) | its C interface, the shared library `pvb` |
| [`uvd`](crates/uvd/README.md) | reader and writer for tomes |
| [`uvd-dump`](crates/uvd-dump/README.md) | prints and checks tomes |
| [`pvb-harness`](crates/pvb-harness/README.md) | builds real game cells and measures the tomes |
| [`pvb-scene`](crates/pvb-scene/README.md) | reads, draws and queries game cells for the harness and the GUI |
| [`pvb-gui`](crates/pvb-gui/README.md) | a window that shows game cells and what their previs hides wrongly, and builds them with `pvb` |
| [`cli`](cli/README.md) | `pvb`, a reference host in C# |

## Build

    mise install
    cargo build --release

A GPU with Vulkan and hardware ray queries is required to generate.

    cargo build --release -p previsibine-ffi
    dotnet build cli -c Release
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --out out --cell ConcordMuseum01

### Release

CI builds `pvb` and `pvb-gui` for Linux and Windows. The `release` workflow, started by hand, puts such a build into a release:

    gh workflow run release.yml --ref main -f tag=v0.1.0-alpha.2

A new tag is made at the tip of the branch. One that exists stays where it is, and the files of its release are replaced by
the build of its commit. A commit without a build is built first. `-f prerelease=false` makes a full release.

## Documents

| Document | Subject |
|---|---|
| [Algorithm](docs/Algorithm.md) | what the generator does, stage by stage |
| [Settings](docs/Settings.md) | every setting, its default for exteriors and interiors, its effect |
| [C-API](docs/C-API.md) | the C interface |
| [CLI](docs/CLI.md) | the `pvb` tool |
| [GUI](docs/GUI.md) | the `pvb-gui` window |
| [Testing](docs/Testing.md) | the harness, the tome checks and what each can tell |
| [Precombine](docs/Precombine.md) | precombined meshes and how the game uses them |
| [Previs](docs/Previs.md) | the tome format and its limits |
| [Occlusion](docs/Occlusion.md) | the game's visibility query |
| [Physics](docs/Physics.md) | collision in precombined meshes |
| [Records](docs/Records.md) | the plugin fields involved |
| [References](docs/References.md) | published work on the subject |

## Results

Against the game's shipped meshes and tomes, 2026-12-28, generated over the Unofficial Patch 2.2.2 and the repair
pack's fix plugin 83.3. Frame time and draw calls in game at 3440x1440 with a frozen scene, four headings per site
averaged; launches differ by up to 0.5 ms. The generated side is the default settings with `tome.fine.open_sides`
off, the mean of two launches.

| Site | Shipped ms | Generated ms | Shipped draws | Generated draws |
|---|---|---|---|---|
| Sanctuary | 6.41 | 5.62 | 5,612 | 4,318 |
| Trinity Tower | 11.97 | 7.90 | 9,044 | 4,120 |
| Far Harbor | 6.96 | 5.75 | 5,022 | 3,493 |
| Lexington | 7.94 | 5.71 | 5,896 | 3,140 |
| Corvega plant, outside | 8.72 | 6.10 | 6,365 | 2,826 |
| wilderness, north west | 6.46 | 6.36 | 4,496 | 3,247 |
| Vault 114, outside | 2.75 | 2.19 | 2,241 | 1,152 |
| Vault 114, inside | 4.06 | 3.04 | 2,918 | 1,718 |
| Corvega plant, inside | 3.18 | 3.27 | 1,065 | 1,086 |
| Mechanist's Lair | 4.95 | 4.98 | 611 | 572 |

With `open_sides` on, as the defaults have it, Trinity Tower reads 7.95 ms and 4,062 draws in one launch.

| | Shipped | Generated |
|---|---|---|
| Interior poses that hide over 2,000 visible pixels, in 248 interiors | 405 | 26 |
| Tomes of 75 exterior clusters | 129 MB | 189 MB |
| Tomes of 248 interiors | | 267 MB |

The whole game with its DLC and both plugins, meshes and 1,565 tomes, builds in 10 min 47 s on 8 threads and an RTX
4080 (one run on a machine in use, 2026-12-28). The measures are described in [Testing](docs/Testing.md).

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
