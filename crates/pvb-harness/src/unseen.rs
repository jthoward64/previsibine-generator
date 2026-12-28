// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a view draws targets that show no pixel: what real rays do in the cells that draw each.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use previsibine::scene::Tri;
use previsibine::sight::{NONE, Ray};
use rayon::prelude::*;

use crate::previs::coverage::GRID;
use crate::previs::graph::Key;
use crate::previs::query::{Options, query, target_rect};
use crate::{depth, pixels, previs};

/// Rays along each side of a coverage pixel.
const SUB: usize = 4;
/// Units before the occluder that ends it a ray must be in a cell to count as getting there: the solid by a surface is
/// given to cells on either side.
const SHORT: f32 = 8.0;
/// Units between the points of a ray whose cells are looked up.
const STEP: f32 = 8.0;
/// A ray stopped this near a cell's box was on its way in.
const NEAR: f32 = 96.0;

struct Walked {
    lo: [f32; 3],
    hi: [f32; 3],
    mask: [u64; 64],
    coarse: bool,
}

/// Where a ray is inside a box.
fn span(r: &Ray, lo: [f32; 3], hi: [f32; 3]) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for k in 0..3 {
        let (a, b) = ((lo[k] - r.origin[k]) / r.dir[k], (hi[k] - r.origin[k]) / r.dir[k]);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    (t0 <= t1).then_some((t0, t1))
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The nearest of `tris` on each ray, from either side, and the side: 1 or -1 by the winding seen.
fn raster(v: &previs::query::View, rays: &[Ray], tris: &[Tri], out: &mut [f32], side: &mut [i8]) {
    let n = GRID as usize * SUB;
    for t in tris {
        let c = t.map(|p| {
            let d = sub(p, v.eye);
            (dot(d, v.right), dot(d, v.up), dot(d, v.fwd))
        });
        let (x, y) = if c.iter().any(|c| c.2 < 1.0) {
            ((0, n), (0, n))
        } else {
            let range = |f: &dyn Fn(&(f32, f32, f32)) -> f32| {
                let s = c.each_ref().map(|c| (f(c) + 1.0) * 0.5 * n as f32 - 0.5);
                let (lo, hi) = (s[0].min(s[1]).min(s[2]), s[0].max(s[1]).max(s[2]));
                ((lo.floor().max(0.0) as usize).min(n), ((hi.ceil() + 1.0).max(0.0) as usize).min(n))
            };
            (range(&|c| c.0 / (c.2 * v.tx)), range(&|c| c.1 / (c.2 * v.ty)))
        };
        let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
        let s = sub(v.eye, t[0]);
        let q = cross(s, e1);
        for j in (y.0..y.1).flat_map(|y| (x.0..x.1).map(move |x| y * n + x)) {
            let d = rays[j].dir;
            let p = cross(d, e2);
            let det = dot(e1, p);
            if det.abs() < 1e-12 {
                continue;
            }
            let inv = 1.0 / det;
            let u = dot(s, p) * inv;
            let w = dot(d, q) * inv;
            if u < 0.0 || w < 0.0 || u + w > 1.0 {
                continue;
            }
            let at = dot(e2, q) * inv;
            if at > 0.0 && at < out[j] {
                out[j] = at;
                side[j] = if det > 0.0 { 1 } else { -1 };
            }
        }
    }
}

/// Per pose a line `pose`, then one per target the tome draws there, tab separated: the pose, its id, pixels seen, whether
/// past the distance `vanilla` (a tome, or `-`) gives it, triangles, box diagonal, distance, leaf cells listing it, cells
/// drawing it and the coarse ones among them, then counts over the sub-pixel rays of the pixels where those cells'
/// coverage meets its rect: rays; those not in the cell whose box they miss too; those in the cell before their occluder,
/// as the tome's locators place them; of these the ones that meet the target before an occluder (and of those from the
/// front, and with other drawn geometry before it), behind the occluder that ends the ray in that cell, behind one past
/// the cell, and not at all; of the rays not in the cell those in a cell that led to it, those of them stopped within
/// [`NEAR`] of the cell's box, and the rest; then the least depth of the target behind the first occluder over its rect and
/// over the coverage, the drawing cell most rays are in with its box, and the target's box.
/// `clips` gives each pose's view as [`previs::view`] takes it, or `-` for the poses themselves.
pub fn run(refs: &str, tome: &str, vanilla: &str, poses: &str, clips: &str, archives: &[String]) -> Result<(), String> {
    let poses: Vec<String> = poses.split(';').map(str::to_owned).collect();
    let clips: Vec<String> = if clips == "-" { poses.clone() } else { clips.split(';').map(str::to_owned).collect() };
    if clips.len() != poses.len() {
        return Err(format!("{} views for {} poses", clips.len(), poses.len()));
    }
    let views: Vec<_> = clips.iter().map(|p| previs::view(p)).collect::<Result<_, _>>()?;
    let (m, _) = previs::load(tome)?;
    // a leaf cell's cells in the coarse blocks over it, which the tome says for tiles on its sides only
    let told = previs::model::Model::load(&std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))?)?.lifts;
    let mut parent = vec![usize::MAX; m.items.len()];
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_some()) {
        it.children.iter().for_each(|&c| parent[c] = i);
    }
    let above: Vec<Vec<usize>> = (0..m.items.len())
        .map(|i| {
            let (mut out, mut a) = (Vec::new(), parent[i]);
            while a != usize::MAX {
                if m.items[a].block.is_some() {
                    out.push(a);
                }
                a = parent[a];
            }
            out
        })
        .collect();
    eprintln!("{} of {} leaf tiles name their cells' coarse cells", told.len(), m.items.iter().filter(|i| i.axis.is_none() && i.block.is_some()).count());
    let limits: HashMap<u32, f32> = if vanilla == "-" { HashMap::new() } else { previs::load(vanilla)?.0.targets.iter().map(|t| (t.id, t.dist2.1)).collect() };
    let data = std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))?;
    let tids: Vec<u32> = uvd::Tome::parse(&data).map_err(|e| e.to_string())?.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let by_id: HashMap<u32, usize> = m.targets.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let (seen, drawn_tris) = pixels::seen_and_triangles(refs, tome, &poses, archives)?;
    let mut of: Vec<Vec<Tri>> = vec![Vec::new(); m.targets.len()];
    let mut every: Vec<Tri> = Vec::with_capacity(drawn_tris.len());
    for (id, t, _) in &drawn_tris {
        every.push(*t);
        if let Some(&i) = tids.get(*id as usize).and_then(|id| by_id.get(id)) {
            of[i].push(*t);
        }
    }
    let mut listed = vec![0u32; m.targets.len()];
    for b in m.blocks.iter().filter(|b| m.items[b.item].axis.is_none()) {
        b.cells.iter().flat_map(|c| &c.targets).for_each(|&t| listed[t as usize] += 1);
    }
    let g = depth::occluders(refs, archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    let scene = gpu.scene(&g);
    let blocks: HashMap<usize, usize> = m.items.iter().enumerate().filter_map(|(i, it)| Some((i, it.block?))).collect();
    let n = GRID as usize * SUB;
    for ((pose, v), seen) in poses.iter().zip(&views).zip(&seen) {
        let o = query(&m, v, &Options { log: true, ..Default::default() });
        if o.fail.is_some() {
            println!("pose\t{pose}\tFAIL");
            continue;
        }
        let rays = depth::rays(v);
        let occ: Vec<f32> = scene.cast(&rays).iter().map(|h| if h.tri == NONE { f32::INFINITY } else { h.t }).collect();
        let all = every
            .par_chunks(20_000)
            .map(|c| {
                let (mut d, mut s) = (vec![f32::INFINITY; n * n], vec![0i8; n * n]);
                raster(v, &rays, c, &mut d, &mut s);
                d
            })
            .reduce(|| vec![f32::INFINITY; n * n], |a, b| a.iter().zip(&b).map(|(x, y)| x.min(*y)).collect());
        let mut cells: BTreeMap<Key, Walked> = BTreeMap::new();
        let mut via: HashMap<usize, BTreeSet<Key>> = HashMap::new();
        for l in &o.logs {
            for ((key, _, drew), mask) in l.flushed.iter().zip(&l.masks) {
                let c = cells.entry(*key).or_insert_with(|| {
                    let b = &m.blocks[blocks[&key.0]];
                    let c = &b.cells[key.1 as usize];
                    Walked {
                        lo: std::array::from_fn(|k| f32::from(c.q[k].0) * b.s[k] + b.lo[k]),
                        hi: std::array::from_fn(|k| f32::from(c.q[k].1) * b.s[k] + b.lo[k]),
                        mask: [0; 64],
                        coarse: m.items[key.0].axis.is_some(),
                    }
                });
                c.mask.iter_mut().zip(mask).for_each(|(a, b)| *a |= b);
                drew.iter().for_each(|&t| {
                    via.entry(t).or_default().insert(*key);
                });
            }
        }
        // per ray, where it is in each walked cell before its occluder, by the tome's own locators
        let walked: std::collections::HashSet<usize> = cells.keys().map(|k| k.0).collect();
        let through: Vec<HashMap<Key, (f32, f32)>> = rays
            .par_iter()
            .zip(&occ)
            .map(|(r, &end)| {
                let mut out: HashMap<Key, (f32, f32)> = HashMap::new();
                let mut t = 0.0;
                while t <= end.min(60_000.0) {
                    let p: [f32; 3] = std::array::from_fn(|k| r.origin[k] + r.dir[k] * t);
                    let mut i = 0;
                    while let Some(a) = m.items[i].axis {
                        i = m.items[i].children[usize::from(p[a] >= m.items[i].split)];
                    }
                    let Some(b) = m.items[i].block else {
                        t += STEP;
                        continue;
                    };
                    for c in m.blocks[b].cells_at(p) {
                        let mut put = |k: Key| _ = out.entry(k).and_modify(|s: &mut (f32, f32)| s.1 = t).or_insert((t, t));
                        put((i, c));
                        if let Some(l) = told.get(&i) {
                            l.anc.iter().zip(&l.cells[c as usize]).filter(|(a, _)| walked.contains(a)).for_each(|(&a, &c)| put((a, c)));
                        }
                    }
                    // else a free point is in every coarse cell whose box holds it
                    if !told.contains_key(&i) && !m.blocks[b].cells_at(p).is_empty() {
                        for &a in &above[i] {
                            for (k, _) in cells.range((a, 0)..(a + 1, 0)).filter(|(_, w)| (0..3).all(|x| w.lo[x] <= p[x] && p[x] <= w.hi[x])) {
                                out.entry(*k).and_modify(|s: &mut (f32, f32)| s.1 = t).or_insert((t, t));
                            }
                        }
                    }
                    t += STEP;
                }
                out
            })
            .collect();
        let mut before: HashMap<Key, BTreeSet<Key>> = HashMap::new();
        for &(a, b, _) in o.logs.iter().flat_map(|l| &l.steps).filter(|(a, b, _)| a != b) {
            before.entry(b).or_default().insert(a);
        }
        let drawn: Vec<usize> = (0..m.targets.len()).filter(|&i| o.visible[i]).collect();
        let px = |ti: usize| tids.iter().position(|&id| id == m.targets[ti].id).and_then(|i| seen.get(&(i as u32))).copied().unwrap_or(0);
        let holes = seen.keys().filter(|&&i| tids.get(i as usize).and_then(|id| by_id.get(id)).is_some_and(|&t| !o.visible[t])).count();
        let got: std::collections::HashSet<Key> = through.iter().zip(&occ).flat_map(|(h, &end)| h.iter().filter(move |(_, s)| s.0 <= end - SHORT).map(|(k, _)| *k)).filter(|k| cells.contains_key(k)).collect();
        println!(
            "pose\t{pose}\tok\tdrawn {}\tseen {}\tseen undrawn {holes}\tcells {}\tcoarse {}\tcells a ray gets to {}\tcoarse of those {}",
            drawn.len(),
            drawn.iter().filter(|&&t| px(t) > 0).count(),
            cells.len(),
            cells.values().filter(|c| c.coarse).count(),
            got.len(),
            got.iter().filter(|k| cells[*k].coarse).count()
        );
        let lines: Vec<String> = drawn
            .par_iter()
            .map(|&ti| {
                let t = &m.targets[ti];
                let d2: f32 = (0..3).map(|k| (v.eye[k].clamp(t.lo[k], t.hi[k]) - v.eye[k]).powi(2)).sum();
                let limited = limits.get(&t.id).is_some_and(|&l| d2 >= l);
                let rect = target_rect(v, t.lo, t.hi);
                let (mut tt, mut side) = (vec![f32::INFINITY; n * n], vec![0i8; n * n]);
                raster(v, &rays, &of[ti], &mut tt, &mut side);
                // rays, miss, live, open, open front, open behind drawn, in, far, box, led, led near, leak
                let mut c = [0u32; 12];
                let (mut behind, mut behind_cov) = (f32::INFINITY, f32::INFINITY);
                let mut best: Option<(u32, Key)> = None;
                let keys = via.get(&ti).cloned().unwrap_or_default();
                let subs = |x: i32, y: i32| (0..SUB * SUB).map(move |i| (y as usize * SUB + i / SUB) * n + x as usize * SUB + i % SUB);
                let inside = (rect.y0.max(0)..rect.y1.min(GRID)).flat_map(|y| (rect.x0.max(0)..rect.x1.min(GRID)).map(move |x| (x, y)));
                for (x, y) in inside.clone() {
                    for j in subs(x, y).filter(|&j| tt[j].is_finite()) {
                        behind = behind.min((tt[j] - occ[j]).max(0.0));
                    }
                }
                for key in &keys {
                    let cell = &cells[key];
                    let mut live = 0;
                    for (x, y) in inside.clone().filter(|&(x, y)| cell.mask[y as usize] >> x & 1 == 1) {
                        for j in subs(x, y) {
                            c[0] += 1;
                            if tt[j].is_finite() {
                                behind_cov = behind_cov.min((tt[j] - occ[j]).max(0.0));
                            }
                            let got = |k: &Key| through[j].get(k).filter(|s| s.0 <= occ[j] - SHORT).copied();
                            if let Some((_, out)) = got(key) {
                                c[2] += 1;
                                live += 1;
                                if !tt[j].is_finite() {
                                    c[8] += 1;
                                } else if tt[j] <= occ[j] + 1.0 {
                                    c[3] += 1;
                                    c[4] += u32::from(side[j] > 0);
                                    c[5] += u32::from(all[j] < tt[j] - 1.0);
                                } else if out >= occ[j] - 32.0 {
                                    c[6] += 1;
                                } else {
                                    c[7] += 1;
                                }
                            } else {
                                let led = before.get(key).into_iter().flatten().any(|p| cells.get(p).is_some_and(|w| w.mask[y as usize] >> x & 1 == 1) && got(p).is_some());
                                let ent = span(&rays[j], cell.lo, cell.hi).map(|s| s.0);
                                c[1] += u32::from(ent.is_none());
                                if led {
                                    c[9] += 1;
                                    c[10] += u32::from(ent.is_some_and(|e| e - occ[j] <= NEAR));
                                } else {
                                    c[11] += 1;
                                }
                            }
                        }
                    }
                    if best.is_none_or(|(n, _)| live > n) {
                        best = Some((live, *key));
                    }
                }
                let at = best.map_or(String::new(), |(_, k)| {
                    let w = &cells[&k];
                    format!("{}:{} {}..{}", k.0, k.1, w.lo.map(|x| format!("{x:.0}")).join(","), w.hi.map(|x| format!("{x:.0}")).join(","))
                });
                format!(
                    "{pose}\t{:08x}\t{}\t{}\t{}\t{:.0}\t{:.0}\t{}\t{}\t{}\t{}\t{behind:.0}\t{behind_cov:.0}\t{at}\t{}..{}",
                    t.id,
                    px(ti),
                    u8::from(limited),
                    of[ti].len(),
                    (0..3).map(|k| (t.hi[k] - t.lo[k]).powi(2)).sum::<f32>().sqrt(),
                    d2.sqrt(),
                    listed[ti],
                    keys.len(),
                    keys.iter().filter(|k| cells[*k].coarse).count(),
                    c.map(|x| x.to_string()).join("\t"),
                    t.lo.map(|x| format!("{x:.0}")).join(","),
                    t.hi.map(|x| format!("{x:.0}")).join(",")
                )
            })
            .collect();
        lines.iter().for_each(|l| println!("{l}"));
    }
    Ok(())
}

