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

pub fn depth(refs_tsv: &str, tomes: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    let views: Vec<_> = poses.iter().map(|p| previs::view(p)).collect::<Result<_, _>>()?;
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let src = Archives::open(archives)?;
    let max_cut = env("PVB_MAX_CUT").map_or(previsibine::previs::Settings::default().max_cut, |v| v as f32);
    let tris = losses::occluder_tris(&lib, &src, max_cut);
    let g = Geometry { opaque: Surfaces { target: vec![NONE; tris.len()], tris }, ..Default::default() };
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
        let rays: Vec<Ray> = (0..n * n)
            .map(|i| {
                let at = |c: usize| (c as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                let (x, y) = (at(i % n), at(i / n));
                let d: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + x * v.tx * v.right[k] + y * v.ty * v.up[k]);
                let len = d.iter().map(|c| c * c).sum::<f32>().sqrt();
                Ray::new(v.eye, d.map(|c| c / len), FAR)
            })
            .collect();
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
