// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! How a shipped tome lists targets in its cells, against rules that would list them again.

use std::collections::{HashMap, HashSet};

use previsibine::generate::Drawn;
use previsibine::retarget::Space;
use previsibine::scene;
use rayon::prelude::*;

use crate::{Archives, csgs, env_csg_maps, env_settings, lib_cell, read_cells};

/// The targets of the cells of `refs_tsv` with what they draw.
pub fn drawn(refs_tsv: &str, archives: &[String]) -> Result<Vec<Drawn>, String> {
    let src = Archives::open(archives)?;
    let cells = read_cells(refs_tsv)?;
    let meshes = scene::load_meshes(cells.iter().flat_map(|(_, r)| r).map(|r| &r.model), &src, env_settings().max_cut);
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let maps = env_csg_maps()?;
    previsibine::generate::drawn(&meshes, &lib, &src, &csgs(&maps)?).map_err(|e| e.to_string())
}

/// (cell, target) pairs as one number.
fn pair(c: usize, t: usize) -> u64 {
    (c as u64) << 24 | t as u64
}

/// Per margin, each rule's lists against the tome's own over the leaf tiles' cells: pairs in both, the rule's only,
/// the tome's only. Rules: a triangle within the margin of the cell's free space (`tri`), one turned to it (`face`),
/// the target's box within the margin of it (`box`), and the same three against the cell's box (`ctri`, `cface`, `cbox`).
pub fn rule(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let drawn = drawn(refs_tsv, archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let space = Space::new(&tome).map_err(|e| e.to_string())?;
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let mut at: HashMap<u32, usize> = HashMap::new();
    let mut twice = 0;
    for (i, id) in ids.iter().enumerate() {
        twice += usize::from(at.insert(*id, i).is_some());
    }
    let ours: HashSet<u32> = drawn.iter().map(|d| d.target.id).collect();
    let lists = tome.cell_lists().map_err(|e| e.to_string())?;
    let leaf: Vec<bool> = (0..space.blocks.len()).flat_map(|b| vec![space.leaf(b); space.blocks[b].nodes.len()]).collect();
    let boxes: Vec<uvd::Aabb> = (0..space.cells()).map(|c| space.cell_box(c)).collect();
    let mut theirs: HashSet<u64> = HashSet::new();
    let (mut coarse, mut unknown) = (0usize, 0usize);
    for (c, l) in lists.iter().flatten().enumerate() {
        for &t in l {
            if !ours.contains(&ids[t as usize]) {
                unknown += 1;
            } else if leaf[c] {
                theirs.insert(pair(c, t as usize));
            } else {
                coarse += 1;
            }
        }
    }
    let known: Vec<&Drawn> = drawn.iter().filter(|d| at.contains_key(&d.target.id)).collect();
    println!(
        "targets {} tome, {} derived, {} in both, {twice} tome ids twice; shadow {} loose {} no triangles {}; cells {} ({} in leaf tiles); pairs {} leaf, {coarse} above, {unknown} of targets not derived",
        ids.len(),
        drawn.len(),
        known.len(),
        known.iter().filter(|d| d.shadow).count(),
        known.iter().filter(|d| !d.fixed && !d.shadow).count(),
        known.iter().filter(|d| d.tris.is_empty()).count(),
        space.cells(),
        leaf.iter().filter(|&&l| l).count(),
        theirs.len()
    );
    let margins: Vec<f32> = std::env::var("PVB_RULE_MARGINS").map_or(vec![0.0, 1.0, 4.0, 16.0, 32.0, 64.0], |v| v.split(',').filter_map(|m| m.parse().ok()).collect());
    println!("margin\trule\tboth\trule only\ttome only\tprecision\trecall\tcombined both/rule/tome\treferences\tno triangles");
    let known_at: HashMap<usize, &Drawn> = known.iter().map(|d| (at[&d.target.id], *d)).collect();
    for &m in &margins {
        // tri, face, box, ctri, cface, cbox
        let per: Vec<[Vec<u64>; 6]> = known
            .par_iter()
            .map(|d| {
                let t = at[&d.target.id];
                let mut out: [HashSet<u64>; 6] = Default::default();
                let b = uvd::Aabb { min: d.target.aabb.min, max: d.target.aabb.max };
                space.boxed(&b, m, |c| {
                    out[2].insert(pair(c, t));
                });
                let g = uvd::Aabb { min: b.min.map(|v| v - m), max: b.max.map(|v| v + m) };
                let near: Vec<usize> = (0..boxes.len()).filter(|&c| leaf[c] && (0..3).all(|k| g.min[k] <= boxes[c].max[k] && g.max[k] >= boxes[c].min[k])).collect();
                out[5].extend(near.iter().map(|&c| pair(c, t)));
                for tri in &d.tris {
                    space.reached(tri, m, |r| {
                        out[0].insert(pair(r.cell, t));
                        if r.facing {
                            out[1].insert(pair(r.cell, t));
                        }
                    });
                    for &c in &near {
                        if out[4].contains(&pair(c, t)) {
                            continue;
                        }
                        let gb = uvd::Aabb { min: boxes[c].min.map(|v| v - m), max: boxes[c].max.map(|v| v + m) };
                        let half: [f32; 3] = std::array::from_fn(|k| (gb.max[k] - gb.min[k]) / 2.0);
                        if previsibine::voxel::tri_box_overlap(std::array::from_fn(|k| gb.min[k] + half[k]), half, tri) {
                            out[3].insert(pair(c, t));
                            let n = previsibine::sight::normal(tri);
                            if (0..3).map(|k| n[k] * (if n[k] > 0.0 { boxes[c].max[k] } else { boxes[c].min[k] } - tri[0][k])).sum::<f32>() > 0.0 {
                                out[4].insert(pair(c, t));
                            }
                        }
                    }
                }
                out.map(|s| s.into_iter().collect())
            })
            .collect();
        // precombined and fixed, a reference of its own, nothing to draw
        let class = |d: &Drawn| if d.tris.is_empty() { 2 } else if d.target.id >> 24 == 0xFD { 0 } else { 1 };
        let mut all = [0usize; 3];
        for p in &theirs {
            all[class(known_at[&((p & 0xFF_FFFF) as usize)])] += 1;
        }
        for (k, name) in ["tri", "face", "box", "ctri", "cface", "cbox"].iter().enumerate() {
            let (mut both, mut only) = ([0usize; 3], [0usize; 3]);
            for (d, p) in known.iter().zip(&per).flat_map(|(d, p)| p[k].iter().map(move |p| (d, p))) {
                match theirs.contains(p) {
                    true => both[class(d)] += 1,
                    false => only[class(d)] += 1,
                }
            }
            let (b, o, a): (usize, usize, usize) = (both.iter().sum(), only.iter().sum(), all.iter().sum());
            let by: Vec<String> = (0..3).map(|c| format!("{}/{}/{}", both[c], only[c], all[c] - both[c])).collect();
            println!("{m}\t{name}\t{b}\t{o}\t{}\t{:.4}\t{:.4}\t{}", a - b, b as f64 / (b + o).max(1) as f64, b as f64 / a.max(1) as f64, by.join("\t"));
        }
    }
    Ok(())
}

/// Lattice voxels of side `v` that `tris` cross.
fn voxels(tris: &[scene::Tri], v: f32) -> HashSet<[i32; 3]> {
    let mut out = HashSet::new();
    for t in tris {
        let lo: [i32; 3] = std::array::from_fn(|k| (t[0][k].min(t[1][k]).min(t[2][k]) / v).floor() as i32);
        let hi: [i32; 3] = std::array::from_fn(|k| (t[0][k].max(t[1][k]).max(t[2][k]) / v).floor() as i32);
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    let c = [x, y, z].map(|i| (i as f32 + 0.5) * v);
                    if !out.contains(&[x, y, z]) && previsibine::voxel::tri_box_overlap(c, [v / 2.0; 3], t) {
                        out.insert([x, y, z]);
                    }
                }
            }
        }
    }
    out
}

