<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine

The generator library: it builds combined meshes, tomes and their index for Fallout 4 game cells from placed
references and the game's files.

`job::run` does a whole run. It takes the name of the plugin the files are for, the game cells, and an
`AssetSource` that reads game files by path:

```rust
use previsibine::asset::AssetSource;
use previsibine::job::{self, CellInput};

fn build(cells: &[CellInput], files: &dyn AssetSource) -> std::io::Result<()> {
    let out = job::run("Patch.esp", cells, files)?;
    for f in &out.files {
        println!("{}: {} bytes", f.path, f.bytes.len());
    }
    Ok(())
}
```

A GPU with Vulkan and hardware ray queries is required.

- [Algorithm.md](../../docs/Algorithm.md): what the generator does
- [Settings.md](../../docs/Settings.md): its settings and their defaults
- [Precombine.md](../../docs/Precombine.md), [Previs.md](../../docs/Previs.md): the files it writes
