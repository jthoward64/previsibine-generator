// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a run made, as the interface shows it.

use previsibine::job::{JobOutput, LeftWhy};

use crate::types::*;

impl Made {
    pub(crate) fn new(job: JobOutput) -> Self {
        let meshes: Vec<Vec<PvbMesh>> = job
            .cells
            .iter()
            .map(|c| c.combined.iter().flatten().map(|(key, refs)| PvbMesh { key: *key, refs: refs.as_ptr(), ref_count: refs.len() }).collect())
            .collect();
        let apart: Vec<Vec<PvbApart>> =
            job.cells.iter().map(|c| c.apart.iter().map(|a| PvbApart { form_id: a.form_id, why: str_of(&a.why) }).collect()).collect();
        let cells = job
            .cells
            .iter()
            .zip(&meshes)
            .zip(&apart)
            .map(|((c, m), a)| {
                let physics = c.physics.as_deref().unwrap_or_default();
                PvbCellOut {
                    form_id: c.form_id,
                    has_combined: c.combined.is_some(),
                    meshes: m.as_ptr(),
                    mesh_count: m.len(),
                    apart: a.as_ptr(),
                    apart_count: a.len(),
                    has_physics: c.physics.is_some(),
                    physics: physics.as_ptr(),
                    physics_count: physics.len(),
                    has_tome_of: c.in_tome_of.is_some(),
                    in_tome_of: c.in_tome_of.unwrap_or_default(),
                }
            })
            .collect();
        let kept = job.kept.iter().map(|k| str_of(k)).collect();
        let left = (job.left.iter())
            .map(|l| PvbLeft { cell: l.cell, why: match l.why { LeftWhy::Asked => PVB_LEFT_LATER, LeftWhy::GpuMemory => PVB_LEFT_GPU_MEMORY } })
            .collect();
        let mut r = Self { job, _meshes: meshes, _apart: apart, cells, kept, left, view: PvbOutput::EMPTY };
        // the vectors' buffers stay where they are while the result lives, moved or not
        r.view = PvbOutput {
            cells: r.cells.as_ptr(),
            cell_count: r.cells.len(),
            kept: r.kept.as_ptr(),
            kept_count: r.kept.len(),
            state: r.job.state.as_ptr(),
            state_len: r.job.state.len(),
        };
        r
    }
}

impl PvbOutput {
    const EMPTY: Self = Self {
        cells: std::ptr::null(),
        cell_count: 0,
        kept: std::ptr::null(),
        kept_count: 0,
        state: std::ptr::null(),
        state_len: 0,
    };
}

pub(crate) const fn str_of(s: &str) -> PvbStr {
    PvbStr { ptr: s.as_ptr(), len: s.len() }
}
