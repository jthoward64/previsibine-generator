// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Several jobs side by side, as many as memory allows.

use std::any::Any;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};

/// What a job unwinds with that ran short of memory, to be begun again.
pub struct GaveWay;

/// What `job` makes, or panics with, once it does not give way, None if it does each of `tries` times.
pub fn again<T>(tries: usize, job: impl Fn() -> T) -> Option<std::thread::Result<T>> {
    (0..tries).map(|_| catch_unwind(AssertUnwindSafe(&job))).find(|made| !made.as_ref().is_err_and(|p| p.is::<GaveWay>()))
}

struct State<T, const N: usize> {
    /// Not begun yet, in order.
    left: Vec<usize>,
    /// Those under way, and what they may take between them.
    running: usize,
    taken: [u64; N],
    /// What they may take, less than is free while that has turned out too much.
    room: [u64; N],
    failed: bool,
    done: Vec<Option<Result<io::Result<T>, Box<dyn Any + Send>>>>,
}

/// Wakes all who wait when it goes, on a panic too.
struct Wakes<'a>(&'a Condvar);

impl Drop for Wakes<'_> {
    fn drop(&mut self) {
        self.0.notify_all();
    }
}

/// What `job` makes of each of `0..n`, up to `most` at once as far as each kind of `free` memory, None for one not known, has
/// room for the `need` of all under way, and one whatever it needs. They are begun in order, but for those there is no room for
/// yet: of equal needs, none is passed. Ends in the first error by order among the jobs begun. One that gives way is begun
/// again with less beside it than before, and one that does with none, or panics, is tried again on its own after all others.
pub fn run<T: Send, const N: usize>(n: usize, most: usize, free: impl Fn() -> [Option<u64>; N] + Sync, need: impl Fn(usize) -> [u64; N] + Sync, job: impl Fn(usize) -> io::Result<T> + Sync) -> io::Result<Vec<T>> {
    let free = || free().map(|f| f.unwrap_or(u64::MAX));
    let whole = free();
    let state = Mutex::new(State { left: (0..n).collect(), running: 0, taken: [0; N], room: whole, failed: false, done: (0..n).map(|_| None).collect() });
    let ended = Condvar::new();
    let work = || {
        crate::threads::begun();
        // goes after the lock, which a panic of `free` or `need` poisons
        let _wakes = Wakes(&ended);
        let mut s = state.lock().expect("no job panics with it");
        while !s.left.is_empty() && !s.failed {
            // what is free now still has in it what those under way will grow by, and the sum knows nothing of other programs
            let now = free();
            let room: [u64; N] = std::array::from_fn(|k| s.room[k].saturating_sub(s.taken[k]).min(now[k]));
            let fits = if s.running == 0 { Some(0) } else { s.left.iter().position(|&i| need(i).iter().zip(room).all(|(n, r)| *n <= r)) };
            let Some(at) = fits else {
                s = ended.wait(s).expect("no job panics with it");
                continue;
            };
            let i = s.left.remove(at);
            let need = need(i);
            s.running += 1;
            s.taken.iter_mut().zip(need).for_each(|(t, n)| *t += n);
            drop(s);
            let made = catch_unwind(AssertUnwindSafe(|| job(i)));
            s = state.lock().expect("no job panics with it");
            s.running -= 1;
            s.taken.iter_mut().zip(need).for_each(|(t, n)| *t -= n);
            if s.running > 0 && made.as_ref().is_err_and(|p| p.is::<GaveWay>()) {
                s.room = std::array::from_fn(|k| s.room[k].min(s.taken[k]));
                let at = s.left.partition_point(|&l| l < i);
                s.left.insert(at, i);
            } else {
                // by a little for each that ends well, as what was short may be free again
                if matches!(made, Ok(Ok(_))) {
                    s.room = std::array::from_fn(|k| s.room[k].saturating_add(need[k] / 8).min(whole[k]));
                }
                s.failed |= matches!(made, Ok(Err(_)));
                s.done[i] = Some(made);
            }
            ended.notify_all();
        }
    };
    // on threads of their own, which wait on the pool's: a pool thread that waits would begin another job meanwhile
    std::thread::scope(|s| (0..most.clamp(1, n.max(1))).for_each(|_| drop(s.spawn(work))));
    let done = state.into_inner().expect("no job panics with it").done;
    done.into_iter()
        .enumerate()
        .filter_map(|(i, made)| Some((i, made?)))
        .map(|(i, made)| made.unwrap_or_else(|_| again(3, || job(i)).unwrap_or_else(|| panic!("out of GPU memory")).unwrap_or_else(|p| resume_unwind(p))))
        .collect()
}

