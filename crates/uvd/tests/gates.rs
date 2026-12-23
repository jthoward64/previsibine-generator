// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every shipped tome with gates, of any tile count, written again from its cells, portals and gates.

use std::path::PathBuf;
use uvd::{Aabb, Block, CellRef, CellSpec, CoarseSpec, FaceSpec, Gate, GateFace, KdTree, TileSpec, Tome, TomeSpec, encode};

type Key = (Vec<u32>, [[u32; 3]; 2]);

fn key(t: &Tome, g: &GateFace) -> Key {
    assert_eq!(g.points.len(), 2);
    let p = |i: usize| t.points().unwrap()[i].map(|v| v.get().to_bits());
    (t.gate_list().unwrap()[g.doors.clone()].iter().map(|d| d.get()).collect(), [p(g.points.start), p(g.points.start + 1)])
}

fn records(b: &Block) -> impl Iterator<Item = [u32; 4]> {
    (0..b.record_count()).map(|i| b.record(i))
}

/// The cells, portals and gates of `t`. Locators are stubs and coarse cells cover what the encoder needs of them.
fn read(t: &Tome) -> TomeSpec {
    let blocks = t.blocks().unwrap();
    let (leaves, coarse): (Vec<&Block>, Vec<&Block>) = blocks.iter().partition(|b| b.flag == 1);
    let mut index = vec![u32::MAX; t.items() as usize];
    for (i, b) in leaves.iter().chain(&coarse).enumerate() {
        index[b.index] = i as u32;
    }
    let mut found: Vec<(usize, Key)> =
        blocks.iter().flat_map(records).filter_map(GateFace::from_words).map(|g| (g.points.start, key(t, &g))).collect();
    found.sort_unstable();
    found.dedup();
    let gates = found
        .iter()
        .map(|(_, (doors, b))| {
            let [min, max] = b.map(|p| p.map(f32::from_bits));
            Gate { doors: doors.clone(), aabb: Aabb { min, max } }
        })
        .collect();
    let cells = |b: &Block| -> Vec<CellSpec> {
        let (lo, hi) = (b.aabb.min, b.aabb.max);
        let w = |k: usize, q: u32| (f64::from(lo[k]) + (f64::from(hi[k]) - f64::from(lo[k])) * f64::from(q) / 65535.0) as f32;
        b.nodes
            .iter()
            .map(|n| {
                let q = n.xyz();
                let faces = (n.first_record..n.first_record + n.record_count)
                    .map(|i| {
                        let r = b.record(i as usize);
                        let to = CellRef { tile: index.get((r[0] & 0x03FF_FFFF) as usize).copied().unwrap_or(0), cell: (r[1] >> 16) as u16 };
                        if let Some(g) = GateFace::from_words(r) {
                            let at = found.binary_search(&(g.points.start, key(t, &g))).unwrap();
                            return FaceSpec { axis: 0, side: 0, neighbour: Some(to), plane: 0.0, rect: [(0.0, 0.0); 2], gate: Some(at as u32) };
                        }
                        let (axis, side) = ((r[0] >> 30) as u8, (r[0] >> 29 & 1) as u8);
                        let a = usize::from(axis);
                        let rect = [2, 3].map(|j| (w((a + j - 1) % 3, r[j] >> 16), w((a + j - 1) % 3, r[j] & 0xFFFF)));
                        let neighbour = (r[0] >> 28 & 1 == 0).then_some(to);
                        FaceSpec { axis, side, neighbour, plane: w(a, r[1] & 0xFFFF), rect, gate: None }
                    })
                    .collect();
                let side = |j: usize| std::array::from_fn(|k| w(k, u32::from([q[k].0, q[k].1][j])));
                CellSpec { min: side(0), max: side(1), faces, targets: Vec::new() }
            })
            .collect()
    };
    let (shape, splits) = t.tile_tree().unwrap();
    let regions = t.tile_regions().unwrap();
    let prefix = shape.internal_prefix();
    let build = |i: usize| -> KdTree<u32> {
        fn walk(i: usize, code: &dyn Fn(usize) -> (u8, f32, usize), index: &[u32]) -> KdTree<u32> {
            let (axis, pos, child) = code(i);
            if axis == uvd::LEAF {
                return KdTree::Leaf(index[i]);
            }
            KdTree::Split { axis, pos, lo: Box::new(walk(child, code, index)), hi: Box::new(walk(child + 1, code, index)) }
        }
        walk(i, &|i| (shape.code(i), splits[i].get(), 2 * prefix[i] as usize + 1), &index)
    };
    let tiles: Vec<TileSpec> =
        leaves.iter().map(|b| TileSpec { cells: cells(b), locator: KdTree::Leaf(Some(0)), block_scale: f32::from_bits(b.header[6]) }).collect();
    let all: Vec<CellRef> =
        tiles.iter().enumerate().flat_map(|(t, s)| (0..s.cells.len()).map(move |c| CellRef { tile: t as u32, cell: c as u16 })).collect();
    let coarse = coarse
        .iter()
        .map(|b| {
            let mut covers = vec![vec![all[0]]; b.nodes.len()];
            covers[0].clone_from(&all);
            CoarseSpec { region: regions[b.index], cells: cells(b), covers, block_scale: f32::from_bits(b.header[6]), near: 1.0 }
        })
        .collect();
    TomeSpec {
        tree: build(0),
        tiles,
        coarse,
        doors: t.gate_ids().unwrap().iter().map(|d| d.get() & 0xFF_FFFF).collect(),
        gates,
        targets: Vec::new(),
        ..TomeSpec::shell(t).unwrap()
    }
}

