// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the query's depth buffer ends short of what is in view, which hides what no tome lists.

use previsibine::sight::{FAR, Geometry, NONE, Ray, Surfaces};

use crate::previs::coverage::GRID;
use crate::{Archives, env, lib_cell, losses, previs, read_cells};

/// Rays along each side of a depth pixel.
const SUB: usize = 4;
/// Units a surface may lie past the depth written for it: an object in front of it is nearer by its own size.
const SLACK: f32 = 32.0;
/// Half the width and the height of someone standing before a surface, and how far their near side is from it.
const BODY: [f32; 3] = [32.0, 64.0, 64.0];

/// `SUB` rays along each side of each depth pixel, by row.
pub(crate) fn rays(v: &previs::query::View) -> Vec<Ray> {
    let n = GRID as usize * SUB;
    (0..n * n)
        .map(|i| {
            let at = |c: usize| (c as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let (x, y) = (at(i % n), at(i / n));
            let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k]);
            let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
            Ray::new(v.eye, d.map(|c| c / len), FAR)
        })
        .collect()
}

pub(crate) fn occluders(refs_tsv: &str, archives: &[String]) -> Result<Geometry, String> {
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let src = Archives::open(archives)?;
    let max_cut = crate::env_settings().max_cut;
    let tris = losses::occluder_tris(&lib, &src, max_cut);
    Ok(Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() })
}

/// For each line `name x y z` of the file `points`: the name, then the shares of 256 rays from the point that meet the
/// back of an occluder first and that meet nothing.
pub fn inside(refs_tsv: &str, points: &str, archives: &[String]) -> Result<(), String> {
    let text = std::fs::read_to_string(points).map_err(|e| format!("{points}: {e}"))?;
    let (names, eyes): (Vec<&str>, Vec<previsibine::sight::Eye>) = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let name = w.next()?;
            let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
            let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
            (v.len() == 3).then(|| (name, previsibine::sight::Eye { at: [v[0], v[1], v[2]], pad: 0.0, turn: id }))
        })
        .unzip();
    let g = occluders(refs_tsv, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    const N: usize = 256;
    let dirs: Vec<[f32; 4]> = (0..N)
        .map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / N as f32;
            let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * cos, r * sin, z, 0.0]
        })
        .collect();
    let (_, counts) = scene.look(&eyes, &dirs, 0);
    for (name, [back, void]) in names.iter().zip(counts) {
        println!("{name}\t{:.3}\t{:.3}", back as f32 / N as f32, void as f32 / N as f32);
    }
    Ok(())
}

/// For each line `name x y z` of the file `points`: the name, then of 1024 rays from the point how many go `PVB_FAR`
/// units (4096) without meeting the front of an occluder: all of them, those within 15 degrees of level, and those
/// between 30 degrees down and 15 up.
pub fn outlook(refs_tsv: &str, points: &str, archives: &[String]) -> Result<(), String> {
    let text = std::fs::read_to_string(points).map_err(|e| format!("{points}: {e}"))?;
    let (names, at): (Vec<&str>, Vec<[f32; 3]>) = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let name = w.next()?;
            let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
            (v.len() == 3).then(|| (name, [v[0], v[1], v[2]]))
        })
        .unzip();
    let far = env("PVB_FAR").map_or(4096.0, |v| v as f32);
    let g = occluders(refs_tsv, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    const N: usize = 1024;
    let dirs: Vec<[f32; 3]> = (0..N)
        .map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / N as f32;
            let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * cos, r * sin, z]
        })
        .collect();
    let rays: Vec<previsibine::sight::Ray> =
        at.iter().flat_map(|&p| dirs.iter().map(move |&d| previsibine::sight::Ray::new(p, d, far))).collect();
    let hits = scene.cast(&rays);
    for (name, h) in names.iter().zip(hits.chunks(N)) {
        let count = |keep: &dyn Fn(f32) -> bool| h.iter().zip(&dirs).filter(|(h, d)| h.tri == NONE && keep(d[2])).count();
        println!("{name}\t{}\t{}\t{}", count(&|_| true), count(&|z| z.abs() < 0.26), count(&|z| (-0.5..0.26).contains(&z)));
    }
    Ok(())
}

