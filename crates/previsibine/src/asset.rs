// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

/// Game files by data-relative path (`meshes\...`), resolved as the game resolves them.
pub trait AssetSource: Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    /// Several files at once, in order; sources that can resolve a batch faster than one path at a time override this.
    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        use rayon::prelude::*;
        paths.par_iter().map(|p| self.read(p)).collect()
    }
}
