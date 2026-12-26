// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rooms out of a tome's cells: neighbours join where the views across them save more walking than what one shows the
//! other costs, and two tiles become one once their cells fit a block, so rooms do not end at tile planes. A joined
//! cell draws and leads on to all its parts did, so it hides nothing they show.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use uvd::{CellRef, CellSpec, KdTree, LocatorTree, TileSpec, TomeSpec};

use crate::unions::group;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Knit {
    /// Longest side of a joined cell's box.
    pub side: f32,
    /// What a target drawn for nothing costs, in cells walked.
    pub draw: f32,
    /// What a cell a view is led on to for nothing costs, in cells walked.
    pub leak: f32,
    /// As [`crate::unions::rooms`] has it for the faces of joined cells.
    pub waste: f32,
    /// Most cells a tile may hold for two to become one.
    pub cap: usize,
    /// What a face between two cells costs a view across both, in cells walked.
    pub face: f32,
}

/// Skins a tile keeps apart at least, when it has as many.
const LEAST: usize = 8;
type Bits = Vec<u64>;

#[derive(Clone)]
struct Room {
    /// Cells of the tome as it came, by [`Whole::id`].
    cells: Vec<u32>,
    min: [f32; 3],
    max: [f32; 3],
    list: Bits,
    /// Views across it, rising.
    views: Vec<u32>,
    /// Open area to each cell it leads to, and the cells a gate is before.
    out: FxHashMap<u32, f32>,
    shut: Vec<u32>,
    /// Whether any face leads into it: a skin only holds cameras.
    led: bool,
}

struct Whole<'a> {
    first: Vec<u32>,
    /// Of the cells as they came.
    views: Vec<&'a [u32]>,
    /// Per view, the targets of all it crosses.
    drawn: Vec<Bits>,
    by: Knit,
}

impl Whole<'_> {
    fn id(&self, r: CellRef) -> u32 {
        self.first[r.tile as usize] + u32::from(r.cell)
    }
}

enum Tree {
    Tile(Vec<Room>, LocatorTree),
    Split(u8, f32, Box<Tree>, Box<Tree>),
}

/// Values of rising `a` not in rising `b`.
fn without(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut j = 0;
    a.iter()
        .copied()
        .filter(|&v| {
            while j < b.len() && b[j] < v {
                j += 1;
            }
            j == b.len() || b[j] != v
        })
        .collect()
}

fn joined(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut all = [a, b].concat();
    all.sort_unstable();
    all.dedup();
    all
}

