// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What of a build's voxels, cells and portals culls a target that is on screen: [`crate::trace`] joined with the voxels
//! the build wrote.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use previsibine::causes::SOLID;
use previsibine::voxel::tri_box_overlap;

use crate::previs::graph::Key;
use crate::previs::model::Model;
use crate::previs::query::View;
use crate::trace::{self, End, Occluders, Path, Posed, Tome, Voxels, name};
use crate::{Archives, lib_cell, pixels, previs, read_cells};

/// Voxels each way about where a ray fails that two cells are compared in, and that are printed along the ray.
const ABOUT: usize = 4;
const BESIDE: usize = 3;
/// Units outside a portal that are rounding.
const SLACK: f32 = 0.05;

struct Why<'a> {
    m: &'a Model,
    t: &'a Tome<'a>,
    x: &'a Voxels,
    o: &'a Occluders<'a>,
    p: &'a Posed,
    /// Each step the walk took from cell to cell.
    steps: HashMap<Key, HashSet<Key>>,
}

/// From one cell on a ray to the next.
struct Step {
    from: Key,
    to: Key,
    /// Where the one is left and the other entered.
    left: f32,
    at: f32,
    /// How far the ray passes outside the nearest portal as the runtime grows it, none without one.
    missed: Option<f32>,
}

/// Solid voxels in a row on a ray.
struct Run {
    voxels: Vec<[usize; 3]>,
    from: f32,
    to: f32,
}

/// What first stops a ray.
struct Stop {
    /// The word for it, the cells it is between and what it is by.
    what: (&'static str, String, String),
    missed: Option<f32>,
    at: f32,
}

/// How the free voxels of two cells lie to each other.
struct Touch {
    /// Pairs that share a side, an edge, a corner.
    pairs: [usize; 3],
    /// Where the nearest to the ray of the first kind there is meet, and how far off it.
    nearest: Option<([f32; 3], f32)>,
    /// The fewest solid voxels between, by sides, where no side is shared.
    apart: Option<Vec<[usize; 3]>>,
}

/// How far the ray passes outside a box, 0 inside.
fn outside(lo: [f32; 3], hi: [f32; 3], eye: [f32; 3], d: [f32; 3], far: f32) -> f32 {
    let [lo, hi, eye, d] = [lo, hi, eye, d].map(|v| v.map(f64::from));
    let off = |t: f64| (0..3).map(|k| (lo[k] - eye[k] - d[k] * t).max(eye[k] + d[k] * t - hi[k])).fold(0.0f64, f64::max);
    // convex along the ray
    let (mut a, mut b) = (0.0, f64::from(far));
    for _ in 0..96 {
        let (m, n) = (a + (b - a) / 3.0, b - (b - a) / 3.0);
        if off(m) <= off(n) { b = n } else { a = m }
    }
    off(0.5 * (a + b)) as f32
}

fn place(p: [f32; 3]) -> String {
    p.map(|c| format!("{c:.0}")).join(",")
}

/// The most frequent first, as `name*n`.
fn counted<T: AsRef<str>>(names: impl IntoIterator<Item = T>) -> String {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    names.into_iter().for_each(|c| *n.entry(c.as_ref().into()).or_default() += 1);
    let mut n: Vec<_> = n.into_iter().collect();
    n.sort_by_key(|c| std::cmp::Reverse(c.1));
    if n.is_empty() { "-".into() } else { n.iter().map(|(c, n)| format!("{c}*{n}")).collect::<Vec<_>>().join(" ") }
}

impl Why<'_> {
    fn view(&self) -> &View {
        &self.p.v
    }

    fn solid(&self, v: [usize; 3]) -> bool {
        self.x.bits[self.x.index(v)] & SOLID != 0
    }

    /// The cell a build gave a voxel, None in solid.
    fn key(&self, v: [usize; 3]) -> Option<Key> {
        let (c, p) = (self.x.cell(v)?, self.x.middle(v));
        self.t.leaves.iter().find(|b| (0..3).all(|k| b.lo[k] <= p[k] && p[k] < b.hi[k])).map(|b| (b.item, c))
    }

