// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! In a process of its own, as threads are set once in one.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use previsibine::at_once;
use pvb::{pvb_error_free, pvb_threads};

extern "C" fn begin(count: *mut c_void) {
    // SAFETY: as the test makes it
    unsafe { count.cast::<AtomicUsize>().as_ref() }.unwrap().fetch_add(1, SeqCst);
}

#[test]
fn threads_are_as_many_as_asked_and_each_begins_with_the_host() {
    static BEGUN: AtomicUsize = AtomicUsize::new(0);
    let ctx = (&raw const BEGUN).cast_mut().cast();
    let mut error = std::ptr::null_mut();
    // SAFETY: what it points to is static, and the error is only freed once
    unsafe {
        assert!(pvb_threads(3, Some(begin), ctx, &mut error) && error.is_null());
        assert!(!pvb_threads(2, None, std::ptr::null_mut(), &mut error) && !error.is_null());
        pvb_error_free(error);
    }
    assert_eq!(rayon::broadcast(|_| ()).len(), 3);
    assert_eq!(BEGUN.load(SeqCst), 3);
    at_once::run(4, 2, || [None], |_| [0], |_| Ok(())).unwrap();
    assert_eq!(BEGUN.load(SeqCst), 5);
}
