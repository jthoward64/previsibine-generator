// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sets `PVB_BUILD`, which differs between builds of different source or dependencies.

include!("build_hash.rs");

fn main() {
    println!("cargo::rustc-env=PVB_BUILD={:016x}", build_hash(&["src", "../uvd/src", "Cargo.toml", "../uvd/Cargo.toml", "../../Cargo.lock"]));
}