    /// The voxels a ray goes through, with where it enters and leaves each.
    fn line(&self, d: [f32; 3], far: f32) -> Vec<([usize; 3], f32, f32)> {
        let (x, eye) = (self.x, self.view().eye);
        let mut at = vec![0.0, far];
        for k in (0..3).filter(|&k| d[k] != 0.0) {
            let side = |t: f32| (eye[k] + d[k] * t - x.origin[k]) / x.size;
            let (a, b) = (side(0.0).min(side(far)), side(0.0).max(side(far)));
            at.extend((a.ceil() as i64..=b.floor() as i64).map(|i| (x.origin[k] + i as f32 * x.size - eye[k]) / d[k]).filter(|t| (0.0..far).contains(t)));
        }
        at.sort_by(f32::total_cmp);
        at.windows(2).filter(|w| w[1] - w[0] > 1e-3).filter_map(|w| Some((x.voxel(self.at(d, 0.5 * (w[0] + w[1])))?, w[0], w[1]))).collect()
    }

    fn at(&self, d: [f32; 3], t: f32) -> [f32; 3] {
        std::array::from_fn(|k| self.view().eye[k] + d[k] * t)
    }

    fn runs(&self, line: &[([usize; 3], f32, f32)]) -> Vec<Run> {
        line.chunk_by(|a, b| self.solid(a.0) == self.solid(b.0)).filter(|r| self.solid(r[0].0)).map(|r| Run { voxels: r.iter().map(|v| v.0).collect(), from: r[0].1, to: r[r.len() - 1].2 }).collect()
    }

    fn portal(&self, a: Key, w: &[u32; 4]) -> ([f32; 3], [f32; 3]) {
        let b = self.t.by_item[&a.0];
        let k = (w[0] >> 30) as usize;
        let mut q = [(0, 0); 3];
        q[k] = (w[1] & 0xFFFF, w[1] & 0xFFFF);
        q[(k + 1) % 3] = (w[2] >> 16, w[2] & 0xFFFF);
        q[(k + 2) % 3] = (w[3] >> 16, w[3] & 0xFFFF);
        let world = |k: usize, q: u32| b.lo[k] + q as f32 * b.s[k];
        (std::array::from_fn(|k| world(k, q[k].0)), std::array::from_fn(|k| world(k, q[k].1)))
    }

