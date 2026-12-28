// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The exterior tome collection (DEPTH.md 7): loaded tomes merged under one tile tree over their union box, holes
//! filled with one-cell empty tiles, and portals matched across tome borders from the 0xA8 face trees.

use super::model::{Block, FaceLeaf, Item, Model};
use std::collections::{BTreeMap, HashMap};
use uvd::Aabb;
use uvd::FACE_ORDER;

const ITEM: u32 = 0x3FF_FFFF;

struct Tile {
    item: usize,
    /// Leaf tile (stitched) rather than an internal item's LOD block.
    leaf: bool,
    /// Source tome and its item, None for a hole.
    src: Option<(usize, usize)>,
    block: usize,
}

struct Builder<'a> {
    tomes: &'a [Model],
    union: Aabb,
    items: Vec<Item>,
    blocks: Vec<Block>,
    tiles: Vec<Tile>,
    item_base: Vec<usize>,
    shared: std::cell::Cell<usize>,
    missing: std::cell::Cell<usize>,
}

/// One tome is used as it is; several are merged with the first tome's targets first, at their own indices. Targets
/// sharing an ID across tomes become one target over the union of their boxes and draw distances.
pub fn merge(mut tomes: Vec<Model>, links: Option<&mut Vec<String>>) -> Model {
    if tomes.len() == 1 {
        return tomes.pop().expect("one tome");
    }
    let mut union = tomes[0].aabb;
    for t in &tomes[1..] {
        for k in 0..3 {
            union.min[k] = union.min[k].min(t.aabb.min[k]);
            union.max[k] = union.max[k].max(t.aabb.max[k]);
        }
    }
    let mut b = Builder {
        tomes: &tomes,
        union,
        items: Vec::new(),
        blocks: Vec::new(),
        tiles: Vec::new(),
        item_base: vec![usize::MAX; tomes.len()],
        shared: Default::default(),
        missing: Default::default(),
    };
    let all: Vec<usize> = (0..tomes.len()).collect();
    b.partition(&all, union);

    let mut point_base = Vec::new();
    let (mut targets, mut points) = (Vec::new(), Vec::new());
    let (mut list_base, mut gates, mut gate_list) = (Vec::new(), Vec::new(), Vec::new());
    for t in &tomes {
        list_base.push(gate_list.len() as u32);
        let g0 = gates.len() as u32;
        gate_list.extend(t.gate_list.iter().map(|&g| g + g0));
        gates.extend_from_slice(&t.gates);
    }
    let mut by_id: HashMap<u32, u32> = HashMap::new();
    let mut remap: Vec<Vec<u32>> = Vec::new();
    for t in &tomes {
        point_base.push(points.len() as u32);
        let mut r = Vec::with_capacity(t.targets.len());
        for tg in &t.targets {
            match by_id.get(&tg.id).copied() {
                Some(g) => {
                    let e: &mut super::model::Target = &mut targets[g as usize];
                    for k in 0..3 {
                        e.lo[k] = e.lo[k].min(tg.lo[k]);
                        e.hi[k] = e.hi[k].max(tg.hi[k]);
                    }
                    e.dist2 = (e.dist2.0.min(tg.dist2.0), e.dist2.1.max(tg.dist2.1));
                    r.push(g);
                }
                None => {
                    by_id.insert(tg.id, targets.len() as u32);
                    r.push(targets.len() as u32);
                    targets.push(tg.clone());
                }
            }
        }
        remap.push(r);
        points.extend_from_slice(&t.points);
    }
    let ext = b.stitch();
    eprintln!(
        "collection: {} tiles, {} holes, {} extension records over {} cells, {} shared faces, {} without a face tree",
        b.tiles.iter().filter(|t| t.leaf).count(),
        b.tiles.iter().filter(|t| t.src.is_none()).count(),
        ext.values().map(Vec::len).sum::<usize>(),
        ext.len(),
        b.shared.get(),
        b.missing.get()
    );
    let Builder { items, mut blocks, tiles, item_base, .. } = b;
    if let Some(links) = links {
        for t in &tiles {
            let (tome, local) = t.src.map_or((-1, 0), |(a, b)| (a as i64, b));
            links.push(format!("tile\t{}\t{tome}\t{local}\t{}", t.item, t.leaf as u8));
            for c in 0..blocks[t.block].cells.len().max(t.src.map_or(1, |(ti, l)| {
                tomes[ti].blocks[tomes[ti].items[l].block.expect("tile block")].cells.len()
            })) {
                for w in ext.get(&(t.block, c as u32)).into_iter().flatten() {
                    links.push(format!("link\t{}\t{c}\t{:08x} {:08x} {:08x} {:08x}", t.item, w[0], w[1], w[2], w[3]));
                }
            }
        }
    }
    for tile in &tiles {
        let Some((ti, local)) = tile.src else { continue };
        let src = &tomes[ti].blocks[tomes[ti].items[local].block.expect("tile block")];
        let mut records = Vec::new();
        let mut cells = Vec::new();
        for (c, cell) in src.cells.iter().enumerate() {
            let first = records.len();
            for &w in &src.records[cell.records.clone()] {
                records.push(rebase(w, item_base[ti] as u32, point_base[ti], list_base[ti]));
            }
            if let Some(x) = ext.get(&(tile.block, c as u32)) {
                records.extend_from_slice(x);
            }
            cells.push(super::model::Cell {
                q: cell.q,
                records: first..records.len(),
                targets: cell.targets.iter().map(|&g| remap[ti][g as usize]).collect(),
            });
        }
        let blk = &mut blocks[tile.block];
        blk.records = records;
        blk.cells = cells;
    }
    for tile in tiles.iter().filter(|t| t.src.is_none()) {
        let blk = &mut blocks[tile.block];
        blk.records = ext.get(&(tile.block, 0)).cloned().unwrap_or_default();
        // its way out of the collection: a boundary record over each whole face on the union box
        for (f, &(k, high)) in FACE_ORDER.iter().enumerate() {
            let (mine, outer) = if high { (blk.hi[k], union.max[k]) } else { (blk.lo[k], union.min[k]) };
            if mine == outer {
                blk.mask |= 1 << f;
                let plane = if high { 0xFFFF } else { 0 };
                blk.records.push([(f as u32) << 29 | 1 << 28 | ITEM, 0xFFFF << 16 | plane, 0xFFFF, 0xFFFF]);
            }
        }
        blk.cells[0].records = 0..blk.records.len();
    }
    Model { aabb: union, items, blocks, targets, points, faces: HashMap::new(), lifts: HashMap::new(), gates, gate_list }
}

