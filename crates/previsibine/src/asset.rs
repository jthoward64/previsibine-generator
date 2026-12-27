// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io;

/// Takes the files a run makes as they are finished, in no order, from several threads.
pub trait FileSink: Sync {
    /// `path` is data-relative. One given again replaces the first.
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// A file it took, by the path it was given with.
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
}

/// Game files by data-relative path (`meshes\...`), resolved as the game resolves them.
pub trait AssetSource: Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    /// Several files at once, in order; sources that can resolve a batch faster than one path at a time override this.
    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        use rayon::prelude::*;
        paths.par_iter().map(|p| self.read(p)).collect()
    }

    /// DDS textures, each from at least its first mip no wider than `max_width` down; sources that can skip the larger
    /// mips override this.
    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        let _ = max_width;
        self.read_all(paths)
    }
}
