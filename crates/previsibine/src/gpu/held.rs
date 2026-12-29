// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Who waits for GPU memory. Tomes that each hold some while they wait for more could wait for each other without end, so when
//! none goes on the last one begun gives way: it unwinds with [`GaveWay`], and all it holds is free. So does one without others, for
//! those yet to begin that need less.

use std::collections::BTreeMap;
use std::panic::resume_unwind;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::at_once::GaveWay;

/// Between two tries.
const ROUND: Duration = Duration::from_millis(50);
/// Rounds without a scene dropped before a tome gives way: with every tome waiting, and with some at work, which may be to end
/// soon or need a thread that one waits on.
const ALL_WAIT: usize = 20;
const SOME_WAIT: usize = 200;
/// Rounds before work that is no tome's gives up: with no scene alive, and with none dropped. A tome without others waits no longer.
const NONE_HELD: usize = 100;
const STUCK: usize = 1200;

#[derive(Default)]
struct State {
    /// Scenes and resident sights alive.
    live: usize,
    /// How many of them, and of tomes, have ended.
    gone: u64,
    begun: u64,
    /// Times one gave way without others: the next waits longer, as its own threads may have been at work.
    alone: u32,
    /// Those under way, in the order they were begun.
    tomes: BTreeMap<u64, Tome>,
}

#[derive(Default)]
struct Tome {
    /// Its threads that wait.
    waiting: usize,
    gives_way: bool,
}

#[derive(Default)]
struct Held {
    state: Mutex<State>,
    freed: Condvar,
}

impl Held {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a tome, or work that is no tome's, has to do with the GPU's memory. A tome ends when dropped.
#[derive(Default)]
pub(super) struct Share {
    held: Arc<Held>,
    tome: Option<u64>,
}

/// A claim on GPU memory, given back when dropped.
pub(super) struct Hold(Arc<Held>);

impl Drop for Hold {
    fn drop(&mut self) {
        let mut s = self.0.state();
        s.live -= 1;
        s.gone += 1;
        self.0.freed.notify_all();
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        let Some(tome) = self.tome else { return };
        let mut s = self.held.state();
        s.tomes.remove(&tome);
        s.gone += 1;
        self.held.freed.notify_all();
    }
}

impl Share {
    /// That of a tome begun now.
    pub fn tome(&self) -> Self {
        let mut s = self.held.state();
        s.begun += 1;
        let tome = s.begun;
        s.tomes.insert(tome, Tome::default());
        Self { held: self.held.clone(), tome: Some(tome) }
    }

    pub fn hold(&self) -> Hold {
        self.held.state().live += 1;
        Hold(self.held.clone())
    }

    /// What `attempt` makes once there is room for it; `poll` lets go of what was dropped.
    pub fn wait<T>(&self, attempt: impl Fn() -> Option<T>, poll: impl Fn()) -> T {
        if let Some(made) = attempt() {
            return made;
        }
        // retries one at a time, so they do not crowd each other out
        let mut s = self.held.state();
        self.waits(&mut s, true);
        let (mut idle, mut still) = (0, 0);
        loop {
            if self.tome.is_some_and(|t| s.tomes[&t].gives_way) {
                self.waits(&mut s, false);
                drop(s);
                resume_unwind(Box::new(GaveWay));
            }
            if let Some(made) = attempt() {
                self.waits(&mut s, false);
                return made;
            }
            poll();
            let gone = s.gone;
            let (next, wait) = self.held.freed.wait_timeout_while(s, ROUND, |s| s.gone == gone).unwrap_or_else(PoisonError::into_inner);
            s = next;
            still = if wait.timed_out() { still + 1 } else { 0 };
            idle = if wait.timed_out() && s.live == 0 { idle + 1 } else { 0 };
            if let Some(tome) = self.tome {
                let alone = s.tomes.len() == 1;
                let last = s.tomes.iter().rev().find(|(_, t)| t.waiting > 0 && !t.gives_way).map(|(&t, _)| t);
                let enough = if alone {
                    (SOME_WAIT << s.alone).min(STUCK)
                } else if s.tomes.values().all(|t| t.waiting > 0) {
                    ALL_WAIT
                } else {
                    SOME_WAIT
                };
                if last == Some(tome) && still >= enough {
                    s.alone = (s.alone + u32::from(alone)).min(3);
                    s.tomes.get_mut(&tome).expect("under way").gives_way = true;
                }
            } else if idle >= NONE_HELD || still >= STUCK {
                drop(s);
                panic!("out of GPU memory");
            }
        }
    }

    fn waits(&self, s: &mut State, on: bool) {
        if let Some(t) = self.tome.and_then(|t| s.tomes.get_mut(&t)) {
            t.waiting = if on { t.waiting + 1 } else { t.waiting - 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Instant;

    use super::*;

    /// Some of a memory that only tells whether there is room.
    struct Part<'a>(&'a AtomicUsize, usize);

    impl Drop for Part<'_> {
        fn drop(&mut self) {
            self.0.fetch_add(self.1, SeqCst);
        }
    }

    fn take(free: &AtomicUsize, n: usize) -> Option<Part<'_>> {
        free.try_update(SeqCst, SeqCst, |f| f.checked_sub(n)).ok().map(|_| Part(free, n))
    }

    #[test]
    fn tomes_that_wait_for_each_other_all_get_done() {
        let (free, all, tries) = (AtomicUsize::new(10), Share::default(), AtomicUsize::new(0));
        let begun = Instant::now();
        let made = crate::at_once::run(8, 8, || [None], |_| [6], |i| {
            tries.fetch_add(1, SeqCst);
            let own = all.tome();
            let first = (own.wait(|| take(&free, 3), || ()), own.hold());
            // the others have theirs by then
            std::thread::sleep(Duration::from_millis(100));
            let second = own.wait(|| take(&free, 3), || ());
            drop((first, second));
            Ok(i)
        });
        assert_eq!(made.unwrap(), (0..8).collect::<Vec<_>>());
        assert!(tries.into_inner() > 8, "none waited for another");
        assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", begun.elapsed());
        assert_eq!(free.into_inner(), 10);
        let s = all.held.state();
        assert_eq!((s.live, s.tomes.len()), (0, 0));
    }

    #[test]
    fn every_thread_of_a_tome_gives_way() {
        let (free, all) = (AtomicUsize::new(4), Share::default());
        let old = all.tome();
        let olds = old.wait(|| take(&free, 2), || ());
        std::thread::scope(|scope| {
            let new = scope.spawn(|| {
                let own = all.tome();
                let _some = own.wait(|| take(&free, 2), || ());
                std::thread::scope(|s| [(); 2].map(|()| s.spawn(|| drop(own.wait(|| take(&free, 1), || ())))).map(|t| t.join().unwrap_err().is::<GaveWay>()))
            });
            std::thread::sleep(Duration::from_millis(100));
            drop(old.wait(|| take(&free, 1), || ()));
            assert_eq!(new.join().unwrap(), [true; 2]);
        });
        drop(olds);
        assert_eq!(free.into_inner(), 4);
    }
}
