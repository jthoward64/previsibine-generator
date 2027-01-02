// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The GPUs there are, as the interface shows them.

use std::panic::catch_unwind;
use std::sync::OnceLock;

use previsibine::gpu::Gpu;

use crate::output::str_of;
use crate::types::*;

struct List(Vec<*const PvbGpu>);

// SAFETY: the vector does not change once made, and what it points at is never freed
unsafe impl Send for List {}
// SAFETY: as above
unsafe impl Sync for List {}

pub(crate) fn all() -> &'static [*const PvbGpu] {
    static ALL: OnceLock<List> = OnceLock::new();
    let list = ALL.get_or_init(|| {
        // a driver that panics is one without a GPU
        let found = catch_unwind(Gpu::adapters).unwrap_or_default();
        List(found.into_iter().map(|a| std::ptr::from_ref(Box::leak(Box::new(PvbGpu { name: str_of(a.name.leak()), memory: a.memory, ray_queries: a.ray_queries })))).collect())
    });
    &list.0
}
