// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU samples of the whole run when `PVB_PROFILE` names a flamegraph SVG to write; the busiest functions go to stderr.

use std::collections::HashMap;

pub struct Profile(Option<(pprof::ProfilerGuard<'static>, String)>);

pub fn start() -> Profile {
    Profile(std::env::var("PVB_PROFILE").ok().and_then(|svg| {
        // samples in these are dropped: unwinding from inside them may crash. PVB_PROFILE_ALL=1 takes them and that risk
        let skip: &[&str] = if std::env::var_os("PVB_PROFILE_ALL").is_some() { &[] } else { &["libc", "libgcc", "pthread", "vdso"] };
        let guard = pprof::ProfilerGuardBuilder::default()
            .frequency(997)
            .blocklist(skip)
            .build()
            .map_err(|e| eprintln!("PVB_PROFILE: {e}"))
            .ok()?;
        Some((guard, svg))
    }))
}

impl Profile {
    pub fn finish(self) {
        let Some((guard, svg)) = self.0 else { return };
        let report = match guard.report().build() {
            Ok(r) => r,
            Err(e) => return eprintln!("PVB_PROFILE: {e}"),
        };
        if let Err(e) = std::fs::File::create(&svg).map_err(|e| e.to_string()).and_then(|f| report.flamegraph(f).map_err(|e| e.to_string())) {
            eprintln!("{svg}: {e}");
        }
        let total: isize = report.data.values().sum();
        let (mut own, mut within): (HashMap<String, isize>, HashMap<String, isize>) = Default::default();
        for (frames, &n) in &report.data {
            // inlined frames carry short names, so the source file tells whose they are
            let names: Vec<String> = frames
                .frames
                .iter()
                .flatten()
                .map(|s| match s.filename.as_deref().and_then(|f| f.to_str()) {
                    Some(f) => format!("{}:{}", f.rsplit_once("/src/").map_or(f, |(c, r)| if c.ends_with("previsibine") { r } else { f }), s.name()),
                    None => s.name(),
                })
                .collect();
            let lines: Vec<Option<u32>> = frames.frames.iter().flatten().map(|s| s.lineno).collect();
            let ours = |i: usize| !names[i].starts_with('/') && names[i].contains(".rs:");
            let at = |i: usize| lines[i].map_or(String::new(), |l| format!(" line {l}"));
            if let Some(leaf) = names.first() {
                // a leaf outside previsibine is named with its nearest caller inside
                let caller = (!ours(0)).then(|| (1..names.len()).find(|&i| ours(i))).flatten();
                let from = caller.map_or(String::new(), |i| format!(" from {}{}", names[i], at(i)));
                *own.entry(format!("{leaf}{}{from}", at(0))).or_default() += n;
            }
            let mut seen: Vec<&String> = names.iter().filter(|s| !s.starts_with('/') && s.contains(".rs:")).collect();
            seen.sort_unstable();
            seen.dedup();
            for s in seen {
                *within.entry(s.clone()).or_default() += n;
            }
        }
        let top = |m: HashMap<String, isize>, title: &str| {
            let mut v: Vec<_> = m.into_iter().collect();
            v.sort_unstable_by_key(|(_, n)| -n);
            eprintln!("{title}");
            for (s, n) in v.into_iter().take(30) {
                eprintln!("{:6.2}%  {s}", 100.0 * n as f64 / total as f64);
            }
        };
        eprintln!("{total} samples at 997 Hz, flamegraph {svg}");
        top(own, "self:");
        top(within, "inclusive, previsibine:");
    }
}
