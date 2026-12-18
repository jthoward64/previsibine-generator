// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;

const EXAMPLES: usize = 5;

/// Named pass/fail counts over a run, with a few failing files per check.
#[derive(Default)]
pub struct Stats {
    checks: BTreeMap<&'static str, (u64, u64, Vec<String>)>,
}

impl Stats {
    pub fn check(&mut self, name: &'static str, ok: bool, file: &str) -> bool {
        let e = self.checks.entry(name).or_default();
        if ok {
            e.0 += 1;
        } else {
            e.1 += 1;
            if e.2.len() < EXAMPLES && e.2.last().is_none_or(|f| f != file) {
                e.2.push(file.to_owned());
            }
        }
        ok
    }

    pub fn print(&self) {
        for (name, (pass, fail, ex)) in &self.checks {
            eprintln!("{name}: {pass} of {}", pass + fail);
            for f in ex {
                eprintln!("    {f}");
            }
        }
    }
}
