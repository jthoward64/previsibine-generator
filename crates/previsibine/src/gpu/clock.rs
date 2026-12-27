// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long the GPU is at each shader.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use super::Gpu;

pub(super) const FEATURES: wgpu::Features = wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS).union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

/// Two timestamps for each dispatch, once all before it are done and once it is.
#[derive(Default)]
pub(super) struct Clock(Mutex<(Vec<wgpu::QuerySet>, Vec<&'static str>)>);

impl Clock {
    fn next(&self, device: &wgpu::Device, name: &'static str) -> (wgpu::QuerySet, u32) {
        let (sets, names) = &mut *self.0.lock().expect("clock");
        let at = 2 * names.len() as u32;
        if at % wgpu::QUERY_SET_MAX_QUERIES == 0 {
            sets.push(device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: wgpu::QUERY_SET_MAX_QUERIES }));
        }
        names.push(name);
        (sets[sets.len() - 1].clone(), at % wgpu::QUERY_SET_MAX_QUERIES)
    }
}

impl Gpu {
    /// Has `run` record a dispatch of `pipeline` in `pass`.
    pub(super) fn timed(&self, pass: &mut wgpu::ComputePass, pipeline: &wgpu::ComputePipeline, run: impl FnOnce(&mut wgpu::ComputePass)) {
        let Some(clock) = &self.clock else { return run(pass) };
        let (set, at) = clock.next(&self.device, self.name_of(pipeline));
        pass.write_timestamp(&set, at);
        run(pass);
        pass.write_timestamp(&set, at + 1);
    }

    /// [`Self::timed`] for what is recorded outside passes.
    pub(super) fn timed_as(&self, enc: &mut wgpu::CommandEncoder, name: &'static str, run: impl FnOnce(&mut wgpu::CommandEncoder)) {
        let Some(clock) = &self.clock else { return run(enc) };
        let (set, at) = clock.next(&self.device, name);
        enc.write_timestamp(&set, at);
        run(enc);
        enc.write_timestamp(&set, at + 1);
    }

    /// Per shader its dispatches, all their time and the longest, by time; empty but for a [`Self::with_clock`]. Everything recorded must be submitted.
    pub fn times(&self) -> Vec<(&'static str, usize, Duration, Duration)> {
        let Some(clock) = &self.clock else { return Vec::new() };
        let (sets, names) = &*clock.0.lock().expect("clock");
        let mut by: BTreeMap<&str, (usize, Duration, Duration)> = BTreeMap::new();
        for (set, names) in sets.iter().zip(names.chunks(wgpu::QUERY_SET_MAX_QUERIES as usize / 2)) {
            let n = 2 * names.len();
            let to = self.buffer(8 * n, wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC);
            let mut enc = self.device.create_command_encoder(&Default::default());
            enc.resolve_query_set(set, 0..n as u32, &to, 0);
            self.queue.submit([enc.finish()]);
            for (&name, t) in names.iter().zip(self.read::<u64>(&to, n).chunks(2)) {
                let took = Duration::from_nanos((t[1].saturating_sub(t[0]) as f64 * f64::from(self.queue.get_timestamp_period())) as u64);
                let e = by.entry(name).or_default();
                *e = (e.0 + 1, e.1 + took, e.2.max(took));
            }
        }
        let mut all: Vec<_> = by.into_iter().map(|(name, (n, all, most))| (name, n, all, most)).collect();
        all.sort_by_key(|t| std::cmp::Reverse(t.2));
        all
    }
}
