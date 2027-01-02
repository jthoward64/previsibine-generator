// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Generates `include/pvb.h` and sets `PVB_FFI_BUILD`, which differs between builds of different source of this crate.

include!("../previsibine/build_hash.rs");

fn main() {
    let dir = env!("CARGO_MANIFEST_DIR");
    println!("cargo::rustc-env=PVB_FFI_BUILD={:016x}", build_hash(&["src", "build.rs", "cbindgen.toml", "Cargo.toml"]));
    let config = cbindgen::Config::from_file(format!("{dir}/cbindgen.toml")).expect("reading cbindgen.toml");
    cbindgen::Builder::new().with_crate(dir).with_config(config).generate().expect("generating the C header").write_to_file(format!("{dir}/include/pvb.h"));
    // the C++ of dependencies would be exported besides the interface
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo::rustc-cdylib-link-arg=-Wl,--exclude-libs,ALL");
    }
}