impl Whole<'_> {
    /// Cells walked that one room of `x` and `y` saves over the views, less what it costs.
    fn gain(&self, rooms: &[Option<Room>], of: &FxHashMap<u32, usize>, x: usize, y: usize) -> Option<f32> {
        let (a, b) = (rooms[x].as_ref()?, rooms[y].as_ref()?);
        if !a.led || !b.led || (0..3).any(|k| a.max[k].max(b.max[k]) - a.min[k].min(b.min[k]) > self.by.side) {
            return None;
        }
        if a.shut.iter().any(|c| of.get(c) == Some(&y)) || b.shut.iter().any(|c| of.get(c) == Some(&x)) {
            return None;
        }
        let only = [without(&a.views, &b.views), without(&b.views, &a.views)];
        let both = a.views.len() - only[0].len();
        let mut cost = 0.0;
        for (views, other, me) in [(&only[0], b, x), (&only[1], a, y)] {
            if views.is_empty() {
                continue;
            }
            let some: Vec<(usize, u64)> = other.list.iter().copied().enumerate().filter(|l| l.1 != 0).collect();
            let more: usize = views
                .iter()
                .map(|&v| {
                    let drawn = &self.drawn[v as usize];
                    some.iter().map(|&(i, l)| (l & !drawn[i]).count_ones() as usize).sum::<usize>()
                })
                .sum();
            let mut beyond: Vec<usize> = Vec::new();
            let mut led = 0;
            for &c in other.out.keys().filter(|_| self.by.leak > 0.0) {
                match of.get(&c) {
                    Some(&r) if r == me || beyond.contains(&r) => {}
                    Some(&r) => {
                        beyond.push(r);
                        led += without(views, &rooms[r].as_ref().expect("a room holds the cell").views).len();
                    }
                    None => led += without(views, self.views[c as usize]).len(),
                }
            }
            cost += self.by.draw * more as f32 + self.by.leak * led as f32;
        }
        let between = |a: &Room, y: usize| a.out.keys().filter(|c| of.get(c) == Some(&y)).count();
        let faces = if self.by.face > 0.0 { between(a, y) + between(b, x) } else { 0 };
        let gain = both as f32 * (1.0 + self.by.face * faces as f32) - cost;
        // cells no view crosses say nothing: such a cell goes with one that lists what it does
        let blind = a.views.is_empty() || b.views.is_empty();
        let (s, l) = if a.views.len() < b.views.len() { (a, b) } else { (b, a) };
        let alike = s.list.iter().zip(&l.list).all(|(s, l)| s & !l == 0);
        (gain > 0.0 || blind && alike && cost <= 0.0).then_some(gain)
    }

    fn join(&self, rooms: Vec<Room>) -> Vec<Room> {
        let mut of: FxHashMap<u32, usize> = FxHashMap::default();
        for (i, r) in rooms.iter().enumerate() {
            of.extend(r.cells.iter().map(|&c| (c, i)));
        }
        let mut rooms: Vec<Option<Room>> = rooms.into_iter().map(Some).collect();
        let mut stamp = vec![0u32; rooms.len()];
        let mut heap = std::collections::BinaryHeap::new();
        #[derive(PartialEq)]
        struct At(f32, f32, usize, usize, [u32; 2]);
        impl Eq for At {}
        impl PartialOrd for At {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for At {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                self.0.total_cmp(&o.0).then(self.1.total_cmp(&o.1)).then((o.2, o.3).cmp(&(self.2, self.3)))
            }
        }
        let beside = |rooms: &[Option<Room>], of: &FxHashMap<u32, usize>, x: usize| {
            let mut near: Vec<(usize, f32)> = Vec::new();
            for (c, area) in &rooms[x].as_ref().expect("a room").out {
                if let Some(&y) = of.get(c).filter(|&&y| y != x) {
                    match near.iter_mut().find(|n| n.0 == y) {
                        Some(n) => n.1 += area,
                        None => near.push((y, *area)),
                    }
                }
            }
            near.sort_by_key(|n| n.0);
            near
        };
        for x in 0..rooms.len() {
            for (y, area) in beside(&rooms, &of, x) {
                if let Some(gain) = self.gain(&rooms, &of, x, y).filter(|_| x < y || !rooms[y].as_ref().expect("a room").out.keys().any(|c| of.get(c) == Some(&x))) {
                    heap.push(At(gain, area, x, y, [0, 0]));
                }
            }
        }
        while let Some(At(was, _, x, y, s)) = heap.pop() {
            if s != [stamp[x], stamp[y]] || rooms[x].is_none() || rooms[y].is_none() {
                continue;
            }
            // rooms around the two may have changed since
            match self.gain(&rooms, &of, x, y) {
                Some(g) if g >= was * 0.9 - 1.0 => {}
                Some(g) => {
                    heap.push(At(g, 0.0, x, y, s));
                    continue;
                }
                None => continue,
            }
            let b = rooms[y].take().expect("checked");
            for &c in &b.cells {
                of.insert(c, x);
            }
            let a = rooms[x].as_mut().expect("checked");
            merge(a, b);
            a.out.retain(|c, _| of.get(c) != Some(&x));
            stamp[x] += 1;
            for (z, area) in beside(&rooms, &of, x) {
                if let Some(gain) = self.gain(&rooms, &of, x, z) {
                    heap.push(At(gain, area, x, z, [stamp[x], stamp[z]]));
                }
            }
        }
        self.skinned(rooms.into_iter().flatten().collect())
    }

    /// `rooms` of one tile with each skin put into the one room it leads to, or with those that lead to the same rooms.
    fn skinned(&self, rooms: Vec<Room>) -> Vec<Room> {
        let of: FxHashMap<u32, usize> = rooms.iter().enumerate().filter(|(_, r)| r.led).flat_map(|(i, r)| r.cells.iter().map(move |&c| (c, i))).collect();
        let mut rooms: Vec<Option<Room>> = rooms.into_iter().map(Some).collect();
        let mut alike: FxHashMap<Vec<(bool, u32)>, usize> = FxHashMap::default();
        for x in 0..rooms.len() {
            let Some(r) = rooms[x].as_ref().filter(|r| !r.led && r.shut.is_empty()) else { continue };
            let mut to: Vec<(bool, u32)> = r.out.keys().map(|c| of.get(c).map_or((false, *c), |&y| (true, y as u32))).collect();
            to.sort_unstable();
            to.dedup();
            let into = match to[..] {
                [(true, y)] => y as usize,
                _ => *alike.entry(to).or_insert(x),
            };
            if into != x {
                let r = rooms[x].take().expect("a skin");
                merge(rooms[into].as_mut().expect("a room"), r);
            }
        }
        rooms.into_iter().flatten().collect()
    }

    /// `rooms` of one tile, its skins put together until a block holds them, those that lead to the most of the same
    /// rooms first: a camera in a wall then starts in more rooms than it is beside. None when the rooms alone are too many.
    fn fitted(&self, mut rooms: Vec<Room>) -> Option<Vec<Room>> {
        let (mut skins, led): (Vec<Room>, Vec<Room>) = rooms.drain(..).partition(|r| !r.led);
        let left = self.by.cap.checked_sub(led.len()).filter(|&left| left >= skins.len().min(LEAST))?;
        if skins.len() > left {
            let of: FxHashMap<u32, u32> = led.iter().enumerate().flat_map(|(i, r)| r.cells.iter().map(move |&c| (c, i as u32))).collect();
            let mut to: Vec<Vec<u32>> = skins
                .iter()
                .map(|r| {
                    let mut to: Vec<u32> = r.out.keys().map(|c| of.get(c).copied().unwrap_or(led.len() as u32 + c)).collect();
                    to.sort_unstable();
                    to.dedup();
                    to
                })
                .collect();
            while skins.len() > left {
                let (_, i, j) = (0..skins.len())
                    .flat_map(|i| (0..i).map(move |j| (i, j)))
                    .map(|(i, j)| (without(&to[i], &to[j]).len() + without(&to[j], &to[i]).len(), i, j))
                    .min()
                    .expect("two skins");
                let (r, t) = (skins.swap_remove(i), to.swap_remove(i));
                merge(&mut skins[j], r);
                to[j] = joined(&to[j], &t);
            }
        }
        rooms.extend(led);
        rooms.extend(skins);
        Some(rooms)
    }

    fn visit(&self, spec: &TomeSpec, node: &KdTree<u32>, rooms: &[Room]) -> Tree {
        match node {
            KdTree::Leaf(t) => {
                let t = *t as usize;
                let first = self.first[t] as usize;
                let mut locator = spec.tiles[t].locator.clone();
                named(&mut locator, &|c| c + first as u32);
                Tree::Tile(self.join(rooms[first..first + spec.tiles[t].cells.len()].to_vec()), locator)
            }
            KdTree::Split { axis, pos, lo, hi } => {
                let (a, b) = rayon::join(|| self.visit(spec, lo, rooms), || self.visit(spec, hi, rooms));
                let (a, b) = match (a, b) {
                    (Tree::Tile(a, p), Tree::Tile(b, q)) => {
                        if let Some(one) = self.fitted(self.join([&a[..], &b[..]].concat())) {
                            return Tree::Tile(one, KdTree::Split { axis: *axis, pos: *pos, lo: Box::new(p), hi: Box::new(q) });
                        }
                        (Tree::Tile(a, p), Tree::Tile(b, q))
                    }
                    two => two,
                };
                Tree::Split(*axis, *pos, Box::new(a), Box::new(b))
            }
        }
    }
}

