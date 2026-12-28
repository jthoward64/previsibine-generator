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
| [`pvb-scene`](crates/pvb-scene/README.md) | reads, draws and queries game cells for the harness and the viewer |
| [`pvb-viewer`](crates/pvb-viewer/README.md) | shows game cells and what their previs hides wrongly, in a window |
| [`cli`](cli/README.md) | `pvb`, a reference host in C# |

## Build

    mise install
    cargo build --release

A GPU with Vulkan and hardware ray queries is required to generate.

    cargo build --release -p previsibine-ffi
    dotnet build cli -c Release
    dotnet cli/bin/Release/net10.0/pvb.dll --data "Fallout 4/Data" --out out --cell ConcordMuseum01

## Documents

| Document | Subject |
|---|---|
| [Algorithm](docs/Algorithm.md) | what the generator does, stage by stage |
| [Settings](docs/Settings.md) | every setting, its default for exteriors and interiors, its effect |
| [C-API](docs/C-API.md) | the C interface |
| [CLI](docs/CLI.md) | the `pvb` tool |
| [Testing](docs/Testing.md) | the harness, the tome checks and what each can tell |
| [Precombine](docs/Precombine.md) | precombined meshes and how the game uses them |
| [Previs](docs/Previs.md) | the tome format and its limits |
| [Occlusion](docs/Occlusion.md) | the game's visibility query |
| [Physics](docs/Physics.md) | collision in precombined meshes |
| [Records](docs/Records.md) | the plugin fields involved |
| [References](docs/References.md) | published work on the subject |

## Results

Default settings against the game's shipped meshes and tomes, 2026-12-25. Frame time and draw calls in game at
3440x1440 with a frozen scene, four headings per site averaged, one launch a side; launches differ by up to 0.5 ms.

| Site | Shipped ms | Generated ms | Shipped draws | Generated draws |
|---|---|---|---|---|
| Sanctuary | 5.88 | 5.75 | 5,620 | 4,353 |
| Trinity Tower | 12.18 | 8.18 | 9,047 | 4,212 |
| Far Harbor | 6.71 | 5.88 | 5,036 | 3,520 |
| Back Bay | 8.95 | 7.66 | 6,323 | 4,152 |
| Corvega plant, outside | 8.69 | 6.40 | 6,104 | 3,119 |
| Lexington | 7.90 | 6.00 | 5,722 | 3,180 |
| wilderness, north west | 6.52 | 4.72 | 4,537 | 3,248 |
| wilderness, south west | 6.64 | 5.67 | 2,622 | 1,524 |
| Institute concourse | 5.63 | 5.63 | 3,050 | 3,071 |
| Corvega plant, inside | 3.20 | 3.31 | 1,064 | 1,104 |
| Mechanist's Lair | 4.91 | 5.26 | 610 | 523 |
| Concord museum | 3.04 | 3.05 | 1,542 | 1,588 |

| | Shipped | Generated |
|---|---|---|
| Interior poses that hide over 2,000 visible pixels, of 13,884 in 248 interiors | 168 | 17 |
| Tomes of 75 exterior clusters | 129 MB | 184 MB |
| Tomes of 250 interiors | 110 MB | 209 MB |

The whole game with its DLC, meshes and 1,480 tomes, builds in 5 min 24 s on 24 threads and an RTX 4080 (one run,
2026-12-27). The measures are described in [Testing](docs/Testing.md).

## Licence

The code and the documents on the generator are GPL-3.0-or-later. The documents on the game's formats and behaviour
(Precombine, Previs, Occlusion, Physics, Records) are CC-BY-NC-SA-4.0. Each file names its licence.
