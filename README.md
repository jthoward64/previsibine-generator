<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# previsibine-generator

Generates precombined meshes and previs for Fallout 4. It takes placed references and the game's files, and writes
precombined meshes with their collision, previs tomes (`.uvd`) and an index of both.

| Crate                                                 | Use                                                                                                 |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| [`previsibine`](crates/previsibine/README.md)         | the generator library                                                                               |
| [`previsibine-ffi`](crates/previsibine-ffi/README.md) | its C interface, the shared library `pvb`                                                           |
| [`uvd`](crates/uvd/README.md)                         | reader and writer for tomes                                                                         |
| [`uvd-dump`](crates/uvd-dump/README.md)               | prints and checks tomes                                                                             |
| [`pvb-harness`](crates/pvb-harness/README.md)         | builds real game cells and measures the tomes                                                       |
| [`pvb-scene`](crates/pvb-scene/README.md)             | reads, draws and queries game cells for the harness and the GUI                                     |
| [`pvb-gui`](crates/pvb-gui/README.md)                 | shows game cells in a window, marks what their previs wrongly hides, and builds new ones with `pvb` |
| [`cli`](cli/README.md)                                | `pvb`, a reference host in C#                                                                       |

## Build

    mise install
    cargo build --release

Building tomes takes a GPU with Vulkan and hardware ray queries.

To build `pvb` and run it on one interior:

    cargo build --release -p previsibine-ffi
    dotnet build cli -c Release
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --out out --cell ConcordMuseum01

### Release

CI builds `pvb` and `pvb-gui` for Linux and Windows. The `release` workflow publishes such a build. Start it by hand:

    gh workflow run release.yml --ref main -f tag=v0.1.0-alpha.2

If the tag is new, it is made at the tip of the branch. If it exists, it stays where it is and the files of its release are
replaced by the build of its commit. A commit that has no build yet is built first. `-f prerelease=false` makes a full release.

## Documents

| Document                         | Subject                                                            |
| -------------------------------- | ------------------------------------------------------------------ |
| [Algorithm](docs/Algorithm.md)   | what the generator does, stage by stage                            |
| [Settings](docs/Settings.md)     | every setting, its default for exteriors and interiors, its effect |
| [C-API](docs/C-API.md)           | the C interface                                                    |
| [CLI](docs/CLI.md)               | the `pvb` tool                                                     |
| [GUI](docs/GUI.md)               | the `pvb-gui` window                                               |
| [Testing](docs/Testing.md)       | the harness, the tome checks and the limits of each                |
| [Precombine](docs/Precombine.md) | precombined meshes and how the game uses them                      |
| [Previs](docs/Previs.md)         | the tome format and its limits                                     |
| [Occlusion](docs/Occlusion.md)   | the game's visibility query                                        |
| [Physics](docs/Physics.md)       | collision in precombined meshes                                    |
| [Records](docs/Records.md)       | the plugin fields involved                                         |
| [References](docs/References.md) | published work on the subject                                      |

## Results

These tables compare generated meshes and tomes with those the game ships, as of 2026-12-28. The generated ones were
built over the Unofficial Patch 2.2.2 and the repair pack's fix plugin 83.3.

Frame times and draw calls were measured in the game at 3440x1440 with a frozen scene and averaged over four headings per
site. Launches differ by up to 0.5 ms. The generated figures are the mean of two launches, with the default settings
except that `tome.fine.open_sides` was off.

| Site                   | Shipped ms | Generated ms | Shipped draws | Generated draws |
| ---------------------- | ---------- | ------------ | ------------- | --------------- |
| Sanctuary              | 6.41       | 5.62         | 5,612         | 4,318           |
| Trinity Tower          | 11.97      | 7.90         | 9,044         | 4,120           |
| Far Harbor             | 6.96       | 5.75         | 5,022         | 3,493           |
| Lexington              | 7.94       | 5.71         | 5,896         | 3,140           |
| Corvega plant, outside | 8.72       | 6.10         | 6,365         | 2,826           |
| wilderness, north west | 6.46       | 6.36         | 4,496         | 3,247           |
| Vault 114, outside     | 2.75       | 2.19         | 2,241         | 1,152           |
| Vault 114, inside      | 4.06       | 3.04         | 2,918         | 1,718           |
| Corvega plant, inside  | 3.18       | 3.27         | 1,065         | 1,086           |
| Mechanist's Lair       | 4.95       | 4.98         | 611           | 572             |

With `open_sides` on, which is the default, one launch at Trinity Tower gave 7.95 ms and 4,062 draws.

|                                                                      | Shipped | Generated |
| -------------------------------------------------------------------- | ------- | --------- |
| Interior poses that hide over 2,000 visible pixels, in 248 interiors | 405     | 26        |
| Tomes of 75 exterior clusters                                        | 129 MB  | 189 MB    |
| Tomes of 248 interiors                                               |         | 267 MB    |

The meshes and 1,565 tomes of the whole game, with its DLC and both plugins, took 10 min 47 s to build on 8 threads and an
RTX 4080 (one run on a machine in use, 2026-12-28). [Testing](docs/Testing.md) describes how hidden pixels are counted.

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