/// Where someone could get to, by straight ways between standing eyes. The eyes of `eyes_tsv` (lines `eye x y z`, a
/// build's sample eyes; `-` for its own) and the `points` (x,y,z) are joined to their `PVB_LINKED_NEAR` (16) nearest eyes within
/// `PVB_LINKED_REACH` (192) units wherever five rays `PVB_LINKED_WIDTH` (8) units apart pass both ways without meeting
/// a static, see-through ones too, the terrain, or a door that leads elsewhere, which never opens. Prints the eyes'
/// groups by size (`group`, eyes, one of them) and per point `point`, its place, the largest group it is joined to (`-`
/// for none), that group's eyes, all the eyes, and the eyes it is joined to.
pub fn linked(refs_tsv: &str, eyes_tsv: &str, points: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::scene;
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let src = Archives::open(archives)?;
    let max_cut = crate::env_settings().max_cut;
    let mut tris = {
        let refs: Vec<_> = lib.iter().flat_map(|c| c.refs).filter(|r| r.occludes()).collect();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, max_cut);
        let placed: Vec<_> = refs.iter().filter_map(|r| Some((r.placement, meshes.get(&r.model)?.as_ref().ok()?))).collect();
        scene::world_tris(&placed, |_| true)
    };
    for (v, t) in lib.iter().filter_map(previsibine::generate::Cell::land_grid) {
        tris.extend(t.iter().map(|t| t.map(|i| v[usize::from(i)])));
    }
    let mut doors = 0;
    for f in refs_tsv.split(',') {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        // dumps from before the probe said which doors load name none
        if !text.contains("load-door=") {
            continue;
        }
        let refs: Vec<_> = crate::read_refs(f)?.into_iter().filter(|r| r.base_type == "DOOR" && r.facts.load_door).collect();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, max_cut);
        let at: Vec<_> = refs.iter().map(|r| r.placement()).collect();
        let placed: Vec<_> = refs.iter().zip(&at).filter_map(|(r, p)| Some((*p, meshes.get(&r.model)?.as_ref().ok()?))).collect();
        doors += placed.len();
        tris.extend(scene::world_tris(&placed, |_| true));
    }
    let g = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() };
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    let num = |s: &str| s.parse::<f32>().map_err(|e| format!("{s}: {e}"));
    let mut at: Vec<[f32; 3]> = Vec::new();
    if eyes_tsv == "-" {
        // its own: PVB_LINKED_EYES (30000) spots over the floors of the cluster, or of everything
        let mut b = previsibine::cells::WBox { min: [f32::INFINITY; 3], max: [f32::NEG_INFINITY; 3] };
        for v in g.opaque.tris.iter().flatten() {
            (b.min, b.max) = (std::array::from_fn(|k| b.min[k].min(v[k])), std::array::from_fn(|k| b.max[k].max(v[k])));
        }
        if let Some((lo, hi)) = crate::env_region()? {
            (b.min[0], b.min[1], b.max[0], b.max[1]) = (lo[0], lo[1], hi[0], hi[1]);
        }
        let s = previsibine::sight::Sampling {
            eyes: env("PVB_LINKED_EYES").unwrap_or(30000.0) as usize,
            rays: 0,
            seed: 1,
            enclosed: false,
            high: (0.0, 0.0),
            back: 1.0,
            aims: 0,
            near: (0, 0.0),
            size: 0.0,
            rounds: 0,
        };
        at.extend(previsibine::sight::stand(&scene, &g, &b, &s).iter().map(|s| s.at));
    }
    for l in if eyes_tsv == "-" { String::new() } else { std::fs::read_to_string(eyes_tsv).map_err(|e| format!("{eyes_tsv}: {e}"))? }.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        if let ["eye", x, y, z, ..] = w[..] {
            at.push([num(x)?, num(y)?, num(z)?]);
        }
    }
    let eyes = at.len();
    for p in points.split(';').filter(|p| !p.is_empty()) {
        let v: Vec<f32> = p.split(',').map(num).collect::<Result<_, _>>()?;
        at.push([v[0], v[1], v[2]]);
    }
    let (near, reach, width) = (env("PVB_LINKED_NEAR").unwrap_or(16.0) as usize, env("PVB_LINKED_REACH").unwrap_or(192.0) as f32, env("PVB_LINKED_WIDTH").unwrap_or(8.0) as f32);
    let key = |p: &[f32; 3]| -> [i32; 3] { p.map(|c| (c / reach).floor() as i32) };
    let mut bins: std::collections::HashMap<[i32; 3], Vec<u32>> = std::collections::HashMap::new();
    for (i, p) in at.iter().enumerate().take(eyes) {
        bins.entry(key(p)).or_default().push(i as u32);
    }
    // each node's nearest eyes; an eye's own pairs once, from the lower
    let mut pairs: Vec<[u32; 2]> = Vec::new();
    for (i, p) in at.iter().enumerate() {
        let k = key(p);
        let mut c: Vec<(f32, u32)> = Vec::new();
        for d in 0..27 {
            let b = [k[0] + d % 3 - 1, k[1] + d / 3 % 3 - 1, k[2] + d / 9 - 1];
            for &j in bins.get(&b).into_iter().flatten().filter(|&&j| j as usize != i) {
                let q = at[j as usize];
                let d2: f32 = (0..3).map(|a| (q[a] - p[a]).powi(2)).sum();
                if d2 <= reach * reach && d2 > 1.0 {
                    c.push((d2, j));
                }
            }
        }
        c.sort_by(|a, b| a.0.total_cmp(&b.0));
        pairs.extend(c.iter().take(near).map(|&(_, j)| [i as u32, j]));
    }
    let mut rays = Vec::with_capacity(pairs.len() * 10);
    for &[a, b] in &pairs {
        let (p, q) = (at[a as usize], at[b as usize]);
        let d: [f32; 3] = std::array::from_fn(|k| q[k] - p[k]);
        let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
        let d = d.map(|c| c / len);
        let u = if d[2].abs() > 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
        let u = [d[1] * u[2] - d[2] * u[1], d[2] * u[0] - d[0] * u[2], d[0] * u[1] - d[1] * u[0]];
        let ul = u.iter().map(|c| c * c).sum::<f32>().sqrt();
        let u = u.map(|c| c / ul * width);
        let v = [d[1] * u[2] - d[2] * u[1], d[2] * u[0] - d[0] * u[2], d[0] * u[1] - d[1] * u[0]];
        for o in [[0.0; 3], u, u.map(|c| -c), v, v.map(|c| -c)] {
            rays.push(Ray::new(std::array::from_fn(|k| p[k] + o[k]), d, len));
            rays.push(Ray::new(std::array::from_fn(|k| q[k] + o[k]), d.map(|c| -c), len));
        }
    }
    let hits = scene.cast(&rays);
    let clear: Vec<bool> = hits.chunks(10).map(|h| h.iter().all(|h| h.tri == NONE)).collect();
    let mut group: Vec<u32> = (0..eyes as u32).collect();
    fn top(g: &mut [u32], mut i: u32) -> u32 {
        while g[i as usize] != i {
            g[i as usize] = g[g[i as usize] as usize];
            i = g[i as usize];
        }
        i
    }
    for (&[a, b], _) in pairs.iter().zip(&clear).filter(|(p, c)| **c && (p[0] as usize) < eyes) {
        let (x, y) = (top(&mut group, a), top(&mut group, b));
        group[x as usize] = y;
    }
    let mut size = vec![0u32; eyes];
    for i in 0..eyes as u32 {
        size[top(&mut group, i) as usize] += 1;
    }
    let mut order: Vec<u32> = (0..eyes as u32).filter(|&i| size[i as usize] > 0).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(size[i as usize]));
    eprintln!("{} triangles, {doors} doors that lead elsewhere, {eyes} eyes in {} groups, {} pairs, {} clear", g.opaque.tris.len(), order.len(), pairs.len(), clear.iter().filter(|c| **c).count());
    for &i in order.iter().take(env("PVB_LINKED_GROUPS").unwrap_or(12.0) as usize) {
        let p = at[i as usize];
        println!("group\t{}\t{},{},{}", size[i as usize], p[0], p[1], p[2]);
    }
    for (n, p) in at.iter().enumerate().skip(eyes) {
        let mine: Vec<u32> = pairs.iter().zip(&clear).filter(|(q, c)| **c && q[0] as usize == n).map(|(q, _)| top(&mut group, q[1])).collect();
        let best = mine.iter().copied().max_by_key(|&t| size[t as usize]);
        println!(
            "point\t{},{},{}\t{}\t{}\t{eyes}\t{}",
            p[0],
            p[1],
            p[2],
            best.map_or("-".into(), |t| order.iter().position(|&o| o == t).map_or("?".into(), |r| r.to_string())),
            best.map_or(0, |t| size[t as usize]),
            mine.len()
        );
    }
    Ok(())
}

