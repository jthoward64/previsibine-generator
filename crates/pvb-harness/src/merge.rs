// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Cells joined where the emulator's walk gets cheaper: neighbours of a tile are scored by the portal records a union
//! saves over sample views against the targets it adds to them, and a batch of unions stays only if the emulated cost
//! of all views falls.

use rayon::prelude::*;
use uvd::{KdTree, TomeSpec};

use crate::previs::model::Model;
use crate::previs::query::{Options, View, query};

pub struct Settings {
    pub views: usize,
    /// Portal records one drawn target is worth.
    pub draw: f64,
    pub side: Option<f32>,
    pub extra: usize,
    pub fill: f32,
    pub gain: f32,
    pub cell_cap: usize,
}

type Bits = Vec<u64>;

struct Eval {
    records: u64,
    drawn: u64,
    /// Views whose query failed.
    failed: Vec<bool>,
    /// Per tile and cell, the views that walk it.
    visits: Vec<Vec<Bits>>,
}

impl Eval {
    fn cost(&self, s: &Settings) -> f64 {
        self.records as f64 + s.draw * self.drawn as f64
    }
}

fn with_coarse(spec: &TomeSpec, s: &Settings) -> TomeSpec {
    let mut full = spec.clone();
    if let Some(side) = s.side {
        previsibine::coarse::add(&mut full, side, s.extra, s.fill, s.gain, s.cell_cap, None);
    }
    full
}

/// The tile each leaf item of `m` holds, by walking `tree` and the items together.
fn tiles_of(m: &Model, tree: &KdTree<u32>) -> Result<Vec<Option<u32>>, String> {
    let mut out = vec![None; m.items.len()];
    let mut stack = vec![(0usize, tree)];
    while let Some((i, n)) = stack.pop() {
        match (n, m.items[i].axis) {
            (KdTree::Leaf(t), None) => out[i] = Some(*t),
            (KdTree::Split { lo, hi, .. }, Some(_)) => {
                stack.push((m.items[i].children[0], lo));
                stack.push((m.items[i].children[1], hi));
            }
            _ => return Err(format!("item {i} and the tile tree differ")),
        }
    }
    Ok(out)
}

fn eval(spec: &TomeSpec, views: &[View], skip: &[bool], s: &Settings) -> Result<Eval, String> {
    let bytes = uvd::encode(&with_coarse(spec, s)).map_err(|e| e.to_string())?;
    let m = Model::load(&bytes)?;
    let tiles = tiles_of(&m, &spec.tree)?;
    let opt = Options { log: true, ..Options::default() };
    let per: Vec<_> = views
        .par_iter()
        .zip(skip)
        .map(|(v, &skip)| {
            if skip {
                return (true, 0, 0, Vec::new());
            }
            let o = query(&m, v, &opt);
            let records = o.stats.iter().map(|s| s.records_walked + s.records_picked).sum::<u64>();
            let mut cells: Vec<(u32, u32)> = o
                .logs
                .iter()
                .flat_map(|l| l.flushed.iter().map(|f| f.0).chain(l.starts.iter().copied()))
                .filter_map(|(item, cell)| Some((tiles[item]?, cell)))
                .collect();
            cells.sort_unstable();
            cells.dedup();
            (o.fail.is_some(), records, o.visible.iter().filter(|v| **v).count() as u64, cells)
        })
        .collect();
    let words = views.len().div_ceil(64);
    let mut visits: Vec<Vec<Bits>> = spec.tiles.iter().map(|t| vec![vec![0; words]; t.cells.len()]).collect();
    let (mut records, mut drawn) = (0, 0);
    for (v, (failed, r, d, cells)) in per.iter().enumerate() {
        if *failed {
            continue;
        }
        records += r;
        drawn += d;
        for &(t, c) in cells {
            visits[t as usize][c as usize][v / 64] |= 1 << (v % 64);
        }
    }
    Ok(Eval { records, drawn, failed: per.iter().map(|p| p.0).collect(), visits })
}

fn count(a: &Bits) -> u64 {
    a.iter().map(|w| u64::from(w.count_ones())).sum()
}

fn both(a: &Bits, b: &Bits) -> u64 {
    a.iter().zip(b).map(|(x, y)| u64::from((x & y).count_ones())).sum()
}

/// In a sorted list, those not in the other.
fn only(a: &[u32], b: &[u32]) -> u64 {
    a.iter().filter(|t| b.binary_search(t).is_err()).count() as u64
}

