<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-ckpe

A plugin for [CKPE](https://github.com/Perchik71/Creation-Kit-Platform-Extended) that runs the generator inside the
Creation Kit. So far it builds interiors only, and it does not write the results to the plugin's records. It adds three
entries to CKPE's Extensions menu:

- "Previsibines: Build Current Interior" builds the combined meshes and the previs of the open interior for the active
  plugin. The files go to `pvb-staging\<plugin>` beside `CreationKit.exe`, which is emptied first. The game cannot use
  them yet, as they need the records.
- "Previsibines: Log Current Cell" writes the open interior, or the exterior cell at the middle of the loaded area, to
  the log window.
- "Previsibines: Dump Current Interior" writes what the generator is given of the open interior as text to
  `pvb-cell.tsv` beside `CreationKit.exe`.

A build works on a copy of the cell, so you can go on editing. Cancelling takes effect when the file in progress is
done. The result goes to the log window.

References are taken from the Creation Kit's memory, unsaved edits included. Object bounds are read from the saved
plugins, because the Creation Kit replaces those it holds when it loads a model. So save before a build if you changed
the bounds of an object. The active plugin must have been saved once, and must have as masters all plugins whose
references can go into combined meshes.

Game files are read from the `Data` folder: loose files first, then the archives of the game and of the loaded plugins
in load order. It does not read the archive lists of the INI files.

It is tested with Creation Kit 1.10.162.0 and CKPE 0.6 build 783, and says it fits only that version of the Creation
Kit.

CKPE has no SDK, so the build takes the headers from a checkout and the exports from the DLLs of a release. The two must
be of the same version, here commit `a2abacd8f7a411190facae232cf48d7fcac91268`:

    git clone --filter=blob:none --no-checkout https://github.com/Perchik71/Creation-Kit-Platform-Extended.git ckpe-source
    git -C ckpe-source sparse-checkout set CKPE CKPE.Common CKPE.Fallout4 CKPE.PluginAPI
    git -C ckpe-source checkout a2abacd8f7a411190facae232cf48d7fcac91268
    cmake -S ckpe -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DCKPE_SOURCE=ckpe-source -DCKPE_BIN="Fallout 4"
    cmake --build build

It needs `clang-cl`, `llvm-readobj` and `llvm-lib`. Outside Windows, also give a toolchain file with the Windows SDK and
CRT.

The generator is a library of its own, `pvb.dll`; see [C-API.md](../docs/C-API.md#building-and-linking). Building previs
needs a GPU with Vulkan and hardware ray queries.

To install, copy `pvb-ckpe.dll` to the `CKPEPlugins` folder beside `CreationKit.exe`, and `pvb.dll` beside
`CreationKit.exe`.