/// Per pose, the walked cells no view ray gets as far as before a permanent occluder, and the targets only they draw.
/// `PVB_REACH_CELLS=1` lists those cells: what leads to each and the targets it alone draws.
/// `PVB_REACH_PLANE=axis,value` adds, of the coverage the walk carries over that plane, the part real rays cross it
/// under; with the cell list, each cell entered from the near side as `enter`: box, px, whether live, the cells before,
/// and the screen by row: o carried over and crossed by a ray, x carried only, + crossed only. `PVB_REACH_STOPS=1`
/// lists where the middle ray of each tile carried only ends.
pub fn reach(refs_tsv: &str, tomes: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    use std::collections::{BTreeMap, BTreeSet};
    let views: Vec<_> = poses.iter().map(|p| previs::view(p)).collect::<Result<_, _>>()?;
    let g = occluders(refs_tsv, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    let (m, _) = previs::load(tomes)?;
    // PVB_REACH_GRID: the first tome built again, to say what its voxels and cells hold where rays end
    let built = if std::env::var_os("PVB_REACH_GRID").is_some() {
        let cells = read_cells(refs_tsv)?;
        let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
        let src = Archives::open(archives)?;
        let st = crate::env_settings();
        let o = previsibine::generate::tome(&lib, crate::env_region()?, &src, &crate::csgs(&crate::env_csg_maps()?)?, &st, None, crate::gpu(&st)?.as_ref())
            .map_err(|e| e.to_string())?;
        let tome = tomes.split(',').next().unwrap_or_default();
        if std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))? != o.tome {
            return Err(format!("{tome} was built with other settings or code"));
        }
        let labels = o.previs.partition.labels(o.previs.grid.dims);
        Some((o.previs, labels))
    } else {
        None
    };
    let kind = |p: [f32; 3]| -> usize {
        let Some((pv, labels)) = &built else { return 0 };
        let g = &pv.grid;
        let v: [f32; 3] = std::array::from_fn(|k| (p[k] - g.origin[k]) / g.size);
        if (0..3).any(|k| v[k] < 0.0 || v[k] >= g.dims[k] as f32) {
            return 0;
        }
        let v = v.map(|x| x as usize);
        let c = &pv.partition.cells[labels[v[0] + g.dims[0] * (v[1] + g.dims[1] * v[2])] as usize];
        1 + usize::from(g.get(v)) * 3 + if c.sealed { 2 } else { usize::from(c.solid) }
    };
    let list = std::env::var_os("PVB_REACH_CELLS").is_some();
    let plane = std::env::var("PVB_REACH_PLANE").ok().and_then(|p| p.split_once(',').and_then(|(a, v)| Some((a.parse::<usize>().ok().filter(|&a| a < 3)?, v.parse::<f32>().ok()?))));
    let n = GRID as usize * SUB;
    println!("pose\tstatus\tcells\tdead\tdrawn\tdead only\tdead px\tpx\tcoarse\tcoarse dead\tleaf dead only");
    for (pose, v) in poses.iter().zip(&views) {
        let o = previs::query::query(&m, v, &previs::query::Options { log: true, ..Default::default() });
        if o.fail.is_some() {
            println!("{pose}\tFAIL\t0\t0\t0\t0\t0\t0\t0\t0\t0");
            continue;
        }
        let rays = rays(v);
        let hit: Vec<f32> = scene.cast(&rays).iter().map(|h| if h.tri == NONE { f32::INFINITY } else { h.t }).collect();
        if std::env::var_os("PVB_REACH_EYE").is_some() {
            // how near the eye is to an occluder in the 26 directions of a cube's faces, edges and corners
            let around: Vec<Ray> = (0..27)
                .filter(|&i| i != 13)
                .map(|i| {
                    let d = [(i % 3) as f32 - 1.0, (i / 3 % 3) as f32 - 1.0, (i / 9) as f32 - 1.0];
                    let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                    Ray::new(v.eye, d.map(|c| c / len), FAR)
                })
                .collect();
            if let Some((pv, _)) = &built {
                // sample eyes the build kept near this one
                let mut d: Vec<f32> = pv.eyes.iter().map(|e| (0..3).map(|k| (e[k] - v.eye[k]).powi(2)).sum::<f32>().sqrt()).collect();
                d.sort_by(f32::total_cmp);
                let within = |r: f32| d.partition_point(|&x| x < r);
                println!("eye sampled\t{pose}\tnearest {:.1}\twithin 16: {}, 32: {}, 64: {}, of {}", d.first().copied().unwrap_or(f32::INFINITY), within(16.0), within(32.0), within(64.0), d.len());
            }
            if let Some((pv, labels)) = &built {
                // the voxels around the eye, a layer each at, over and under it: # solid, . free, cells as letters
                let g = &pv.grid;
                let e: [isize; 3] = std::array::from_fn(|k| ((v.eye[k] - g.origin[k]) / g.size).floor() as isize);
                if (0..3).all(|k| e[k] >= 0 && e[k] < g.dims[k] as isize) {
                    // the eye's column and a row through it, low to high: # solid, . free, @ or O the eye
                    let line = |k: usize| -> String {
                        (0..g.dims[k])
                            .map(|i| {
                                let mut p = e.map(|c| c as usize);
                                p[k] = i;
                                match (i as isize == e[k], g.get(p)) {
                                    (true, s) => if s { '@' } else { 'O' },
                                    (_, true) => '#',
                                    _ => '.',
                                }
                            })
                            .collect()
                    };
                    println!("eye column\t{pose}\tz from {}: {}", g.origin[2], line(2));
                    println!("eye column\t{pose}\tx from {}: {}", g.origin[0], line(0));
                }
                if (0..3).all(|k| e[k] >= 0 && e[k] < g.dims[k] as isize) {
                    let p = e.map(|c| c as usize);
                    let ci = labels[p[0] + g.dims[0] * (p[1] + g.dims[1] * p[2])] as usize;
                    let show = |c: usize| {
                        let b = pv.partition.world_box(g, c);
                        format!("{}..{}", b.min.map(|x| format!("{x:.0}")).join(","), b.max.map(|x| format!("{x:.0}")).join(","))
                    };
                    let (b, sum) = (pv.partition.cells[ci].bounds, previsibine::cells::SolidSum::new(g));
                    let mut kinds = [[0usize; 4]; 3];
                    for c in pv.partition.cells.iter().filter(|c| !c.solid) {
                        let (n, v) = (sum.count(&c.bounds) as usize, c.bounds.volume());
                        kinds[if n == 0 { 0 } else if n == v { 2 } else { 1 }][if v == 1 { 0 } else if v <= 4 { 1 } else if v <= 32 { 2 } else { 3 }] += 1;
                    }
                    // free, mixed and solid open cells of 1, up to 4, up to 32 and more voxels
                    println!("eye cells\t{pose}\t{kinds:?}");
                    let n = pv.partition.cells.len();
                    let (mut into, mut out) = (vec![false; n], vec![false; n]);
                    for (i, q) in pv.portals.iter().enumerate() {
                        let u = pv.used.get(i).map_or([true, true], |u| [u[0].is_some(), u[1].is_some()]);
                        // down the axis leaves the high cell
                        (into[q.cells[0]], out[q.cells[1]]) = (into[q.cells[0]] | u[0], out[q.cells[1]] | u[0]);
                        (into[q.cells[1]], out[q.cells[0]]) = (into[q.cells[1]] | u[1], out[q.cells[0]] | u[1]);
                    }
                    let mut reach = [[0usize; 4]; 3];
                    for (i, c) in pv.partition.cells.iter().enumerate().filter(|(_, c)| !c.solid) {
                        let (s, v) = (sum.count(&c.bounds) as usize, c.bounds.volume());
                        reach[if s == 0 { 0 } else if s == v { 2 } else { 1 }][usize::from(into[i]) * 2 + usize::from(out[i])] += 1;
                    }
                    // free, mixed and solid open cells with neither a way in nor out, only out, only in, both
                    println!("eye ways\t{pose}\t{reach:?}");
                    println!(
                        "eye cell\t{pose}\t{}\tvoxels {:?}..{:?}\tsolid {} of {}\tblocked {:?}",
                        show(ci),
                        b.lo,
                        b.hi,
                        sum.count(&b),
                        b.volume(),
                        previsibine::cells::blocked_cut(&sum, &b)
                    );
                    for (i, q) in pv.portals.iter().enumerate().filter(|(_, q)| q.cells.contains(&ci)) {
                        // an exit down the axis leaves the high cell
                        let out = usize::from(q.cells[0] == ci);
                        let (r, u) = (pv.exit_rays.get(i).map_or([0, 0], |r| r[out]), pv.used.get(i).and_then(|u| u[out]));
                        println!(
                            "eye exit\t{pose}\taxis {} {} at {}\tto {}\taimed {} through {}\tvoxels {:?}..{:?}\tkept {}",
                            q.axis,
                            if out == 1 { "up" } else { "down" },
                            g.origin[q.axis] + q.at as f32 * g.size,
                            show(q.cells[out]),
                            r[0],
                            r[1],
                            q.lo,
                            q.hi,
                            u.map_or("none".into(), |(lo, hi)| format!("{:.0},{:.0}..{:.0},{:.0}", lo[0], lo[1], hi[0], hi[1]))
                        );
                    }
                }
                for dz in [1, 0, -1] {
                    println!("eye map\t{pose}\tz {:+}, x right from {}, y down from {}, voxel {}", dz, g.origin[0] + (e[0] - 12) as f32 * g.size, g.origin[1] + (e[1] + 8) as f32 * g.size, g.size);
                    for dy in (-8..=8).rev() {
                        let row: String = (-12..=12)
                            .map(|dx| {
                                let p = [e[0] + dx, e[1] + dy, e[2] + dz];
                                if (0..3).any(|k| p[k] < 0 || p[k] >= g.dims[k] as isize) {
                                    return ' ';
                                }
                                let p = p.map(|c| c as usize);
                                let ci = labels[p[0] + g.dims[0] * (p[1] + g.dims[1] * p[2])];
                                let c = &pv.partition.cells[ci as usize];
                                let letter = (b'a' + (ci % 26) as u8) as char;
                                match (dx == 0 && dy == 0, g.get(p), c.solid) {
                                    (true, s, _) => if s { '@' } else { 'O' },
                                    (_, true, true) => '#',
                                    (_, true, false) => letter.to_ascii_uppercase(),
                                    (_, false, _) => letter,
                                }
                            })
                            .collect();
                        println!("eye map\t{row}");
                    }
                }
            }
            let hits = scene.cast(&around);
            let near = hits.iter().zip(&around).filter(|(h, _)| h.tri != NONE).map(|(h, r)| (h.t, r.dir)).min_by(|a, b| a.0.total_cmp(&b.0));
            if built.is_some() {
                let all: Vec<String> = hits.iter().zip(&around).map(|(h, r)| format!("{:.0},{:.0},{:.0}={}", r.dir[0] * 9.0, r.dir[1] * 9.0, r.dir[2] * 9.0, if h.tri == NONE { "-".into() } else { format!("{:.0}", h.t) })).collect();
                println!("eye around\t{pose}\t{}", all.join(" "));
            }
            // straight down and up: indices 4 and 21 of the 26
            let along = |i: usize| if hits[i].tri == NONE { "-".into() } else { format!("{:.1}", hits[i].t) };
            // as the generator judges a sample eye: rays over a sphere that pass the back of a surface first, or meet nothing
            let sphere: Vec<[f32; 4]> = (0..256)
                .map(|i| {
                    let z = 1.0 - (2 * i + 1) as f32 / 256.0;
                    let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
                    let r = (1.0 - z * z).sqrt();
                    [r * cos, r * sin, z, 0.0]
                })
                .collect();
            let id = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
            let (_, counts) = scene.look(&[previsibine::sight::Eye { at: v.eye, pad: 0.0, turn: id }], &sphere, 0);
            println!(
                "eye\t{pose}\t{}\t{}\t{}\t{}\t{}",
                near.map_or("-\t-".into(), |(t, d)| format!("{t:.1}\t{:.2},{:.2},{:.2}", d[0], d[1], d[2])),
                along(4),
                along(21),
                counts[0][0],
                counts[0][1]
            );
        }
        let graph = previs::graph::graph(&m, v, &o.logs);
        // a cell is flushed once per job that walks it
        let mut live: BTreeMap<previs::graph::Key, (bool, usize, usize)> = BTreeMap::new();
        let mut masks: BTreeMap<previs::graph::Key, [u64; 64]> = BTreeMap::new();
        for l in &o.logs {
            for ((key, _, _), mask) in l.flushed.iter().zip(&l.masks) {
                let node = &graph[key];
                let e = live.entry(*key).or_default();
                masks.entry(*key).or_insert([0; 64]).iter_mut().zip(mask).for_each(|(a, b)| *a |= b);
                for (y, row) in mask.iter().enumerate() {
                    for x in (0..GRID as usize).filter(|x| row >> x & 1 == 1) {
                        let seen = (0..SUB * SUB).any(|i| {
                            let j = (y * SUB + i / SUB) * n + x * SUB + i % SUB;
                            enter(&rays[j], node.lo, node.hi).is_some_and(|t| t <= hit[j] + SLACK)
                        });
                        e.0 |= seen;
                        e.1 += 1;
                        e.2 += usize::from(!seen);
                    }
                }
            }
        }
        let draws = |alive: bool| -> BTreeSet<u32> {
            graph.iter().filter(|(k, _)| live[*k].0 == alive).flat_map(|(_, n)| n.draws.iter().copied()).collect()
        };
        if let Some((a, at)) = plane {
            let beyond = |lo: [f32; 3], hi: [f32; 3]| if v.eye[a] < at { lo[a] >= at } else { hi[a] <= at };
            let bx = |lo: [f32; 3], hi: [f32; 3]| [lo, hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join("..");
            let mut over = [0u64; 64];
            let mut cells = 0;
            for (k, node) in graph.iter().filter(|(_, n)| beyond(n.lo, n.hi)) {
                let from: Vec<_> = node.from.iter().filter(|(p, _)| !beyond(graph[*p].lo, graph[*p].hi)).collect();
                if from.is_empty() {
                    continue;
                }
                cells += 1;
                over.iter_mut().zip(&masks[k]).for_each(|(a, b)| *a |= b);
                if list {
                    let from: Vec<_> = from.iter().map(|(p, px)| format!("{}={px}", bx(graph[*p].lo, graph[*p].hi))).collect();
                    let px: u32 = masks[k].iter().map(|r| r.count_ones()).sum();
                    println!("enter\t{pose}\t{}\t{px}\t{}\t{}", bx(node.lo, node.hi), u8::from(live[k].0), from.join(" "));
                }
            }
            let (mut tiles, mut open_tiles, mut all, mut open) = (0, 0, 0, 0);
            let through = |x: usize, y: usize| {
                (0..SUB * SUB)
                    .filter(|i| {
                        let j = (y * SUB + i / SUB) * n + x * SUB + i % SUB;
                        let t = (at - v.eye[a]) / rays[j].dir[a];
                        t > 0.0 && hit[j] + SLACK >= t
                    })
                    .count()
            };
            for (y, row) in over.iter().enumerate().rev().filter(|_| list) {
                // o carried over and crossed by a ray, x carried only, + crossed only
                let tile = |x: usize| match (row >> x & 1 == 1, through(x, y) > 0) {
                    (true, true) => 'o',
                    (true, false) => 'x',
                    (false, true) => '+',
                    _ => '.',
                };
                println!("row\t{pose}\t{y}\t{}", (0..GRID as usize).map(tile).collect::<String>());
            }
            if std::env::var_os("PVB_REACH_STOPS").is_some() {
                // where the middle ray of each tile that is carried over and not crossed ends
                for (y, row) in over.iter().enumerate() {
                    for x in (0..GRID as usize).filter(|&x| row >> x & 1 == 1 && through(x, y) == 0) {
                        let j = (y * SUB + SUB / 2) * n + x * SUB + SUB / 2;
                        let p: [f32; 3] = std::array::from_fn(|k| v.eye[k] + rays[j].dir[k] * hit[j]);
                        println!("stop\t{pose}\t{x}\t{y}\t{:.0}\t{}", hit[j], p.map(|c| format!("{c:.0}")).join(","));
                    }
                }
            }
            for (y, row) in over.iter().enumerate() {
                for x in (0..GRID as usize).filter(|x| row >> x & 1 == 1) {
                    let through = through(x, y);
                    tiles += 1;
                    open_tiles += usize::from(through > 0);
                    all += SUB * SUB;
                    open += through;
                }
            }
            println!("plane\t{pose}\t{cells} cells entered\t{tiles} px\t{open_tiles} with a ray through\t{open} of {all} rays through");
        }
        let (seen, unseen) = (draws(true), draws(false));
        let coarse = |k: &previs::graph::Key| m.items[k.0].axis.is_some();
        if std::env::var_os("PVB_REACH_WHY").is_some() {
            // drawn targets by what it would take to hide them: rays get to the box; none does, but one gets into a cell
            // that lists it under a tile of the target's; only into one elsewhere on the screen; into none
            let by_id: BTreeMap<u32, &previs::model::Target> = m.targets.iter().map(|t| (t.id, t)).collect();
            let mut via: BTreeMap<u32, Vec<previs::graph::Key>> = BTreeMap::new();
            for (k, n) in &graph {
                n.draws.iter().for_each(|d| via.entry(*d).or_default().push(*k));
            }
            // only what the game has loaded: the 5x5 cells around the camera's
            let cell = |x: f32| (x / 4096.0).floor();
            via.retain(|id, _| (0..2).all(|a| (cell((by_id[id].lo[a] + by_id[id].hi[a]) / 2.0) - cell(v.eye[a])).abs() <= 2.0));
            let grown = |lo: [f32; 3], hi: [f32; 3]| (lo.map(|v| v - 1.0), hi.map(|v| v + 1.0));
            use rayon::prelude::*;
            // of a target's cells reached, the shortest way through one: how deep the view gets into it
            let kinds: Vec<(usize, f32)> = via
                .par_iter()
                .map(|(id, cells)| {
                    let t = by_id[id];
                    let (lo, hi) = grown(t.lo, t.hi);
                    let reached: Vec<usize> = (0..rays.len()).filter(|&j| enter(&rays[j], lo, hi).is_some_and(|d| d <= hit[j] + 1.0)).collect();
                    if !reached.is_empty() {
                        return (0, 0.0);
                    }
                    let mut kind = 3;
                    let mut size = f32::INFINITY;
                    for k in cells.iter().filter(|k| live[*k].0) {
                        let n_ = &graph[k];
                        kind = kind.min(2);
                        // rays towards the target's box that get into the cell
                        let through = (0..rays.len()).any(|j| {
                            let (x, y) = (j % n / SUB, j / n / SUB);
                            masks[k][y] >> x & 1 == 1 && enter(&rays[j], lo, hi).is_some() && enter(&rays[j], n_.lo, n_.hi).is_some_and(|d| d <= hit[j] + SLACK)
                        });
                        if through {
                            kind = 1;
                            size = size.min((0..3).map(|a| n_.hi[a] - n_.lo[a]).fold(0.0, f32::max));
                        }
                    }
                    (kind, size)
                })
                .collect();
            // of those no ray gets to, how much larger their box has to be for one to
            let mut grow = [0usize; 6];
            const BY: [f32; 5] = [32.0, 64.0, 128.0, 256.0, 512.0];
            let ids: Vec<u32> = via.keys().copied().collect();
            let at: Vec<usize> = ids
                .par_iter()
                .zip(&kinds)
                .filter(|(_, k)| k.0 != 0)
                .map(|(id, _)| {
                    let t = by_id[id];
                    BY.iter().position(|g| (0..rays.len()).any(|j| enter(&rays[j], t.lo.map(|v| v - g), t.hi.map(|v| v + g)).is_some_and(|d| d <= hit[j] + 1.0))).unwrap_or(5)
                })
                .collect();
            let far_ids = ids.iter().zip(&kinds).filter(|(_, k)| k.0 != 0).map(|(id, _)| *id).zip(at.iter().copied());
            for (id, i) in far_ids.filter(|x| x.1 >= 2) {
                // hidden by over 64 units: what draws it
                let t = by_id[&id];
                let near = |k: &previs::graph::Key| {
                    let c = &graph[k];
                    (0..3).map(|a| (c.lo[a] - t.hi[a]).max(t.lo[a] - c.hi[a]).max(0.0)).fold(0.0, f32::max)
                };
                let side = |k: &previs::graph::Key| (0..3).map(|a| graph[k].hi[a] - graph[k].lo[a]).fold(0.0, f32::max);
                let of = &via[&id];
                let best = of.iter().min_by(|a, b| (coarse(a), near(a) > 33.0, !live[*a].0).cmp(&(coarse(b), near(b) > 33.0, !live[*b].0)).then(side(a).total_cmp(&side(b)))).expect("drawn");
                println!(
                    "far\t{pose}\t{id:08x}\tgrow {i}\tdistance {:.0}\tsize {:.0}\t{}\t{}\t{}\tside {:.0}\tcells {}\tpx {}",
                    previs::query::dist(v.eye, t.lo, t.hi),
                    (0..3).map(|a| t.hi[a] - t.lo[a]).fold(0.0, f32::max),
                    if coarse(best) { "coarse" } else { "leaf" },
                    if near(best) > 33.0 { "remote" } else { "beside" },
                    if live[best].0 { "live" } else { "dead" },
                    side(best),
                    of.len(),
                    graph[best].pixels
                );
            }
            at.into_iter().for_each(|i| grow[i] += 1);
            println!("grow\t{pose}\tfirst reached grown by 32, 64, 128, 256, 512, more: {grow:?}");
            let count = |k: usize| kinds.iter().filter(|x| x.0 == k).count();
            let small = |to: f32| kinds.iter().filter(|x| x.0 == 1 && x.1 <= to).count();
            println!("why\t{pose}\tdrawn {}\tbox reached {}\tcell reached under it {} (<=256 {} <=512 {} <=1024 {})\tcell reached elsewhere {}\tno cell reached {}", kinds.len(), count(0), count(1), small(256.0), small(512.0), small(1024.0), count(2), count(3));
        }
        let only: BTreeSet<u32> = unseen.difference(&seen).copied().collect();
        let leaf_only = graph.iter().filter(|(k, _)| !live[*k].0 && !coarse(k)).flat_map(|(_, n)| n.draws.iter()).filter(|d| only.contains(d)).collect::<BTreeSet<_>>().len();
        let coarse_cells = live.keys().filter(|k| coarse(k)).count();
        let coarse_dead = live.iter().filter(|(k, l)| coarse(k) && !l.0).count();
        let dead = live.values().filter(|l| !l.0).count();
        let (px, dead_px) = live.values().fold((0, 0), |a, l| (a.0 + l.1, a.1 + l.2));
        println!(
            "{pose}\tok\t{}\t{dead}\t{}\t{}\t{dead_px}\t{px}\t{coarse_cells}\t{coarse_dead}\t{leaf_only}",
            live.len(),
            seen.union(&unseen).count(),
            unseen.difference(&seen).count()
        );
        if std::env::var_os("PVB_REACH_ENDS").is_some() {
            // rays that get into a cell and end in it short of a cell it leads to
            let mut ends: BTreeMap<previs::graph::Key, (BTreeSet<usize>, BTreeSet<previs::graph::Key>)> = BTreeMap::new();
            for &(a, b, _) in o.logs.iter().flat_map(|l| &l.steps) {
                let (Some(ma), Some(mb)) = (masks.get(&a), masks.get(&b)) else { continue };
                let (na, nb) = (&graph[&a], &graph[&b]);
                for y in 0..GRID as usize {
                    let row = ma[y] & mb[y];
                    for x in (0..GRID as usize).filter(|x| row >> x & 1 == 1) {
                        for i in 0..SUB * SUB {
                            let j = (y * SUB + i / SUB) * n + x * SUB + i % SUB;
                            let (Some(ta), Some(tb)) = (enter(&rays[j], na.lo, na.hi), enter(&rays[j], nb.lo, nb.hi)) else { continue };
                            if ta <= hit[j] && hit[j] + SLACK < tb && ta <= tb {
                                let e = ends.entry(a).or_default();
                                e.0.insert(j);
                                e.1.insert(b);
                            }
                        }
                    }
                }
            }
            if built.is_some() {
                let mut kinds = [[0usize; 7]; 2];
                for (js, next) in ends.values() {
                    let dead = usize::from(next.iter().any(|b| !live[b].0));
                    for &j in js {
                        let p: [f32; 3] = std::array::from_fn(|c| rays[j].origin[c] + rays[j].dir[c] * (hit[j] + 4.0));
                        kinds[dead][kind(p)] += 1;
                    }
                }
                // outside the grid, then free and solid voxels in open, solid and sealed cells
                println!("grid\t{pose}\t{:?}\t{:?}", kinds[0], kinds[1]);
            }
            for (k, (js, next)) in &ends {
                let node = &graph[k];
                let at = |j: usize| -> [f32; 3] { std::array::from_fn(|c| rays[j].origin[c] + rays[j].dir[c] * hit[j]) };
                let pts: Vec<String> = js.iter().step_by((js.len() / 6).max(1)).map(|&j| at(j).map(|x| format!("{x:.0}")).join(",")).collect();
                println!(
                    "end\t{pose}\t{}:{}\t{:.0}\t{}\t{}\t{}\t{}\t{}",
                    k.0,
                    k.1,
                    node.distance,
                    [node.lo, node.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                    js.len(),
                    next.len(),
                    next.iter().filter(|b| !live[*b].0).count(),
                    pts.join(" ")
                );
            }
        }
        if std::env::var_os("PVB_REACH_WALK").is_some() {
            for (k, n) in &graph {
                let from: Vec<_> = n.from.iter().map(|((i, c), px)| format!("{i}:{c}={px}")).collect();
                println!(
                    "walk\t{pose}\t{}:{}\t{}\t{:.0}\t{}\t{}\t{}\t{}",
                    k.0,
                    k.1,
                    if live[k].0 { "live" } else { "dead" },
                    n.distance,
                    [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                    n.pixels,
                    n.draws.len(),
                    from.join(" ")
                );
            }
        }
        if std::env::var_os("PVB_REACH_LEAKS").is_some() {
            // per step from a live cell into a dead one: the dead cells it leads on to and what only they draw
            let mut next: BTreeMap<previs::graph::Key, BTreeSet<previs::graph::Key>> = BTreeMap::new();
            for &(a, b, _) in o.logs.iter().flat_map(|l| &l.steps) {
                if live.contains_key(&a) && live.get(&b).is_some_and(|l| !l.0) {
                    next.entry(a).or_default().insert(b);
                }
            }
            let mut leaks = Vec::new();
            for (a, to) in next.iter().filter(|(a, _)| live[*a].0) {
                for b in to {
                    let (mut seen_cells, mut stack) = (BTreeSet::from([*b]), vec![*b]);
                    while let Some(c) = stack.pop() {
                        for d in next.get(&c).into_iter().flatten() {
                            if seen_cells.insert(*d) {
                                stack.push(*d);
                            }
                        }
                    }
                    let draws: BTreeSet<u32> = seen_cells.iter().flat_map(|c| graph[c].draws.iter().copied()).filter(|d| only.contains(d)).collect();
                    leaks.push((draws.len(), seen_cells.len(), *a, *b));
                }
            }
            leaks.sort_by(|x, y| y.cmp(x));
            let show = |k: &previs::graph::Key| {
                let n = &graph[k];
                let from: Vec<_> = n.from.iter().map(|((i, c), px)| format!("{i}:{c}={px}")).collect();
                format!("{}:{}\t{:.0}\t{}\t{} px from {}", k.0, k.1, n.distance, [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."), n.pixels, from.join(" "))
            };
            for (draws, cells, a, b) in leaks.iter().take(24) {
                println!("leak\t{pose}\t{draws}\t{cells}\t{}\t{}", show(a), show(b));
            }
        }
        if list {
            for (k, node) in graph.iter().filter(|(k, _)| !live[*k].0) {
                // where the rays under its coverage end against the live cell that gives it the most
                let parent = node.from.iter().filter(|(p, _)| live[*p].0).max_by_key(|(_, px)| **px).map(|(p, _)| &graph[p]);
                let (mut ends, mut at) = ([0usize; 3], None);
                if let Some(p) = parent {
                    for (y, row) in masks[k].iter().enumerate() {
                        for x in (0..GRID as usize).filter(|x| row >> x & 1 == 1) {
                            for i in 0..SUB * SUB {
                                let j = (y * SUB + i / SUB) * n + x * SUB + i % SUB;
                                let r = &rays[j];
                                match enter(r, p.lo, p.hi) {
                                    None => ends[2] += 1,
                                    Some(t) if hit[j] < t => ends[0] += 1,
                                    Some(_) => {
                                        ends[1] += 1;
                                        at = at.or(Some(std::array::from_fn::<f32, 3, _>(|c| r.origin[c] + r.dir[c] * hit[j])));
                                    }
                                }
                            }
                        }
                    }
                }
                let ends = format!("{} {} {} {}", ends[0], ends[1], ends[2], at.map_or("-".into(), |p| p.map(|x| format!("{x:.0}")).join(",")));
                let from: Vec<_> = node.from.iter().map(|((i, c), px)| format!("{i}:{c}={px}{}", if live[&(*i, *c)].0 { "" } else { "d" })).collect();
                println!(
                    "cell\t{pose}\t{}:{}\t{}\t{:.0}\t{}\t{}\t{}\t{}\t{}\t{ends}",
                    k.0,
                    k.1,
                    node.hops.map_or("-".into(), |h| h.to_string()),
                    node.distance,
                    [node.lo, node.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                    node.pixels,
                    node.draws.len(),
                    node.draws.iter().filter(|d| !seen.contains(d)).count(),
                    from.join(" ")
                );
            }
        }
    }
    Ok(())
}

/// How far along a ray it enters a box, if it does.
fn enter(r: &Ray, lo: [f32; 3], hi: [f32; 3]) -> Option<f32> {
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for k in 0..3 {
        let (a, b) = ((lo[k] - r.origin[k]) / r.dir[k], (hi[k] - r.origin[k]) / r.dir[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    (t0 <= t1).then_some(t0)
}

pub fn depth(refs_tsv: &str, tomes: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let views: Vec<_> = poses.iter().map(|p| previs::view(p)).collect::<Result<_, _>>()?;
    let g = occluders(refs_tsv, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    let n = GRID as usize * SUB;
    println!("pose\tstatus\trays\tshort\tshort px\tunwritten\tworst\tover 128\tover 512\tbodies");
    let mut sum = [0usize; 3];
    for ((pose, v), depth) in poses.iter().zip(&views).zip(previs::depths(tomes, &views)?) {
        let Some(depth) = depth else {
            println!("{pose}\tFAIL\t0\t0\t0\t0\t0\t0\t0\t0");
            continue;
        };
        let rays = rays(v);
        let (mut hit, mut short, mut unwritten, mut worst, mut over, mut bodies) = (0usize, 0usize, 0usize, 0.0f32, [0usize; 2], 0usize);
        let far = |z: f32| if z >= 1.0 { f32::INFINITY } else { v.near * v.far / (v.far - z * (v.far - v.near)) };
        for (i, (r, h)) in rays.iter().zip(scene.cast(&rays)).enumerate() {
            if h.tri == NONE {
                continue;
            }
            hit += 1;
            let z = depth[i / n / SUB * GRID as usize + i % n / SUB];
            let w = far(z);
            let real = h.t * (0..3).map(|k| r.dir[k] * v.fwd[k]).sum::<f32>();
            if real > w + SLACK {
                short += 1;
                unwritten += usize::from(z == 0.0);
                worst = worst.max(real - w);
                over[0] += usize::from(real > w + 128.0);
                over[1] += usize::from(real > w + 512.0);
                // a body there is hidden when nothing under its box is written as far as its near side
                let g = GRID as usize;
                let (cx, cy) = ((i % n) as f32 / SUB as f32, (i / n) as f32 / SUB as f32);
                let (hw, hh) = (BODY[0] / (real * v.tx) * g as f32 / 2.0, BODY[1] / (real * v.ty) * g as f32 / 2.0);
                let span = |c: f32, h: f32| ((c - h).max(0.0) as usize, ((c + h) as usize).min(g - 1));
                let ((x0, x1), (y0, y1)) = (span(cx, hw), span(cy, hh));
                let seen = (y0..=y1).any(|y| (x0..=x1).any(|x| far(depth[y * g + x]) >= real - BODY[2]));
                bodies += usize::from(!seen);
            }
        }
        let px = short * 1920 * 1080 / (n * n);
        println!("{pose}\tok\t{hit}\t{short}\t{px}\t{unwritten}\t{worst:.0}\t{}\t{}\t{bodies}", over[0], over[1]);
        sum = [sum[0] + hit, sum[1] + short, sum[2] + px];
    }
    eprintln!("{} rays on surfaces, {} past the depth written ({} px at 1080p)", sum[0], sum[1], sum[2]);
    Ok(())
}
