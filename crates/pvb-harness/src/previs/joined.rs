// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a tome with joined cells draws more than the tome it was joined from.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::graph::Key;
use super::model::Model;
use super::query::{Options, query};

type Box3 = ([f32; 3], [f32; 3]);

/// Every cell of the leaf tiles, its box and the IDs it lists.
fn leaves(m: &Model) -> BTreeMap<Key, (Box3, HashSet<u32>)> {
    let mut out = BTreeMap::new();
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_none()) {
        let Some(b) = it.block.map(|b| &m.blocks[b]) else { continue };
        for (ci, c) in b.cells.iter().enumerate() {
            let lo = std::array::from_fn(|k| f32::from(c.q[k].0) * b.s[k] + b.lo[k]);
            let hi = std::array::from_fn(|k| f32::from(c.q[k].1) * b.s[k] + b.lo[k]);
            out.insert((i, ci as u32), ((lo, hi), c.targets.iter().map(|&t| m.targets[t as usize].id).collect()));
        }
    }
    out
}

/// Per pose the targets `joined` draws that `base`, whose cells are boxes, does not, by the best reason of the cells that
/// draw them: `cover`, a part listing it is walked in both but seen through more of the screen; `list`, only parts that do not
/// list it are walked in the base; `leak`, none of the cell's parts is. No coarse blocks in either.
pub fn run(base: &str, joined: &str, poses: &[String]) -> Result<(), String> {
    let ((b, _), (j, _)) = (super::load(base)?, super::load(joined)?);
    let (lb, lj) = (leaves(&b), leaves(&j));
    let mut parts: HashMap<Key, Vec<Key>> = HashMap::new();
    let mut lost = 0;
    for (k, ((lo, hi), _)) in &lb {
        let p: [f32; 3] = std::array::from_fn(|a| (lo[a] + hi[a]) / 2.0);
        let at = lj.keys().map(|k| k.0).collect::<std::collections::BTreeSet<_>>().into_iter().find_map(|i| {
            let r = &j.items[i].region;
            let b = &j.blocks[j.items[i].block?];
            super::query::holds(r, p).then(|| b.cells_at(p).first().map(|c| (i, *c))).flatten()
        });
        match at {
            Some(at) => parts.entry(at).or_default().push(*k),
            None => lost += 1,
        }
    }
    println!("base cells {} joined {} without a joined cell {lost}", lb.len(), lj.len());
    let opt = Options { gates: super::gates()?, log: true };
    let (mut n, mut drawn) = ([0usize; 3], [0usize; 2]);
    // of `list`: how far the walked part is from the nearest that lists the target
    let mut gaps: Vec<f32> = Vec::new();
    for pose in poses {
        let v = super::view(pose)?;
        let (ob, oj) = (query(&b, &v, &opt), query(&j, &v, &opt));
        if ob.fail.is_some() || oj.fail.is_some() {
            continue;
        }
        let ids = |m: &Model, o: &super::query::Outcome| -> HashSet<u32> { (0..m.targets.len()).filter(|&i| o.visible[i]).map(|i| m.targets[i].id).collect() };
        let (db, dj) = (ids(&b, &ob), ids(&j, &oj));
        drawn[0] += db.len();
        drawn[1] += dj.len();
        let walked: HashSet<Key> = ob.logs.iter().flat_map(|l| &l.flushed).map(|f| f.0).collect();
        let mut by: HashMap<u32, Vec<Key>> = HashMap::new();
        for (k, _, seen) in oj.logs.iter().flat_map(|l| &l.flushed) {
            for t in seen.iter().map(|&t| j.targets[t].id).filter(|t| !db.contains(t)) {
                by.entry(t).or_default().push(*k);
            }
        }
        for (t, rooms) in by {
            let best = rooms.iter().filter_map(|r| parts.get(r)).map(|p| {
                let on: Vec<&Key> = p.iter().filter(|k| walked.contains(k)).collect();
                let lists: Vec<&Key> = p.iter().filter(|k| lb[k].1.contains(&t)).collect();
                if on.iter().any(|k| lists.contains(k)) {
                    return (0, 0.0);
                }
                let gap = on.iter().flat_map(|a| lists.iter().map(move |c| (a, c))).map(|(a, c)| {
                    let ((al, ah), (cl, ch)) = (lb[a].0, lb[c].0);
                    (0..3).map(|k| (al[k] - ch[k]).max(cl[k] - ah[k]).max(0.0).powi(2)).sum::<f32>().sqrt()
                }).fold(f32::INFINITY, f32::min);
                (if on.is_empty() { 2 } else { 1 }, gap)
            }).min_by(|a, b| a.partial_cmp(b).expect("no NaN"));
            if let Some((why, gap)) = best {
                n[why] += 1;
                if why == 1 {
                    gaps.push(gap);
                }
            }
        }
    }
    gaps.sort_by(f32::total_cmp);
    let q = |f: f32| gaps.get((gaps.len().saturating_sub(1) as f32 * f) as usize).copied().unwrap_or(0.0);
    println!("drawn {} -> {}, only joined: cover {} list {} leak {}; list gap p25 {:.0} median {:.0} p75 {:.0} p90 {:.0}", drawn[0], drawn[1], n[0], n[1], n[2], q(0.25), q(0.5), q(0.75), q(0.9));
    Ok(())
}
