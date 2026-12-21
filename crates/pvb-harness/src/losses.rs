// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What stops a tome's walk from reaching targets that are on screen.

use std::collections::BTreeMap;

use previsibine::previs::Previs;
use previsibine::scene::{self, Tri};
use rayon::prelude::*;

use crate::previs::query::View;
use crate::trigrid::TriGrid;
use crate::{Archives, csgs, env, env_csg_maps, env_region, env_settings, gpu, lib_cell, pixels, point_tri_distance, previs, ray_hits, read_cells};

/// Pixel rays followed per lost target.
const RAYS: usize = 32;
/// Triangles are binned at this size.
const BIN: f32 = 128.0;

struct Block {
    /// Eye distance.
    at: f32,
    axis: usize,
    cells: [usize; 2],
    /// Whether the voxels before and after the plane are solid.
    solid: [bool; 2],
    /// In-plane distance to the nearest portal between the two cells.
    gap: f32,
    /// Distance from the crossing point to the nearest occluder triangle, up to [`BIN`].
    clear: f32,
}

pub fn losses(refs_tsv: &str, tomes: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let tome = tomes.split(',').next().unwrap_or_default();
    let ids = pixels::id_buffers(refs_tsv, tome, poses, archives)?;
    let (w, h) = pixels::resolution()?;
    let views: Vec<View> = poses
        .iter()
        .map(|p| {
            let v: Vec<f32> = p.split(',').map(|x| x.parse().map_err(|e| format!("{p}: {e}"))).collect::<Result<_, _>>()?;
            let mut o = View::new([v[0], v[1], v[2]], v[3], v.get(4).copied().unwrap_or(0.0), 80.0, 353840.0);
            o.threshold = env("PVB_THRESHOLD").unwrap_or(768.0) as f32;
            Ok(o)
        })
        .collect::<Result<_, String>>()?;
    let drawn = previs::drawn_ids(tomes, &views)?;

    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let src = Archives::open(archives)?;
    let maps = env_csg_maps()?;
    let s = env_settings();
    let o = previsibine::generate::tome(&lib, env_region()?, &src, &csgs(&maps)?, &s, None, gpu(&s)?.as_ref()).map_err(|e| e.to_string())?;
    if std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))? != o.tome {
        return Err(format!("{tome} was built with other settings or code"));
    }
    let pv = &o.previs;
    eprintln!("voxel {}", pv.grid.size);
    let tris = occluder_tris(&lib, &src, s.max_cut);
    let grid = TriGrid::new(&tris, BIN);
    // the cell of every voxel, and each cell pair's portals
    let labels = pv.partition.labels(pv.grid.dims);
    let mut portals: BTreeMap<[usize; 2], Vec<usize>> = BTreeMap::new();
    for (i, p) in pv.portals.iter().enumerate() {
        portals.entry([p.cells[0].min(p.cells[1]), p.cells[0].max(p.cells[1])]).or_default().push(i);
    }
    println!("pose\tid\tpx\tray\tstart\tend\tblock\tat\taxis\tsolid\tgap\tclear\tcells");
    for (((pose, v), ids), drawn) in poses.iter().zip(&views).zip(&ids).zip(&drawn) {
        let mut lost: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (i, &t) in ids.iter().enumerate() {
            if o.spec.targets.get(t as usize).is_some_and(|g| drawn.as_ref().is_none_or(|d| !d.contains(&g.id))) {
                lost.entry(t).or_default().push(i);
            }
        }
        for (t, px) in lost {
            let g = &o.spec.targets[t as usize];
            let step = px.len().div_ceil(RAYS);
            let rays: Vec<usize> = px.iter().copied().skip(step / 2).step_by(step).collect();
            let lines: Vec<String> = rays
                .par_iter()
                .enumerate()
                .map(|(n, &i)| {
                    let x = ((i % w as usize) as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                    let y = 1.0 - ((i / w as usize) as f32 + 0.5) / h as f32 * 2.0;
                    let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k]);
                    let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                    let d = d.map(|c| c / len);
                    let (start, end, blocks) = follow(pv, &labels, &portals, &tris, &grid, v.eye, d, t, &g.aabb);
                    let head = format!("{pose}\t{:08x}\t{}\t{n}/{}\t{start}\t{end}", g.id, px.len(), rays.len());
                    if blocks.is_empty() {
                        return format!("{head}\t0\t\t\t\t\t\t\n");
                    }
                    blocks
                        .iter()
                        .enumerate()
                        .map(|(k, b)| {
                            format!(
                                "{head}\t{}\t{:.1}\t{}\t{}{}\t{:.1}\t{:.1}\t{}-{}\n",
                                k + 1,
                                b.at,
                                ["x", "y", "z"][b.axis],
                                u8::from(b.solid[0]),
                                u8::from(b.solid[1]),
                                b.gap,
                                b.clear,
                                b.cells[0],
                                b.cells[1]
                            )
                        })
                        .collect()
                })
                .collect();
            print!("{}", lines.concat());
        }
    }
    Ok(())
}