    /// The portal from `a` to `b` a ray passes nearest to once grown, and how far outside it.
    fn nearest(&self, a: Key, b: Key, d: [f32; 3], far: f32) -> Option<(([f32; 3], [f32; 3]), f32)> {
        let g = self.t.by_item[&a.0].grow + self.view().growth;
        self.t
            .records(a)
            .filter(|&(to, _)| to == b)
            .map(|(_, w)| {
                let (lo, hi) = self.portal(a, w);
                ((lo, hi), outside(lo.map(|v| v - g), hi.map(|v| v + g), self.view().eye, d, far))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn steps(&self, path: &Path, d: [f32; 3], far: f32) -> Vec<Step> {
        let cells: Vec<usize> = (0..path.len()).filter(|&n| path[n].0.is_some()).collect();
        let steps = cells.windows(2).map(|w| {
            let (from, to) = (path[w[0]].0.expect("a cell"), path[w[1]].0.expect("a cell"));
            Step { from, to, left: path[w[0] + 1].1, at: path[w[1]].1, missed: self.nearest(from, to, d, far).map(|n| n.1) }
        });
        steps.filter(|s| s.from != s.to).collect()
    }

    /// The occluders with a triangle that nears a voxel by less than half its side, most triangles first.
    fn makers(&self, voxels: &[[usize; 3]]) -> Vec<u32> {
        let s = self.x.size;
        let mut n: BTreeMap<u32, HashSet<u32>> = BTreeMap::new();
        for &v in voxels {
            let c = self.x.middle(v);
            for i in self.o.bins.about(c.map(|c| c - s), c.map(|c| c + s)) {
                if tri_box_overlap(c, [s; 3], &self.o.tris[i as usize]) {
                    n.entry(self.o.owner[i as usize]).or_default().insert(i);
                }
            }
        }
        let mut n: Vec<_> = n.into_iter().collect();
        n.sort_by_key(|r| std::cmp::Reverse(r.1.len()));
        n.into_iter().map(|r| r.0).collect()
    }

    fn named(&self, r: u32) -> String {
        let r = self.o.refs[r as usize];
        format!("{:08x} {}", r.form_id, r.model.path)
    }

    fn all_named(&self, r: &[u32]) -> String {
        if r.is_empty() { "nothing".into() } else { r.iter().take(3).map(|&r| self.named(r)).collect::<Vec<_>>().join("; ") + &if r.len() > 3 { format!("; {} more", r.len() - 3) } else { String::new() } }
    }

    /// The occluder triangles a ray crosses within a voxel of a run, nearest first: which, from the back, how far on.
    fn met(&self, r: &Run, d: [f32; 3]) -> Vec<(u32, bool, f32)> {
        let far = r.to + self.x.size;
        let crossed = self.o.crossed(self.view().eye, d, far);
        let mut met: Vec<_> = crossed.into_iter().map(|i| (self.o.owner[i as usize], self.o.back(i, d), trace::met_at(self.view().eye, d, &self.o.tris[i as usize], far))).filter(|m| m.2 >= r.from - self.x.size).collect();
        met.sort_by(|a, b| a.2.total_cmp(&b.2).then((a.0, a.1).cmp(&(b.0, b.1))));
        met.dedup_by_key(|m| (m.0, m.1));
        met
    }

    /// Of the voxels within [`ABOUT`] of the box of two, a free one of each cell.
    fn touch(&self, (v, a): ([usize; 3], Key), (u, b): ([usize; 3], Key), d: [f32; 3], far: f32) -> Touch {
        let mut out = Touch { pairs: [0; 3], nearest: None, apart: None };
        let lo: [usize; 3] = std::array::from_fn(|k| v[k].min(u[k]).saturating_sub(ABOUT));
        let hi: [usize; 3] = std::array::from_fn(|k| (v[k].max(u[k]) + ABOUT + 1).min(self.x.dims[k]));
        let all: Vec<[usize; 3]> = (lo[2]..hi[2]).flat_map(|z| (lo[1]..hi[1]).flat_map(move |y| (lo[0]..hi[0]).map(move |x| [x, y, z]))).collect();
        let of = |k: Key| -> BTreeSet<[usize; 3]> { all.iter().filter(|v| self.key(**v) == Some(k)).copied().collect() };
        let (a, b) = (of(a), of(b));
        let mut best = [None::<([f32; 3], f32)>; 3];
        for v in &a {
            for n in (0..27).filter(|n| *n != 13) {
                let e = [n % 3, n / 3 % 3, n / 9];
                let u: [usize; 3] = std::array::from_fn(|k| (v[k] + e[k]).wrapping_sub(1));
                if !b.contains(&u) {
                    continue;
                }
                let kind = e.iter().filter(|e| **e != 1).count() - 1;
                out.pairs[kind] += 1;
                let (p, q) = (self.x.middle(*v), self.x.middle(u));
                let m: [f32; 3] = std::array::from_fn(|k| 0.5 * (p[k] + q[k]));
                let off = outside(m, m, self.view().eye, d, far);
                if best[kind].is_none_or(|b| off < b.1) {
                    best[kind] = Some((m, off));
                }
            }
        }
        out.nearest = best.into_iter().flatten().next();
        if out.pairs[0] == 0 {
            let mut from: HashMap<[usize; 3], Option<[usize; 3]>> = HashMap::new();
            let mut first: Vec<_> = a.iter().copied().collect();
            first.sort_unstable();
            let mut queue: VecDeque<[usize; 3]> = first.into();
            queue.iter().for_each(|v| { from.insert(*v, None); });
            'walk: while let Some(v) = queue.pop_front() {
                for n in 0..6 {
                    let mut u = v;
                    u[n / 2] = if n % 2 == 0 { v[n / 2].wrapping_sub(1) } else { v[n / 2] + 1 };
                    if (0..3).any(|k| u[k] < lo[k] || u[k] >= hi[k]) || from.contains_key(&u) {
                        continue;
                    }
                    if b.contains(&u) {
                        let mut way = vec![v];
                        while let Some(Some(w)) = from.get(&way[way.len() - 1]) {
                            way.push(*w);
                        }
                        way.pop();
                        way.reverse();
                        out.apart = Some(way);
                        break 'walk;
                    }
                    if self.solid(u) {
                        from.insert(u, Some(v));
                        queue.push_back(u);
                    }
                }
            }
        }
        out
    }

    /// The free voxels on a ray before and after where it is at `at`, with their cells.
    fn about(&self, line: &[([usize; 3], f32, f32)], at: f32) -> Option<[([usize; 3], Key); 2]> {
        let n = line.iter().position(|v| v.2 > at)?;
        // between two free ones, the one it is about to enter is the one after
        let free = |v: &([usize; 3], f32, f32)| Some((v.0, self.key(v.0)?));
        let on = n + usize::from(line[n].2 - at < at - line[n].1);
        Some([line[..on.min(line.len())].iter().rev().find_map(free)?, line[on.min(line.len())..].iter().find_map(free)?])
    }

    /// Whether a cell has no free voxel: one made of the solid ones between others.
    fn skin(&self, k: Key) -> bool {
        let b = self.t.by_item[&k.0];
        let q = b.cells[k.1 as usize].q;
        let v = |i: usize, q: u16| ((b.lo[i] + f32::from(q) * b.s[i] - self.x.origin[i]) / self.x.size).round().max(0.0) as usize;
        let [x, y, z] = [0, 1, 2].map(|i| v(i, q[i].0)..v(i, q[i].1).min(self.x.dims[i]));
        !z.flat_map(|z| y.clone().map(move |y| (y, z))).any(|(y, z)| x.clone().any(|x| self.key([x, y, z]) == Some(k)))
    }

    fn cell(&self, k: Key) -> String {
        format!("{}{}", name(k), if self.skin(k) { " between" } else { "" })
    }

    /// The first thing on the way that stops the view along a ray that ends so.
    fn because(&self, target: u32, path: &Path, end: &End, d: [f32; 3], far: f32) -> Stop {
        let last = match *end {
            End::Stops { to, .. } => path[to].1,
            _ => far,
        };
        let line = self.line(d, far);
        let runs = self.runs(&line);
        if let Some(s) = self.steps(path, d, far).iter().find(|s| s.at <= last && s.missed.is_none_or(|m| m > SLACK)) {
            let stop = |word, by| Stop { what: (if s.missed.is_some() { "portal" } else { word }, format!("{} -> {}", self.cell(s.from), self.cell(s.to)), by), missed: s.missed, at: s.at };
            // the solid voxels it is in between the two, or a voxel each way
            let off = |r: &Run| (r.from - s.at).max(s.left - r.to).max(0.0);
            let Some(r) = runs.iter().filter(|r| off(r) <= self.x.size).min_by(|a, b| off(a).total_cmp(&off(b))) else {
                let touch = self.about(&line, s.at).map(|[a, b]| self.touch(a, b, d, far));
                let word = touch.and_then(|t| ["side", "edge", "corner"].into_iter().zip(t.pairs).find(|k| k.1 > 0)).map_or("apart", |k| k.0);
                return stop(word, "no solid voxel on the ray".into());
            };
            let causes = r.voxels.iter().map(|v| self.x.cause(*v)).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join("+");
            return match self.met(r, d).first() {
                Some(m) => stop(if m.1 { "back" } else { "front" }, format!("solid by {causes}\t{} of {}", if m.1 { "back" } else { "front" }, self.named(m.0))),
                None => stop("opening", format!("solid by {causes}\tcrosses nothing, about it {}", self.makers(&r.voxels).first().map_or("nothing".into(), |&r| self.named(r)))),
            };
        }
        let what = if self.past(target).is_some() {
            ("distance", "past what it is drawn from")
        } else {
            match end {
                End::Unlisted { .. } if path.last().is_some_and(|c| c.0.is_none()) => ("list", "ends in solid no cell names"),
                End::Unlisted { .. } => ("list", "the cell it ends in does not list the target"),
                End::Stops { .. } => ("walk", "passes every portal the walk does not"),
                End::Seen => ("cover", "passes every portal, left out by the walk's own cover"),
            }
        };
        Stop { what: (what.0, "-".into(), what.1.into()), missed: None, at: last }
    }

    fn off(&self, target: u32) -> f32 {
        let (t, eye) = (&self.m.targets[target as usize], self.view().eye);
        (0..3).map(|k| (eye[k].clamp(t.lo[k], t.hi[k]) - eye[k]).powi(2)).sum::<f32>()
    }

    /// How far off a target is drawn from, where the eye is farther.
    fn past(&self, target: u32) -> Option<f32> {
        let far = self.m.targets[target as usize].dist2.1;
        (self.off(target) >= far).then(|| far.sqrt())
    }

    /// The steps of the walk to `to` that the ray passes the least far outside of at the worst.
    fn chain(&self, to: Key, d: [f32; 3], far: f32) -> Option<Vec<Key>> {
        // worst miss in 64ths of a unit, then steps
        let mut best: HashMap<Key, ((u32, u32), Option<Key>)> = self.p.starts().into_iter().map(|k| (k, ((0, 0), None))).collect();
        let mut left: BTreeSet<((u32, u32), Key)> = best.iter().map(|(k, b)| (b.0, *k)).collect();
        while let Some((c, k)) = left.pop_first() {
            if k == to {
                let mut way = vec![k];
                while let Some(b) = best[&way[way.len() - 1]].1 {
                    way.push(b);
                }
                way.reverse();
                return Some(way);
            }
            for &n in self.steps.get(&k).into_iter().flatten() {
                // a gate has no plane to miss
                let miss = self.nearest(k, n, d, far).map_or(0, |n| (n.1 * 64.0).ceil() as u32);
                let e = (c.0.max(miss), c.1 + 1);
                if best.get(&n).is_none_or(|b| e < b.0) {
                    if let Some(b) = best.insert(n, (e, Some(k))) {
                        left.remove(&(b.0, n));
                    }
                    left.insert((e, n));
                }
            }
        }
        None
    }

    /// Prints a voxel a line, from where the ray enters it.
    fn voxel(&self, head: &str, v: [usize; 3], at: f32) {
        let named = Tome::at(&self.t.leaves, self.x.middle(v)).first().map_or("solid".into(), |&k| name(k));
        let by = if self.solid(v) { self.all_named(&self.makers(&[v])) } else { "-".into() };
        println!("voxel\t{head}\t{at:.0}\t{}\t{}\t{}\t{}\tnamed {named}\t{by}", place(self.x.middle(v)), if self.solid(v) { "solid" } else { "free" }, self.x.cause(v), self.key(v).map_or("-".into(), name));
    }

    /// All there is to say of one ray.
    fn tell(&self, head: &str, target: u32, box_: ([f32; 3], [f32; 3]), path: &Path, end: &End, d: [f32; 3], far: f32, failed: f32) {
        let line = self.line(d, far);
        for s in self.steps(path, d, far) {
            let walked = self.p.tested.contains(&s.to);
            println!("step\t{head}\t{:.0}\t{} -> {}\t{}\t{}", s.at, name(s.from), name(s.to), s.missed.map_or("no portal".into(), |m| format!("missed by {m:.1}")), if walked { "walked" } else { "not walked" });
        }
        for r in self.runs(&line) {
            let met: Vec<String> = self.met(&r, d).iter().map(|m| format!("{} {} at {:.0}", if m.1 { "back" } else { "front" }, self.named(m.0), m.2)).collect();
            println!("solid\t{head}\t{:.0}\t{:.0}\t{}\t{}\tof {}", r.from, r.to, counted(r.voxels.iter().map(|v| self.x.cause(*v))), if met.is_empty() { "clear".into() } else { met.join("; ") }, self.all_named(&self.makers(&r.voxels)));
        }
        if let Some(n) = line.iter().position(|v| v.2 >= failed) {
            line[n.saturating_sub(BESIDE)..(n + BESIDE + 1).min(line.len())].iter().for_each(|v| self.voxel(head, v.0, v.1));
        }
        if let Some([a, b]) = (failed < far).then(|| self.about(&line, failed)).flatten() {
            let t = self.touch(a, b, d, far);
            println!(
                "between\t{head}\t{} -> {}\t{} portals\tsides {} edges {} corners {}\t{}\t{}",
                name(a.1),
                name(b.1),
                self.t.records(a.1).filter(|r| r.0 == b.1).count(),
                t.pairs[0],
                t.pairs[1],
                t.pairs[2],
                t.nearest.map_or("-".into(), |(p, off)| format!("nearest {} off the ray by {off:.0}", place(p))),
                match &t.apart {
                    Some(w) => format!("apart {} {} of {}", w.len(), counted(w.iter().map(|v| self.x.cause(*v))), self.all_named(&self.makers(w))),
                    None => "-".into(),
                }
            );
        }
        match *end {
            End::Stops { to, from: None } => println!("start\t{head}\t{}\tholds the eye and is no start", self.cell(path[to].0.expect("a cell"))),
            End::Stops { .. } => {}
            End::Seen => {
                let on: Vec<Key> = path.iter().filter_map(|c| c.0.filter(|k| c.2 && self.t.lists(*k, target))).collect();
                let Some((to, way)) = on.iter().find_map(|&k| Some((k, self.chain(k, d, far)?))) else {
                    println!("chain\t{head}\tnone to a leaf cell on the ray");
                    return;
                };
                println!("chain\t{head}\t{}\t{} steps", self.cell(to), way.len() - 1);
                for w in way.windows(2) {
                    let Some(((lo, hi), miss)) = self.nearest(w[0], w[1], d, far) else {
                        println!("portal\t{head}\t{} -> {}\tgate", name(w[0]), name(w[1]));
                        continue;
                    };
                    let g = self.t.by_item[&w[0].0].grow + self.view().growth;
                    println!("portal\t{head}\t{} -> {}\t{}..{}\tgrown {g:.0}\tray outside {miss:.1}\tbox outside {:.1}", name(w[0]), name(w[1]), place(lo), place(hi), self.beyond(lo.map(|v| v - g), hi.map(|v| v + g), box_));
                }
            }
            End::Unlisted { .. } => {
                let near = path.iter().rev().find_map(|c| c.0.filter(|_| c.2).map(|k| (k, c.1)));
                let Some((k, at)) = near else {
                    println!("reached\t{head}\tno cell on the ray");
                    return;
                };
                println!("reached\t{head}\t{}\tfrom {at:.0} of {far:.0}", self.cell(k));
                let mut beside: Vec<Key> = self.t.records(k).map(|r| r.0).filter(|&b| self.t.by_item.contains_key(&b.0)).collect();
                beside.sort_unstable();
                beside.dedup();
                let listing: Vec<_> = beside.iter().filter(|&&b| self.t.lists(b, target)).collect();
                println!("neighbours\t{head}\t{}\t{} listing it", beside.len(), listing.len());
                for &&b in &listing {
                    println!("neighbour\t{head}\t{}\t{}\t{}", self.cell(b), if self.p.tested.contains(&b) { "walked" } else { "not walked" }, self.nearest(k, b, d, far).map_or("-".into(), |n| format!("missed by {:.1}", n.1)));
                }
            }
        }
        if !matches!(end, End::Seen) {
            let all: Vec<Key> = self.t.leaves.iter().flat_map(|b| (0..b.cells.len() as u32).map(|c| (b.item, c))).filter(|&k| self.t.lists(k, target)).collect();
            println!("listed\t{head}\t{} cells\t{} walked", all.len(), all.iter().filter(|k| self.p.tested.contains(k)).count());
        }
    }

    /// The least that any of 5 x 5 x 5 lines from the eye into `b` pass outside a portal by.
    fn beyond(&self, lo: [f32; 3], hi: [f32; 3], b: ([f32; 3], [f32; 3])) -> f32 {
        let eye = self.view().eye;
        let to = (0..125).map(|i| [i % 5, i / 5 % 5, i / 25]).map(|i| -> [f32; 3] { std::array::from_fn(|k| b.0[k] + (b.1[k] - b.0[k]) * i[k] as f32 / 4.0 - eye[k]) });
        to.map(|d| outside(lo, hi, eye, d, 1.0)).fold(f32::MAX, f32::min)
    }
}

/// Refuses voxels of another build than the tome: their cells are not its locator's.
fn agrees(w: &Why) -> Result<(), String> {
    if !w.x.has_cells() {
        return Err("the voxels hold no cells: written by an older build".into());
    }
    let (n, mut all, mut other) = (w.x.bits.len(), 0, 0);
    for i in (0..n).step_by(n.div_ceil(200_000)) {
        let v = [i % w.x.dims[0], i / w.x.dims[0] % w.x.dims[1], i / w.x.dims[0] / w.x.dims[1]];
        if let Some(c) = w.x.cell(v) {
            all += 1;
            other += usize::from(Tome::at(&w.t.leaves, w.x.middle(v)).first().is_none_or(|k| k.1 != c));
        }
    }
    println!("voxels\t{}\t{:.0}\t{}\tfree ones asked {all}\tin another cell {other}", place(w.x.origin), w.x.size, w.x.dims.map(|d| d.to_string()).join(","));
    if other * 100 > all { Err(format!("{other} of {all} free voxels are in another cell of the tome: not of the same build")) } else { Ok(()) }
}

/// Per target on screen that the emulated query leaves out (or each of `PVB_TRACE_IDS`), after the `lost` lines of
/// [`trace::run`]: `query`, how far off it is, the distance it is drawn from if that is less, and what each quarter of the screen made of it; `because`, what
/// first stops each ray, rays that agree summed; `crosses`, the occluders the rays pass before its box; and of the middle ray of the largest sum, a fact a line:
/// `ray`, its end as `lost` has it; `step`, from a cell on it to the next, with how far it passes outside the portal
/// between as the runtime grows it; `solid`, solid voxels in a row on it, what made them so ([`previsibine::causes::Cause`]), the
/// occluders it crosses within a voxel of them, if any, and those about them; `voxel`, each about where it fails: middle, state,
/// cause, the cell the build gave it and the one the locator names there; `between`, how the free voxels of the cells on the ray
/// before and after it fails touch near there, and the fewest solid ones from one to the other. Then by its end: `chain` and
/// `portal`, the steps the walk took to the cell that lists the target, those the ray fits best, with how far the ray and
/// the nearest line into the target's box pass outside; `reached` and `neighbour`, the last cell on the ray the walk got to, and those beside it
/// that list the target. A cell followed by ` between` has no free voxels, only solid ones between others.
/// `because` is `portal` where there is one and the ray misses it; with none, `back` or `front` of an occluder crossed, `opening`
/// where voxels are solid and the ray crosses nothing, `side`, `edge`, `corner` or `apart` by how two cells touch with
/// nothing solid on the ray; with every portal passed, `distance`, `list`, `cover` or `walk`.
pub fn run(refs_tsv: &str, tome: &str, voxels: &str, pose: &str, archives: &[String]) -> Result<(), String> {
    let x = Voxels::read(voxels)?;
    let ids = pixels::id_buffers(refs_tsv, tome, &[pose.to_owned()], archives)?;
    let (m, n0) = previs::load(tome)?;
    let cells = read_cells(refs_tsv)?;
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let o = Occluders::load(&lib, &Archives::open(archives)?);
    let t = Tome::new(&m);
    let p = Posed::new(&m, pose)?;
    println!("{}", p.tell(&t, pose));
    let mut steps: HashMap<Key, HashSet<Key>> = HashMap::new();
    p.o.logs.iter().flat_map(|l| &l.steps).for_each(|s| { steps.entry(s.0).or_default().insert(s.1); });
    let w = Why { m: &m, t: &t, x: &x, o: &o, p: &p, steps };
    agrees(&w)?;
    if let Some(v) = x.voxel(p.v.eye) {
        w.voxel(&format!("{pose}\teye"), v, 0.0);
    }
    for (g, px) in p.lost(&m, n0, &ids[0], trace::asked().as_ref()) {
        let tg = &m.targets[g as usize];
        let head = format!("{pose}\t{:08x}", tg.id);
        let mut ends: BTreeMap<String, usize> = BTreeMap::new();
        let mut crosses: BTreeMap<(u32, bool), usize> = BTreeMap::new();
        let mut by: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for i in trace::followed(&px) {
            let d = p.ray(i);
            let far = trace::hit(&o.bins, &o.tris, p.v.eye, d, tg.lo, tg.hi);
            let enter = (0..3).map(|k| ((tg.lo[k] - p.v.eye[k]) / d[k]).min((tg.hi[k] - p.v.eye[k]) / d[k])).fold(0.0f32, f32::max);
            let crossed: BTreeSet<(u32, bool)> = o.crossed(p.v.eye, d, enter - 1.0).into_iter().map(|i| (o.owner[i as usize], o.back(i, d))).collect();
            crossed.into_iter().for_each(|c| *crosses.entry(c).or_default() += 1);
            let path = t.path(&p.tested, p.v.eye, d, far);
            let end = t.end(&path, g);
            *ends.entry(t.tell(&path, &end, p.v.eye, d)).or_default() += 1;
            let stop = w.because(g, &path, &end, d, far);
            by.entry(stop.what).or_default().push((path, end, d, far, stop.missed, stop.at));
        }
        let all: usize = ends.values().sum();
        let mut ends: Vec<_> = ends.into_iter().collect();
        ends.sort_by_key(|e| std::cmp::Reverse(e.1));
        for (e, n) in ends {
            println!("lost\t{head}\t{}\t{n}\t{e}", px.len());
        }
        println!("query\t{head}\t{:.0} off{}\t{}", w.off(g).sqrt(), w.past(g).map_or(String::new(), |f| format!(", drawn from {f:.0}")), p.o.why.iter().map(|w| format!("{:?}", w[g as usize]).to_lowercase()).collect::<Vec<_>>().join(" "));
        let mut by: Vec<_> = by.into_iter().collect();
        by.sort_by_key(|b| std::cmp::Reverse(b.1.len()));
        for ((word, of, what), rays) in &by {
            let missed = rays.iter().filter_map(|r| r.4).fold(None, |m: Option<(f32, f32)>, v| Some(m.map_or((v, v), |m| (m.0.min(v), m.1.max(v)))));
            println!("because\t{head}\t{} of {all}\t{word}\t{of}\t{}\t{what}", rays.len(), missed.map_or("-".into(), |(a, b)| format!("missed by {a:.1} to {b:.1}")));
        }
        let mut crosses: Vec<_> = crosses.into_iter().collect();
        crosses.sort_by_key(|c| std::cmp::Reverse(c.1));
        for ((r, back), n) in crosses.into_iter().take(4) {
            println!("crosses\t{head}\t{n} of {all}\t{}\t{}", if back { "back" } else { "front" }, w.named(r));
        }
        if let Some((_, rays)) = by.first() {
            let (path, end, d, far, _, failed) = &rays[rays.len() / 2];
            println!("ray\t{head}\t{} of {all}\t{far:.0}\t{}\t{}", rays.len(), d.map(|c| format!("{c:.4}")).join(","), t.tell(path, end, p.v.eye, *d));
            w.tell(&head, g, (tg.lo, tg.hi), path, end, *d, *far, *failed);
        }
    }
    Ok(())
}