/// As [`rule`] for rules on a lattice: a target is in a cell when a voxel of side v that it crosses (`vox`: its
/// triangles; `bvox`: its box) shares volume with the cell's free space (`a0`), or one beside it by a face (`a6`) or
/// a corner (`a26`) does. Classes as there.
pub fn vox(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let drawn = drawn(refs_tsv, archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let space = Space::new(&tome).map_err(|e| e.to_string())?;
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let at: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let lists = tome.cell_lists().map_err(|e| e.to_string())?;
    let leaf: Vec<bool> = (0..space.blocks.len()).flat_map(|b| vec![space.leaf(b); space.blocks[b].nodes.len()]).collect();
    let known: Vec<&Drawn> = drawn.iter().filter(|d| at.contains_key(&d.target.id)).collect();
    let class = |d: &Drawn| if d.tris.is_empty() { 2 } else if d.target.id >> 24 == 0xFD { 0 } else { 1 };
    let of: HashMap<usize, usize> = known.iter().map(|d| (at[&d.target.id], class(d))).collect();
    let mut theirs: HashSet<u64> = HashSet::new();
    let mut all = [0usize; 3];
    for (c, l) in lists.iter().flatten().enumerate().filter(|(c, _)| leaf[*c]) {
        for t in l.iter().filter(|t| of.contains_key(&(**t as usize))) {
            theirs.insert(pair(c, *t as usize));
            all[of[&(*t as usize)]] += 1;
        }
    }
    let sizes: Vec<f32> = std::env::var("PVB_RULE_VOXELS").map_or(vec![8.0, 16.0, 32.0], |v| v.split(',').filter_map(|m| m.parse().ok()).collect());
    println!("voxel\trule\tcombined both/rule/tome\treferences\tno triangles");
    for &v in &sizes {
        // vox a0 a6 a26, bvox a0 a6 a26
        let per: Vec<[Vec<u64>; 6]> = known
            .par_iter()
            .map(|d| {
                let t = at[&d.target.id];
                let b = d.target.aabb;
                let lo: [i32; 3] = std::array::from_fn(|k| (b.min[k] / v).floor() as i32);
                let hi: [i32; 3] = std::array::from_fn(|k| (b.max[k] / v).ceil() as i32 - 1);
                // a box's voxels are a box: only its shell can be beside free space it is not in
                let whole = uvd::Aabb { min: lo.map(|i| i as f32 * v), max: hi.map(|i| (i + 1) as f32 * v) };
                let mut out: [HashSet<u64>; 6] = Default::default();
                let e = 0.01;
                let shrunk = |q: &uvd::Aabb, by: [f32; 3]| uvd::Aabb { min: std::array::from_fn(|k| q.min[k] - by[k] + e), max: std::array::from_fn(|k| q.max[k] + by[k] - e) };
                if (0..3).all(|k| hi[k] >= lo[k]) {
                    space.boxed(&shrunk(&whole, [0.0; 3]), 0.0, |c| {
                        out[3].insert(pair(c, t));
                    });
                    for a in 0..3 {
                        let mut by = [0.0; 3];
                        by[a] = v;
                        space.boxed(&shrunk(&whole, by), 0.0, |c| {
                            out[4].insert(pair(c, t));
                        });
                    }
                    space.boxed(&shrunk(&whole, [v; 3]), 0.0, |c| {
                        out[5].insert(pair(c, t));
                    });
                }
                for x in voxels(&d.tris, v) {
                    let q = uvd::Aabb { min: x.map(|i| i as f32 * v), max: x.map(|i| (i + 1) as f32 * v) };
                    space.boxed(&shrunk(&q, [0.0; 3]), 0.0, |c| {
                        out[0].insert(pair(c, t));
                    });
                    for a in 0..3 {
                        let mut by = [0.0; 3];
                        by[a] = v;
                        space.boxed(&shrunk(&q, by), 0.0, |c| {
                            out[1].insert(pair(c, t));
                        });
                    }
                    space.boxed(&shrunk(&q, [v; 3]), 0.0, |c| {
                        out[2].insert(pair(c, t));
                    });
                }
                out.map(|s| s.into_iter().collect())
            })
            .collect();
        for (k, name) in ["vox a0", "vox a6", "vox a26", "bvox a0", "bvox a6", "bvox a26"].iter().enumerate() {
            let (mut both, mut only) = ([0usize; 3], [0usize; 3]);
            for (d, p) in known.iter().zip(&per).flat_map(|(d, p)| p[k].iter().map(move |p| (d, p))) {
                match theirs.contains(p) {
                    true => both[class(d)] += 1,
                    false => only[class(d)] += 1,
                }
            }
            let by: Vec<String> = (0..3).map(|c| format!("{}/{}/{}", both[c], only[c], all[c] - both[c])).collect();
            println!("{v}\t{name}\t{}", by.join("\t"));
        }
    }
    Ok(())
}

/// Whether the cells of the blocks above the leaf tiles list what the leaf cells under them list together.
pub fn coarse(tome_path: &str) -> Result<(), String> {
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let m = crate::previs::model::Model::load(&data)?;
    let mut under: HashMap<(usize, u32), HashSet<u32>> = HashMap::new();
    let mut leaves = [0usize; 2];
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_none()) {
        let Some(b) = it.block else { continue };
        let Some(l) = m.lifts.get(&i) else {
            leaves[0] += 1;
            continue;
        };
        leaves[1] += 1;
        for (c, row) in l.cells.iter().enumerate() {
            for (&a, &ac) in l.anc.iter().zip(row) {
                let Some(ab) = m.items[a].block else { continue };
                under.entry((ab, ac)).or_default().extend(&m.blocks[b].cells[c].targets);
            }
        }
    }
    let (mut both, mut below, mut above, mut cells, mut same, mut bare) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    for (bi, b) in m.blocks.iter().enumerate().filter(|(_, b)| m.items[b.item].axis.is_some()) {
        for (ci, c) in b.cells.iter().enumerate() {
            cells += 1;
            let own: HashSet<u32> = c.targets.iter().copied().collect();
            let Some(u) = under.get(&(bi, ci as u32)) else {
                bare += 1;
                above += own.len();
                continue;
            };
            let n = own.intersection(u).count();
            both += n;
            below += u.len() - n;
            above += own.len() - n;
            same += usize::from(own == *u);
        }
    }
    println!("leaf tiles with cells mapped above {}, without {}; cells above {cells}, {same} list just what is listed under them, {bare} with no leaf cell under; pairs in both {both}, under only {below}, above only {above}", leaves[1], leaves[0]);
    Ok(())
}

