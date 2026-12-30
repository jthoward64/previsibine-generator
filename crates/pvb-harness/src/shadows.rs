// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! `shadows`: whether combined meshes cast the sun's shadows as the references they stand for do.

use std::collections::HashMap;

use pvb_scene::render::{Camera, Renderer, open_device};
use pvb_scene::scene::casters::{self, Casters, Rules};
use pvb_scene::scene::{NONE, OTHER, Scene};
use rayon::prelude::*;

use crate::Archives;

/// Where the sun stands: degrees clockwise from north, and up.
const SUNS: &str = "90,20;107,45;180,60;250,45;270,20";
/// Texels to a side of one shadow map.
const MAP: u32 = 4096;

/// What light falls on in one map: whose it is, and how far along the light.
struct Hit {
    ids: Vec<u32>,
    near: Vec<f32>,
}

/// Texels where only one side stops the light at a place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Change {
    /// The references stop it, the meshes let it by.
    Lost,
    /// The meshes stop it, the references let it by.
    Added,
}

/// Of each texel, how the two sides differ by over `apart` of the nearness, where all its neighbours differ the same way.
fn changes(source: &Hit, combined: &Hit, apart: f32, side: usize) -> Vec<Option<Change>> {
    let raw: Vec<Option<Change>> = source
        .near
        .par_iter()
        .zip(&combined.near)
        .map(|(&a, &b)| match a - b {
            d if d > apart => Some(Change::Lost),
            d if d < -apart => Some(Change::Added),
            _ => None,
        })
        .collect();
    (0..raw.len())
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % side, i / side);
            let around = |x: usize| x.saturating_sub(1)..(x + 2).min(side);
            raw[i].filter(|_| around(y).all(|y| around(x).all(|x| raw[y * side + x] == raw[i])))
        })
        .collect()
}

fn unit(v: &str) -> Result<([f32; 3], String), String> {
    let parsed = v.split_once(',').and_then(|(a, e)| Some((a.trim().parse::<f32>().ok()?, e.trim().parse::<f32>().ok()?)));
    let (azimuth, up) = parsed.filter(|(_, e)| *e > 0.0 && *e <= 90.0).ok_or_else(|| format!("{v}: want where the sun stands as azimuth,elevation"))?;
    let ((sa, ca), (se, ce)) = (azimuth.to_radians().sin_cos(), up.to_radians().sin_cos());
    Ok(([-sa * ce, -ca * ce, -se], format!("{azimuth},{up}")))
}

/// Middle, half sizes across the light and half the depth of what light along the camera's axes has to pass.
fn extent(of: [&Scene; 2], along: [f32; 3]) -> ([f32; 3], [f32; 2], f32) {
    let axes = Camera::sun(along, [0.0; 3], [1.0; 2], 1.0);
    let dot = |a: &[f32; 4], p: &[f32; 3]| a[0] * p[0] + a[1] * p[1] + a[2] * p[2];
    let axes = [axes.right, axes.up, axes.forward];
    let empty = || ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    let join = |a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3])| (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k])));
    // what is not combined reaches past the cells and is the same for both
    let (lo, hi) = of
        .into_iter()
        .map(|s| {
            s.vertices
                .par_iter()
                .filter(|v| v.id != OTHER)
                .map(|v| {
                    let p: [f32; 3] = std::array::from_fn(|k| dot(&axes[k], &v.pos));
                    (p, p)
                })
                .reduce(empty, join)
        })
        .fold(empty(), join);
    let at: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let centre = std::array::from_fn(|k| (0..3).map(|a| axes[a][k] * at[a]).sum());
    (centre, [(hi[0] - lo[0]) / 2.0, (hi[1] - lo[1]) / 2.0], (hi[2] - lo[2]) / 2.0 + 4096.0)
}

/// Texels lost or added of one owner, and the middle of where the light should have met or did meet it.
#[derive(Default, Clone, Copy)]
struct Sum {
    texels: usize,
    at: [f64; 3],
}

