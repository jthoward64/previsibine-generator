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

These tables compare generated meshes and tomes with *Fallout 4 1.11.240*'s shipped copies. The generated ones were
built over the Unofficial Patch 2.2.2 and the repair pack's fix plugin 83.3, with the default settings.

Testing is done by placing a player at a given location and view direction (a pose) and measuring using an f4se plugin.

Frame times and draw calls were measured in the game at 3440x1440 with a frozen scene and averaged over four headings per
site, at commit [53bea6c]. Each figure is the mean of the launches of its site, one to three. Run-to-run variance is generally
under 0.5 ms.

| Site                   | Shipped ms | Generated ms | Shipped draws | Generated draws |
| ---------------------- | ---------- | ------------ | ------------- | --------------- |
| Sanctuary              | 6.51       | 5.68         | 5,611         | 4,319           |
| Trinity Tower          | 12.30      | 7.30         | 9,047         | 3,476           |
| Far Harbor             | 7.05       | 5.82         | 5,024         | 3,480           |
| Lexington              | 8.17       | 5.75         | 5,894         | 3,155           |
| Corvega plant, outside | 9.14       | 6.09         | 6,354         | 2,748           |
| wilderness, north west | 6.64       | 6.46         | 4,500         | 3,105           |
| Vault 114, outside     | 2.80       | 2.76         | 2,241         | 1,527           |
| Vault 114, inside      | 4.34       | 3.86         | 2,916         | 2,567           |
| Corvega plant, inside  | 3.22       | 3.19         | 1,064         | 1,066           |
| Mechanist's Lair       | 5.06       | 5.04         | 610           | 576             |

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

[53bea6c]: https://github.com/jthoward64/previsibine-generator/commit/53bea6c466b79289eb6f25251bcff95e436c1333
[da3374c]: https://github.com/jthoward64/previsibine-generator/commit/da3374c33f2169066d288c8736d18c2b902a258f

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