/// The cell of each block above a leaf tile that a leaf cell is under, where the tome does not say: the one whose box
/// holds the leaf cell's and whose list holds the most of its list, the smallest of equals. Tried here on the leaf
/// tiles whose map the tome has.
pub fn above(tome_path: &str) -> Result<(), String> {
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let m = crate::previs::model::Model::load(&data)?;
    let mut parent = vec![usize::MAX; m.items.len()];
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_some()) {
        for c in it.children {
            parent[c] = i;
        }
    }
    let cell_box = |b: &crate::previs::model::Block, c: &crate::previs::model::Cell| -> ([f32; 3], [f32; 3]) {
        (std::array::from_fn(|k| f32::from(c.q[k].0) * b.s[k] + b.lo[k]), std::array::from_fn(|k| f32::from(c.q[k].1) * b.s[k] + b.lo[k]))
    };
    let (mut right, mut wrong, mut none, mut empty) = (0usize, 0usize, 0usize, 0usize);
    let mut under: HashMap<(usize, u32), HashSet<u32>> = HashMap::new();
    for (i, it) in m.items.iter().enumerate().filter(|(_, it)| it.axis.is_none()) {
        let Some(b) = it.block else { continue };
        let lift = m.lifts.get(&i);
        let mut a = parent[i];
        let mut level = 0;
        while a != usize::MAX {
            let Some(ab) = m.items[a].block else {
                a = parent[a];
                continue;
            };
            for (ci, c) in m.blocks[b].cells.iter().enumerate() {
                let (lo, hi) = cell_box(&m.blocks[b], c);
                let own: HashSet<u32> = c.targets.iter().copied().collect();
                let best = m.blocks[ab]
                    .cells
                    .iter()
                    .enumerate()
                    .filter_map(|(k, kc)| {
                        let (klo, khi) = cell_box(&m.blocks[ab], kc);
                        let inside = (0..3).all(|x| klo[x] <= lo[x] + 1.0 && khi[x] >= hi[x] - 1.0);
                        let share = kc.targets.iter().filter(|t| own.contains(t)).count();
                        let size: f32 = (0..3).map(|x| khi[x] - klo[x]).product();
                        inside.then_some((share, -size, k))
                    })
                    .max_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
                if own.is_empty() {
                    empty += 1;
                }
                let truth = lift.and_then(|l| l.anc.iter().position(|&x| x == a).map(|j| l.cells[ci][j]));
                match (best, truth) {
                    (Some((_, _, k)), Some(t)) if !own.is_empty() => {
                        if k as u32 == t { right += 1 } else { wrong += 1 }
                    }
                    (None, Some(_)) => none += 1,
                    _ => {}
                }
                if let Some((_, _, k)) = best {
                    under.entry((ab, k as u32)).or_default().extend(&own);
                }
            }
            level += 1;
            a = parent[a];
        }
        let _ = level;
    }
    let (mut both, mut below, mut over, mut cells, mut same) = (0usize, 0usize, 0usize, 0usize, 0usize);
    for (bi, b) in m.blocks.iter().enumerate().filter(|(_, b)| m.items[b.item].axis.is_some()) {
        for (ci, c) in b.cells.iter().enumerate() {
            cells += 1;
            let own: HashSet<u32> = c.targets.iter().copied().collect();
            let none = HashSet::new();
            let u = under.get(&(bi, ci as u32)).unwrap_or(&none);
            let n = own.intersection(u).count();
            both += n;
            below += u.len() - n;
            over += own.len() - n;
            same += usize::from(own == *u);
        }
    }
    println!("guessed cell above, of leaf cells with a list whose map the tome has: right {right}, wrong {wrong}, none {none} ({empty} leaf cell and level pairs list nothing); cells above {cells}, {same} list just what the guessed cells under them do; pairs in both {both}, under only {below}, above only {over}");
    Ok(())
}

