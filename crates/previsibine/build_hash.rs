// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

// included by the build scripts of this crate and of the C interface

/// A hash of every file at or below `roots`, which has the build script run again when one changes.
fn build_hash(roots: &[&str]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    for root in roots {
        println!("cargo::rerun-if-changed={root}");
        for file in files(std::path::Path::new(root)) {
            file.hash(&mut hash);
            std::fs::read(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display())).hash(&mut hash);
        }
    }
    hash.finish()
}

/// Every file at or below `path`, in a stable order.
fn files(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    if !path.is_dir() {
        return vec![path.to_owned()];
    }
    let mut inside: Vec<std::path::PathBuf> = std::fs::read_dir(path).expect("a readable folder").map(|e| e.expect("a readable entry").path()).collect();
    inside.sort();
    inside.iter().flat_map(|p| files(p)).collect()
}