/// Does `job` for each of `0..n` on the pool, up to `most` at once.
pub fn few(n: usize, most: usize, job: impl Fn(usize) + Sync) {
    fn next<'a>(s: &rayon::Scope<'a>, from: &'a AtomicUsize, n: usize, job: &'a (impl Fn(usize) + Sync)) {
        // a job each: a thread that waits within one may take another before it goes on
        s.spawn(move |s| {
            let i = from.fetch_add(1, Relaxed);
            if i < n {
                job(i);
                next(s, from, n, job);
            }
        });
    }
    let from = AtomicUsize::new(0);
    rayon::scope(|s| (0..most.min(n)).for_each(|_| next(s, &from, n, &job)));
}

/// Bytes of memory free for this process, None when the system does not say.
pub fn free_memory() -> Option<u64> {
    let mut s = sysinfo::System::new().ok()?;
    s.refresh_memory();
    let free = Some(s.available_memory()).filter(|&b| b > 0)?;
    let own = sysinfo::get_current_pid().ok()?;
    s.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[own]), false);
    let limit = s.process(own).and_then(|p| p.cgroup_limits());
    Some(limit.map_or(free, |l| free.min(l.total_memory.saturating_sub(l.rss))))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Duration;

    use super::*;

    /// The most jobs under way at once, of 20 that need 2 each, with `free` memory.
    fn peak(most: usize, free: Option<u64>) -> usize {
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let made = run(20, most, || [free], |_| [2], |i| {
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
        assert!(peak(8, Some(7)) <= 3);
        assert!(peak(3, None) <= 3);
    }

    #[test]
    fn smaller_jobs_pass_one_without_room() {
        let begun = Mutex::new(Vec::new());
        let job = |i| {
            begun.lock().unwrap().push(i);
            std::thread::sleep(Duration::from_millis(if i == 0 { 50 } else { 5 }));
            Ok(i)
        };
        assert_eq!(run(4, 2, || [Some(10)], |i| [[8, 8, 2, 2][i]], job).unwrap(), [0, 1, 2, 3]);
        assert_eq!(begun.into_inner().unwrap(), [0, 2, 3, 1]);
    }

    #[test]
    fn each_kind_of_memory_has_to_do() {
        let begun = Mutex::new(Vec::new());
        let job = |i| {
            begun.lock().unwrap().push(i);
            std::thread::sleep(Duration::from_millis(if i == 0 { 50 } else { 5 }));
            Ok(i)
        };
        assert_eq!(run(3, 2, || [Some(10), Some(4)], |i| [[1, 3], [1, 2], [2, 1]][i], job).unwrap(), [0, 1, 2]);
        assert_eq!(begun.into_inner().unwrap(), [0, 2, 1]);
    }

    #[test]
    fn errors_end_the_run() {
        let e = run(100, 4, || [None], |_| [0], |i| if i < 3 { Ok(i) } else { Err(io::Error::other(i.to_string())) }).unwrap_err();
        assert_eq!(e.to_string(), "3");
    }

    #[test]
    fn an_error_past_one_not_begun_is_told() {
        let job = |i| {
            std::thread::sleep(Duration::from_millis(if i == 0 { 50 } else { 5 }));
            if i == 2 { Err(io::Error::other("2")) } else { Ok(i) }
        };
        assert_eq!(run(3, 2, || [Some(10)], |i| [[8, 8, 2][i]], job).unwrap_err().to_string(), "2");
    }

    #[test]
    fn one_that_gives_way_is_begun_again() {
        let (now, begun, met) = (AtomicUsize::new(0), Mutex::new(Vec::new()), std::sync::Barrier::new(2));
        let job = |i| {
            now.fetch_add(1, SeqCst);
            // the first two are under way together, once
            let together = i < 2 && {
                let mut begun = begun.lock().unwrap();
                begun.push(i);
                begun.iter().filter(|&&b| b == i).count() == 1
            };
            if together {
                met.wait();
            }
            let beside = now.load(SeqCst) > 1;
            if together {
                met.wait();
            }
            now.fetch_sub(1, SeqCst);
            // with any beside it
            if i == 1 && beside { resume_unwind(Box::new(GaveWay)) }
            Ok(i)
        };
        assert_eq!(run(6, 2, || [None], |_| [8], job).unwrap(), (0..6).collect::<Vec<_>>());
        assert!(begun.into_inner().unwrap().iter().filter(|&&i| i == 1).count() > 1);
    }

    #[test]
    fn one_that_gives_way_alone_is_left_for_last() {
        let begun = Mutex::new(Vec::new());
        let job = |i| {
            let mut b = begun.lock().unwrap();
            b.push(i);
            if i == 0 && b.len() < 4 { drop(b); resume_unwind(Box::new(GaveWay)) }
            Ok(i)
        };
        assert_eq!(run(3, 1, || [None], |_| [8], job).unwrap(), [0, 1, 2]);
        assert_eq!(begun.into_inner().unwrap(), [0, 1, 2, 0]);
        let p = catch_unwind(|| run(1, 1, || [None], |_| [8], |_| -> io::Result<()> { resume_unwind(Box::new(GaveWay)) })).unwrap_err();
        assert_eq!(p.downcast_ref(), Some(&"out of GPU memory"));
    }

    #[test]
    fn a_panic_is_tried_again_alone() {
        let tries = AtomicUsize::new(0);
        let job = |i| {
            assert!(i != 2 || tries.fetch_add(1, SeqCst) > 0, "first try");
            Ok(i)
        };
        assert_eq!(run(5, 2, || [None], |_| [0], job).unwrap(), [0, 1, 2, 3, 4]);
        let p = catch_unwind(|| run(2, 2, || [None], |_| [0], |_| -> io::Result<()> { panic!("always") })).unwrap_err();
        assert_eq!(p.downcast_ref(), Some(&"always"));
    }

    #[test]
    fn a_panic_of_free_leaves_none_waiting() {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let asked = AtomicUsize::new(0);
            // once for the whole, once by each of three, then by the one that waits and the one whose job has ended: the other sleeps
            let free = || {
                assert!(asked.fetch_add(1, SeqCst) != 5, "free");
                [Some(10)]
            };
            let job = |i| {
                std::thread::sleep(Duration::from_millis(if i == 1 { 50 } else { 200 }));
                Ok(i)
            };
            let made = catch_unwind(AssertUnwindSafe(|| run(3, 3, free, |i| [[8, 1, 8][i]], job)));
            tell.send(made.is_err()).unwrap();
        });
        assert_eq!(told.recv_timeout(Duration::from_secs(20)), Ok(true));
    }

    #[test]
    fn few_do_each_once() {
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let done: Vec<AtomicUsize> = (0..50).map(|_| AtomicUsize::new(0)).collect();
        few(50, 3, |i| {
            peak.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
            // waits, for others to be taken meanwhile
            rayon::join(|| std::thread::sleep(Duration::from_millis(1)), || std::thread::sleep(Duration::from_millis(1)));
            now.fetch_sub(1, SeqCst);
            done[i].fetch_add(1, SeqCst);
        });
        assert!(done.iter().all(|d| d.load(SeqCst) == 1) && peak.into_inner() <= 3);
        few(0, 3, |_| unreachable!());
    }

    #[test]
    fn nothing_makes_nothing() {
        assert!(run(0, 4, || [None], |_| [0], |_| Ok(())).unwrap().is_empty());
    }
}
