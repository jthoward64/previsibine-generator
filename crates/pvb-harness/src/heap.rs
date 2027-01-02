// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Heap in use and its peak, counted only once [`count`] turns it on (two shared atomics per allocation cost speed), over
//! mimalloc: glibc frees into the arena a block came from, whose lock every thread then waits on.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use libmimalloc_sys::{mi_option_purge_delay, mi_option_set};
use mimalloc::MiMalloc as System;

/// Freed pages are kept: giving them back and faulting them in again costs more than the build's own peak does.
pub fn keep_freed() {
    // SAFETY: may be set at any time
    unsafe { mi_option_set(mi_option_purge_delay, -1) };
}

pub struct Counting;

static ON: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to System unchanged; only the counters are added
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() && ON.load(Relaxed) {
            grew(l.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() && ON.load(Relaxed) {
            grew(l.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        if ON.load(Relaxed) {
            shrank(l.size());
        }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, size) };
        if !q.is_null() && ON.load(Relaxed) {
            shrank(l.size());
            grew(size);
        }
        q
    }
}

fn grew(n: usize) {
    let live = LIVE.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(live, Relaxed);
}

// blocks freed after counting started may have been taken before it
fn shrank(n: usize) {
    let _ = LIVE.try_update(Relaxed, Relaxed, |v| Some(v.saturating_sub(n)));
}

/// Starts counting from here, as if the heap were empty.
pub fn count() {
    LIVE.store(0, Relaxed);
    PEAK.store(0, Relaxed);
    ON.store(true, Relaxed);
}

pub fn counting() -> bool {
    ON.load(Relaxed)
}

/// Bytes in use, and the most in use since the last [`reset_peak`].
pub fn now() -> (usize, usize) {
    (LIVE.load(Relaxed), PEAK.load(Relaxed))
}

pub fn reset_peak() {
    PEAK.store(LIVE.load(Relaxed), Relaxed);
}
