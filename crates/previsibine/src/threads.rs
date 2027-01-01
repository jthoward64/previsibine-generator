// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The threads of this process that the work is done on.

use std::io;
use std::sync::{Arc, OnceLock};

type Begin = Arc<dyn Fn() + Send + Sync>;

static BEGIN: OnceLock<Begin> = OnceLock::new();

/// Has the pool be of `count` threads, 0 for as many as the processor has, and each thread that does work call `begin` first. Only
/// once in a process, and before any work.
pub fn set(count: usize, begin: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    let begin: Begin = Arc::new(begin);
    let of_pool = begin.clone();
    rayon::ThreadPoolBuilder::new().num_threads(count).start_handler(move |_| of_pool()).build_global().map_err(io::Error::other)?;
    BEGIN.get_or_init(|| begin);
    Ok(())
}

/// The first thing a thread outside the pool does.
pub(crate) fn begun() {
    if let Some(begin) = BEGIN.get() {
        begin();
    }
}
