// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The commands of the emulated query.

pub mod graph;
pub mod joined;

pub use pvb_scene::previs::{collection, coverage, model, query};

use query::{Gates, Options, Reason, View, Watch, query};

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
    let mut links = std::env::var_os("PVB_PREVIS_LINKS").map(|_| Vec::new());
    let mut m = collection::merge(tomes, links.as_mut());
    links.iter().flatten().for_each(|l| println!("{l}"));
    simulated(&mut m)?;
    eprintln!("loaded {} items, {} blocks, {} targets in {:?}", m.items.len(), m.blocks.len(), m.targets.len(), t0.elapsed());
    Ok((m, n0))
}

/// Changes a tome could carry, made to the loaded one: `PVB_SIM_LOD=<factor>` scales the distance from which coarse blocks
/// are walked (0: never), `PVB_SIM_GROW=<units>` sets every block's portal growth, `PVB_SIM_WINDOWS=<tome>` takes each
/// target's distance window from the target of that id there, `PVB_SIM_FAR=<file>,<times>,<plus>,<least>` caps each
/// target's distance by what `pvb-harness farthest` found.
fn simulated(m: &mut model::Model) -> Result<(), String> {
    let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
    if let Some(f) = num("PVB_SIM_LOD") {
        m.items.iter_mut().for_each(|i| i.lod *= f);
    }
    if let Some(g) = num("PVB_SIM_GROW") {
        m.blocks.iter_mut().for_each(|b| b.grow = g);
    }
    if let Ok(f) = std::env::var("PVB_SIM_WINDOWS") {
        let o = model::Model::load(&std::fs::read(&f).map_err(|e| format!("{f}: {e}"))?).map_err(|e| format!("{f}: {e}"))?;
        let by: std::collections::HashMap<u32, (f32, f32)> = o.targets.iter().map(|t| (t.id, t.dist2)).collect();
        m.targets.iter_mut().for_each(|t| t.dist2 = by.get(&t.id).copied().unwrap_or(t.dist2));
    }
    // file, times, plus, at least: no target is drawn from farther than its line's distance says, lines `id distance rays partly`
    if let Ok(v) = std::env::var("PVB_SIM_FAR") {
        let p: Vec<&str> = v.split(',').collect();
        let [f, k @ ..] = &p[..] else { return Err(format!("{v}: no file")) };
        let k: Vec<f32> = k.iter().map(|x| x.parse().map_err(|e| format!("{x}: {e}"))).collect::<Result<_, _>>()?;
        let [times, plus, least] = k[..] else { return Err(format!("{v}: not file,times,plus,least")) };
        let mut by = std::collections::HashMap::new();
        for l in std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?.lines() {
            let c: Vec<&str> = l.split('\t').collect();
            if let [id, d, _, _] = c[..] {
                by.insert(u32::from_str_radix(id, 16).map_err(|e| format!("{id}: {e}"))?, d.parse::<f32>().map_err(|e| format!("{d}: {e}"))?);
            }
        }
        for t in &mut m.targets {
            if let Some(d) = by.get(&t.id) {
                t.dist2.1 = t.dist2.1.min((d * times + plus).max(least).powi(2));
            }
        }
    }
    Ok(())
}

/// The query's options from `PVB_GATES` and the variables that make it print its walk.
pub fn options(log: bool) -> Result<Options, String> {
    let var = |k: &str| std::env::var(k).ok();
    let watch = Watch {
        target: var("PVB_PREVIS_TRACE").and_then(|v| v.parse().ok()),
        faces: var("PVB_PREVIS_FACES").and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))),
        items: var("PVB_PREVIS_ITEMS").map_or(Vec::new(), |v| v.split(',').filter_map(|i| i.parse().ok()).collect()),
        starts: std::env::var_os("PVB_PREVIS_START").is_some(),
        pixel: var("PVB_PREVIS_PIXEL").and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))),
        raster: std::env::var_os("PVB_PREVIS_CHECK").is_some(),
    };
    Ok(Options { gates: gates()?, log, watch })
}

