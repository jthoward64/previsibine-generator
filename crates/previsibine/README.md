<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine

The generator library: it builds combined meshes, tomes and their index for Fallout 4 game cells from placed
references and the game's files.

`job::run` does a whole run. It takes an `AssetSource` that reads game files by path, `Options`, whose settings can be
set by name, a `Patch` for each plugin to write, and a `Host`, what the run asks of your program besides files. A
`Patch` has the plugin's name, its game cells, a `FileSink` that takes the files made, what an earlier run left, if any,
and the cells whose tomes are built first:

```rust
use previsibine::asset::{AssetSource, FileSink};
use previsibine::job::{self, CellInput, Host, Patch};
use previsibine::options::Options;

fn build(cells: &[CellInput], files: &dyn AssetSource, to: &dyn FileSink) -> std::io::Result<()> {
    let mut options = Options::default();
    options.set("exterior.tome.fine.gap", "12")?;
    let patch = Patch { plugin: "Patch.esp", cells, to, previous: None, first: &[] };
    let out = job::run(&[patch], files, &options, &Host::default())?;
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
