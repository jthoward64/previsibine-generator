// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What stops a tome's walk from reaching targets that are on screen.

use std::collections::BTreeMap;

use previsibine::previs::Previs;
use previsibine::scene::{self, Tri};
use rayon::prelude::*;

use crate::previs::query::View;
use crate::trigrid::TriGrid;
use crate::{Archives, csgs, env_csg_maps, env_region, env_settings, gpu, lib_cell, pixels, point_tri_distance, previs, ray_hits, read_cells};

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
    let mut ids = pixels::id_buffers(refs_tsv, tome, poses, archives)?;
    let (w, h) = pixels::resolution()?;
    let views: Vec<View> = poses.iter().map(|p| previs::view(p)).collect::<Result<_, _>>()?;
    let drawn = previs::drawn_ids(tomes, &views)?;

    let (o, tris) = rebuilt(refs_tsv, tome, archives)?;
    // from the tome's numbers to those of what was built
    let at: BTreeMap<u32, u32> = o.spec.targets.iter().zip(0..).map(|(t, i)| (t.id, i)).collect();
    let to: Vec<u32> = uvd::Tome::parse(&o.tome).and_then(|t| Ok(t.target_ids()?.iter().map(|id| at[&id.get()]).collect())).map_err(|e| e.to_string())?;
    ids.iter_mut().flatten().for_each(|t| *t = to.get(*t as usize).copied().unwrap_or(u32::MAX));
    let b = Built::new(&o.previs, &tris);
    let mut kept = String::new();
    print!("{HEAD}");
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
            let lines: Vec<(String, String)> = rays
                .par_iter()
                .enumerate()
                .map(|(n, &i)| {
                    let x = ((i % w as usize) as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                    let y = 1.0 - ((i / w as usize) as f32 + 0.5) / h as f32 * 2.0;
                    let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k]);
                    let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                    let d = d.map(|c| c / len);
                    let far = b.hit(v.eye, d, &g.aabb);
                    let head = format!("{pose}\t{:08x}\t{}\t{n}/{}", g.id, px.len(), rays.len());
                    let ray = [v.eye, d].concat().iter().map(|c| format!("{c}")).collect::<Vec<_>>().join(",");
                    (b.lines(&head, v.eye, d, far, Some(t)), format!("{head}\t{ray},{far}\n"))
                })
                .collect();
            for (line, ray) in lines {
                print!("{line}");
                kept += &ray;
            }
        }
    }
    // the rays, for `follow` to take through another tome
    if let Ok(f) = std::env::var("PVB_LOSSES_RAYS") {
        std::fs::write(&f, kept).map_err(|e| format!("{f}: {e}"))?;
    }
    Ok(())
}

/// What stops the rays `losses` wrote (`PVB_LOSSES_RAYS`) in the first of `tomes`, up to their ends or its sides.
pub fn follow(refs_tsv: &str, tome: &str, rays: &str, archives: &[String]) -> Result<(), String> {
    let (o, tris) = rebuilt(refs_tsv, tome, archives)?;
    let b = Built::new(&o.previs, &tris);
    let text = std::fs::read_to_string(rays).map_err(|e| format!("{rays}: {e}"))?;
    let lines: Vec<&str> = text.lines().collect();
    let out: Vec<String> = lines
        .par_iter()
        .map(|l| {
            let (head, ray) = l.rsplit_once('\t').ok_or("no ray")?;
            let v: Vec<f32> = ray.split(',').map(|x| x.parse().map_err(|e| format!("{ray}: {e}"))).collect::<Result<_, String>>()?;
            let &[x, y, z, i, j, k, far] = &v[..] else { return Err(format!("{ray}: not 7 numbers")) };
            Ok(b.lines(head, [x, y, z], [i, j, k], far, None))
        })
        .collect::<Result<_, String>>()?;
    print!("{HEAD}{}", out.concat());
    Ok(())
}

const HEAD: &str = "pose\tid\tpx\tray\tstart\tend\tblock\tat\taxis\tsolid\tgap\tclear\tcells\n";

/// The tome at `path` built again, and its occluders.
fn rebuilt(refs_tsv: &str, tome: &str, archives: &[String]) -> Result<(previsibine::generate::Output, Vec<Tri>), String> {
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let src = Archives::open(archives)?;
    let maps = env_csg_maps()?;
    let s = env_settings();
    let o = previsibine::generate::tome(&lib, env_region()?, &src, &csgs(&maps)?, &s, None, gpu(&s)?.as_ref()).map_err(|e| e.to_string())?;
    if std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))? != o.tome {
        return Err(format!("{tome} was built with other settings or code"));
    }
    let tris = occluder_tris(&lib, &src, &s);
    Ok((o, tris))
}

struct Built<'a> {
    pv: &'a Previs,
    tris: &'a [Tri],
    bins: TriGrid,
    /// The cell of every voxel.
    labels: Vec<u32>,
    /// Each cell pair's portals.
    portals: BTreeMap<[usize; 2], Vec<usize>>,
}

pub fn occluder_tris(cells: &[previsibine::generate::Cell], src: &Archives, s: &previsibine::previs::Settings) -> Vec<Tri> {
    let refs: Vec<_> = cells.iter().flat_map(|c| c.refs).filter(|r| r.occludes()).collect();
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), src, s.max_cut);
    let placed: Vec<_> = refs.iter().filter_map(|r| Some((r.placement, meshes.get(&r.model)?.as_ref().ok()?))).collect();
    let mut tris = scene::world_tris(&placed, |p| s.hides(p));
    for (v, t) in cells.iter().filter_map(previsibine::generate::Cell::land_grid) {
        tris.extend(t.iter().map(|t| t.map(|i| v[usize::from(i)])));
    }
    tris
}

