// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::any::{Any, TypeId};
use std::io;
use std::sync::Arc;

use rayon::prelude::*;

/// Why a file did not give what it was read for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unloaded {
    Missing,
    Unreadable(String),
}

impl std::fmt::Display for Unloaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "not found",
            Self::Unreadable(why) => why,
        })
    }
}

impl Unloaded {
    pub fn trouble(&self) -> Trouble {
        match self {
            Self::Missing => Trouble::Missing,
            Self::Unreadable(_) => Trouble::Unreadable,
        }
    }
}

/// What is wrong with a file that a run passes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trouble {
    Missing,
    Unreadable,
    /// A combined mesh whose shared geometry file is not among those read.
    NoGeometry,
}

/// A file a run goes on without.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOver {
    /// Data-relative.
    pub path: String,
    pub why: Trouble,
}

/// What was made of a file, and about how many bytes it takes.
pub type Thing = (Arc<dyn Any + Send + Sync>, usize);

/// The bytes of a file, given back when dropped.
pub type Lent<'a> = Box<dyn AsRef<[u8]> + Send + Sync + 'a>;

/// Takes the files a run makes as they are finished, in no order, from several threads.
pub trait FileSink: Sync {
    /// `path` is data-relative. One given again replaces the first.
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()>;

    /// Takes what the run says of files it took, for [`crate::reuse::Previous::notes`] should it not end: to be put after what was given
    /// before. Never from two threads at once.
    fn note(&self, _bytes: &[u8]) -> io::Result<()> {
        Ok(())
    }

    /// Hears of each file of [`crate::reuse::Previous::output`] that stays as it is, as soon as that is known.
    fn kept(&self, _path: &str) {}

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
        paths.par_iter().map(|p| self.read(p)).collect()
    }

    /// DDS textures, each from at least its first mip no wider than `max_width` down; sources that can skip the larger
    /// mips override this.
    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        let _ = max_width;
        self.read_all(paths)
    }

    /// What `make` makes of each of `paths`, read as textures given a width; sources read from again and again may keep it. Of one type
    /// it makes the same of a file wherever it is asked for. See [`made`].
    fn things(&self, paths: &[String], max_width: Option<u32>, _: TypeId, make: &(dyn Fn(Option<Vec<u8>>) -> Thing + Sync)) -> Vec<Thing> {
        let files = match max_width {
            Some(w) => self.read_textures(paths, w),
            None => self.read_all(paths),
        };
        files.into_par_iter().map(make).collect()
    }
}

/// What `make` makes of each of `paths` of `src`, with its size, or what it made of it before.
pub fn made<T: Any + Send + Sync>(src: &dyn AssetSource, paths: &[String], max_width: Option<u32>, make: impl Fn(Option<Vec<u8>>) -> (T, usize) + Sync) -> Vec<Arc<T>> {
    let make = |b: Option<Vec<u8>>| -> Thing {
        let (thing, size) = make(b);
        (Arc::new(thing), size)
    };
    src.things(paths, max_width, TypeId::of::<T>(), &make).into_iter().map(|(t, _)| t.downcast().expect("kept by its type")).collect()
}
