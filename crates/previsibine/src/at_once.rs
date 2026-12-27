// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Several jobs side by side, as many as memory allows.

use std::any::Any;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Condvar, Mutex};

/// Free memory a job is begun with, for itself and for each under way, which may still grow.
const ROOM: u64 = 2 << 30;

struct State<T> {
    next: usize,
    running: usize,
    failed: bool,
    done: Vec<Option<Result<io::Result<T>, Box<dyn Any + Send>>>>,
}

/// What `job` makes of each of `0..n`, in order, up to `most` at once and one at a time while `free` memory is short.
/// Ends in the first error by order among the jobs begun. One that panics is tried again on its own.
pub fn run<T: Send>(n: usize, most: usize, free: impl Fn() -> Option<u64> + Sync, job: impl Fn(usize) -> io::Result<T> + Sync) -> io::Result<Vec<T>> {
    let state = Mutex::new(State { next: 0, running: 0, failed: false, done: (0..n).map(|_| None).collect() });
    let ended = Condvar::new();
    let work = || {
        let mut s = state.lock().expect("no job panics with it");
        while s.next < n && !s.failed {
            if s.running > 0 && free().is_some_and(|f| f < ROOM * (s.running as u64 + 1)) {
                s = ended.wait(s).expect("no job panics with it");
                continue;
            }
            let i = s.next;
            s.next += 1;
            s.running += 1;
            drop(s);
            let made = catch_unwind(AssertUnwindSafe(|| job(i)));
            s = state.lock().expect("no job panics with it");
            s.running -= 1;
            s.failed |= matches!(made, Ok(Err(_)));
            s.done[i] = Some(made);
            ended.notify_all();
        }
    };
    // on threads of their own, which wait on the pool's: a pool thread that waits would begin another job meanwhile
    std::thread::scope(|s| (0..most.clamp(1, n.max(1))).for_each(|_| drop(s.spawn(work))));
    let done = state.into_inner().expect("no job panics with it").done;
    done.into_iter()
        .enumerate()
        .map_while(|(i, made)| Some((i, made?)))
        .map(|(i, made)| made.unwrap_or_else(|_| catch_unwind(AssertUnwindSafe(|| job(i))).unwrap_or_else(|p| resume_unwind(p))))
        .collect()
}

/// Bytes of memory free for use, None when the system does not say.
pub fn free_memory() -> Option<u64> {
    let mut s = sysinfo::System::new().ok()?;
    s.refresh_memory();
    Some(s.available_memory()).filter(|&b| b > 0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    use super::*;

    /// The most jobs under way at once, of 20 with `free` memory.
    fn peak(most: usize, free: Option<u64>) -> usize {
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let made = run(20, most, || free, |i| {
            peak.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
            std::thread::sleep(Duration::from_millis(5));
            now.fetch_sub(1, SeqCst);
            Ok(i)
        });
        assert_eq!(made.unwrap(), (0..20).collect::<Vec<_>>());
        peak.into_inner()
    }

    #[test]
    fn jobs_keep_to_memory() {
        assert_eq!(peak(4, Some(0)), 1);
        assert!(peak(8, Some(3 * ROOM)) <= 3);
        assert!(peak(3, None) <= 3);
    }

    #[test]
    fn errors_end_the_run() {
        let e = run(100, 4, || None, |i| if i < 3 { Ok(i) } else { Err(io::Error::other(i.to_string())) }).unwrap_err();
        assert_eq!(e.to_string(), "3");
    }

    #[test]
    fn a_panic_is_tried_again_alone() {
        let tries = AtomicUsize::new(0);
        let job = |i| {
            assert!(i != 2 || tries.fetch_add(1, SeqCst) > 0, "first try");
            Ok(i)
        };
        assert_eq!(run(5, 2, || None, job).unwrap(), [0, 1, 2, 3, 4]);
        let p = catch_unwind(|| run(2, 2, || None, |_| -> io::Result<()> { panic!("always") })).unwrap_err();
        assert_eq!(p.downcast_ref(), Some(&"always"));
    }

    #[test]
    fn nothing_makes_nothing() {
        assert!(run(0, 4, || None, |_| Ok(())).unwrap().is_empty());
    }
}