#[test]
fn shipped_gates_come_back() {
    let dir = std::env::var_os("UVD_SAMPLES").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h).join("Projects/Scratch/previsibine-generator/data/uvd-samples/vanilla-fallout4/vis/fallout4.esm")
        })
    });
    let Some(dir) = dir.filter(|d| d.is_dir()) else { return };
    let (mut tomes, mut gates, mut list, mut pool) = (0, 0, 0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let data = std::fs::read(&path).unwrap();
        let Ok(old) = Tome::parse(&data) else { continue };
        if old.word(0x68) == 0 {
            continue;
        }
        let name = path.display();
        let data = encode(&read(&old)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let new = Tome::parse(&data).unwrap();
        assert_eq!((old.word(0x68), old.section(0x6C)), (new.word(0x68), new.section(0x6C)), "{name}");
        let (ob, nb) = (old.blocks().unwrap(), new.blocks().unwrap());
        assert_eq!(ob.len(), nb.len(), "{name}");
        let mut same = true;
        for (p, q) in ob.iter().zip(&nb) {
            assert_eq!((p.index, p.flag, p.record_count()), (q.index, q.flag, q.record_count()), "{name}");
            for (r, s) in records(p).zip(records(q)) {
                let (Some(g), Some(h)) = (GateFace::from_words(r), GateFace::from_words(s)) else {
                    assert_eq!(GateFace::from_words(r), GateFace::from_words(s), "{name}");
                    continue;
                };
                assert_eq!((r[0], r[1], key(&old, &g)), (s[0], s[1], key(&new, &h)), "{name}");
                same &= r == s;
                gates += 1;
            }
            // clusters leave gates out
            if p.flag == 1 {
                assert!(p.nodes.iter().map(|n| n.c).eq(q.nodes.iter().map(|n| n.c)), "{name} item {}", p.index);
            }
        }
        list += usize::from(old.section(0x78) == new.section(0x78));
        pool += usize::from(same);
        tomes += 1;
    }
    eprintln!("{tomes} tomes, {gates} gate records; 0x78 the same in {list}, words 2 and 3 of every record in {pool}");
    assert!(tomes > 0);
}