impl<'a> Built<'a> {
    fn new(pv: &'a Previs, tris: &'a [Tri]) -> Self {
        let mut portals: BTreeMap<[usize; 2], Vec<usize>> = BTreeMap::new();
        for (i, p) in pv.portals.iter().enumerate() {
            portals.entry([p.cells[0].min(p.cells[1]), p.cells[0].max(p.cells[1])]).or_default().push(i);
        }
        Self { pv, tris, bins: TriGrid::new(tris, BIN), labels: pv.partition.labels(pv.grid.dims), portals }
    }

    /// Where the ray from `eye` along the unit vector `d` meets an occluder, within `aabb`.
    fn hit(&self, eye: [f32; 3], d: [f32; 3], aabb: &uvd::Aabb) -> f32 {
        let (mut t0, mut t1) = (0.0f32, f32::MAX);
        for k in 0..3 {
            let (a, b) = ((aabb.min[k] - eye[k]) / d[k], (aabb.max[k] - eye[k]) / d[k]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
        let mut hit = t1;
        self.bins.any_on_segment(eye, d, t1, |i| {
            // the nearest hit, by halving
            while ray_hits(eye, d, &self.tris[i as usize], hit) {
                let (mut lo, mut hi) = (0.0, hit);
                for _ in 0..24 {
                    let m = 0.5 * (lo + hi);
                    if ray_hits(eye, d, &self.tris[i as usize], m) { hi = m } else { lo = m }
                }
                hit = lo;
            }
            false
        });
        hit.clamp(t0, t1.max(t0))
    }

    fn lines(&self, head: &str, eye: [f32; 3], d: [f32; 3], far: f32, target: Option<u32>) -> String {
        let (start, end, blocks) = self.follow(eye, d, far, target);
        if blocks.is_empty() {
            return format!("{head}\t{start}\t{end}\t0\t\t\t\t\t\t\n");
        }
        let line = |(k, b): (usize, &Block)| {
            format!(
                "{head}\t{start}\t{end}\t{}\t{:.1}\t{}\t{}{}\t{:.1}\t{:.1}\t{}-{}\n",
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
        };
        blocks.iter().enumerate().map(line).collect()
    }

    /// Follows the ray from `eye` along the unit vector `d`, from where it gets into the tome, until `end` or out of it.
    /// Returns the start cell's kind, how it ended (`listed` or `unlisted` for a target, `left` or `inside` without) and
    /// the boundaries it cannot cross.
    fn follow(&self, eye: [f32; 3], d: [f32; 3], end: f32, target: Option<u32>) -> (String, &'static str, Vec<Block>) {
        let (pv, tris, g) = (self.pv, self.tris, &self.pv.grid);
        let at = |v: [usize; 3]| self.labels[v[0] + g.dims[0] * (v[1] + g.dims[1] * v[2])] as usize;
        let p0: [f32; 3] = std::array::from_fn(|k| (eye[k] - g.origin[k]) / g.size);
        let outside = (0..3).any(|k| p0[k] < 0.0 || p0[k] >= g.dims[k] as f32);
        let (mut near, mut far) = (0.0f32, end);
        for k in (0..3).filter(|_| outside) {
            let (a, b) = (-p0[k] * g.size / d[k], (g.dims[k] as f32 - p0[k]) * g.size / d[k]);
            near = near.max(a.min(b));
            far = far.min(a.max(b));
        }
        if near >= far {
            return ("outside".into(), "unlisted", Vec::new());
        }
        let mut c: [usize; 3] = std::array::from_fn(|k| ((p0[k] + d[k] * (near + if outside { 0.01 } else { 0.0 }) / g.size).max(0.0) as usize).min(g.dims[k] - 1));
        let start = match (pv.partition.cells[at(c)].solid, g.get(c)) {
            (true, _) => "solid",
            (false, true) => "voxel",
            (false, false) => "open",
        };
        let start = format!("{}{start}", if outside { "in-" } else { "" });
        let lists = |cell: usize| target.is_some_and(|t| pv.lists[cell].contains(&t));
        let mut blocks = Vec::new();
        let mut listed = false;
        let how = loop {
            let cell = at(c);
            listed |= lists(cell);
            let next: [f32; 3] = std::array::from_fn(|k| match d[k] {
                0.0 => f32::INFINITY,
                v => ((c[k] + usize::from(v > 0.0)) as f32 - p0[k]) * g.size / v,
            });
            let k = (0..3).min_by(|&a, &b| next[a].total_cmp(&next[b])).expect("three axes");
            let t = next[k];
            if t >= end {
                break if target.is_none() { "inside" } else if lists(cell) { "listed" } else { "unlisted" };
            }
            let n = c[k] as isize + if d[k] > 0.0 { 1 } else { -1 };
            if n < 0 || n >= g.dims[k] as isize {
                break if target.is_none() { "left" } else if listed { "listed" } else { "unlisted" };
            }
            let was = c;
            c[k] = n as usize;
            let to = at(c);
            if to == cell {
                continue;
            }
            let x: [f32; 3] = std::array::from_fn(|j| eye[j] + d[j] * t);
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            let gap = self.portals.get(&[cell.min(to), cell.max(to)]).into_iter().flatten().fold(f32::INFINITY, |m, &i| {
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
                    self.bins.any_on_segment(from, dir, BIN, |i| {
                        clear = clear.min(point_tri_distance(x, &tris[i as usize]));
                        false
                    });
                }
                blocks.push(Block { at: t, axis: k, cells: [cell, to], solid: [g.get(was), g.get(c)], gap, clear });
            }
        };
        (start, how, blocks)
    }
}
