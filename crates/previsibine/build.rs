// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sets `PVB_BUILD`, which differs between builds of different source or dependencies.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let mut hash = DefaultHasher::new();
    for root in ["src", "../uvd/src", "Cargo.toml", "../uvd/Cargo.toml", "../../Cargo.lock"] {
        println!("cargo::rerun-if-changed={root}");
        for file in files(Path::new(root)) {
            file.hash(&mut hash);
            std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display())).hash(&mut hash);
        }
    }
    println!("cargo::rustc-env=PVB_BUILD={:016x}", hash.finish());
}

/// Every file at or below `path`, in a stable order.
fn files(path: &Path) -> Vec<PathBuf> {
    if !path.is_dir() {
        return vec![path.to_owned()];
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(path).expect("a readable folder").map(|e| e.expect("a readable entry").path()).collect();
    inside.sort();
    inside.iter().flat_map(|p| files(p)).collect()
}
