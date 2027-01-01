<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine-ffi

The C interface of the generator. It is a shared library named `pvb` with the header `include/pvb.h`.

    cargo build --release -p previsibine-ffi
    cc -I crates/previsibine-ffi/include host.c -L target/release -lpvb -o host

The host passes callbacks that read game files, and one patch for each plugin to write: its game cells and the callbacks that
take the files made for it. It gets record data back:

```c
PvbPatch patch = { .plugin = plugin, .cells = cells, .cell_count = cell_count, .files = files };
PvbOption options[] = {{ name, value }}; /* such as exterior.tome.fine.gap and 12 */
PvbResult *result;
PvbError *error;
if (pvb_run(&patch, 1, &assets, options, 1, NULL, &result, &error)) {
    const PvbOutput *out = pvb_result_output(result, 0);
    /* install the files that were given to patch.files, write out->cells to the plugin */
    pvb_result_free(result);
} else {
    pvb_error_free(error);
}
```

`pvb_options` lists every option with its default. The build generates the header from the Rust source with cbindgen, so do
not edit it by hand.

[C-API.md](../../docs/C-API.md) describes every function and struct and has a complete example.