/// Same-tile neighbours a union of which is worth having, best first, each cell at most once.
fn candidates(spec: &TomeSpec, e: &Eval, s: &Settings) -> Vec<(f64, (u32, u16, u16))> {
    let mut all: Vec<(f64, (u32, u16, u16))> = spec
        .tiles
        .par_iter()
        .enumerate()
        .flat_map_iter(|(t, tile)| {
            let v = &e.visits[t];
            let mut out = Vec::new();
            for (i, a) in tile.cells.iter().enumerate() {
                let mut near: Vec<usize> = a
                    .faces
                    .iter()
                    .filter(|f| f.gate.is_none())
                    .filter_map(|f| f.neighbour)
                    .filter(|r| r.tile as usize == t && usize::from(r.cell) > i)
                    .map(|r| usize::from(r.cell))
                    .collect();
                near.sort_unstable();
                near.dedup();
                for j in near {
                    let b = &tile.cells[j];
                    let to = |c: &uvd::CellSpec, o: usize| {
                        c.faces.iter().filter(|f| f.neighbour.is_some_and(|r| r.tile as usize == t && usize::from(r.cell) == o)).count()
                    };
                    let (na, nb, nab) = (count(&v[i]), count(&v[j]), both(&v[i], &v[j]));
                    let (fa, fb) = (a.faces.len() as u64, b.faces.len() as u64);
                    let joined = fa + fb - (to(a, j) + to(b, i)) as u64;
                    let saved = (na * fa + nb * fb) as f64 - ((na + nb - nab) * joined) as f64;
                    let added = (na - nab) * only(&b.targets, &a.targets) + (nb - nab) * only(&a.targets, &b.targets);
                    let score = saved - s.draw * added as f64;
                    if score > 0.0 {
                        out.push((score, (t as u32, i as u16, j as u16)));
                    }
                }
            }
            out
        })
        .collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut taken: Vec<Vec<bool>> = spec.tiles.iter().map(|t| vec![false; t.cells.len()]).collect();
    all.retain(|&(_, (t, a, b))| {
        let k = &mut taken[t as usize];
        let free = !k[usize::from(a)] && !k[usize::from(b)];
        if free {
            k[usize::from(a)] = true;
            k[usize::from(b)] = true;
        }
        free
    });
    all
}

fn views(spec: &TomeSpec, n: usize) -> Vec<View> {
    let cells: Vec<&uvd::CellSpec> = spec.tiles.iter().flat_map(|t| &t.cells).collect();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = x;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..n)
        .map(|_| {
            let c = cells[(next() * cells.len() as f64) as usize % cells.len()];
            let eye = std::array::from_fn(|k| c.min[k] + (c.max[k] - c.min[k]) * (0.1 + 0.8 * next() as f32));
            View::new(eye, next() as f32 * 360.0, 0.0, 80.0, 353_840.0)
        })
        .collect()
}

/// Joins cells of `spec`, which has no coarse blocks yet, and says what each round did.
pub fn merge(spec: &mut TomeSpec, s: &Settings) -> Result<String, String> {
    use std::fmt::Write;
    if spec.tiles.iter().all(|t| t.cells.is_empty()) {
        return Ok(String::new());
    }
    let views = views(spec, s.views);
    let cells = |spec: &TomeSpec| spec.tiles.iter().map(|t| t.cells.len()).sum::<usize>();
    let mut now = eval(spec, &views, &vec![false; views.len()], s)?;
    let skip = now.failed.clone();
    let mut r = String::new();
    // writing to a String cannot fail
    let _ = writeln!(
        r,
        "merge: {} views ({} fail), {} cells, records {}, drawn {}",
        views.len(),
        skip.iter().filter(|f| **f).count(),
        cells(spec),
        now.records,
        now.drawn
    );
    let mut share = 1.0;
    for round in 0..40 {
        let found = candidates(spec, &now, s);
        let take = ((found.len() as f64 * share).ceil() as usize).min(found.len());
        if take == 0 {
            break;
        }
        let pairs: Vec<_> = found[..take].iter().map(|c| c.1).collect();
        let mut tried = spec.clone();
        previsibine::unions::join(&mut tried, &pairs);
        let e = eval(&tried, &views, &skip, s)?;
        let broke = e.failed.iter().zip(&skip).any(|(f, s)| *f && !*s);
        let kept = !broke && e.cost(s) < now.cost(s);
        let _ = writeln!(
            r,
            "merge round {round}: {take} of {} pairs, {} cells, records {}, drawn {}{}{}",
            found.len(),
            cells(&tried),
            e.records,
            e.drawn,
            if broke { ", a query fails" } else { "" },
            if kept { "" } else { ", dropped" }
        );
        if kept {
            *spec = tried;
            now = e;
        } else if take == 1 || share < 0.02 {
            break;
        } else {
            share /= 2.0;
        }
    }
    Ok(r)
}
