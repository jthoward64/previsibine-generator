<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine

The generator library: it builds combined meshes, tomes and their index for Fallout 4 game cells from placed
references and the game's files.

`job::run` does a whole run. It takes an `AssetSource` that reads game files by path, `Options`, whose settings can be set by
name, and a `Patch` for each plugin to write. A `Patch` has the plugin's name, its game cells, a `FileSink` that takes the files
made, and what an earlier run left, if any:

```rust
use previsibine::asset::{AssetSource, FileSink};
use previsibine::job::{self, CellInput, Patch};
use previsibine::options::Options;

fn build(cells: &[CellInput], files: &dyn AssetSource, to: &dyn FileSink) -> std::io::Result<()> {
    let mut options = Options::default();
    options.set("exterior.tome.fine.gap", "12")?;
    let patch = Patch { plugin: "Patch.esp", cells, to, previous: None };
    let out = job::run(&[patch], files, &options)?;
    for c in &out[0].cells {
        println!("{:08x}: {} references left out of combined meshes", c.form_id, c.apart.len());
    }
    Ok(())
}
```

Building tomes takes a GPU with Vulkan and hardware ray queries.

- [Algorithm.md](../../docs/Algorithm.md): what the generator does
- [Settings.md](../../docs/Settings.md): its settings and their defaults
- [Precombine.md](../../docs/Precombine.md), [Previs.md](../../docs/Previs.md): the files it writes