/// From spots where someone could stand, as [`previsibine::sight::stand`] finds `eyes` of them in the drawn scene, `rays`
/// each: per tome target its id, the farthest its box is from an eye that sees it (0: none does), the rays that meet it,
/// and whether some of it is see-through, alpha tested or a decal. Such triangles stop no ray; they are seen where one
/// is the first of them before an opaque surface, or, in a second scene where they do stop rays, the first surface of
/// all, a quarter unit off their plane either way so that a decal comes before what it lies on.
/// An eye counts when at most a quarter of its rays pass the back of a surface first or meet nothing.
pub fn farthest(refs: &str, tome: &str, eyes: &str, rays: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::sight::{Eye, Geometry, Sampling, Surfaces, normal, stand};
    let (n_eyes, n_rays): (usize, usize) = if eyes == "ranges" || eyes == "limits" || eyes == "probe" { (0, 0) } else { (eyes.parse().map_err(|e| format!("{eyes}: {e}"))?, rays.parse().map_err(|e| format!("{rays}: {e}"))?) };
    let (m, _) = previs::load(tome)?;
    let data = std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))?;
    let tids: Vec<u32> = uvd::Tome::parse(&data).map_err(|e| e.to_string())?.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let by_id: HashMap<u32, usize> = m.targets.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
    let (_, tris) = pixels::seen_and_triangles(refs, tome, &[], archives)?;
    let mut g = Geometry { fixed: vec![true; m.targets.len()], ..Default::default() };
    let mut all = Geometry { fixed: vec![true; m.targets.len()], ..Default::default() };
    let mut soft = vec![false; m.targets.len()];
    for (id, t, kind) in &tris {
        let target = tids.get(*id as usize).and_then(|id| by_id.get(id)).map_or(NONE, |&i| i as u32);
        let put = |s: &mut Surfaces, t: Tri| {
            s.tris.push(t);
            s.target.push(target);
        };
        match kind {
            0 => {
                put(&mut g.opaque, *t);
                put(&mut all.opaque, *t);
            }
            1 => {
                for s in [&mut g.sheets, &mut all.sheets] {
                    put(s, *t);
                    put(s, [t[0], t[2], t[1]]);
                }
            }
            _ => {
                put(&mut g.soft, *t);
                let n = normal(t);
                let len = n.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-9);
                for side in [0.25, -0.25] {
                    let o = t.map(|v| std::array::from_fn(|k| v[k] + n[k] / len * side));
                    put(&mut all.sheets, if side > 0.0 { o } else { [o[0], o[2], o[1]] });
                }
                if target != NONE {
                    soft[target as usize] = true;
                }
            }
        }
    }
    let gpu = previsibine::gpu::Gpu::new()?;
    // `limits` for the eyes: the limit the builder would give each target, `rays` as times,plus
    if eyes == "limits" {
        let (times, plus) = rays.split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))).ok_or("limits takes times,plus")?;
        let boxes: Vec<_> = m.targets.iter().map(|t| previsibine::cells::WBox { min: t.lo, max: t.hi }).collect();
        let far = previsibine::sight::limits(&gpu.scene(&g), &g, &boxes, &previsibine::cells::WBox { min: m.aabb.min, max: m.aabb.max }, times, plus, std::env::var_os("PVB_LIMIT_WHY").is_some());
        for ((t, f), s) in m.targets.iter().zip(&far).zip(&soft) {
            println!("{:08x}\t{:.0}\t{}\t{}", t.id, f.unwrap_or(0.0), u8::from(f.is_some()), u8::from(*s));
        }
        return Ok(());
    }
    // `probe` for the eyes: what stands between each of `rays` (x,y,z;...) and the targets of PVB_LIMIT_IDS in this scene
    if eyes == "probe" {
        let ids: Vec<u32> = std::env::var("PVB_LIMIT_IDS").unwrap_or_default().split(',').filter_map(|i| u32::from_str_radix(i, 16).ok()).collect();
        let which: Vec<usize> = ids.iter().filter_map(|i| m.targets.iter().position(|t| t.id == *i)).collect();
        let boxes: Vec<_> = m.targets.iter().map(|t| previsibine::cells::WBox { min: t.lo, max: t.hi }).collect();
        let asked: Vec<_> = which.iter().map(|&i| boxes[i]).collect();
        for at in rays.split(';') {
            let v: Vec<f32> = at.split(',').filter_map(|c| c.parse().ok()).collect();
            let e = [v[0], v[1], v[2]];
            let (seen, text) = previsibine::sight::probe(&gpu, &g, &boxes, &previsibine::cells::WBox { min: m.aabb.min, max: m.aabb.max }, e);
            println!("{text}");
            for (&i, (through, by)) in which.iter().zip(previsibine::sight::blockers(&gpu, &g, &asked, e)) {
                let by: Vec<String> = by.iter().map(|(t, n, d)| format!("{}:{n}@{d:.0}", m.targets.get(*t as usize).map_or("none".into(), |t| format!("{:08x}", t.id)))).collect();
                println!("  to {:08x} met {} aimed {}: {through} of 125 through; in the way {}", m.targets[i].id, seen[i].0, seen[i].1, by.join(" "));
            }
        }
        return Ok(());
    }
    // `ranges` for the eyes: the farthest standing eye each target is seen by, lines from its own triangles; `rays` as eyes,area,most,least
    if eyes == "ranges" {
        let a: Vec<f32> = rays.split(',').filter_map(|v| v.parse().ok()).collect();
        let [n, area, most, least] = a[..] else { return Err("ranges takes eyes,area,most,least".into()) };
        let scene = gpu.scene(&g);
        let at = previsibine::sight::indoors(&scene, &g, &previsibine::cells::WBox { min: m.aabb.min, max: m.aabb.max }, n as usize);
        let at: Vec<[f32; 3]> = match std::env::var("PVB_RANGES_AT") {
            Ok(v) => vec![std::array::from_fn(|k| v.split(',').nth(k).and_then(|x| x.parse().ok()).unwrap_or(0.0))],
            Err(_) => at,
        };
        eprintln!("{} eyes", at.len());
        if let Ok(f) = std::env::var("PVB_RANGES_EYES") {
            std::fs::write(&f, at.iter().map(|e| format!("{:.1}\t{:.1}\t{:.1}\n", e[0], e[1], e[2])).collect::<String>()).map_err(|e| format!("{f}: {e}"))?;
        }
        let boxes: Vec<_> = m.targets.iter().map(|t| previsibine::cells::WBox { min: t.lo, max: t.hi }).collect();
        let t = std::time::Instant::now();
        let far = previsibine::sight::ranges(&gpu, &g, &boxes, &at, area, most as usize, |_| Some(least));
        eprintln!("ranges in {:?}", t.elapsed());
        for ((t, f), s) in m.targets.iter().zip(&far).zip(&soft) {
            let (d, e) = f.unwrap_or_default();
            println!("{:08x}\t{:.0}\t{}\t{}\t{:.1},{:.1},{:.1}", t.id, d.ceil(), u8::from(f.is_some()), u8::from(*s), e[0], e[1], e[2]);
        }
        return Ok(());
    }
    let scene = gpu.scene(&g);
    let s = Sampling { eyes: n_eyes, rays: n_rays, seed: 1, enclosed: true, high: (0.25, 250.0), back: 0.25, aims: 0, near: (0, 0.0), size: 0.0, rounds: 0 };
    let spots = stand(&scene, &g, &previsibine::cells::WBox { min: m.aabb.min, max: m.aabb.max }, &s);
    let dirs: Vec<[f32; 4]> = (0..n_rays)
        .map(|i| {
            let z = 1.0 - (2 * i + 1) as f32 / n_rays as f32;
            let (sin, cos) = ((i as f64 * 2.399_963_229_728_653 % std::f64::consts::TAU) as f32).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * cos, r * sin, z, 0.0]
        })
        .collect();
    let mut far = vec![(0.0f32, 0u64); m.targets.len()];
    let mut kept = vec![false; spots.len()];
    let both = [scene, gpu.scene(&all)];
    for (pass, scene) in both.iter().enumerate() {
        for (b, chunk) in spots.chunks(4096).enumerate() {
            // each eye turns the directions its own way about the vertical
            let eyes: Vec<Eye> = chunk
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let (sin, cos) = ((b * 4096 + i) as f32 * 2.399_963).sin_cos();
                    Eye { at: p.at, pad: 0.0, turn: [[cos, -sin, 0.0, 0.0], [sin, cos, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] }
                })
                .collect();
            let (looked, counts) = scene.look(&eyes, &dirs, 0);
            let seen = gpu.read_seen(&looked);
            for (i, ((e, c), row)) in eyes.iter().zip(&counts).zip(seen.chunks(n_rays)).enumerate() {
                if pass == 0 {
                    kept[b * 4096 + i] = (c[0] + c[1]) as usize * 4 <= n_rays;
                }
                if !kept[b * 4096 + i] {
                    continue;
                }
                for r in row {
                    for (t, at) in [(r.target, r.t), (r.soft, r.soft_t)] {
                        if t == NONE || at < 0.0 {
                            continue;
                        }
                        let tg = &m.targets[t as usize];
                        let d = (0..3).map(|k| (e.at[k].clamp(tg.lo[k], tg.hi[k]) - e.at[k]).powi(2)).sum::<f32>().sqrt();
                        let f = &mut far[t as usize];
                        *f = (f.0.max(d), f.1 + 1);
                    }
                }
            }
        }
    }
    // PVB_FAR_PROBE=x,y,z,id;...: what stands near a point, and what lines from it at a target's box meet in both scenes
    for p in std::env::var("PVB_FAR_PROBE").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
        let c: Vec<&str> = p.split(',').collect();
        let at: [f32; 3] = std::array::from_fn(|k| c[k].parse().unwrap_or(0.0));
        let Some(&ti) = u32::from_str_radix(c[3], 16).ok().and_then(|i| by_id.get(&i)) else { continue };
        let tg = &m.targets[ti];
        let gap = |q: [f32; 3]| (0..3).map(|k| (q[k] - at[k]).powi(2)).sum::<f32>().sqrt();
        let near: Vec<usize> = (0..spots.len()).filter(|&i| gap(spots[i].at) <= 128.0).collect();
        let d = (0..3).map(|k| (at[k].clamp(tg.lo[k], tg.hi[k]) - at[k]).powi(2)).sum::<f32>().sqrt();
        eprintln!(
            "probe {p}: box {d:.0} away, sampled farthest {:.0} by {} rays; spots within 128: {} ({} kept), nearest {:.0}",
            far[ti].0,
            far[ti].1,
            near.len(),
            near.iter().filter(|&&i| kept[i]).count(),
            spots.iter().map(|s| gap(s.at)).fold(f32::MAX, f32::min)
        );
        let aimed: Vec<[f32; 4]> = (0..4096)
            .map(|i| {
                let f = [i % 16, i / 16 % 16, i / 256].map(|j| (j as f32 + 0.5) / 16.0);
                let v: [f32; 3] = std::array::from_fn(|k| tg.lo[k] + (tg.hi[k] - tg.lo[k]) * f[k] - at[k]);
                let len = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
                [v[0] / len, v[1] / len, v[2] / len, 0.0]
            })
            .collect();
        let eye = |q: [f32; 3]| Eye { at: q, pad: 0.0, turn: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]] };
        let name = |t: u32| if t == NONE { "none".to_string() } else { format!("{:08x}", m.targets[t as usize].id) };
        for (set, rays, eyes) in [("aimed from the point", &aimed, vec![eye(at)]), ("sphere from the point", &dirs, vec![eye(at)]), ("sphere from the spots near", &dirs, near.iter().map(|&i| eye(spots[i].at)).collect())] {
            if eyes.is_empty() {
                continue;
            }
            for (pass, scene) in both.iter().enumerate() {
                let (looked, counts) = scene.look(&eyes, rays, 0);
                let seen = gpu.read_seen(&looked);
                let (mut hit, mut soft_hit, mut back) = (0, 0, 0);
                let (mut first, mut softs): (HashMap<u32, usize>, HashMap<u32, usize>) = Default::default();
                for r in &seen {
                    hit += usize::from(r.target == ti as u32 && r.t >= 0.0);
                    soft_hit += usize::from(r.soft == ti as u32 && r.soft_t >= 0.0);
                    back += usize::from(r.t < 0.0);
                    if r.target != ti as u32 && r.soft != ti as u32 {
                        *first.entry(r.target).or_default() += 1;
                        *softs.entry(r.soft).or_default() += 1;
                    }
                }
                let top = |h: &HashMap<u32, usize>| {
                    let mut v: Vec<_> = h.iter().collect();
                    v.sort_by(|a, b| b.1.cmp(a.1));
                    v.iter().take(5).map(|(t, n)| format!("{}:{n}", name(**t))).collect::<Vec<_>>().join(" ")
                };
                eprintln!(
                    "  {set}, scene {pass}: {} rays, target first opaque {hit}, target as see-through {soft_hit}, back first {back}, backs/nothing of eye 0 {:?}; others first opaque: {}; their see-through: {}",
                    seen.len(),
                    counts[0],
                    top(&first),
                    top(&softs)
                );
            }
        }
    }
    eprintln!(
        "{} spots, {} eyes kept, {} of {} targets seen, {} partly see-through, of those {} unseen",
        spots.len(),
        kept.iter().filter(|k| **k).count(),
        far.iter().filter(|f| f.1 > 0).count(),
        far.len(),
        soft.iter().filter(|s| **s).count(),
        soft.iter().zip(&far).filter(|(s, f)| **s && f.1 == 0).count()
    );
    for ((t, f), s) in m.targets.iter().zip(&far).zip(&soft) {
        println!("{:08x}\t{:.0}\t{}\t{}", t.id, f.0, f.1, u8::from(*s));
    }
    Ok(())
}