fn gates() -> Result<Gates, String> {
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

/// Prints every cell of the comma list `tome`: its block's item, its index, its box, the block's distance scale, whether
/// the item is a leaf and the targets it lists. `PVB_LIST_WINDOWS` prints each target's id, distance window and box instead.
pub fn lists(tome: &str) -> Result<(), String> {
    let (m, _) = load(tome)?;
    if std::env::var_os("PVB_LIST_WINDOWS").is_some() {
        for t in &m.targets {
            println!("{:08x}\t{}\t{}\t{}", t.id, t.dist2.0.sqrt(), t.dist2.1.sqrt(), [t.lo, t.hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."));
        }
        return Ok(());
    }
    println!("cell\tbox\tlod\tleaf\tids");
    for b in &m.blocks {
        for (i, c) in b.cells.iter().enumerate() {
            let lo: [f32; 3] = std::array::from_fn(|k| f32::from(c.q[k].0) * b.s[k] + b.lo[k]);
            let hi: [f32; 3] = std::array::from_fn(|k| f32::from(c.q[k].1) * b.s[k] + b.lo[k]);
            println!(
                "{}:{i}\t{}\t{}\t{}\t{}",
                b.item,
                [lo, hi].map(|p| p.map(|x| format!("{x:.0}")).join(",")).join(".."),
                m.items[b.item].lod,
                u8::from(m.items[b.item].axis.is_none()),
                c.targets.iter().map(|&t| format!("{:08x}", m.targets[t as usize].id)).collect::<Vec<_>>().join(" ")
            );
        }
    }
    Ok(())
}

/// Prints how the cells of the comma list `tome` are linked: records per cell and by kind, and how far faces are split.
pub fn portals(tome: &str) -> Result<(), String> {
    let (m, _) = load(tome)?;
    let dist = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v.get(((v.len() - 1) as f64 * q) as usize).copied().unwrap_or(0.0);
        format!("mean {:.1} median {:.1} p90 {:.1} max {:.1}", v.iter().sum::<f64>() / v.len().max(1) as f64, at(0.5), at(0.9), at(1.0))
    };
    let (mut cells, mut per_cell, mut near, mut split, mut area, mut side) = (0usize, vec![], vec![], vec![], vec![], vec![]);
    // same tile, other tile, boundary, gate
    let mut kind = [0u64; 4];
    // cells a boundary face tree cannot name, and of those the ones with a boundary record
    let (mut past, mut shut) = (0usize, 0usize);
    // per block: its cells, and the groups of them joined by its own portals
    let (mut held, mut regions, mut boxed) = (vec![], vec![], vec![]);
    for b in &m.blocks {
        cells += b.cells.len();
        let mut group: Vec<usize> = (0..b.cells.len()).collect();
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i {
                g[i] = g[g[i]];
                i = g[i];
            }
            i
        }
        for (ci, c) in b.cells.iter().enumerate() {
            for w in b.records[c.records.clone()].iter().filter(|w| w[0] & 3 << 27 == 0 && (w[0] & 0x3FF_FFFF) as usize == b.item) {
                let (x, y) = (root(&mut group, ci), root(&mut group, (w[1] >> 16) as usize));
                group[x] = y;
            }
        }
        // over 1 only where cells' boxes overlap
        let vol = |q: &[(u16, u16); 3]| q.iter().map(|&(l, h)| f64::from(h.saturating_sub(l))).product::<f64>();
        let whole = (0..3).map(|k| f64::from((b.hi[k] - b.lo[k]) / b.s[k])).product::<f64>();
        if whole > 0.0 {
            boxed.push(b.cells.iter().map(|c| vol(&c.q)).sum::<f64>() / whole);
        }
        held.push(b.cells.len() as f64);
        regions.push((0..group.len()).filter(|&i| group[i] == i).count() as f64);
        for (ci, c) in b.cells.iter().enumerate() {
            let recs = &b.records[c.records.clone()];
            per_cell.push(recs.len() as f64);
            if ci as u32 > uvd::MAX_FACE_CELL {
                past += 1;
                shut += usize::from(recs.iter().any(|w| w[0] & 1 << 28 != 0));
            }
            side.push((0..3).map(|a| (c.q[a].1 - c.q[a].0) as f64 * b.s[a] as f64).fold(0.0, f64::max));
            let mut to = std::collections::HashMap::<(u32, u32), u32>::new();
            for w in recs {
                let (gate, boundary) = (w[0] & 1 << 27 != 0, w[0] & 1 << 28 != 0);
                let item = w[0] & 0x3FF_FFFF;
                kind[if gate { 3 } else if boundary { 2 } else if item as usize != b.item { 1 } else { 0 }] += 1;
                if gate || boundary {
                    continue;
                }
                *to.entry((item, w[1] >> 16)).or_default() += 1;
                let a = (w[0] >> 30) as usize;
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                let span = |x: u32, k: usize| ((x & 0xFFFF) as f64 - (x >> 16) as f64) * b.s[k] as f64;
                area.push((span(w[2], u) * span(w[3], v)).abs().sqrt());
            }
            near.push(to.len() as f64);
            split.extend(to.values().map(|&n| n as f64));
        }
    }
    if let Ok(id) = std::env::var("PVB_PORTALS_TARGET") {
        let id = u32::from_str_radix(&id, 16).map_err(|e| format!("{id}: {e}"))?;
        for (ti, t) in m.targets.iter().enumerate().filter(|(_, t)| t.id == id) {
            println!("target {id:08x} box {:?}..{:?}", t.lo, t.hi);
            for b in &m.blocks {
                for (ci, c) in b.cells.iter().enumerate().filter(|(_, c)| c.targets.contains(&(ti as u32))) {
                    let world = |k: usize, q: u16| b.lo[k] + f32::from(q) * b.s[k];
                    println!("  listed by {}:{ci} {:?}..{:?}", b.item, std::array::from_fn::<f32, 3, _>(|k| world(k, c.q[k].0)), std::array::from_fn::<f32, 3, _>(|k| world(k, c.q[k].1)));
                }
            }
        }
    }
    if let Ok(at) = std::env::var("PVB_PORTALS_AT") {
        let p: Vec<f32> = at.split(',').map(|c| c.parse().map_err(|e| format!("{at}: {e}"))).collect::<Result<_, _>>()?;
        let p = [p[0], p[1], p[2]];
        for b in m.blocks.iter().filter(|b| (0..3).all(|k| b.lo[k] <= p[k] && p[k] <= b.hi[k])) {
            let world = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
            let bounds = |c: &model::Cell| format!("{:?}..{:?}", std::array::from_fn::<f32, 3, _>(|k| world(k, c.q[k].0.into())), std::array::from_fn::<f32, 3, _>(|k| world(k, c.q[k].1.into())));
            for ci in b.cells_at(p) {
                let c = &b.cells[ci as usize];
                println!("cell {}:{ci} {} targets {} records {}", b.item, bounds(c), c.targets.len(), c.records.len());
                for w in &b.records[c.records.clone()] {
                    let a = (w[0] >> 30) as usize;
                    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                    let span = |x: u32, k: usize| format!("{}..{}", world(k, x >> 16), world(k, x & 0xFFFF));
                    println!(
                        "  face {} axis {a} bits {:#x} to {}:{} plane {} rect {} {}",
                        w[0] >> 29,
                        w[0] >> 26 & 7,
                        w[0] & 0x3FF_FFFF,
                        w[1] >> 16,
                        world(a, w[1] & 0xFFFF),
                        span(w[2], u),
                        span(w[3], v)
                    );
                }
            }
        }
    }
    let n: u64 = kind.iter().sum();
    println!("blocks {} cells {cells} records {n}", m.blocks.len());
    let coarse: Vec<&model::Item> = m.items.iter().filter(|i| i.axis.is_some() && i.block.is_some()).collect();
    let cells_of = |i: &model::Item| i.block.map_or(0, |b| m.blocks[b].cells.len());
    println!(
        "coarse blocks {} with {} cells, lod scale {:?}; leaf blocks {}",
        coarse.len(),
        coarse.iter().map(|i| cells_of(i)).sum::<usize>(),
        coarse.iter().map(|i| i.lod).fold(None, |r: Option<(f32, f32)>, l| Some(r.map_or((l, l), |(a, b)| (a.min(l), b.max(l))))),
        m.blocks.len() - coarse.len()
    );
    println!("records by kind: same tile {} other tile {} boundary {} gate {}", kind[0], kind[1], kind[2], kind[3]);
    println!("cells over 128 records: {}", per_cell.iter().filter(|&&n| n > 128.0).count());
    println!("cells past index {}: {past}, with a boundary record: {shut}", uvd::MAX_FACE_CELL);
    println!("regions {}", regions.iter().sum::<f64>());
    println!("cells per block: {}", dist(&mut held));
    println!("regions per block: {}", dist(&mut regions));
    println!("cell boxes over block volume: {}", dist(&mut boxed));
    println!("records per cell: {}", dist(&mut per_cell));
    println!("neighbours per cell: {}", dist(&mut near));
    println!("records per neighbour: {}", dist(&mut split));
    println!("portal side (root of area, units): {}", dist(&mut area));
    println!("cell longest side (units): {}", dist(&mut side));
    Ok(())
}

/// Prints the portals between the leaf cells of different tomes of the comma list `tome`, one way each: the cells, as item and
/// index, the axis, the plane and the rectangle on the next two axes, without what the runtime grows them by.
pub fn borders(tome: &str) -> Result<(), String> {
    let boxes: Vec<uvd::Aabb> = tome
        .split(',')
        .map(|f| Ok(model::Model::load(&std::fs::read(f).map_err(|e| format!("{f}: {e}"))?).map_err(|e| format!("{f}: {e}"))?.aabb))
        .collect::<Result<_, String>>()?;
    let (m, _) = load(tome)?;
    let own = |i: &model::Item| boxes.iter().position(|b| (0..3).all(|k| b.min[k] <= i.region.min[k] && i.region.max[k] <= b.max[k]));
    println!("from\tto\taxis\tplane\tlo\thi");
    for b in m.blocks.iter().filter(|b| m.items[b.item].axis.is_none()) {
        let Some(from) = own(&m.items[b.item]) else { continue };
        for (ci, c) in b.cells.iter().enumerate() {
            for w in b.records[c.records.clone()].iter().filter(|w| w[0] >> 29 & 1 == 1 && w[0] & 3 << 27 == 0) {
                let to = &m.items[(w[0] & 0x3FF_FFFF) as usize];
                if to.axis.is_some() || own(to).is_none_or(|t| t == from) {
                    continue;
                }
                let a = (w[0] >> 30) as usize;
                let world = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                println!(
                    "{}:{ci}\t{}:{}\t{a}\t{:.0}\t{:.1},{:.1}\t{:.1},{:.1}",
                    b.item, w[0] & 0x3FF_FFFF, w[1] >> 16, world(a, w[1] & 0xFFFF),
                    world(u, w[2] >> 16), world(v, w[3] >> 16), world(u, w[2] & 0xFFFF), world(v, w[3] & 0xFFFF)
                );
            }
        }
    }
    Ok(())
}

/// The view of a pose, see [`run`].
pub fn view(pose: &str) -> Result<View, String> {
    let env = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (hfov, shape, far) = (env("PVB_HFOV", 80.0), env("PVB_SHAPE", 9.0 / 16.0), env("PVB_FAR", 353840.0));
    let n: Vec<f32> = pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
    let mut v = match n[..] {
        [x, y, z, h] => View::shaped([x, y, z], h, 0.0, hfov, shape, far),
        [x, y, z, h, p] => View::shaped([x, y, z], h, p, hfov, shape, far),
        ref m if m.len() == 16 => View::from_clip(std::array::from_fn(|r| std::array::from_fn(|k| m[4 * r + k])), far),
        ref m if m.len() == 19 => View {
            eye: [m[0], m[1], m[2]],
            ..View::from_clip(std::array::from_fn(|r| std::array::from_fn(|k| m[3 + 4 * r + k])), far)
        },
        _ => return Err(format!("{pose}: not x,y,z,heading[,pitch], a 4 x 4 matrix or an eye and one")),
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

/// The depth buffer of each pose with the tomes of the comma list `tome` loaded, gates open; None where the query fails.
pub fn depths(tome: &str, poses: &[View]) -> Result<Vec<Option<Vec<f32>>>, String> {
    let (m, _) = load(tome)?;
    Ok(poses
        .iter()
        .map(|v| {
            let o = query(&m, v, &Options::default());
            o.fail.is_none().then_some(o.depth)
        })
        .collect())
}

/// A pose is `x,y,z,heading[,pitch]`, or the 16 values of the game's own world to clip matrix by row, whose angles come
/// out up to 0.001 degrees off those asked for, enough to move a portal edge across a pixel. With x,y,z before them
/// they are the eye, which the matrix alone holds only coarsely far from the origin.
/// `tome` is one tome or a comma list merged as an exterior collection, reported for the first tome's targets (drawn
/// when any target with its id is visible). Per pose: whether the query failed, targets drawn and culled, walk
/// statistics and time. `PVB_HFOV` (80), `PVB_SHAPE` (0.5625, height over width), `PVB_FAR` (353840) and `PVB_THRESHOLD` (768; `fAccurateOcclusionThreshold`,
/// the largest ANAM of the player cell's regions) set the view; `PVB_PREVIS_LIST` prints the culled target indices and
/// `PVB_PREVIS_WHY=<target or x<hex id>,...>` each job's reason for those targets; `PVB_PREVIS_DEPTH=<dir>` writes the
/// depth buffer, named by the pose or a matrix's place among them; `PVB_PREVIS_IDS` prints the tome's target IDs, then
/// each pose's drawn IDs; `PVB_PREVIS_JOBS` the collection's target IDs, then each job's visible target indices;
/// `PVB_PREVIS_CELLS` prints each cell tested, its coverage pixels and the targets it shows;
/// `PVB_PREVIS_WORK` prints each job's counts of what its time goes to ([`query::Work`]);
/// `PVB_PREVIS_LINKS` prints the collection's cross-tome records as `link <item> <cell> <words>`. `PVB_GATES` is `open`
/// (default), `closed`, or a file of open doors' form IDs in hex, one per line (only the low 24 bits count).
pub fn run(tome: &str, poses: &[String]) -> Result<(), String> {
    let (m, n0) = load(tome)?;
    let list = std::env::var_os("PVB_PREVIS_LIST").is_some();
    let cells = std::env::var_os("PVB_PREVIS_CELLS").is_some();
    let opt = options(cells)?;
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
        if cells {
            for ((item, cell), px, seen) in o.logs.iter().flat_map(|l| &l.flushed) {
                println!("cell\t{item}:{cell}\t{px}\t{}", seen.iter().map(|&t| format!("{:08x}", m.targets[t].id)).collect::<Vec<_>>().join(" "));
            }
        }
        if std::env::var_os("PVB_PREVIS_WORK").is_some() {
            for (j, s) in o.stats.iter().enumerate() {
                println!("work\t{j}\tcells {} records {} picked {} {}", s.cells_walked, s.records_walked, s.records_picked, format!("{:?}", s.work).replace(['{', '}', ',', ':'], "").replacen("Work ", "", 1));
            }
        }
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
