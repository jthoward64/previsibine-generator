// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's callbacks, as the library's own traits.

use std::io;

use previsibine::asset::{AssetSource, FileSink, Lent, Trouble};
use previsibine::failure::Failure;
use previsibine::job::Stage;

use crate::input::slice;
use crate::output::str_of;
use crate::types::*;

/// The host's files through its callbacks.
pub(crate) struct Host<'a>(pub(crate) &'a PvbAssets);

// SAFETY: PvbAssets requires its functions to be callable from many threads at once
unsafe impl Sync for Host<'_> {}

impl<'a> Host<'a> {
    pub(crate) fn file(&self, path: &str) -> Option<HostFile<'a>> {
        let mut out = PvbBytes { ptr: std::ptr::null(), len: 0, handle: std::ptr::null_mut() };
        (self.0.read)(self.0.ctx, str_of(path), &raw mut out).then(|| HostFile(self.0, out))
    }
}

impl AssetSource for Host<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        Some(self.file(path)?.as_ref().to_vec())
    }

    fn lend(&self, path: &str) -> Option<Lent<'_>> {
        Some(Box::new(self.file(path)?))
    }
}

/// A file of the host until it is dropped.
pub(crate) struct HostFile<'a>(&'a PvbAssets, PvbBytes);

// SAFETY: the bytes do not change until release, and PvbAssets requires its functions to be callable from any thread
unsafe impl Send for HostFile<'_> {}
// SAFETY: as above
unsafe impl Sync for HostFile<'_> {}

impl AsRef<[u8]> for HostFile<'_> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the host lends `len` bytes at `ptr` until release
        unsafe { slice(self.1.ptr, self.1.len) }
    }
}

impl Drop for HostFile<'_> {
    fn drop(&mut self) {
        (self.0.release)(self.0.ctx, self.1);
    }
}

/// What the host is asked through its callback.
pub(crate) struct Asked<'a>(pub(crate) &'a PvbHost);

// SAFETY: PvbHost requires its functions to be callable from many threads at once
unsafe impl Sync for Asked<'_> {}

impl Asked<'_> {
    pub(crate) fn go_on(&self) -> bool {
        self.0.go_on.is_none_or(|go_on| go_on(self.0.ctx))
    }

    pub(crate) fn later(&self, patch: usize, cell: u32) -> bool {
        self.0.later.is_some_and(|later| later(self.0.ctx, patch, cell))
    }

    pub(crate) fn progress(&self, stage: Stage, done: usize, total: usize) {
        let stage = match stage {
            Stage::Cells => PVB_STAGE_CELLS,
            Stage::Tomes => PVB_STAGE_TOMES,
        };
        if let Some(progress) = self.0.progress {
            progress(self.0.ctx, stage, done, total);
        }
    }

    pub(crate) fn warn_file(&self, why: Trouble, path: &str) {
        if let Some(warn) = self.0.warn_file {
            warn(self.0.ctx, code(why), str_of(path));
        }
    }

    pub(crate) fn warn_cell(&self, why: Trouble, patch: usize, cell: u32, path: &str) {
        if let Some(warn) = self.0.warn_cell {
            warn(self.0.ctx, code(why), patch, cell, str_of(path));
        }
    }
}

fn code(why: Trouble) -> u32 {
    match why {
        Trouble::Missing => PVB_WARNING_MISSING,
        Trouble::Unreadable => PVB_WARNING_UNREADABLE,
        Trouble::NoGeometry => PVB_WARNING_NO_GEOMETRY,
    }
}

/// The host's callback for finished files.
pub(crate) struct Taker<'a>(pub(crate) &'a PvbSink);

// SAFETY: PvbSink requires its function to be callable from many threads at once
unsafe impl Sync for Taker<'_> {}

impl FileSink for Taker<'_> {
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let file = PvbFile { path: str_of(path), data: bytes.as_ptr(), len: bytes.len() };
        (self.0.write)(self.0.ctx, file).then_some(()).ok_or_else(|| Failure::NotTaken.error(format!("{path} was not taken")))
    }

    fn note(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.note.is_none_or(|note| note(self.0.ctx, bytes.as_ptr(), bytes.len())).then_some(()).ok_or_else(|| Failure::NotTaken.error("a note was not taken"))
    }

    fn kept(&self, path: &str) {
        if let Some(kept) = self.0.kept {
            kept(self.0.ctx, str_of(path));
        }
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        Ok(self.lend(path)?.as_ref().as_ref().to_vec())
    }

    fn lend(&self, path: &str) -> io::Result<Lent<'_>> {
        let file = Host(&self.0.written).file(path).ok_or_else(|| io::Error::other(format!("{path} was taken and cannot be read")))?;
        Ok(Box::new(file))
    }
}
