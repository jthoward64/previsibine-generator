<!-- SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev> -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# previsibine-generator

Generates precombined meshes and previs for Fallout 4. It takes placed references and the game's files, and writes
precombined meshes with their collision, previs tomes (`.uvd`) and an index of both, for the PC and, as an
[experiment](docs/CLI.md#playstation-4), for the PS4 too.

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

## Documents

| Document                           | Subject                                                            |
| ---------------------------------- | ------------------------------------------------------------------ |
| [Algorithm](docs/Algorithm.md)     | what the generator does, stage by stage                            |
| [Settings](docs/Settings.md)       | every setting, its default for exteriors and interiors, its effect |
| [C-API](docs/C-API.md)             | the C interface                                                    |
| [CLI](docs/CLI.md)                 | the `pvb` tool                                                     |
| [GUI](docs/GUI.md)                 | the `pvb-gui` window                                               |
| [Testing](docs/Testing.md)         | the harness, the tome checks and the limits of each                |
| [Precombine](docs/Precombine.md)   | precombined meshes and how the game uses them                      |
| [Previs](docs/Previs.md)           | the tome format and its limits                                     |
| [Occlusion](docs/Occlusion.md)     | the game's visibility query                                        |
| [Physics](docs/Physics.md)         | collision in precombined meshes                                    |
| [Records](docs/Records.md)         | the plugin fields involved                                         |
| [Repair-Pack](docs/Repair-Pack.md) | the faults PRP repairs, and which of them `pvb` does not make      |
| [References](docs/References.md)   | published work on the subject                                      |

## Results

These tables compare generated meshes and tomes with *Fallout 4 1.11.240*'s shipped copies. The generated ones were
built over the Unofficial Patch 2.2.2 and the repair pack's fix plugin 83.3, with the default settings.

Testing is done by placing a player at a given location and view direction (a pose) and measuring using an f4se plugin.

Frame times and draw calls were measured in the game at 3440x1440 with a frozen scene and averaged over four headings per
site, at commit [d6ef4c3]. Each figure is from one launch, two rounds of the four headings. Run-to-run variance is generally
under 1 ms.

| Site                   | Shipped ms | Generated ms | Shipped draws | Generated draws |
| ---------------------- | ---------- | ------------ | ------------- | --------------- |
| Sanctuary              | 7.58       | 6.55         | 5,504         | 4,334           |
| Trinity Tower          | 13.53      | 9.72         | 9,006         | 4,471           |
| Far Harbor             | 8.10       | 6.38         | 4,998         | 3,611           |
| Lexington              | 9.50       | 6.42         | 5,824         | 3,309           |
| Corvega plant, outside | 10.72      | 7.15         | 6,285         | 2,960           |
| wilderness, north west | 7.62       | 7.41         | 4,413         | 3,088           |
| Vault 114, outside     | 3.12       | 2.74         | 2,243         | 1,556           |
| Vault 114, inside      | 4.15       | 3.78         | 2,588         | 2,152           |
| Corvega plant, inside  | 3.35       | 3.55         | 1,059         | 1,067           |
| Mechanist's Lair       | 5.67       | 5.39         | 608           | 577             |

Poses that hide over 2,000 visible pixels, at [places a player can stand at](docs/Testing.md#places-to-stand), four
headings each ([c5652d7]):

|                                         | Shipped | Generated |
| --------------------------------------- | ------- | --------- |
| Of 25,420 poses in 265 interiors        | 184     | 7         |
| Of 14,400 poses in 75 exterior clusters | 349     | 15        |

Five of these poses are bad with the generated tomes alone. 20 poses in Kellogg's memories are not counted, as no usable
door leads there: 7 of them are bad with the shipped tomes and 5 with the generated ones, which hide more pixels there.
58 of the 323 interiors listed have no tome.

At the poses counted, the generated tomes draw as many targets as the shipped ones in interiors, and 34% fewer of the loaded
cells in exteriors.

|                               | Shipped | Generated |
| ----------------------------- | ------- | --------- |
| Tomes of 75 exterior clusters | 129 MB  | 163 MB    |
| Tomes of 265 interiors        | 152 MB  | 334 MB    |

The meshes and tomes of the whole game, with its DLC and both plugins (398 interiors and 1,166 exterior clusters), took
5 min 19 s and about 16 GB of memory to build on 16 threads and an RTX 4080 ([c5652d7]).
[Testing](docs/Testing.md) describes how hidden pixels are counted.

[d6ef4c3]: https://github.com/jthoward64/previsibine-generator/commit/d6ef4c3935c79dc67d101211a75d44d3d66397ee
[c5652d7]: https://github.com/jthoward64/previsibine-generator/commit/c5652d75b27d72403fb46434116b9dcd22973fd3

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
