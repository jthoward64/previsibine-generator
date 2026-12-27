// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io;

/// The bytes of a file, given back when dropped.
pub type Lent<'a> = Box<dyn AsRef<[u8]> + Send + Sync + 'a>;

/// Takes the files a run makes as they are finished, in no order, from several threads.
pub trait FileSink: Sync {
    /// `path` is data-relative. One given again replaces the first.
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// A file it took, by the path it was given with.
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;

    /// The same without a copy, from sinks that can.
    fn lend(&self, path: &str) -> io::Result<Lent<'_>> {
        Ok(Box::new(self.read(path)?))
    }
}

/// Game files by data-relative path (`meshes\...`), resolved as the game resolves them.
pub trait AssetSource: Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;

    /// The same without a copy, from sources that can: for large files kept for long.
    fn lend(&self, path: &str) -> Option<Lent<'_>> {
        Some(Box::new(self.read(path)?))
    }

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
