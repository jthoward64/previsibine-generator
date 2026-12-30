// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The commands on pixel truth, and their settings from the environment.

use std::collections::{BTreeMap, HashMap};

use pvb_scene::render::{Camera, Renderer, Tally, open_device};
use pvb_scene::scene::{self, DECAL, NONE, OTHER, Options, Scene, TEST, TWO_SIDED};
use pvb_scene::wgpu;

use crate::Archives;
use crate::previs::query::View as PoseView;

pub mod in_front;
pub mod loose;

fn env_or<T: std::str::FromStr>(k: &str, d: T) -> T {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

fn options(clusters: bool) -> Result<Options, String> {
    let var = |k: &str| std::env::var(k).ok();
    let on = |k: &str| var(k).is_some_and(|v| v != "0");
    let d = Options::new(crate::env_region()?, crate::env_settings());
    Ok(Options {
        clusters,
        whole: on("PVB_PIXEL_WHOLE"),
        match_by: env_or("PVB_PIXEL_MATCH", d.match_by),
        surface: on("PVB_PIXEL_SURFACE"),
        twins: env_or("PVB_PIXEL_TWINS", d.twins),
        own: on("PVB_PIXEL_OWN"),
        placed: env_or("PVB_PIXEL_PLACED", d.placed),
        max_texture: env_or("PVB_PIXEL_TEX", d.max_texture),
        front: match var("PVB_PIXEL_FRONT").as_deref() {
            Some("cw") => Some(wgpu::FrontFace::Cw),
            Some("none") => None,
            _ => d.front,
        },
        through: var("PVB_PIXEL_THROUGH").is_none_or(|v| v != "0"),
        solid: var("PVB_PIXEL_SOLID").unwrap_or_default().split(',').filter_map(|x| u32::from_str_radix(x, 16).ok()).collect(),
        tested_opaque: var("PVB_PIXEL_ALPHA").is_some_and(|v| v == "opaque"),
        listed: var("PVB_PIXEL_SHAPES").unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect(),
        note_shared: var("PVB_PIXEL_SHARED").is_some(),
        note_missing: std::env::var_os("PVB_PIXEL_MISSING").is_some(),
        ..d
    })
}

/// The scene of the cells dumped in `refs_tsv`, see [`scene::load`]; refused when its meshes do not belong to the tome. With several
/// tomes, joined by commas, whatever the cells hold is a target of theirs, past the cluster too.
fn scene(refs_tsv: &str, tome_path: &str, archives: &[String], clusters: bool) -> Result<Scene, String> {
    scene_with(refs_tsv, tome_path, archives, |o| o.clusters = clusters)
}

fn scene_with(refs_tsv: &str, tome_path: &str, archives: &[String], change: impl Fn(&mut Options)) -> Result<Scene, String> {
    let src = Archives::open(archives)?;
    let cells = crate::read_cells(refs_tsv)?;
    let refs: Vec<Vec<crate::Ref>> = refs_tsv.split(',').map(crate::read_refs).collect::<Result<_, _>>()?;
    let maps = crate::env_csg_maps()?;
    let files = tome_path.split(',').map(|p| std::fs::read(p).map_err(|e| format!("{p}: {e}"))).collect::<Result<Vec<_>, _>>()?;
    let tomes = files.iter().map(|b| uvd::Tome::parse(b).map_err(|e| e.to_string())).collect::<Result<Vec<_>, _>>()?;
    let mut opt = options(false)?;
    change(&mut opt);
    if tomes.len() > 1 {
        opt.region = None;
    }
    let mut sc = scene::load(&cells, &refs, &tomes, &src, &crate::csgs(&maps)?, &opt)?;
    sc.notes.iter().for_each(|n| eprintln!("{n}"));
    sc.misfit.take().map_or(Ok(sc), Err)
}

fn renderer(sc: &Scene, w: u32, h: u32) -> Result<Renderer, String> {
    let (device, queue, name) = open_device()?;
    eprintln!("gpu: {name}");
    Renderer::new(device, queue, sc, w, h)
}

/// The render size, `PVB_PIXEL_RES` as WxH.
pub fn resolution() -> Result<(u32, u32), String> {
    let res = std::env::var("PVB_PIXEL_RES").unwrap_or_else(|_| "1920x1080".into());
    res.split_once('x')
        .and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        .ok_or_else(|| format!("PVB_PIXEL_RES {res}: not WxH"))
}

/// The camera of a pose `x,y,z,heading[,pitch]` (degrees, as [`PoseView::new`]) with an 80 degree horizontal field of view.
fn camera(pose: &str, w: u32, h: u32) -> Result<Camera, String> {
    let v: Vec<f32> =
        pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
    let (x, y, z, heading, pitch) = match v[..] {
        [x, y, z, h] => (x, y, z, h, 0.0),
        [x, y, z, h, p] => (x, y, z, h, p),
        _ => return Err(format!("{pose}: not x,y,z,heading[,pitch]")),
    };
    let v = PoseView::new([x, y, z], heading, pitch, env_or("PVB_HFOV", 80f32), f32::MAX);
    Ok(Camera::new(&v, w, h, env_or("PVB_PIXEL_TIE", 0.1)))
}

/// Fragments of each [`scene::CLUSTER`] triangle cluster of each drawn part instance at `pose`, none occluding another: per
/// cluster, its target (tome index or `other`), part instance (position or reference, model and part),
/// index in the part and fragments, tab separated. `PVB_PIXEL_DUMP` gets the image of the nearest ones, as line numbers.
pub fn clusters(refs_tsv: &str, tome_path: &str, pose: &str, archives: &[String]) -> Result<(), String> {
    let sc = scene(refs_tsv, tome_path, archives, true)?;
    let (w, h) = resolution()?;
    let gpu = renderer(&sc, w, h)?;
    let area = gpu.area(&camera(pose, w, h)?)?;
    if let Ok(d) = std::env::var("PVB_PIXEL_DUMP") {
        let (ids, ..) = gpu.render(&camera(pose, w, h)?)?;
        write_dump(&format!("{d}/{}.pgm", pose.replace(',', "_")), &ids, w, h)?;
    }
    for (label, n) in sc.labels.iter().zip(area) {
        println!("{label}\t{n}");
    }
    Ok(())
}

/// Each pose's ID buffer, row 0 at the top: tome target indices, or larger where something else is drawn.
pub fn id_buffers(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<Vec<Vec<u32>>, String> {
    let sc = scene(refs_tsv, tome_path, archives, false)?;
    let (w, h) = resolution()?;
    let gpu = renderer(&sc, w, h)?;
    poses.iter().map(|p| Ok(gpu.render(&camera(p, w, h)?)?.0)).collect()
}

/// Per pose the pixels of each target seen, see-through fragments too, by tome index; then every drawn triangle with its
/// tome target index, one past every target's for what is none, and how it is drawn: 0 opaque from the front, 1 opaque from both
/// sides, 2 see-through, alpha tested or a decal.
pub(crate) fn seen_and_triangles(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(Vec<HashMap<u32, u32>>, Vec<(u32, [[f32; 3]; 3], u8)>), String> {
    let sc = scene(refs_tsv, tome_path, archives, false)?;
    let mut seen = Vec::new();
    if !poses.is_empty() {
        let (w, h) = resolution()?;
        let gpu = renderer(&sc, w, h)?;
        for pose in poses {
            let (ids, hits, _) = gpu.render(&camera(pose, w, h)?)?;
            let mut px: HashMap<u32, u32> = HashMap::new();
            ids.iter().filter(|&&i| i < OTHER).for_each(|&i| *px.entry(i).or_default() += 1);
            hits.iter().enumerate().filter(|(_, n)| **n > 0).for_each(|(i, &n)| *px.entry(i as u32).or_default() += n);
            seen.push(px);
        }
    }
    let tri = |t: &[u32; 3], through: bool| {
        let v = sc.vertices[t[0] as usize];
        let f = sc.mats[v.mat as usize].flags;
        (v.id, t.map(|i| sc.vertices[i as usize].pos), if through || f & (TEST | DECAL) != 0 { 2 } else { u8::from(f & TWO_SIDED != 0) })
    };
    let tris = sc.indices.as_chunks::<3>().0.iter().map(|t| tri(t, false)).chain(sc.through.as_chunks::<3>().0.iter().map(|t| tri(t, true))).collect();
    Ok((seen, tris))
}

/// Targets with at least one pixel of their own geometry in the ID buffer of each pose, as tome target indices, then
/// `[target, fragments]` of each target's fragments that tie with another surface within `PVB_PIXEL_TIE` (eye distance)
/// on pixels the ID buffer gave to something else. With several tomes first the ids that the indices are of.
pub fn pixels(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let sc = scene(refs_tsv, tome_path, archives, false)?;
    let t1 = std::time::Instant::now();
    let (w, h) = resolution()?;
    let gpu = renderer(&sc, w, h)?;
    let t2 = std::time::Instant::now();
    let per_pixel = std::env::var("PVB_PIXEL_COUNTS").is_ok_and(|v| v != "0");
    let dump = std::env::var("PVB_PIXEL_DUMP").ok();
    type Counts = Vec<(usize, u32)>;
    let mut out: BTreeMap<String, (Counts, Counts)> = BTreeMap::new();
    let mut through_only = 0;
    let cams = poses.iter().map(|p| camera(p, w, h)).collect::<Result<Vec<_>, _>>()?;
    if let Some(d) = &dump {
        for (pose, cam) in poses.iter().zip(&cams) {
            write_dump(&format!("{d}/{}.pgm", pose.replace(',', "_")), &gpu.nearest(cam)?.0, w, h)?;
        }
    }
    let some = |n: &[u32]| -> Counts { n.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, &n)| (i, n)).collect() };
    for (pose, Tally { counts, ties }) in poses.iter().zip(gpu.tally(&cams)?) {
        through_only += counts.pixels.iter().zip(&counts.through).filter(|(p, t)| **p == 0 && **t > 0).count();
        let seen: Vec<u32> = counts.pixels.iter().zip(&counts.through).map(|(p, t)| p + t).collect();
        out.insert(pose.clone(), (some(&seen), some(&ties)));
    }
    let t3 = std::time::Instant::now();
    if tome_path.contains(',') {
        println!("index\t{}", sc.ids.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" "));
    }
    let pairs = |c: &Counts| c.iter().map(|(i, n)| format!("[{i}, {n}]")).collect::<Vec<_>>().join(", ");
    for (pose, (seen, ties)) in &out {
        if per_pixel {
            println!("{pose}\t{}\t[{}]\t[{}]", seen.len(), pairs(seen), pairs(ties));
        } else {
            let s: Vec<usize> = seen.iter().map(|(i, _)| *i).collect();
            println!("{pose}\t{}\t{s:?}\t[{}]", seen.len(), pairs(ties));
        }
    }
    eprintln!("target-poses seen only through see-through shapes: {through_only}");
    eprintln!(
        "load {:?}, upload {:?}, {} poses at {w}x{h} in {:?} ({:?} each)",
        t1 - t0,
        t2 - t1,
        poses.len(),
        t3 - t2,
        (t3 - t2) / poses.len().max(1) as u32
    );
    Ok(())
}

