<!--
SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
SPDX-License-Identifier: GPL-3.0-or-later
-->

# previsibine-ffi

The C interface of the generator, a shared library named `pvb` with the header `include/pvb.h`.

    cargo build --release -p previsibine-ffi
    cc -I crates/previsibine-ffi/include host.c -L target/release -lpvb -o host

The host passes game cells and two callbacks that read game files, and gets files and record data back:

```c
PvbResult *result;
PvbError *error;
if (pvb_run(plugin, cells, cell_count, &assets, &result, &error)) {
    const PvbOutput *out = pvb_result_output(result);
    /* install out->files, write out->cells to the plugin */
    pvb_result_free(result);
} else {
    pvb_error_free(error);
}
```

The build writes the header from the Rust source with cbindgen; it is not edited by hand.

[C-API.md](../../docs/C-API.md) describes every function and struct and has a complete example.