/// Every pair of a leaf tile's cell and a target that the tome lists or that has a triangle within the widest margin of
/// the cell's free space, a row each: the triangles' area by the least margin they reach the cell at, those turned to
/// it and those turned away apart.
pub fn pairs(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    const M: [f32; 6] = [0.0, 4.0, 8.0, 16.0, 32.0, 48.0];
    let drawn = drawn(refs_tsv, archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let space = Space::new(&tome).map_err(|e| e.to_string())?;
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let limits = tome.target_cull_distances().map_err(|e| e.to_string())?;
    let at: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let lists = tome.cell_lists().map_err(|e| e.to_string())?;
    let leaf: Vec<bool> = (0..space.blocks.len()).flat_map(|b| vec![space.leaf(b); space.blocks[b].nodes.len()]).collect();
    let mut theirs: HashSet<u64> = HashSet::new();
    for (c, l) in lists.iter().flatten().enumerate().filter(|(c, _)| leaf[*c]) {
        theirs.extend(l.iter().map(|&t| pair(c, t as usize)));
    }
    let area = |t: &scene::Tri| {
        let (a, b): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| t[1][k] - t[0][k]), std::array::from_fn(|k| t[2][k] - t[0][k]));
        let c = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt() / 2.0
    };
    let exact = std::env::var("PVB_RULE_EXACT").is_ok_and(|v| v != "0");
    println!("cell\ttarget\tkind\tlisted\tside\ttris\tlimit\tboxgap\t{}", M.iter().flat_map(|m| [format!("f{m}"), format!("b{m}")]).collect::<Vec<_>>().join("\t"));
    let rows: Vec<String> = drawn
        .par_iter()
        .filter(|d| !d.shadow)
        .map(|d| {
            previsibine::retarget::EXACT.with(|e| e.set(exact));
            let t = at.get(&d.target.id).copied();
            let mut acc: HashMap<usize, [[f32; 2]; 6]> = HashMap::new();
            for tri in &d.tris {
                let mut had: HashSet<usize> = HashSet::new();
                let a = area(tri);
                for (mi, &m) in M.iter().enumerate() {
                    let mut now: HashMap<usize, bool> = HashMap::new();
                    space.reached(tri, m, |r| *now.entry(r.cell).or_default() |= r.facing);
                    for (c, f) in now {
                        if had.insert(c) {
                            acc.entry(c).or_default()[mi][usize::from(!f)] += a;
                        }
                    }
                }
            }
            let b = uvd::Aabb { min: d.target.aabb.min, max: d.target.aabb.max };
            let mut gaps: HashMap<usize, f32> = HashMap::new();
            for &m in M.iter().rev() {
                space.boxed(&b, m, |c| _ = gaps.insert(c, m));
            }
            let mut cells: HashSet<usize> = acc.keys().copied().collect();
            if d.tris.is_empty() || !d.fixed {
                cells.extend(gaps.keys());
            }
            if let Some(t) = t {
                cells.extend((0..leaf.len()).filter(|&c| leaf[c] && theirs.contains(&pair(c, t))));
            }
            let kind = if d.tris.is_empty() { "bare" } else if !d.fixed { "loose" } else if d.target.id >> 24 == 0xFD { "combined" } else { "fixed" };
            let side = (0..3).map(|k| b.max[k] - b.min[k]).fold(0.0, f32::max);
            let mut out = String::new();
            for c in cells {
                let listed = match t {
                    Some(t) => i32::from(theirs.contains(&pair(c, t))),
                    None => -1,
                };
                let a = acc.get(&c).copied().unwrap_or_default();
                let cols: Vec<String> = a.iter().flatten().map(|v| format!("{v:.0}")).collect();
                out += &format!(
                    "{c}\t{:08x}\t{kind}\t{listed}\t{side:.0}\t{}\t{}\t{}\t{}\n",
                    d.target.id,
                    d.tris.len(),
                    t.and_then(|t| limits[t]).map_or(-1.0, |l| l),
                    gaps.get(&c).copied().unwrap_or(-1.0),
                    cols.join("\t")
                );
            }
            out
        })
        .collect();
    rows.iter().for_each(|r| print!("{r}"));
    Ok(())
}
