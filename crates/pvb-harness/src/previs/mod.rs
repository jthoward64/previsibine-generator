// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! An emulator of the game's runtime previs query.

pub mod coverage;
pub mod model;
pub mod query;

use query::{Options, View, query};

/// Per pose: whether the query failed, targets drawn and culled, walk statistics and time. `PVB_HFOV` (80) and
/// `PVB_FAR` (353840) set the view; `PVB_PREVIS_LIST` prints the culled target indices and
/// `PVB_PREVIS_WHY=<target,...>` each job's reason for those targets; `PVB_PREVIS_DEPTH=<dir>` writes the depth buffer.
pub fn run(tome: &str, poses: &[String]) -> Result<(), String> {
    let data = std::fs::read(tome).map_err(|e| format!("{tome}: {e}"))?;
    let t0 = std::time::Instant::now();
    let m = model::Model::load(&data)?;
    eprintln!("loaded {} items, {} blocks, {} targets in {:?}", m.items.len(), m.blocks.len(), m.targets.len(), t0.elapsed());
    let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (hfov, far) = (env("PVB_HFOV", 80.0), env("PVB_FAR", 353840.0));
    let list = std::env::var_os("PVB_PREVIS_LIST").is_some();
    for pose in poses {
        let v: Vec<f32> =
            pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
        let (eye, h, p) = match v[..] {
            [x, y, z, h] => ([x, y, z], h, 0.0),
            [x, y, z, h, p] => ([x, y, z], h, p),
            _ => return Err(format!("{pose}: not x,y,z,heading[,pitch]")),
        };
        let t = std::time::Instant::now();
        let o = query(&m, &View::new(eye, h, p, hfov, far), &Options::default());
        let dt = t.elapsed();
        let drawn = o.visible.iter().filter(|&&v| v).count();
        let s: Vec<String> = o
            .stats
            .iter()
            .map(|s| format!("{}/{}/{}/{}/{}/{}/{}", s.cells_walked, s.evictions, s.cov_floods, s.drops, s.orphans, s.max_live, s.raster_misses))
            .collect();
        println!(
            "{pose}\t{}\tdrawn {drawn}\tculled {}\tjobs walked/evict/flood/drop/orphan/live/miss {}\t{dt:?}",
            o.fail.map_or("ok".into(), |(j, f)| format!("FAIL job {j} {f:?}")),
            o.visible.len() - drawn,
            s.join(" ")
        );
        if let Ok(d) = std::env::var("PVB_PREVIS_DEPTH") {
            let mut b = b"P5\n64 64\n255\n".to_vec();
            for y in (0..64).rev() {
                b.extend((0..64).map(|x| (o.depth[y * 64 + x] * 255.0) as u8));
            }
            let path = format!("{d}/{}.pgm", pose.replace(',', "_"));
            std::fs::write(&path, b).map_err(|e| format!("{path}: {e}"))?;
        }
        if let Ok(w) = std::env::var("PVB_PREVIS_WHY") {
            for t in w.split(',').filter_map(|t| t.parse::<usize>().ok()) {
                println!("why\t{t}\t{:?}", o.why.iter().map(|w| w[t]).collect::<Vec<_>>());
            }
        }
        if list {
            let c: Vec<String> = (0..o.visible.len()).filter(|&i| !o.visible[i]).map(|i| i.to_string()).collect();
            println!("culled\t{}", c.join(" "));
        }
    }
    Ok(())
}
