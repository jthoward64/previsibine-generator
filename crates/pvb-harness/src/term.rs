// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A run ended by SIGTERM (a runner's time limit, a stopped unit) says so, with its wall and CPU time, and exits 143.

/// Call before any other thread starts: threads inherit the mask that leaves the signal to the one waiting here.
pub fn watch() {
    let t0 = std::time::Instant::now();
    // SAFETY: a zeroed sigset_t is valid to pass to sigemptyset, and the calls only touch it and this thread's mask
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut sig = 0;
        // SAFETY: `set` and `sig` outlive the call
        if unsafe { libc::sigwait(&set, &mut sig) } != 0 {
            return;
        }
        eprintln!("{}", message(t0.elapsed().as_secs_f64(), cpu_seconds()));
        // not `exit`: its destructors would run under the threads still at work
        // SAFETY: ends the process at once
        unsafe { libc::_exit(143) }
    });
}

fn message(wall: f64, cpu: f64) -> String {
    // stopped (SIGSTOP) or starved for most of its life: wall far over what the CPU time of even one thread explains
    let idle = if wall > 10.0 && cpu < wall / 4.0 { ", idle or stopped most of that time" } else { "" };
    format!("pvb-harness: terminated by SIGTERM after {wall:.1} s (CPU {cpu:.1} s{idle}); what it was writing is not complete")
}

fn cpu_seconds() -> f64 {
    // SAFETY: a zeroed timespec is valid and clock_gettime only writes it
    let t = unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t);
        t
    };
    t.tv_sec as f64 + t.tv_nsec as f64 * 1e-9
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_frozen_run_is_named() {
        assert!(super::message(1800.1, 2.6).contains("stopped"));
        assert!(!super::message(1800.1, 3000.0).contains("stopped"));
        assert!(!super::message(2.0, 0.1).contains("stopped"));
    }
}