/// Compares, for the sun at each of `PVB_SUNS` (`azimuth,elevation`, joined by `;`), where its light is stopped by the combined
/// meshes of the cells and by the references they stand for, and lists the shapes that lack vertex attributes. Fails over `PVB_SHADOW_LIMIT`.
pub fn shadows(refs_tsv: &str, archives: &[String]) -> Result<(), String> {
    let number = |k: &str, d: f32| std::env::var(k).ok().map_or(Ok(d), |v| v.parse::<f32>().map_err(|e| format!("{k}={v}: {e}")));
    let (step, apart, limit) = (number("PVB_SHADOW_UNITS", 1.0)?, number("PVB_SHADOW_APART", 8.0)?, number("PVB_SHADOW_LIMIT", 0.5)?);
    let listed = number("PVB_SHADOW_LIST", 10.0)? as usize;
    let rules = match std::env::var("PVB_SHADOW_RULES").as_deref() {
        Ok("files") => Rules::Files,
        Ok("game") | Err(_) => Rules::Game,
        Ok(v) => return Err(format!("PVB_SHADOW_RULES={v}: want game or files")),
    };
    let suns = std::env::var("PVB_SUNS").unwrap_or_else(|_| SUNS.into());
    let suns = suns.split(';').map(unit).collect::<Result<Vec<_>, _>>()?;
    let src = Archives::open(archives)?;
    let cells = crate::read_cells(refs_tsv)?;
    let refs: Vec<Vec<crate::Ref>> = refs_tsv.split(',').map(crate::read_refs).collect::<Result<_, _>>()?;
    let maps = crate::env_csg_maps()?;
    let Casters { source, combined, lacking, shadow_only, notes } = casters::load(&cells, &refs, &src, &crate::csgs(&maps)?, rules, true, 1024)?;
    notes.iter().for_each(|n| eprintln!("{n}"));
    eprintln!("{} triangles of references, {} of combined meshes", source.indices.len() / 3, combined.indices.len() / 3);
    println!("shadows only\t{} shapes, {} of them alpha tested", shadow_only[0], shadow_only[1]);
    let mut kinds: HashMap<(bool, String), (usize, usize)> = HashMap::new();
    for l in &lacking {
        let e = kinds.entry((l.shadow_only, l.lacks.join(" "))).or_default();
        *e = (e.0 + 1, e.1 + l.triangles);
    }
    let mut kinds: Vec<_> = kinds.into_iter().collect();
    kinds.sort_unstable();
    for ((hidden, lacks), (n, triangles)) in &kinds {
        println!("lacking\t{n} shapes{} of {triangles} triangles\t{lacks}", if *hidden { " for shadows only" } else { "" });
    }
    for l in lacking.iter().take(listed) {
        println!("lacks\tmesh {:08x} shape {}\t{}\t{}", l.mesh, l.shape, l.lacks.join(" "), l.material);
    }
    if source.indices.is_empty() || combined.indices.is_empty() {
        return Err("nothing casts".into());
    }
    let (device, queue, _) = open_device()?;
    let sides = [&source, &combined].map(|s| Renderer::new(device.clone(), queue.clone(), s, MAP, MAP));
    let [from_source, from_combined] = sides;
    let (from_source, from_combined) = (from_source?, from_combined?);
    let mut worst = 0f32;
    for (along, name) in suns {
        let (centre, half, far) = extent([&source, &combined], along);
        let half_map = MAP as f32 * step / 2.0;
        let tiles = half.map(|h| (h / half_map).ceil().max(1.0) as i32);
        let axes = Camera::sun(along, centre, [half_map; 2], far);
        let (mut covered, mut sums) = (0usize, [HashMap::<u32, Sum>::new(), HashMap::new()]);
        for (tx, ty) in (0..tiles[1]).flat_map(|y| (0..tiles[0]).map(move |x| (x, y))) {
            let off = [(2 * tx + 1 - tiles[0]) as f32 * half_map, (2 * ty + 1 - tiles[1]) as f32 * half_map];
            let middle = std::array::from_fn(|k| centre[k] + axes.right[k] * off[0] + axes.up[k] * off[1]);
            let cam = Camera::sun(along, middle, [half_map; 2], far);
            let hit = |r: &Renderer| r.nearest(&cam).map(|(ids, near)| Hit { ids, near });
            let (a, b) = (hit(&from_source)?, hit(&from_combined)?);
            covered += a.ids.par_iter().filter(|&&i| i < OTHER).count();
            for (i, c) in changes(&a, &b, apart / (2.0 * far), MAP as usize).iter().enumerate() {
                let Some(c) = c else { continue };
                let (of, side) = if *c == Change::Lost { (&a, 0) } else { (&b, 1) };
                debug_assert_ne!(of.ids[i], NONE);
                let s = sums[side].entry(of.ids[i]).or_default();
                let (px, py) = ((i as u32 % MAP) as f32 + 0.5, (i as u32 / MAP) as f32 + 0.5);
                let (x, y, z) = ((px / MAP as f32 * 2.0 - 1.0) * half_map, (1.0 - py / MAP as f32 * 2.0) * half_map, (1.0 - of.near[i]) * 2.0 * far);
                s.texels += 1;
                (0..3).for_each(|k| s.at[k] += f64::from(cam.eye[k] + cam.right[k] * x + cam.up[k] * y + cam.forward[k] * z));
            }
        }
        for (side, what, scene) in [(0, "lost", &source), (1, "added", &combined)] {
            let all: usize = sums[side].values().map(|s| s.texels).sum();
            let share = 100.0 * all as f32 / covered.max(1) as f32;
            worst = worst.max(share);
            println!("sun {name}\t{what}\t{share:.3}%\t{all} of {covered} texels");
            let mut by: Vec<(&u32, &Sum)> = sums[side].iter().collect();
            by.sort_unstable_by_key(|(id, s)| (std::cmp::Reverse(s.texels), **id));
            for (id, s) in by.into_iter().take(listed) {
                let at = s.at.map(|v| v / s.texels as f64);
                let label = scene.labels.get(*id as usize).map_or("what is not combined", |l| l);
                println!("\t{}\tabout {:.0},{:.0},{:.0}\t{label}", s.texels, at[0], at[1], at[2]);
            }
        }
    }
    if !lacking.is_empty() {
        return Err(format!("{} shapes lack vertex attributes their shaders declare", lacking.len()));
    }
    if worst > limit {
        return Err(format!("shadows differ by {worst:.3}%, over {limit}%"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_differs_by_more_than_an_edge_counts() {
        let side = 5;
        let hit = |near: Vec<f32>| Hit { ids: vec![0; near.len()], near };
        let flat = || hit(vec![0.5; side * side]);
        let mut higher = flat();
        // a line and a block of three
        (0..side).for_each(|y| higher.near[y * side] = 0.9);
        (1..4).for_each(|y| (2..5).for_each(|x| higher.near[y * side + x] = 0.9));
        let found = |a: &Hit, b: &Hit| changes(a, b, 0.1, side).iter().enumerate().filter_map(|(i, c)| c.map(|c| (i, c))).collect::<Vec<_>>();
        assert_eq!(found(&higher, &flat()), [(2 * side + 3, Change::Lost), (2 * side + 4, Change::Lost)]);
        assert_eq!(found(&flat(), &higher), [(2 * side + 3, Change::Added), (2 * side + 4, Change::Added)]);
        assert_eq!(found(&flat(), &flat()), []);
    }

    #[test]
    fn a_sun_in_the_east_shines_west_and_down() {
        let (along, _) = unit("90,45").unwrap();
        assert!(along[0] < -0.7 && along[1].abs() < 1e-6 && along[2] < -0.7);
        assert!(unit("90").is_err() && unit("90,0").is_err());
    }
}