fn occluder_tris(cells: &[previsibine::generate::Cell], src: &Archives, max_cut: f32) -> Vec<Tri> {
    let refs: Vec<_> = cells.iter().flat_map(|c| c.refs).filter(|r| r.occludes()).collect();
    let meshes = scene::load_meshes(refs.iter().map(|r| r.model.as_str()), src, max_cut);
    let placed: Vec<_> = refs.iter().filter_map(|r| Some((r.placement, meshes.get(&r.model)?.as_ref().ok()?))).collect();
    let mut tris = scene::world_tris(&placed, scene::opaque);
    for (v, t) in cells.iter().filter_map(previsibine::generate::Cell::land_grid) {
        tris.extend(t.iter().map(|t| t.map(|i| v[usize::from(i)])));
    }
    tris
}

/// Follows the ray from `eye` along the unit vector `d` until it is in a cell listing target `ti` within its box or has
/// passed it. Returns the start cell's kind, how it ended (`listed` or `unlisted`) and the boundaries it cannot cross.
#[allow(clippy::too_many_arguments)]
fn follow(
    pv: &Previs,
    labels: &[u32],
    portals: &BTreeMap<[usize; 2], Vec<usize>>,
    tris: &[Tri],
    bins: &TriGrid,
    eye: [f32; 3],
    d: [f32; 3],
    ti: u32,
    aabb: &uvd::Aabb,
) -> (&'static str, &'static str, Vec<Block>) {
    let g = &pv.grid;
    let at = |v: [usize; 3]| labels[v[0] + g.dims[0] * (v[1] + g.dims[1] * v[2])] as usize;
    let (mut t0, mut t1) = (0.0f32, f32::MAX);
    for k in 0..3 {
        let (a, b) = ((aabb.min[k] - eye[k]) / d[k], (aabb.max[k] - eye[k]) / d[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    let mut hit = t1;
    bins.any_on_segment(eye, d, t1, |i| {
        // the nearest hit, by halving
        while ray_hits(eye, d, &tris[i as usize], hit) {
            let (mut lo, mut hi) = (0.0, hit);
            for _ in 0..24 {
                let m = 0.5 * (lo + hi);
                if ray_hits(eye, d, &tris[i as usize], m) { hi = m } else { lo = m }
            }
            hit = lo;
        }
        false
    });
    let end = hit.clamp(t0, t1.max(t0));
    let p0: [f32; 3] = std::array::from_fn(|k| (eye[k] - g.origin[k]) / g.size);
    if (0..3).any(|k| p0[k] < 0.0 || p0[k] >= g.dims[k] as f32) {
        return ("outside", "unlisted", Vec::new());
    }
    let mut c: [usize; 3] = p0.map(|v| v as usize);
    let start = match (pv.partition.cells[at(c)].solid, g.get(c)) {
        (true, _) => "solid",
        (false, true) => "voxel",
        (false, false) => "open",
    };
    let mut blocks = Vec::new();
    let mut listed = false;
    loop {
        let cell = at(c);
        listed |= pv.lists[cell].contains(&ti);
        let next: [f32; 3] = std::array::from_fn(|k| match d[k] {
            0.0 => f32::INFINITY,
            v => ((c[k] + usize::from(v > 0.0)) as f32 - p0[k]) * g.size / v,
        });
        let k = (0..3).min_by(|&a, &b| next[a].total_cmp(&next[b])).expect("three axes");
        let t = next[k];
        if t >= end {
            listed = pv.lists[cell].contains(&ti);
            break;
        }
        let n = c[k] as isize + if d[k] > 0.0 { 1 } else { -1 };
        if n < 0 || n >= g.dims[k] as isize {
            break;
        }
        let was = c;
        c[k] = n as usize;
        let to = at(c);
        if to == cell {
            continue;
        }
        let x: [f32; 3] = std::array::from_fn(|j| eye[j] + d[j] * t);
        let (u, v) = ((k + 1) % 3, (k + 2) % 3);
        let gap = portals.get(&[cell.min(to), cell.max(to)]).into_iter().flatten().fold(f32::INFINITY, |m, &i| {
            let p = &pv.portals[i];
            if p.axis != k {
                return m;
            }
            let [ca, cb] = p.cells.map(|c| &pv.partition.cells[c].bounds);
            let whole = p.world(g, ca, cb, [u, v], pv.portal_grow);
            let Some((lo, hi)) = pv.used.get(i).map_or(Some(whole), |e| e[usize::from(d[k] > 0.0)]) else { return m };
            m.min((lo[0] - x[u]).max(x[u] - hi[0]).max(lo[1] - x[v]).max(x[v] - hi[1]).max(0.0))
        });
        if gap > 0.0 {
            let mut clear = BIN;
            for a in 0..3 {
                let mut from = x;
                from[a] -= BIN / 2.0;
                let mut dir = [0.0; 3];
                dir[a] = 1.0;
                bins.any_on_segment(from, dir, BIN, |i| {
                    clear = clear.min(point_tri_distance(x, &tris[i as usize]));
                    false
                });
            }
            blocks.push(Block { at: t, axis: k, cells: [cell, to], solid: [g.get(was), g.get(c)], gap, clear });
        }
    }
    (start, if listed { "listed" } else { "unlisted" }, blocks)
}
