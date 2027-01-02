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
PvbPatch patch = { .size = sizeof patch, .plugin = plugin, .cells = cells, .cell_count = cell_count, .files = &files };
const PvbPatch *patches[] = { &patch };
PvbSettingValue values[] = {{ pvb_setting(name), { .kind = PVB_VALUE_TEXT, .of = { .text = value } } }};
PvbResult *result;
PvbError *error;
if (pvb_run(patches, 1, &assets, values, 1, NULL, &result, &error)) {
    const PvbOutput *out = pvb_result_output(result, 0);
    /* install the files that were given to patch.files, write out->cells to the plugin */
    pvb_result_free(result);
} else {
    pvb_error_free(error);
}
```

`pvb_settings` lists the settings with their defaults; `name` is such as `exterior.tome.fine.gap` and `value` such as `12`. The build generates the header from the Rust source with cbindgen, so do
not edit it by hand.

[C-API.md](../../docs/C-API.md) describes every function and struct and has a complete example.
