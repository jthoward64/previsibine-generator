<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# uvd

A reader and writer for tomes, the `.uvd` files that hold previs data.

`Tome` reads a file section by section. `TomeSpec` holds the same content as tiles, cells, portals and
targets, and `encode` writes it. `TomeSpec::from_tome` takes only a tome of one tile without a plane BSP:

```rust
use uvd::{Tome, TomeSpec, encode};

let data = std::fs::read("00001234.uvd")?;
let tome = Tome::parse(&data)?;
println!("{} targets in {:?}", tome.targets(), tome.aabb());

let spec = TomeSpec::from_tome(&tome)?;
std::fs::write("copy.uvd", encode(&spec)?)?;
```

`encode` refuses content that exceeds a limit of the format.

- [Previs.md](../../docs/Previs.md): the format
- [Testing.md](../../docs/Testing.md): the tests, and the folder of tomes some of them read