/// For each line of `points_tsv` (key, tab, world points `x y z` joined by `;`, the sampled vertices of one draw):
/// every tome target whose triangles lie within [`WHOSE_TOLERANCE`] of every point, as `index:distance` with the largest
/// point distance, nearest first and joined by `,`; `other` stands for geometry that is no target.
pub fn whose(refs_tsv: &str, tome_path: &str, points_tsv: &str, archives: &[String]) -> Result<(), String> {
    use rayon::prelude::*;
    let sc = scene(refs_tsv, tome_path, archives, false)?;
    let tris: Vec<([[f32; 3]; 3], u32)> = sc
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .chain(sc.through.as_chunks::<3>().0)
        .map(|t| (std::array::from_fn(|k| sc.vertices[t[k] as usize].pos), sc.vertices[t[0] as usize].id))
        .collect();
    let cell = 32.0f32;
    let key = |p: [f32; 3]| p.map(|v| (v / cell).floor() as i32);
    let mut grid: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
    for (n, (t, _)) in tris.iter().enumerate() {
        let lo = key(std::array::from_fn(|k| t.iter().map(|v| v[k]).fold(f32::INFINITY, f32::min) - WHOSE_TOLERANCE));
        let hi =
            key(std::array::from_fn(|k| t.iter().map(|v| v[k]).fold(f32::NEG_INFINITY, f32::max) + WHOSE_TOLERANCE));
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    grid.entry([x, y, z]).or_default().push(n as u32);
                }
            }
        }
    }
    // id -> distance to that id's nearest triangle, for the ids within tolerance of p
    let near = |p: [f32; 3]| {
        let mut d: HashMap<u32, f32> = HashMap::new();
        for &n in grid.get(&key(p)).into_iter().flatten() {
            let (t, id) = &tris[n as usize];
            let e = point_triangle(p, t);
            if e <= WHOSE_TOLERANCE {
                let v = d.entry(*id).or_insert(f32::INFINITY);
                *v = v.min(e);
            }
        }
        d
    };
    let text = std::fs::read_to_string(points_tsv).map_err(|e| format!("{points_tsv}: {e}"))?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let out: Vec<String> = lines
        .par_iter()
        .map(|l| {
            let (k, pts) = l.split_once('\t').unwrap_or((l, ""));
            let pts: Vec<[f32; 3]> = pts
                .split(';')
                .filter_map(|p| {
                    let v: Vec<f32> = p.split(' ').filter_map(|x| x.parse().ok()).collect();
                    <[f32; 3]>::try_from(v).ok()
                })
                .collect();
            let mut fit: Option<HashMap<u32, f32>> = None;
            for p in &pts {
                let d = near(*p);
                fit = Some(match fit {
                    None => d,
                    Some(f) => f.into_iter().filter_map(|(id, e)| d.get(&id).map(|&e2| (id, e.max(e2)))).collect(),
                });
            }
            let mut fit: Vec<(u32, f32)> = fit.unwrap_or_default().into_iter().collect();
            fit.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            let fit: Vec<String> = fit
                .iter()
                .map(|&(id, e)| if id < OTHER { format!("{id}:{e}") } else { format!("other:{e}") })
                .collect();
            format!("{k}\t{}", fit.join(","))
        })
        .collect();
    for l in out {
        println!("{l}");
    }
    Ok(())
}