fn merge(a: &mut Room, b: Room) {
    a.cells.extend(b.cells);
    a.min = std::array::from_fn(|k| a.min[k].min(b.min[k]));
    a.max = std::array::from_fn(|k| a.max[k].max(b.max[k]));
    for (x, y) in a.list.iter_mut().zip(b.list) {
        *x |= y;
    }
    a.views = joined(&a.views, &b.views);
    a.shut.extend(b.shut);
    for (c, area) in b.out {
        *a.out.entry(c).or_default() += area;
    }
}

/// Joins the cells of `spec`, `seen` the views across each as [`crate::unions::crossed`] gives them. Run before coarse
/// blocks are added. Returns the cells and tiles left.
pub fn knit(spec: &mut TomeSpec, seen: &[Vec<Vec<u32>>], by: Knit) -> (usize, usize) {
    let mut first = Vec::with_capacity(spec.tiles.len());
    let mut n = 0u32;
    for t in &spec.tiles {
        first.push(n);
        n += t.cells.len() as u32;
    }
    let words = spec.targets.len().div_ceil(64);
    let views = seen.iter().flatten().filter_map(|v| v.last()).max().map_or(0, |&v| v as usize + 1);
    let mut drawn = vec![vec![0u64; words]; views];
    for (tile, seen) in spec.tiles.iter().zip(seen) {
        for (c, views) in tile.cells.iter().zip(seen) {
            for &v in views {
                for &t in &c.targets {
                    drawn[v as usize][t as usize / 64] |= 1 << (t % 64);
                }
            }
        }
    }
    let whole = Whole { first, views: seen.iter().flatten().map(Vec::as_slice).collect(), drawn, by };
    let mut led = vec![false; n as usize];
    for r in spec.tiles.iter().flat_map(|t| &t.cells).flat_map(|c| &c.faces).filter_map(|f| f.neighbour) {
        led[whole.id(r) as usize] = true;
    }
    let rooms: Vec<Room> = spec
        .tiles
        .iter()
        .flat_map(|t| &t.cells)
        .enumerate()
        .map(|(i, c)| {
            let mut list = vec![0u64; words];
            for &t in &c.targets {
                list[t as usize / 64] |= 1 << (t % 64);
            }
            let mut out: FxHashMap<u32, f32> = FxHashMap::default();
            let mut shut = Vec::new();
            for (f, r) in c.faces.iter().filter_map(|f| f.neighbour.map(|r| (f, r))) {
                match f.gate {
                    Some(_) => shut.push(whole.id(r)),
                    None => *out.entry(whole.id(r)).or_default() += (f.rect[0].1 - f.rect[0].0) * (f.rect[1].1 - f.rect[1].0),
                }
            }
            Room { cells: vec![i as u32], min: c.min, max: c.max, list, views: whole.views[i].to_vec(), out, shut, led: led[i] }
        })
        .collect();
    let tree = whole.visit(spec, &spec.tree, &rooms);

    // the tiles as they now are, their cells as they came, then those of a room made one
    let mut made = Vec::new();
    spec.tree = place(tree, &mut made);
    let mut was: Vec<Option<CellSpec>> = spec.tiles.iter_mut().flat_map(|t| std::mem::take(&mut t.cells)).map(Some).collect();
    let mut at = vec![CellRef { tile: 0, cell: 0 }; was.len()];
    let block_scale = spec.tiles.first().map_or(16.0, |t| t.block_scale);
    let mut of: Vec<Vec<usize>> = Vec::with_capacity(made.len());
    spec.tiles.clear();
    for (t, (rooms, locator)) in made.into_iter().enumerate() {
        let (mut cells, mut names) = (Vec::new(), Vec::new());
        for r in rooms {
            let least = cells.len();
            for c in r.cells {
                at[c as usize] = CellRef { tile: t as u32, cell: cells.len() as u16 };
                cells.push(was[c as usize].take().expect("a cell is in one room"));
                names.push(least);
            }
        }
        of.push(names);
        spec.tiles.push(TileSpec { cells, locator, block_scale });
    }
    for t in &mut spec.tiles {
        for r in t.cells.iter_mut().flat_map(|c| &mut c.faces).filter_map(|f| f.neighbour.as_mut()) {
            *r = at[whole.id(*r) as usize];
        }
        named(&mut t.locator, &|c| u32::from(at[c as usize].cell));
    }
    group(spec, &of, Some(by.waste));
    (spec.tiles.iter().map(|t| t.cells.len()).sum(), spec.tiles.len())
}

