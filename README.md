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
| [`ckpe`](ckpe/README.md)                              | `pvb-ckpe`, a CKPE plugin that runs the generator in the Creation Kit                               |

## Build

    mise install
    cargo build --release

Building tomes takes a GPU with Vulkan and hardware ray queries.

To build `pvb`, with the .NET SDK 10 or later, and run it on one interior:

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

A pose is a place and view direction. Frame times and draw calls are measured in the game with an F4SE plugin, and hidden
pixels with [`pvb-harness`](crates/pvb-harness/README.md).

Frame times and draw calls were measured in the game at 3440x1440 with a frozen scene and averaged over four headings per
site, at commit [c5652d7]. Each figure is the mean of two launches, two rounds of the four headings in each. Two launches of
the same files lay up to 0.8 ms apart. AI was off, so frames take longer in play.

| Site                   | Shipped ms | Generated ms | Shipped draws | Generated draws |
| ---------------------- | ---------- | ------------ | ------------- | --------------- |
| Sanctuary              | 6.00       | 4.97         | 5,618         | 4,451           |
| Trinity Tower          | 11.98      | 7.77         | 9,051         | 4,456           |
| Far Harbor             | 6.57       | 5.45         | 5,022         | 3,556           |
| Lexington              | 7.61       | 5.93         | 5,894         | 3,365           |
| Corvega plant, outside | 8.76       | 6.38         | 6,363         | 3,023           |
| wilderness, north west | 6.30       | 6.27         | 4,529         | 3,111           |
| Vault 114, outside     | 2.44       | 2.14         | 2,237         | 1,552           |
| Vault 114, inside      | 3.10       | 2.88         | 2,586         | 2,155           |
| Corvega plant, inside  | 2.82       | 2.81         | 1,074         | 1,079           |
| Mechanist's Lair       | 4.70       | 4.67         | 610           | 578             |

Poses that hide over 2,000 visible pixels, at [places a player can stand at](docs/Testing.md#places-to-stand), four
headings each ([c5652d7]):

|                                         | Shipped | Generated |
| --------------------------------------- | ------- | --------- |
| Of 25,420 poses in 265 interiors        | 201     | 7         |
| Of 14,400 poses in 75 exterior clusters | 351     | 15        |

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
5 min 19 s and about 16 GB of memory to build on 24 threads (Ryzen 9 7900X) and an RTX 4080 ([c5652d7]).
[Testing](docs/Testing.md) describes how hidden pixels are counted.

[c5652d7]: https://github.com/jthoward64/previsibine-generator/commit/c5652d75b27d72403fb46434116b9dcd22973fd3

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Parts ported from other projects are also MIT.
Each file names its licence.