/// How far a draw's sampled vertex may lie from a target's triangles in [`whose`].
const WHOSE_TOLERANCE: f32 = 0.5;

/// Distance from `p` to triangle `t`.
fn point_triangle(p: [f32; 3], t: &[[f32; 3]; 3]) -> f32 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let closest = if d1 <= 0.0 && d2 <= 0.0 {
        a
    } else {
        let bp = sub(p, b);
        let (d3, d4) = (dot(ab, bp), dot(ac, bp));
        let cp = sub(p, c);
        let (d5, d6) = (dot(ab, cp), dot(ac, cp));
        let (vc, vb, va) = (d1 * d4 - d3 * d2, d5 * d2 - d1 * d6, d3 * d6 - d5 * d4);
        let lerp = |o: [f32; 3], e: [f32; 3], t: f32| [o[0] + e[0] * t, o[1] + e[1] * t, o[2] + e[2] * t];
        if d3 >= 0.0 && d4 <= d3 {
            b
        } else if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            lerp(a, ab, d1 / (d1 - d3))
        } else if d6 >= 0.0 && d5 <= d6 {
            c
        } else if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            lerp(a, ac, d2 / (d2 - d6))
        } else if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
            lerp(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6)))
        } else {
            let den = va + vb + vc;
            if den.abs() < 1e-12 {
                return [a, b, c].iter().map(|v| dot(sub(p, *v), sub(p, *v)).sqrt()).fold(f32::INFINITY, f32::min);
            }
            let (v, w) = (vb / den, vc / den);
            [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
        }
    };
    let d = sub(p, closest);
    dot(d, d).sqrt()
}

/// The ID buffer as a greyscale image (each target a hashed shade, other geometry dark grey, nothing black) and as
/// raw little endian IDs beside it.
fn write_dump(path: &str, ids: &[u32], w: u32, h: u32) -> Result<(), String> {
    let mut b = format!("P5\n{w} {h}\n255\n").into_bytes();
    b.extend(ids.iter().map(|&i| match i {
        NONE => 0,
        OTHER => 24,
        _ => (i.wrapping_mul(2_654_435_761) >> 24).max(56) as u8,
    }));
    std::fs::write(path, b).map_err(|e| format!("{path}: {e}"))?;
    let raw = path.replace(".pgm", ".ids");
    std::fs::write(&raw, bytemuck::cast_slice::<u32, u8>(ids)).map_err(|e| format!("{raw}: {e}"))
}
