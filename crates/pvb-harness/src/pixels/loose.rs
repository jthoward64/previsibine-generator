// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What is seen of the references no tome lists, and what of it the depth of the query hides.

use pvb_scene::render::Tally;
use pvb_scene::scene::Scene;

use super::{camera, renderer, resolution, scene_with};
use crate::previs;
use crate::previs::query::{View, against_depth};

/// Pixels lost past which a pose is asked again a hair aside, as a camera that moves would.
const AGAIN: u32 = 2000;

/// A shape seen that the game would not draw: its place among the scene's targets, its solid and its see-through pixels, and how far its
/// near corner and the farthest depth where it lands are along the view.
struct Lost {
    shape: usize,
    px: [u32; 2],
    near: f32,
    depth: f32,
}

/// The shapes of `seen` that `depth` hides from `v`.
fn hidden(sc: &Scene, seen: &[(usize, [u32; 2])], v: &View, depth: &[f32]) -> Vec<Lost> {
    let along = |z: f32| if z >= 1.0 { f32::INFINITY } else { v.near * v.far / (v.far - z * (v.far - v.near)) };
    seen.iter()
        .filter_map(|&(shape, px)| {
            let b = &sc.boxes[shape];
            let (_, near, most) = against_depth(v, depth, b.min, b.max)?;
            (near > most).then(|| Lost { shape, px, near: along(near), depth: if most == 0.0 { 0.0 } else { along(most) } })
        })
        .collect()
}

/// How many of the shapes no tome lists the game draws from `v`, seen or not.
fn drawn(sc: &Scene, v: &View, depth: &[f32]) -> usize {
    let away = |b: &uvd::Aabb| {
        let c: Vec<[f32; 4]> = (0..8).map(|i| v.clip(std::array::from_fn(|k| if i >> k & 1 == 1 { b.max[k] } else { b.min[k] }))).collect();
        (0..2).any(|k| c.iter().all(|c| c[k] > c[3]) || c.iter().all(|c| c[k] < -c[3])) || c.iter().all(|c| c[3] < 0.0)
    };
    sc.boxes[sc.targets - sc.loose..sc.targets].iter().filter(|b| b.min[0] <= b.max[0] && !away(b)).filter(|b| against_depth(v, depth, b.min, b.max).is_none_or(|(_, near, most)| near <= most)).count()
}

fn aside(pose: &str, by: f32) -> Result<String, String> {
    let v: Vec<f32> = pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
    Ok(v.iter().enumerate().map(|(i, x)| format!("{:.2}", x + by * [0.03, 0.03, 0.03, 0.05, 0.0][i.min(4)])).collect::<Vec<_>>().join(","))
}

/// Per pose: whether the query failed, the shapes no tome lists that are seen with their solid and see-through pixels, the same of those
/// the depth hides, and each of these as `form id:solid:see-through:near corner:depth`, in units along the view, a depth of 0 where
/// nothing is written; last how many shapes no tome lists the game draws, seen or not. A pose that loses over [`AGAIN`] pixels is asked twice more and the least loss kept.
pub fn run(refs_tsv: &str, tomes: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let sc = scene_with(refs_tsv, tomes, archives, |o| o.loose = true)?;
    let first = sc.targets - sc.loose;
    let (w, h) = resolution()?;
    let gpu = renderer(&sc, w, h)?;
    let cams = poses.iter().map(|p| camera(p, w, h)).collect::<Result<Vec<_>, _>>()?;
    let views = poses.iter().map(|p| previs::view(p)).collect::<Result<Vec<_>, _>>()?;
    let seen: Vec<Vec<(usize, [u32; 2])>> = gpu
        .tally(&cams)?
        .into_iter()
        .map(|Tally { counts, .. }| (first..sc.targets).map(|i| (i, [counts.pixels[i], counts.through[i]])).filter(|(_, n)| n[0] + n[1] > 0).collect())
        .collect();
    let sum = |v: &[Lost]| v.iter().map(|l| l.px[0] + l.px[1]).sum::<u32>();
    let depths = previs::depths(tomes, &views)?;
    let shown: Vec<usize> = depths.iter().zip(&views).map(|(d, v)| d.as_ref().map_or(0, |d| drawn(&sc, v, d))).collect();
    let mut lost: Vec<Option<Vec<Lost>>> =
        depths.iter().zip(&views).zip(&seen).map(|((d, v), s)| d.as_ref().map(|d| hidden(&sc, s, v, d))).collect();
    let again: Vec<(usize, View)> = (0..poses.len())
        .filter(|&i| lost[i].as_ref().is_some_and(|l| sum(l) > AGAIN))
        .flat_map(|i| [1.0, -1.0].map(|by| Ok((i, previs::view(&aside(&poses[i], by)?)?))))
        .collect::<Result<_, String>>()?;
    let asked: Vec<View> = again.iter().map(|a| a.1).collect();
    for ((i, v), d) in again.iter().zip(previs::depths(tomes, &asked)?) {
        let Some(d) = d else { continue };
        let now = hidden(&sc, &seen[*i], v, &d);
        if lost[*i].as_ref().is_some_and(|l| sum(&now) < sum(l)) {
            lost[*i] = Some(now);
        }
    }
    println!("pose\tstatus\tshapes\tsolid\tsee-through\tlost\tsolid\tsee-through\tform:solid:see-through:near:depth\tdrawn");
    let px = |v: &mut dyn Iterator<Item = [u32; 2]>| v.fold([0; 2], |a, p| [a[0] + p[0], a[1] + p[1]]);
    for (((pose, seen), lost), shown) in poses.iter().zip(&seen).zip(&mut lost).zip(shown) {
        let all = px(&mut seen.iter().map(|s| s.1));
        let Some(lost) = lost else {
            println!("{pose}\tFAIL\t{}\t{}\t{}\t0\t0\t0\t\t0", seen.len(), all[0], all[1]);
            continue;
        };
        lost.sort_by_key(|l| std::cmp::Reverse(l.px[0] + l.px[1]));
        let gone = px(&mut lost.iter().map(|l| l.px));
        let each: Vec<String> = lost.iter().map(|l| format!("{:08x}:{}:{}:{:.0}:{:.0}", sc.ids[l.shape], l.px[0], l.px[1], l.near, l.depth)).collect();
        println!("{pose}\tok\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{shown}", seen.len(), all[0], all[1], lost.len(), gone[0], gone[1], each.join(" "));
    }
    Ok(())
}
