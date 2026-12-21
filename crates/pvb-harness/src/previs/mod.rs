// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! An emulator of the game's runtime previs query.

pub mod collection;
pub mod coverage;
pub mod graph;
pub mod model;
pub mod query;

use query::{Gates, Options, Reason, View, query};

/// The tomes of a comma list as one collection, and how many of its targets are the first one's.
pub fn load(tome: &str) -> Result<(model::Model, usize), String> {
    let t0 = std::time::Instant::now();
    let tomes = tome
        .split(',')
        .map(|f| model::Model::load(&std::fs::read(f).map_err(|e| format!("{f}: {e}"))?).map_err(|e| format!("{f}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;
    for (f, t) in tome.split(',').zip(&tomes) {
        eprintln!("tome {f}: {:?}..{:?}", t.aabb.min, t.aabb.max);
    }
    let n0 = tomes[0].targets.len();
    let m = collection::merge(tomes);
    eprintln!("loaded {} items, {} blocks, {} targets in {:?}", m.items.len(), m.blocks.len(), m.targets.len(), t0.elapsed());
    Ok((m, n0))
}

pub fn gates() -> Result<Gates, String> {
    Ok(match std::env::var("PVB_GATES").as_deref() {
        Err(_) | Ok("open") => Gates::Open,
        Ok("closed") => Gates::Closed,
        Ok(f) => Gates::Doors(
            std::fs::read_to_string(f)
                .map_err(|e| format!("{f}: {e}"))?
                .split_whitespace()
                .map(|v| u32::from_str_radix(v, 16).map(|d| d & 0xFF_FFFF).map_err(|e| format!("{f}: {v}: {e}")))
                .collect::<Result<_, _>>()?,
        ),
    })
}

/// The view of a pose, see [`run`].
pub fn view(pose: &str) -> Result<View, String> {
    let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (hfov, far) = (env("PVB_HFOV", 80.0), env("PVB_FAR", 353840.0));
    let n: Vec<f32> = pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
    let mut v = match n[..] {
        [x, y, z, h] => View::new([x, y, z], h, 0.0, hfov, far),
        [x, y, z, h, p] => View::new([x, y, z], h, p, hfov, far),
        ref m if m.len() == 16 => View::from_clip(std::array::from_fn(|r| std::array::from_fn(|k| m[4 * r + k])), far),
        _ => return Err(format!("{pose}: not x,y,z,heading[,pitch] or a 4 x 4 matrix")),
    };
    v.growth = env("PVB_GROWTH", 0.0);
    v.threshold = env("PVB_THRESHOLD", 768.0);
    Ok(v)
}

/// The IDs drawn from each pose with the tomes of the comma list `tome` loaded, gates open; None where the query fails.
/// `PVB_HFOV`, `PVB_FAR`, `PVB_GROWTH` and `PVB_THRESHOLD` as for [`run`].
pub fn drawn_ids(tome: &str, poses: &[View]) -> Result<Vec<Option<std::collections::HashSet<u32>>>, String> {
    let (m, _) = load(tome)?;
    Ok(poses
        .iter()
        .map(|v| {
            let o = query(&m, v, &Options::default());
            o.fail.is_none().then(|| (0..m.targets.len()).filter(|&i| o.visible[i]).map(|i| m.targets[i].id).collect())
        })
        .collect())
}

/// A pose is `x,y,z,heading[,pitch]`, or the 16 values of the game's own world to clip matrix by row, whose angles come
/// out up to 0.001 degrees off those asked for, enough to move a portal edge across a pixel.
/// `tome` is one tome or a comma list merged as an exterior collection, reported for the first tome's targets (drawn
/// when any target with its id is visible). Per pose: whether the query failed, targets drawn and culled, walk
/// statistics and time. `PVB_HFOV` (80), `PVB_FAR` (353840) and `PVB_THRESHOLD` (768; `fAccurateOcclusionThreshold`,
/// the largest ANAM of the player cell's regions) set the view; `PVB_PREVIS_LIST` prints the culled target indices and
/// `PVB_PREVIS_WHY=<target or x<hex id>,...>` each job's reason for those targets; `PVB_PREVIS_DEPTH=<dir>` writes the
/// depth buffer, named by the pose or a matrix's place among them; `PVB_PREVIS_IDS` prints the tome's target IDs, then
/// each pose's drawn IDs; `PVB_PREVIS_JOBS` the collection's target IDs, then each job's visible target indices;
/// `PVB_PREVIS_LINKS` prints the collection's cross-tome records as `link <item> <cell> <words>`. `PVB_GATES` is `open`
/// (default), `closed`, or a file of open doors' form IDs in hex, one per line (only the low 24 bits count).
pub fn run(tome: &str, poses: &[String]) -> Result<(), String> {
    let (m, n0) = load(tome)?;
    let list = std::env::var_os("PVB_PREVIS_LIST").is_some();
    let opt = Options { gates: gates()?, ..Options::default() };
    if std::env::var_os("PVB_PREVIS_IDS").is_some() {
        let mut v: Vec<u32> = m.targets[..n0].iter().map(|g| g.id).collect();
        v.sort_unstable();
        v.dedup();
        println!("targets\t{}", v.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" "));
    }
    if std::env::var_os("PVB_PREVIS_JOBS").is_some() {
        println!("index\t{}", m.targets.iter().map(|g| format!("{:08x}", g.id)).collect::<Vec<_>>().join(" "));
    }
    for (i, pose) in poses.iter().enumerate() {
        let t = std::time::Instant::now();
        let v = view(pose)?;
        let o = query(&m, &v, &opt);
        let dt = t.elapsed();
        let ids: std::collections::HashSet<u32> = (0..m.targets.len()).filter(|&i| o.visible[i]).map(|i| m.targets[i].id).collect();
        let shown: Vec<bool> = m.targets[..n0].iter().map(|g| ids.contains(&g.id)).collect();
        let drawn = shown.iter().filter(|&&v| v).count();
        let s: Vec<String> = o
            .stats
            .iter()
            .map(|s| {
                format!(
                    "{}/{}/{}/{}/{}/{}/{}/{}/{}",
                    s.cells_walked, s.evictions, s.cov_floods, s.drops, s.orphans, s.max_live, s.raster_misses, s.records_walked,
                    s.records_picked
                )
            })
            .collect();
        println!(
            "{pose}\t{}\tdrawn {drawn}\tculled {}\tjobs walked/evict/flood/drop/orphan/live/miss/scan/pick {}\t{dt:?}",
            o.fail.map_or("ok".into(), |(j, f)| format!("FAIL job {j} {f:?}")),
            n0 - drawn,
            s.join(" ")
        );
        if let Ok(d) = std::env::var("PVB_PREVIS_DEPTH") {
            let mut b = b"P5\n64 64\n255\n".to_vec();
            for y in (0..64).rev() {
                b.extend((0..64).map(|x| (o.depth[y * 64 + x] * 255.0) as u8));
            }
            let raw = o.depth.iter().flat_map(|v| v.to_le_bytes()).collect();
            for (ext, bytes) in [("pgm", b), ("f32", raw)] {
                let name = if pose.split(',').count() == 16 { i.to_string() } else { pose.replace(',', "_") };
                let path = format!("{d}/{name}.{ext}");
                std::fs::write(&path, bytes).map_err(|e| format!("{path}: {e}"))?;
            }
        }
        if let Ok(w) = std::env::var("PVB_PREVIS_WHY") {
            for t in w.split(',') {
                let (t, id) = match t.strip_prefix('x') {
                    Some(h) => match u32::from_str_radix(h, 16) {
                        Ok(id) => (usize::MAX, id),
                        Err(_) => continue,
                    },
                    None => match t.parse::<usize>() {
                        Ok(t) if t < m.targets.len() => (t, m.targets[t].id),
                        _ => continue,
                    },
                };
                for (i, tg) in m.targets.iter().enumerate().filter(|(_, g)| g.id == id) {
                    println!("why\t{t}\t{i}\t{id:08x}\t{:?}\t{:?}..{:?}", o.why.iter().map(|w| w[i]).collect::<Vec<_>>(), tg.lo, tg.hi);
                }
            }
        }
        if std::env::var_os("PVB_PREVIS_JOBS").is_some() {
            for (j, w) in o.why.iter().enumerate() {
                let v: Vec<String> = (0..w.len()).filter(|&i| w[i] == Reason::Visible).map(|i| i.to_string()).collect();
                println!("job\t{j}\t{}", v.join(" "));
            }
        }
        if std::env::var_os("PVB_PREVIS_IDS").is_some() {
            let mut v: Vec<u32> = ids.iter().copied().collect();
            v.sort_unstable();
            println!("ids\t{}", v.iter().map(|i| format!("{i:08x}")).collect::<Vec<_>>().join(" "));
        }
        if list {
            let c: Vec<String> = (0..n0).filter(|&i| !shown[i]).map(|i| i.to_string()).collect();
            println!("culled\t{}", c.join(" "));
        }
    }
    Ok(())
}
