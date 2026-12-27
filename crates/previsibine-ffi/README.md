<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine-ffi

The C interface of the generator, a shared library named `pvb` with the header `include/pvb.h`.

    cargo build --release -p previsibine-ffi
    cc -I crates/previsibine-ffi/include host.c -L target/release -lpvb -o host

The host passes game cells, two callbacks that read game files and one that takes the files made, and gets record data back:

```c
PvbResult *result;
PvbError *error;
PvbOption options[] = {{ name, value }}; /* such as exterior.tome.fine.gap and 12 */
if (pvb_run(plugin, cells, cell_count, &assets, &files, options, 1, NULL, &result, &error)) {
    const PvbOutput *out = pvb_result_output(result);
    /* install what files was given, write out->cells to the plugin */
    pvb_result_free(result);
} else {
    pvb_error_free(error);
}
```

`pvb_options` lists every option with its default. The build writes the header from the Rust source with cbindgen; it is not edited by hand.

[C-API.md](../../docs/C-API.md) describes every function and struct and has a complete example.
