// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether someone could have their eyes at a point: a floor to walk on under it, and room for a body between.

use previsibine::scene::{self, Tri};
use previsibine::sight::{Geometry, NONE, Ray, Surfaces};

use crate::{Archives, read_cells, read_refs};

/// How far beside the navmesh someone on it may be: it ends short of walls.
const BESIDE: f32 = 24.0;
/// How far under the eye a floor is looked for.
const DOWN: f32 = 400.0;
const LINES: usize = 256;
/// Directions about the body, and the heights over the floor they start at besides the eye's own.
const ROUND: usize = 16;
const BODY: [f32; 3] = [44.0, 70.0, 96.0];
/// Outdoors, where the surface under the eye is looked for besides straight down: this many ways about, this far aside.
const TREAD: usize = 8;
const ASIDE: f32 = 16.0;
/// How far from its floor's height a surface that far aside still carries a foot.
const STEP: f32 = 40.0;

/// Where the vertical through `p` meets the plane of `t`, if it passes within [`BESIDE`] of it, and how far beside that is.
fn under(p: &[f32; 3], t: &Tri) -> Option<(f32, f32)> {
    let side = |a: &[f32; 3], b: &[f32; 3]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
    let area = (t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0]);
    if area.abs() < 1e-3 {
        return None;
    }
    let w = [side(&t[1], &t[2]) / area, side(&t[2], &t[0]) / area, side(&t[0], &t[1]) / area];
    if w.iter().all(|w| *w >= 0.0) {
        return Some(((0..3).map(|i| w[i] * t[i][2]).sum(), 0.0));
    }
    (0..3)
        .map(|i| {
            let (a, b) = (&t[i], &t[(i + 1) % 3]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let s = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-6)).clamp(0.0, 1.0);
            (a[2] + s * (b[2] - a[2]), (a[0] + s * d[0] - p[0]).hypot(a[1] + s * d[1] - p[1]))
        })
        .filter(|(_, off)| *off <= BESIDE)
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Per line `x,y,z` of `points`, tab separated: the point; how far over the navmesh it is (`-` for none under it) and how far beside;
/// how far over that floor the first solid surface under the point is; how far under the point that surface is, `-` for none, and
/// whether it faces up; the room overhead; the least room about the body; the least from the eye any way; and of 256 lines those that
/// meet a back first and those that meet nothing. Solid is what is drawn opaque of statics, furniture, containers, activators,
/// movable statics, terminals and doors that lead elsewhere. `navmesh` has nine numbers a triangle a line, or is `-`.
/// Outdoors the terrain is solid too, the body stands on the surface under it where no navmesh is within [`STEP`] of that, and four
/// more columns follow: whether that surface is `land` or `solid`; in how many of [`TREAD`] places about it there is footing; the
/// steepest rise between two opposite ones; how far the eye is over the terrain, `-` for none.
pub fn run(refs_tsv: &str, navmesh: &str, points: &str, archives: &[String]) -> Result<(), String> {
    let read = |f: &str| std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"));
    let nums = |l: &str| l.split([' ', ',']).map(|v| v.parse::<f32>().map_err(|e| format!("{l}: {e}"))).collect::<Result<Vec<_>, _>>();
    let mut nav: Vec<Tri> = Vec::new();
    if navmesh != "-" {
        for l in read(navmesh)?.lines() {
            let v = nums(l)?;
            nav.push(std::array::from_fn(|i| std::array::from_fn(|k| v[3 * i + k])));
        }
    }
    let at: Vec<[f32; 3]> = read(points)?.lines().map(|l| nums(l).map(|v| [v[0], v[1], v[2]])).collect::<Result<_, _>>()?;

    let solid = |r: &crate::Ref| {
        let m = r.model.path.to_ascii_lowercase();
        !m.is_empty() && !m.starts_with("effects\\") && !m.starts_with("marker") && match r.base_type.as_str() {
            "STAT" | "SCOL" | "FURN" | "CONT" | "ACTI" | "MSTT" | "TERM" => true,
            "DOOR" => r.facts.load_door,
            _ => false,
        }
    };
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?.into_iter().filter(solid));
    }
    let src = Archives::open(archives)?;
    let s = crate::env_settings();
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, s.max_cut);
    let places: Vec<_> = refs.iter().map(|r| r.placement()).collect();
    let placed: Vec<_> = refs.iter().zip(&places).filter_map(|(r, p)| Some((*p, meshes.get(&r.model)?.as_ref().ok()?))).collect();
    let mut tris = scene::world_tris(&placed, |p| s.hides(p));
    let mut land: Vec<Tri> = Vec::new();
    let mut outdoors = false;
    for (lists, refs) in &read_cells(refs_tsv)? {
        outdoors |= lists.grid.is_some();
        if let Some((v, t)) = crate::lib_cell(lists, refs).land_grid() {
            land.extend(t.iter().map(|t| t.map(|i| v[usize::from(i)])));
        }
    }
    tris.extend_from_slice(&land);
    let turned: Vec<Tri> = tris.iter().map(|t| [t[0], t[2], t[1]]).collect();
    let surfaces = |tris: Vec<Tri>| Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() };
    let gpu = previsibine::gpu::Gpu::new()?;
    let (fronts, backs) = (gpu.scene(&surfaces(tris)), gpu.scene(&surfaces(turned)));

    let floors: Vec<Option<(f32, f32)>> = at
        .iter()
        .map(|p| nav.iter().filter_map(|t| under(p, t)).filter(|(z, _)| (0.0..DOWN).contains(&(p[2] - z))).max_by(|a, b| a.0.total_cmp(&b.0)))
        .collect();
    let mut rays: Vec<Ray> = Vec::new();
    const PER: usize = 2 + ROUND * (BODY.len() + 1) + LINES;
    let ground: Vec<Option<f32>> = at.iter().map(|p| land.iter().filter_map(|t| under(p, t)).filter(|g| g.1 == 0.0).map(|g| g.0).next()).collect();
    let down: Vec<Ray> = at.iter().map(|p| Ray::new(*p, [0.0, 0.0, -1.0], DOWN)).collect();
    let nearest = |rays: &[Ray]| -> Vec<(f32, bool, bool)> {
        // how far, whether a back, whether anything
        fronts.cast(rays).iter().zip(backs.cast(rays)).map(|(f, b)| {
            let t = |h: &previsibine::sight::Hit| if h.tri == NONE { f32::INFINITY } else { h.t };
            let (f, b) = (t(f), t(&b));
            (f.min(b), b + 0.05 < f, f.min(b).is_finite())
        }).collect()
    };
    let first = nearest(&down);
    let round = |k: usize, of: usize| (k as f32 / of as f32 * std::f32::consts::TAU).sin_cos();
    let treads = nearest(
        &at.iter()
            .flat_map(|p| (0..TREAD).map(move |k| (p, round(k, TREAD))))
            .map(|(p, (sin, cos))| Ray::new([p[0] + ASIDE * cos, p[1] + ASIDE * sin, p[2]], [0.0, 0.0, -1.0], DOWN))
            .collect::<Vec<_>>(),
    );
    let mut out = Vec::new();
    for (n, some) in at.chunks(4096).enumerate() {
        rays.clear();
        for (i, p) in some.iter().enumerate() {
            let i = n * 4096 + i;
            let surface = p[2] - first[i].0;
            let nav = floors[i].filter(|f| !outdoors || (f.0 - surface).abs() <= STEP);
            let floor = nav.map_or(surface.max(p[2] - 120.0), |f| f.0);
            rays.push(Ray::new(*p, [0.0, 0.0, -1.0], DOWN));
            rays.push(Ray::new(*p, [0.0, 0.0, 1.0], DOWN));
            for z in BODY.map(|h| (floor + h).min(p[2])).into_iter().chain([p[2]]) {
                for k in 0..ROUND {
                    let (sin, cos) = round(k, ROUND);
                    rays.push(Ray::new([p[0], p[1], z], [cos, sin, 0.0], DOWN));
                }
            }
            for k in 0..LINES {
                let z = 1.0 - (2 * k + 1) as f32 / LINES as f32;
                let (sin, cos) = (k as f32 * 2.399_963).sin_cos();
                let r = (1.0 - z * z).sqrt();
                rays.push(Ray::new(*p, [r * cos, r * sin, z], 20000.0));
            }
        }
        out.extend(nearest(&rays));
    }
    for (i, p) in at.iter().enumerate() {
        let o = &out[i * PER..(i + 1) * PER];
        let least = |o: &[(f32, bool, bool)]| o.iter().map(|h| h.0).fold(DOWN, f32::min);
        let (body, all) = (&o[2..PER - LINES], &o[PER - LINES..]);
        let gap = |v: f32| if v.is_finite() { format!("{v:.1}") } else { "-".into() };
        let nav = floors[i].map_or("-\t-\t-".into(), |(z, off)| format!("{:.1}\t{off:.1}\t{}", p[2] - z, gap(p[2] - o[0].0 - z)));
        let more = if outdoors {
            let treads: Vec<f32> = treads[i * TREAD..(i + 1) * TREAD].iter().map(|h| h.0.min(DOWN)).collect();
            let firm = treads.iter().filter(|t| (**t - o[0].0).abs() <= STEP).count();
            let steep = (0..TREAD / 2).map(|k| (treads[k] - treads[k + TREAD / 2]).abs() / (2.0 * ASIDE)).fold(0.0, f32::max);
            let over = ground[i].map(|z| p[2] - z);
            let on = if over.is_some_and(|z| (z - o[0].0).abs() < 1.0) { "land" } else { "solid" };
            format!("\t{}\t{firm}\t{steep:.2}\t{}", if o[0].2 { on } else { "-" }, over.map_or("-".into(), |z| format!("{z:.1}")))
        } else {
            String::new()
        };
        println!(
            "{},{},{}\t{nav}\t{}\t{}\t{}\t{:.1}\t{:.1}\t{}\t{}{more}",
            p[0], p[1], p[2], gap(o[0].0), if !o[0].2 { "-" } else if o[0].1 { "down" } else { "up" }, gap(o[1].0),
            least(body), least(all), all.iter().filter(|h| h.1).count(), all.iter().filter(|h| !h.2).count()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::under;

    #[test]
    fn a_floor_is_under_what_is_over_it_or_just_beside_it() {
        let ramp = [[0.0, 0.0, 0.0], [100.0, 0.0, 50.0], [0.0, 100.0, 0.0]];
        let (z, off) = under(&[40.0, 10.0, 200.0], &ramp).unwrap();
        assert!((z - 20.0).abs() < 1e-3 && off == 0.0);
        let (z, off) = under(&[50.0, -20.0, 200.0], &ramp).unwrap();
        assert!((z - 25.0).abs() < 1e-3 && (off - 20.0).abs() < 1e-3);
        assert!(under(&[50.0, -30.0, 200.0], &ramp).is_none());
    }
}