/// Adds the rect (min, max, min, max) to disjoint ones, bounding it with those it touches.
fn join(rects: &mut Vec<[u32; 4]>, mut r: [u32; 4]) {
    while let Some(i) = rects.iter().position(|o| o[0] <= r[1] && r[0] <= o[1] && o[2] <= r[3] && r[2] <= o[3]) {
        let o = rects.swap_remove(i);
        r = [r[0].min(o[0]), r[1].max(o[1]), r[2].min(o[2]), r[3].max(o[3])];
    }
    rects.push(r);
}

fn rebase(mut w: [u32; 4], item_base: u32, point_base: u32, list_base: u32) -> [u32; 4] {
    if w[0] & 1 << 28 == 0 {
        let item = (w[0] & ITEM) + item_base;
        w[0] = w[0] & !ITEM | item;
    }
    if w[0] & 1 << 27 != 0 {
        w[2] = ((w[2] >> 12) + list_base) << 12 | (w[2] & 0xFFF);
        w[3] = ((w[3] >> 12) + point_base) << 12 | (w[3] & 0xFFF);
    }
    w
}

impl Builder<'_> {
    fn push(&mut self, it: Item) -> usize {
        self.items.push(it);
        self.items.len() - 1
    }

    fn node(&mut self, r: Aabb, axis: usize, split: f32) -> usize {
        self.push(Item { region: r, axis: Some(axis), split, children: [0, 0], block: None, lod: -1.0 })
    }

    /// The subtree over `r` holding `set`; returns its item.
    fn partition(&mut self, set: &[usize], r: Aabb) -> usize {
        if set.is_empty() {
            let item = self.push(Item { region: r, axis: None, split: 0.0, children: [0, 0], block: None, lod: -1.0 });
            self.items[item].block = Some(self.blocks.len());
            self.blocks.push(Block::empty(item, r));
            self.tiles.push(Tile { item, leaf: true, src: None, block: self.blocks.len() - 1 });
            return item;
        }
        if let [t] = set {
            let a = self.tomes[*t].aabb;
            for k in 0..3 {
                for (low, at) in [(true, a.min[k]), (false, a.max[k])] {
                    if r.min[k] < at && at < r.max[k] {
                        return self.split(set, r, k, at, if low { 1 } else { 0 });
                    }
                }
            }
            return self.copy_tome(*t);
        }
        // a plane on a tome face that cuts no tome, nearest the middle of the longest axis it can be on
        let mut best: Option<(f32, usize, f32)> = None;
        for k in 0..3 {
            let mid = (r.min[k] + r.max[k]) / 2.0;
            for &t in set {
                let a = self.tomes[t].aabb;
                for p in [a.min[k], a.max[k]] {
                    if p <= r.min[k] || p >= r.max[k] {
                        continue;
                    }
                    if set.iter().any(|&u| self.tomes[u].aabb.min[k] < p && p < self.tomes[u].aabb.max[k]) {
                        continue;
                    }
                    let score = (r.max[k] - r.min[k]) - (p - mid).abs();
                    if best.is_none_or(|b| score > b.0) {
                        best = Some((score, k, p));
                    }
                }
            }
        }
        let (_, k, p) = best.expect("tomes overlap: no separating plane");
        self.split(set, r, k, p, 2)
    }

    /// Splits `r` at `p` on `k`; `tome_side` 0 or 1 puts the whole set on that side (the other is a hole), 2 sorts it.
    fn split(&mut self, set: &[usize], r: Aabb, k: usize, p: f32, tome_side: u8) -> usize {
        let node = self.node(r, k, p);
        let (mut lo, mut hi) = (r, r);
        lo.max[k] = p;
        hi.min[k] = p;
        let (sl, sh): (Vec<usize>, Vec<usize>) = match tome_side {
            0 => (set.to_vec(), Vec::new()),
            1 => (Vec::new(), set.to_vec()),
            _ => set.iter().partition(|&&t| self.tomes[t].aabb.max[k] <= p),
        };
        let a = self.partition(&sl, lo);
        let b = self.partition(&sh, hi);
        self.items[node].children = [a, b];
        node
    }

    fn copy_tome(&mut self, t: usize) -> usize {
        let base = self.items.len();
        self.item_base[t] = base;
        let tome = &self.tomes[t];
        for (i, it) in tome.items.iter().enumerate() {
            let leaf = it.axis.is_none();
            self.items.push(Item { children: it.children.map(|c| c + base), block: None, ..it.clone() });
            if let Some(bi) = it.block {
                let b = &tome.blocks[bi];
                let bb = Aabb { min: b.lo, max: b.hi };
                let mut mask = 0u8;
                for (f, &(k, high)) in FACE_ORDER.iter().enumerate() {
                    let (mine, tb, ub) = if high {
                        (bb.max[k], tome.aabb.max[k], self.union.max[k])
                    } else {
                        (bb.min[k], tome.aabb.min[k], self.union.min[k])
                    };
                    if mine == tb && mine == ub {
                        mask |= 1 << f;
                    }
                }
                let mut blk = b.clone();
                blk.item = base + i;
                blk.mask = mask;
                self.items[base + i].block = Some(self.blocks.len());
                self.tiles.push(Tile { item: base + i, leaf, src: Some((t, i)), block: self.blocks.len() });
                self.blocks.push(blk);
            }
        }
        base
    }

    fn block_box(&self, tile: &Tile) -> Aabb {
        let b = &self.blocks[tile.block];
        Aabb { min: b.lo, max: b.hi }
    }

    fn face_leaves(&self, tile: &Tile, face: usize) -> Option<Vec<FaceLeaf>> {
        match tile.src {
            None => Some(vec![(self.block_box(tile), Some(0))]),
            Some((t, local)) => self.tomes[t].faces.get(&(local, face)).cloned().flatten(),
        }
    }

    /// The leaf tile's (collection item, cell), then the LOD cells above it per its tome's blob (14227d0a0).
    fn levels(&self, tile: &Tile, cell: u32) -> Vec<(usize, u32)> {
        let mut out = vec![(tile.item, cell)];
        let Some((t, local)) = tile.src else { return out };
        if let Some(l) = self.tomes[t].lifts.get(&local) {
            if let Some(row) = l.cells.get(cell as usize) {
                out.extend(l.anc.iter().zip(row).map(|(&a, &c)| (self.item_base[t] + a, c)));
            }
        }
        out
    }

    /// 14227e170 / 14227fa50 / 142282270: extension records per (block, cell). Leaf tiles get one rect per pair of
    /// cells; LOD cells keep those of the leaves below them, joined where they touch.
    fn stitch(&self) -> HashMap<(usize, u32), Vec<[u32; 4]>> {
        let mut rects: HashMap<(usize, u32, usize, u32, usize), Vec<[u32; 4]>> = HashMap::new();
        for (i, ti) in self.tiles.iter().enumerate().filter(|(_, t)| t.leaf) {
            let bi = self.block_box(ti);
            for (j, tj) in self.tiles.iter().enumerate().filter(|(_, t)| t.leaf) {
                if i == j || matches!((ti.src, tj.src), (Some((a, _)), Some((b, _))) if a == b) {
                    continue;
                }
                let bj = self.block_box(tj);
                for k in 0..3 {
                    let high = bi.max[k] == bj.min[k];
                    if !high && bi.min[k] != bj.max[k] {
                        continue;
                    }
                    let (b, c) = ((k + 1) % 3, (k + 2) % 3);
                    if [b, c].iter().any(|&o| bi.min[o].max(bj.min[o]) >= bi.max[o].min(bj.max[o])) {
                        continue;
                    }
                    let face = 2 * k + high as usize;
                    self.shared.set(self.shared.get() + 1);
                    let (Some(mine), Some(theirs)) = (self.face_leaves(ti, face), self.face_leaves(tj, face ^ 1)) else {
                        self.missing.set(self.missing.get() + 1);
                        continue;
                    };
                    let mut pairs: BTreeMap<(u32, u32), ([f32; 2], [f32; 2])> = BTreeMap::new();
                    for (ra, ca) in &mine {
                        let Some(ca) = *ca else { continue };
                        for (rb, cb) in &theirs {
                            let Some(cb) = *cb else { continue };
                            let lo = [b, c].map(|o| ra.min[o].max(rb.min[o]));
                            let hi = [b, c].map(|o| ra.max[o].min(rb.max[o]));
                            if lo[0] >= hi[0] || lo[1] >= hi[1] {
                                continue;
                            }
                            let e = pairs.entry((ca, cb)).or_insert((lo, hi));
                            for o in 0..2 {
                                e.0[o] = e.0[o].min(lo[o]);
                                e.1[o] = e.1[o].max(hi[o]);
                            }
                        }
                    }
                    for ((ca, cb), (lo, hi)) in pairs {
                        let dsts = self.levels(tj, cb);
                        for (sb, sc) in self.levels(ti, ca) {
                            let src_block = self.items[sb].block.expect("level block");
                            let blk = &self.blocks[src_block];
                            let q = |o: usize, v: f32| ((v - blk.lo[o]) / blk.s[o]).clamp(0.0, 65535.0) as u32;
                            let r = [q(b, lo[0]), q(b, hi[0]), q(c, lo[1]), q(c, hi[1])];
                            for &(di, dc) in &dsts {
                                join(rects.entry((src_block, sc, di, dc, face)).or_default(), r);
                            }
                        }
                    }
                }
            }
        }
        let mut out: HashMap<(usize, u32), Vec<[u32; 4]>> = HashMap::new();
        let mut keys: Vec<_> = rects.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let (block, cell, item, dst, face) = key;
            let p = if face & 1 == 1 { 0xFFFF } else { 0 };
            let at = out.entry((block, cell)).or_default();
            for r in &rects[&key] {
                at.push([(face as u32) << 29 | item as u32, p | dst << 16, r[0] << 16 | r[1], r[2] << 16 | r[3]]);
            }
        }
        out
    }
}
