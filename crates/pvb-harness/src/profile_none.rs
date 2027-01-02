// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! In place of the CPU profiler, which is only on Unix.

pub struct Profile;

pub fn start() -> Profile {
    if std::env::var_os("PVB_PROFILE").is_some() {
        eprintln!("PVB_PROFILE: only on Unix");
    }
    Profile
}

impl Profile {
    pub fn finish(self) {}
}
