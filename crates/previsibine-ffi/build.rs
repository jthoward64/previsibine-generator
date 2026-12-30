// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

/// FNV-1a of a header without its comments and spaces.
fn fingerprint(header: &str) -> u32 {
    let code = header.split("/*").map(|part| part.split_once("*/").map_or(part, |(_, code)| code));
    code.flat_map(str::bytes).filter(|b| !b.is_ascii_whitespace()).fold(0x811C_9DC5, |hash, b| (hash ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

fn main() {
    let dir = env!("CARGO_MANIFEST_DIR");
    let config = cbindgen::Config::from_file(format!("{dir}/cbindgen.toml")).expect("reading cbindgen.toml");
    cbindgen::Builder::new()
        .with_crate(dir)
        .with_config(config)
        .generate()
        .expect("generating the C header")
        .write_to_file(format!("{dir}/include/pvb.h"));
    let header = std::fs::read_to_string(format!("{dir}/include/pvb.h")).expect("reading the C header");
    println!("cargo::rustc-env=PVB_INTERFACE={}", fingerprint(&header));
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=cbindgen.toml");
}
