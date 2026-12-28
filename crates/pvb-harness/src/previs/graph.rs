// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The `walk` command.

use std::fmt::Write;

pub use pvb_scene::previs::graph::*;

use super::query::{View, query};

/// Prints the graph of each pose, nearest cells first; `PVB_WALK_SVG=<dir>` also draws each as a map,
/// `PVB_WALK_MASK=<units>` the screen rows each cell from that far on is seen through, per job.
pub fn run(tome: &str, poses: &[String]) -> Result<(), String> {
    let (m, _) = super::load(tome)?;
    let opt = super::options(true)?;
    println!("pose\tcell\thops\tdistance\tbox\tpixels\tlisted\tdraws\tonly\tfrom\tids");
    for pose in poses {
        let v = super::view(pose)?;
        let o = query(&m, &v, &opt);
        if let Some((j, f)) = o.fail {
            eprintln!("{pose}: job {j} {f:?}");
            continue;
        }
        let g = graph(&m, &v, &o.logs);
        let mut order: Vec<_> = g.iter().collect();
        order.sort_by(|a, b| a.1.distance.total_cmp(&b.1.distance));
        for ((i, c), n) in order {
            let mut from: Vec<_> = n.from.iter().collect();
            from.sort_by_key(|(_, px)| std::cmp::Reverse(**px));
            println!(
                "{pose}\t{i}:{c}\t{}\t{:.0}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                n.hops.map_or("-".into(), |h| h.to_string()),
                n.distance,
                [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                n.pixels,
                n.listed,
                n.draws.len(),
                n.only,
                from.iter().map(|((i, c), px)| format!("{i}:{c}={px}")).collect::<Vec<_>>().join(" "),
                n.draws.iter().map(|d| format!("{d:08x}")).collect::<Vec<_>>().join(" ")
            );
        }
        if let Some(far) = std::env::var("PVB_WALK_MASK").ok().and_then(|v| v.parse::<f32>().ok()) {
            for (j, l) in o.logs.iter().enumerate() {
                for ((key, ..), mask) in l.flushed.iter().zip(&l.masks).filter(|((key, ..), _)| g[key].distance >= far) {
                    let n = &g[key];
                    let at = [n.lo, n.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join("..");
                    for (y, row) in mask.iter().enumerate().filter(|(_, r)| **r != 0) {
                        println!("mask\t{pose}\t{j}\t{at}\t{y}\t{row:016x}");
                    }
                }
            }
        }
        if let Ok(d) = std::env::var("PVB_WALK_SVG") {
            let path = format!("{d}/{}.svg", pose.replace(',', "_"));
            std::fs::write(&path, svg(&g, &v)).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    Ok(())
}

/// The graph from above, north up: cells redder the more only they draw, each joined to the cell that shows most of it.
fn svg(g: &Graph, v: &View) -> String {
    let (mut lo, mut hi) = ([v.eye[0], v.eye[1]], [v.eye[0], v.eye[1]]);
    for n in g.values() {
        for k in 0..2 {
            lo[k] = lo[k].min(n.lo[k]);
            hi[k] = hi[k].max(n.hi[k]);
        }
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0);
    let scale = 1600.0 / span;
    let at = |x: f32, y: f32| ((x - lo[0]) * scale, (hi[1] - y) * scale);
    let mid = |n: &Node| at((n.lo[0] + n.hi[0]) / 2.0, (n.lo[1] + n.hi[1]) / 2.0);
    let most = g.values().map(|n| n.only).max().unwrap_or(0).max(1) as f32;
    let (w, h) = ((hi[0] - lo[0]) * scale, (hi[1] - lo[1]) * scale);
    let mut s = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='-10 -10 {} {}' font-family='sans-serif'>\
         <rect x='-10' y='-10' width='100%' height='100%' fill='white'/>\n",
        w + 20.0,
        h + 20.0
    );
    for ((i, c), n) in g {
        let (x, y) = at(n.lo[0], n.hi[1]);
        let shade = 235.0 * (1.0 - (n.only as f32 / most).sqrt());
        let _ = writeln!(
            s,
            "<rect x='{x:.1}' y='{y:.1}' width='{:.1}' height='{:.1}' fill='rgb(255,{shade:.0},{shade:.0})' fill-opacity='.45' stroke='#555' \
             stroke-width='.6'><title>{i}:{c}, {} hops, {:.0} away, {} pixels, draws {}, only here {}</title></rect>",
            (n.hi[0] - n.lo[0]) * scale,
            (n.hi[1] - n.lo[1]) * scale,
            n.hops.map_or("?".into(), |h| h.to_string()),
            n.distance,
            n.pixels,
            n.draws.len(),
            n.only
        );
    }
    for n in g.values() {
        let Some(p) = n.from.iter().max_by_key(|(_, px)| **px).and_then(|(k, _)| g.get(k)) else { continue };
        let ((x0, y0), (x1, y1)) = (mid(p), mid(n));
        let _ = writeln!(s, "<path d='M{x0:.1} {y0:.1}L{x1:.1} {y1:.1}' stroke='#36c' stroke-width='.8' stroke-opacity='.6'/>");
    }
    let (x, y) = at(v.eye[0], v.eye[1]);
    for side in [-1.0, 1.0] {
        let d: [f32; 2] = std::array::from_fn(|k| (v.fwd[k] + side * v.tx * v.right[k]) * span);
        let (x1, y1) = at(v.eye[0] + d[0], v.eye[1] + d[1]);
        let _ = writeln!(s, "<path d='M{x:.1} {y:.1}L{x1:.1} {y1:.1}' stroke='#080' stroke-width='1.5' stroke-dasharray='6 4'/>");
    }
    let _ = writeln!(s, "<circle cx='{x:.1}' cy='{y:.1}' r='5' fill='#080'/></svg>");
    s
}
