<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-ckpe

A plugin for [CKPE](https://github.com/Perchik71/Creation-Kit-Platform-Extended) that runs the generator inside the
Creation Kit. It works on the current cell: the open interior, or the exterior cell at the middle of the loaded area. It
adds four entries to CKPE's Extensions menu:

- "Previsibines: Build Current Cell or Cluster" builds the combined meshes and the previs of the interior, or of the 3 x 3
  cluster that the exterior cell is in, for the active plugin. It writes them to the records of the cells, saves the
  plugin and puts the files in the `Data` folder, over those already there.
- "Previsibines: Build Cells of Active Plugin" does the same in one run for every cell that the active plugin has a record
  of, and the clusters of the exterior ones. Those that no plugin gives combined meshes or previs yet can be left out.
- "Previsibines: Log Current Cell" writes the name of the cell to the log window.
- "Previsibines: Dump Current Cell" writes what the generator is given for the interior or the cluster as text to
  `pvb-cell.tsv` beside `CreationKit.exe`.

Both ask what to build:

| Choice                     | Result                                                                                  |
| -------------------------- | --------------------------------------------------------------------------------------- |
| Combined meshes and previs | Both, made to fit each other                                                            |
| Only combined meshes       | The cells lose their previs and are marked No Previs, or the game would load an old one |
| Only previs                | Previs for the combined meshes the cells have, which stay as they are                   |

Cells marked No Previs get none, whether you or a build marked them. When there are any, the window has a box to build
previs for them too, which removes the mark. It covers every marked cell of that build. After a build of only combined meshes,
tick it to build their previs.

Previs also hides single references, those that the XPRI field of a cell lists. The generator takes the list from the
cell and does not add to it. A build of only combined meshes empties it. Later builds then use the list of the last
earlier plugin that has one, so a list that only the active plugin had is lost.

The active plugin must have been saved once. A build saves it before it starts, because object bounds and terrain are
read from the saved plugins, and again at the end with the results. As with any save, the Creation Kit makes every
plugin that is loaded a master, so load only those you want as masters.

You can open other cells during a build. Do not change the cells it builds or, for a cluster, those around it: the
results are then dropped. Cancelling takes effect when the file in progress is done. Once the plugin is saved with the
results, a build cannot be cancelled: leave the Creation Kit open until the files are in the `Data` folder. The Creation
Kit does not save while a dialog is open, so a build that ends then asks you to close it. The result goes to the log
window.

The files wait in `pvb-staging\<plugin>` beside `CreationKit.exe` until the saved plugin has been read back and has the
records for them. If that fails after the save, they stay there.

The cells of a plugin share one geometry file, which every build of combined meshes makes anew. A build of the current
cell therefore includes the other cells that the plugin has combined meshes or previs for in the `Data` folder: those that have
changed since are built again too, with combined meshes and previs. A build of only previs leaves the geometry file and
the other cells as they are. The file can hold 4 GiB, and a build that needs more fails.

A build keeps what would come out the same, by the rules of the
[CLI](https://github.com/jthoward64/previsibine-generator/blob/main/docs/CLI.md#building-again). It takes the earlier
files from the `Data` folder and its notes on them from `pvb-builds\<plugin>.tomes` beside `CreationKit.exe`. Delete
that file to have everything built again.

A build also removes combined meshes of earlier builds that nothing uses any more, and the files of cells that are no
longer in the plugin. `pvb-builds\<plugin>.files` lists what the builds of a plugin made. Only files on that list are removed, and only if they
have not changed since and no other plugin's list has them.

Cells of a light plugin are not built, because the game finds no files for them.

Builds use the default settings. To change some, put a file `pvb.json` beside `CreationKit.exe`. It has the form of a
[config file](https://github.com/jthoward64/previsibine-generator/blob/main/docs/CLI.md#config-file) of the CLI, but can
hold only `set`:

```json
{
  // the names and values are those of docs/Settings.md
  "set": {
    "exterior.tome.fine.gap": 12,
    "interior.join.shared": false
  }
}
```

It is read when a build starts, and the log window lists what it sets. A build with a mistake in the file does not start.

Game files are read from the `Data` folder: loose files first, then the `Fallout4 - *.ba2` archives and the `- Main.ba2`
and `- Textures.ba2` of the loaded plugins in load order. It does not read the archive lists of the INI files.

It is tested with Creation Kit 1.10.162.0 and CKPE 0.6 build 783, and says it fits only that version of the Creation
Kit.

CKPE has no SDK, so the build takes the headers from a checkout. The functions it uses of CKPE's DLLs are listed in
`cmake/*.def`; one that is missing there fails to link. The checkout must be of the CKPE release the plugin is for, here
commit `a2abacd8f7a411190facae232cf48d7fcac91268`:

    git clone --filter=blob:none --no-checkout https://github.com/Perchik71/Creation-Kit-Platform-Extended.git ckpe-source
    git -C ckpe-source sparse-checkout set CKPE CKPE.Common CKPE.Fallout4 CKPE.PluginAPI
    git -C ckpe-source checkout a2abacd8f7a411190facae232cf48d7fcac91268
    cmake -S ckpe -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_CXX_COMPILER=clang-cl -DCKPE_SOURCE=ckpe-source
    cmake --build build

It needs `clang-cl` and, on Windows, a developer command prompt of Visual Studio. Elsewhere, give a toolchain file with
the Windows SDK and CRT instead of the compiler.

The generator is a library of its own, `pvb.dll`; see
[C-API.md](https://github.com/jthoward64/previsibine-generator/blob/main/docs/C-API.md#building-and-linking). Building
previs needs a GPU with Vulkan and hardware ray queries.

To install, unpack `pvb-ckpe.zip` of a release into the folder of `CreationKit.exe`. From a build of your own, copy
`pvb-ckpe.dll` to the `CKPEPlugins` folder there, and `pvb.dll` beside `CreationKit.exe`.