fn place(t: Tree, all: &mut Vec<(Vec<Room>, LocatorTree)>) -> KdTree<u32> {
    match t {
        Tree::Tile(rooms, locator) => {
            all.push((rooms, locator));
            KdTree::Leaf(all.len() as u32 - 1)
        }
        Tree::Split(axis, pos, lo, hi) => {
            let lo = Box::new(place(*lo, all));
            KdTree::Split { axis, pos, lo, hi: Box::new(place(*hi, all)) }
        }
    }
}

fn named(l: &mut LocatorTree, name: &impl Fn(u32) -> u32) {
    match l {
        KdTree::Leaf(c) => *c = c.map(name),
        KdTree::Split { lo, hi, .. } => {
            named(lo, name);
            named(hi, name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uvd::{Aabb, FaceSpec};

    /// Four unit cells in a row along X, two a tile, each listing its own number.
    fn row() -> TomeSpec {
        let face = |side: u8, plane: f32, to: Option<u32>| FaceSpec {
            axis: 0,
            side,
            neighbour: to.map(|c| CellRef { tile: c / 2, cell: (c % 2) as u16 }),
            plane,
            rect: [(0.0, 1.0), (0.0, 1.0)],
            gate: None,
        };
        let tile = |t: u32| {
            let cells = (2 * t..2 * t + 2)
                .map(|c| CellSpec {
                    min: [c as f32, 0.0, 0.0],
                    max: [c as f32 + 1.0, 1.0, 1.0],
                    faces: vec![face(0, c as f32, c.checked_sub(1)), face(1, c as f32 + 1.0, (c < 3).then_some(c + 1))],
                    targets: vec![c],
                })
                .collect();
            let locator = KdTree::Split { axis: 0, pos: 2.0 * t as f32 + 1.0, lo: Box::new(KdTree::Leaf(Some(0))), hi: Box::new(KdTree::Leaf(Some(1))) };
            TileSpec { cells, locator, block_scale: 0.0 }
        };
        TomeSpec {
            aabb: Aabb { min: [0.0; 3], max: [4.0, 1.0, 1.0] },
            tree: KdTree::Split { axis: 0, pos: 2.0, lo: Box::new(KdTree::Leaf(0)), hi: Box::new(KdTree::Leaf(1)) },
            tiles: vec![tile(0), tile(1)],
            ..TomeSpec::for_targets((0..4).map(|id| uvd::Target { aabb: Aabb { min: [0.0; 3], max: [1.0; 3] }, id, cull_distance: None }).collect(), 4.0)
        }
    }

    const BY: Knit = Knit { side: 8.0, draw: 1.0, leak: 1.0, waste: 0.0, cap: 95, face: 0.0 };

    #[test]
    fn a_room_goes_on_over_a_tile_plane() {
        let mut spec = row();
        // view 0 crosses the middle two, view 1 the last alone, view 2 the first alone
        let seen = [vec![vec![2], vec![0]], vec![vec![0], vec![1]]];
        assert_eq!(knit(&mut spec, &seen, BY), (3, 1));
        let KdTree::Leaf(0) = spec.tree else { panic!("two tiles") };
        let middle = spec.tiles[0].cells.iter().find(|c| c.targets == [1, 2]).expect("the joined cell");
        assert_eq!((middle.min, middle.max, middle.faces.len()), ([1.0, 0.0, 0.0], [3.0, 1.0, 1.0], 2));
        uvd::encode(&spec).unwrap();
    }

    #[test]
    fn tiles_stay_two_when_a_block_cannot_hold_their_cells() {
        let mut spec = row();
        let seen = [vec![vec![0], vec![1]], vec![vec![2], vec![3]]];
        assert_eq!(knit(&mut spec, &seen, Knit { cap: 3, ..BY }), (4, 2));
        assert_eq!(spec, row());
    }
}
