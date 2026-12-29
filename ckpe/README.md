<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# pvb-ckpe

A plugin for [CKPE](https://github.com/Perchik71/Creation-Kit-Platform-Extended) that is to run the generator inside
the Creation Kit. It does not build anything yet: it adds "Previsibines: Log Current Cell" to CKPE's Extensions menu,
which writes the open interior, or the exterior cell at the middle of the loaded area, to the log window.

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

To install, copy `pvb-ckpe.dll` to the `CKPEPlugins` folder beside `CreationKit.exe`.
