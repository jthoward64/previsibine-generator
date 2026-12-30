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

Poses that hide over 2,000 visible pixels:

|                                                           | Shipped | Generated |
| --------------------------------------------------------- | ------- | --------- |
| Of 27,244 poses in 248 interiors, picked by the generator | 389     | 2         |
| Of 46,808 poses on the navmesh of 230 interiors           | 635     | 5         |
| Of 22,848 poses in 75 exterior clusters                   | 350     | 2         |

At those poses the generated tomes draw 3% to 4% more targets than the shipped ones in interiors and 54% fewer in
exteriors.

|                               | Shipped | Generated |
| ----------------------------- | ------- | --------- |
| Tomes of 75 exterior clusters | 129 MB  | 156 MB    |
| Tomes of 248 interiors        | 109 MB  | 201 MB    |

The meshes and tomes of the whole game, with its DLC and both plugins (398 interiors and 1,166 exterior clusters), took
8 min 7 s to build on 16 threads and an RTX 4080 ([da3374c]).
[Testing](docs/Testing.md) describes how hidden pixels are counted.

[d6ef4c3]: https://github.com/jthoward64/previsibine-generator/commit/d6ef4c3935c79dc67d101211a75d44d3d66397ee
[da3374c]: https://github.com/jthoward64/previsibine-generator/commit/da3374c33f2169066d288c8736d18c2b902a258f

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
