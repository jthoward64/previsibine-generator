// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use uvd::{
    Aabb, CellRef, CellSpec, CoarseSpec, DEFAULT_SETTINGS, FACE_ORDER, FaceSpec, Gate, Hints, KdTree, Location,
    Locator, LocatorTree, Target, TileSpec, Tome, TomeSpec, encode,
};

const AABB: Aabb = Aabb {
    min: [0.0, 0.0, 0.0],
    max: [1024.0, 1024.0, 512.0],
};

fn face(axis: u8, side: u8, neighbour: Option<u16>, plane: f32, rect: [(f32, f32); 2]) -> FaceSpec {
    FaceSpec {
        axis,
        side,
        neighbour: neighbour.map(|cell| CellRef { tile: 0, cell }),
        plane,
        rect,
        gate: None,
    }
}

fn leaf(c: Option<u32>) -> Box<LocatorTree> {
    Box::new(KdTree::Leaf(c))
}

/// X split at 512; the high half is split in Z at 256 into cells 1 (below) and 2 (above), and
/// the region above 384 in Y is solid.
fn room() -> TomeSpec {
    let b = |x: f32, y: f32, z: f32, e: [f32; 3]| Target {
        aabb: Aabb {
            min: [x, y, z],
            max: [x + e[0], y + e[1], z + e[2]],
        },
        id: 0xFD00_0000 + x as u32,
        cull_distance: None,
    };
    let full = (0.0, 1024.0);
    let cells = vec![
        CellSpec {
            min: [0.0, 0.0, 0.0],
            max: [512.0, 1024.0, 512.0],
            faces: vec![
                face(0, 1, Some(1), 512.0, [full, (0.0, 256.0)]),
                face(0, 1, Some(2), 512.0, [full, (256.0, 512.0)]),
                face(0, 0, None, 0.0, [full, (0.0, 512.0)]),
                face(1, 0, None, 0.0, [(0.0, 512.0), (0.0, 512.0)]),
                face(2, 1, None, 512.0, [(0.0, 512.0), full]),
            ],
            targets: vec![0, 1, 2, 7],
        },
        CellSpec {
            min: [512.0, 0.0, 0.0],
            max: [1024.0, 1024.0, 256.0],
            faces: vec![
                face(0, 0, Some(0), 512.0, [full, (0.0, 256.0)]),
                face(0, 1, None, 1024.0, [full, (0.0, 256.0)]),
                face(2, 1, Some(2), 256.0, [(512.0, 1024.0), full]),
            ],
            targets: vec![],
        },
        CellSpec {
            min: [512.0, 0.0, 256.0],
            max: [1024.0, 1024.0, 512.0],
            faces: vec![
                face(0, 0, Some(0), 512.0, [full, (256.0, 512.0)]),
                face(2, 0, Some(1), 256.0, [(512.0, 1024.0), full]),
                face(2, 1, None, 512.0, [(512.0, 1024.0), full]),
            ],
            // out of order and duplicated on purpose
            targets: vec![6, 4, 3, 4, 5, 0],
        },
    ];
    TomeSpec {
        aabb: AABB,
        tile_size: 512.0,
        settings: DEFAULT_SETTINGS.to_owned(),
        targets: (0..8)
            .map(|i| {
                b(
                    100.0 * i as f32,
                    50.0 + i as f32,
                    3.5 * i as f32,
                    [32.0, 40.0, 8.0],
                )
            })
            .collect(),
        tree: KdTree::Leaf(0),
        tiles: vec![TileSpec {
            cells,
            locator: KdTree::Split {
                axis: 0,
                pos: 512.0,
                lo: leaf(Some(0)),
                hi: Box::new(KdTree::Split {
                    axis: 2,
                    pos: 256.0,
                    lo: leaf(Some(1)),
                    hi: leaf(Some(2)),
                }),
            },
            block_scale: 16.0,
        }],
        coarse: Vec::new(),
        doors: Vec::new(),
        gates: Vec::new(),
        hints: Hints::default(),
    }
}

fn center(c: &CellSpec) -> [f32; 3] {
    std::array::from_fn(|k| (c.min[k] + c.max[k]) / 2.0)
}

/// Checks that `t` decodes to exactly what `spec` describes, up to quantisation.
fn check_decodes(spec: &TomeSpec, data: &[u8]) {
    let t = Tome::parse(data).unwrap();
    assert_eq!(t.stored_crc(), t.computed_crc());
    assert_eq!(t.tile_size(), spec.tile_size);
    assert_eq!(t.aabb(), spec.aabb);
    assert_eq!(t.settings(), spec.settings);
    assert_eq!((t.items(), t.targets()), (1, spec.targets.len() as u32));

    assert_eq!(
        t.target_boxes().unwrap(),
        spec.targets.iter().map(|x| x.aabb).collect::<Vec<_>>()
    );
    let ids: Vec<u32> = t.target_ids().unwrap().iter().map(|v| v.get()).collect();
    assert_eq!(ids, spec.targets.iter().map(|x| x.id).collect::<Vec<_>>());

    let doors: Vec<u32> = t.gate_ids().unwrap().iter().map(|d| d.get()).collect();
    assert_eq!(doors, spec.doors.iter().map(|d| 0xFE00_0000 | d).collect::<Vec<_>>());

    let blocks = t.blocks().unwrap();
    let [block] = blocks.as_slice() else { panic!() };
    assert_eq!(block.aabb, spec.aabb);
    let tile = &spec.tiles[0];
    assert_eq!(block.nodes.len(), tile.cells.len());
    let runs = t.runs().unwrap();
    let (lo, hi) = (spec.aabb.min, spec.aabb.max);
    for (i, cell) in tile.cells.iter().enumerate() {
        let node = &block.nodes[i];
        let quantum = |k: usize| (hi[k] - lo[k]) / 65535.0 * 1.01 + 1e-3;
        let bx = block.node_box(i);
        for k in 0..3 {
            assert!(bx.min[k] <= cell.min[k] + 1e-3 && cell.min[k] - bx.min[k] <= quantum(k));
            assert!(bx.max[k] >= cell.max[k] - 1e-3 && bx.max[k] - cell.max[k] <= quantum(k));
        }

        let faces = block.faces(node);
        assert_eq!(faces.len(), cell.faces.len(), "cell {i}");
        let mut gates = block.gate_faces(node).into_iter();
        for (got, want) in faces.iter().zip(&cell.faces) {
            if let Some(g) = want.gate {
                assert_eq!(*got, None, "cell {i}: a gate reads as a face");
                let (got, gate) = (gates.next().unwrap(), &spec.gates[g as usize]);
                assert_eq!((got.item, got.coarse, Some(got.neighbour)), (0, false, want.neighbour.map(|n| n.cell)));
                let doors: Vec<u32> = t.gate_list().unwrap()[got.doors].iter().map(|d| d.get()).collect();
                assert_eq!(doors, gate.doors);
                let points: Vec<[f32; 3]> = t.points().unwrap()[got.points].iter().map(|p| p.map(|v| v.get())).collect();
                assert_eq!(points, [gate.aabb.min, gate.aabb.max]);
                continue;
            }
            let got = got.unwrap();
            let a = usize::from(want.axis);
            assert_eq!((got.axis, got.side), (want.axis, want.side));
            assert_eq!(got.boundary, want.neighbour.is_none());
            assert_eq!(got.neighbour, want.neighbour.map_or(0, |n| n.cell));
            let world = |k: usize, q: u16| lo[k] + (hi[k] - lo[k]) * f32::from(q) / 65535.0;
            assert!((world(a, got.plane) - want.plane).abs() <= quantum(a));
            for j in 0..2 {
                let k = (a + 1 + j) % 3;
                assert!((world(k, got.rect[j].0) - want.rect[j].0).abs() <= quantum(k));
                assert!((world(k, got.rect[j].1) - want.rect[j].1).abs() <= quantum(k));
            }
        }

        let mut want = cell.targets.clone();
        want.sort_unstable();
        want.dedup();
        let got = runs
            .as_ref()
            .map_or(Vec::new(), |r| r.cell_targets(node).unwrap());
        assert_eq!(got, want, "cell {i} targets");
        assert_eq!(node.target_count as usize, want.len());
    }
}

#[test]
fn round_trip_synthetic() {
    let spec = room();
    let data = encode(&spec).unwrap();
    check_decodes(&spec, &data);
    let t = Tome::parse(&data).unwrap();

    // point location
    let loc = Locator::new(&t).unwrap();
    for (i, c) in spec.tiles[0].cells.iter().enumerate() {
        assert_eq!(
            loc.locate(center(c)).unwrap(),
            Location::Cell {
                tile: 0,
                cell: i as u32
            }
        );
    }
    assert_eq!(loc.locate([2000.0, 0.0, 0.0]).unwrap(), Location::Outside);
    // a point on a split goes to the high side
    assert_eq!(
        loc.locate([512.0, 10.0, 10.0]).unwrap(),
        Location::Cell { tile: 0, cell: 1 }
    );

    // the tree and the target lists come back exactly; positions come back quantised
    let back = TomeSpec::from_tome(&t).unwrap();
    assert_eq!(back.tiles[0].locator, spec.tiles[0].locator);
    assert_eq!(back.targets, spec.targets);
    assert_eq!(back.hints, spec.hints);
    assert_eq!(back.tiles[0].cells[0].targets, [0, 1, 2, 7]);
    assert_eq!(back.tiles[0].cells[2].targets, [0, 3, 4, 5, 6]);
}

#[test]
fn boundary_face_trees() {
    let spec = room();
    let data = encode(&spec).unwrap();
    let t = Tome::parse(&data).unwrap();
    let trees = t.face_trees().unwrap();
    assert_eq!(trees.len(), 6);
    // (face, point on the face, expected cell; None for closed)
    let expect: [(usize, [f32; 3], Option<u32>); 6] = [
        (0, [0.0, 500.0, 100.0], Some(0)),
        (1, [1024.0, 500.0, 100.0], Some(1)),
        (1, [1024.0, 500.0, 400.0], None),
        (2, [100.0, 0.0, 100.0], Some(0)),
        (3, [100.0, 1024.0, 100.0], None),
        (5, [700.0, 500.0, 512.0], Some(2)),
    ];
    for (face, p, want) in expect {
        let ft = &trees[face];
        assert_eq!((ft.axis(), ft.face), (FACE_ORDER[face].0, face));
        let got = match &ft.tree {
            Some(d) => {
                let prefix = d.shape.internal_prefix();
                let v = d.value_at(ft.region, p, &prefix);
                (v != d.sentinel()).then_some(v)
            }
            None => None,
        };
        assert_eq!(got, want, "face {face} at {p:?}");
    }
}

#[test]
fn face_trees_of_open_sides() {
    let mut spec = room();
    // all but the part of the side between 256 and 768 in Y and under 128 in Z is solid
    let f = spec.tiles[0].cells[0].faces.iter_mut().find(|f| f.axis == 0 && f.side == 0).unwrap();
    f.rect = [(256.0, 768.0), (0.0, 128.0)];
    let at = |spec: &TomeSpec, y: f32, z: f32| {
        let data = encode(spec).unwrap();
        let trees = Tome::parse(&data).unwrap().face_trees().unwrap();
        let d = trees[0].tree.as_ref().unwrap();
        let v = d.value_at(trees[0].region, [0.0, y, z], &d.shape.internal_prefix());
        (v != d.sentinel()).then_some(v)
    };
    assert_eq!([(500.0, 100.0), (100.0, 100.0), (500.0, 300.0)].map(|(y, z)| at(&spec, y, z)), [Some(0); 3]);
    spec.hints.open_sides = true;
    assert_eq!([(500.0, 100.0), (100.0, 100.0), (500.0, 300.0), (900.0, 100.0)].map(|(y, z)| at(&spec, y, z)), [Some(0), None, None, None]);
}

#[test]
fn rejects_bad_specs() {
    let mut s = room();
    s.tiles[0].cells[0].targets.push(99);
    assert!(encode(&s).is_err());
    let mut s = room();
    s.tiles[0].cells[0].faces[0].neighbour = Some(CellRef { tile: 0, cell: 9 });
    assert!(encode(&s).is_err());
    let mut s = room();
    s.tiles[0].cells[0].faces[0].neighbour = Some(CellRef { tile: 1, cell: 0 });
    assert!(encode(&s).is_err());
    let mut s = room();
    s.tiles[0].locator = KdTree::Leaf(Some(5));
    assert!(encode(&s).is_err());
    let mut s = room();
    s.tree = KdTree::Leaf(1);
    assert!(encode(&s).is_err());
    let mut s = room();
    s.aabb.max[1] = 0.0;
    assert!(encode(&s).is_err());
}

#[test]
fn no_targets_and_one_cell() {
    let spec = TomeSpec {
        aabb: AABB,
        tile_size: 512.0,
        settings: DEFAULT_SETTINGS.to_owned(),
        targets: Vec::new(),
        tree: KdTree::Leaf(0),
        tiles: vec![TileSpec {
            cells: vec![CellSpec {
                min: AABB.min,
                max: AABB.max,
                faces: Vec::new(),
                targets: Vec::new(),
            }],
            locator: KdTree::Leaf(Some(0)),
            block_scale: 16.0,
        }],
        coarse: Vec::new(),
        doors: Vec::new(),
        gates: Vec::new(),
        hints: Hints::default(),
    };
    let data = encode(&spec).unwrap();
    check_decodes(&spec, &data);
}

/// [`room`] with both ways out of cell 0 through gates: to cell 1 while door 0 is open, to cell 2 while both are.
fn gated_room() -> TomeSpec {
    let mut s = room();
    let gate = |doors: Vec<u32>, z: f32| Gate { doors, aabb: Aabb { min: [512.0, 0.0, z], max: [512.0, 1024.0, z + 256.0] } };
    s.doors = vec![0x05_CA26, 0x13_B85B];
    s.gates = vec![gate(vec![0], 0.0), gate(vec![0, 1], 256.0)];
    for (cell, face, gate) in [(0, 0, 0), (0, 1, 1), (1, 0, 0), (2, 0, 1)] {
        s.tiles[0].cells[cell].faces[face].gate = Some(gate);
    }
    s
}

#[test]
fn gates_round_trip() {
    let spec = gated_room();
    let data = encode(&spec).unwrap();
    check_decodes(&spec, &data);
    let t = Tome::parse(&data).unwrap();
    assert_eq!((t.word(0x68), t.word(0x74)), (2, 4));
    // an entry per door, then the pair
    assert_eq!(t.gate_list().unwrap().iter().map(|v| v.get()).collect::<Vec<_>>(), [0, 1, 0, 1]);
    let block = &t.blocks().unwrap()[0];
    assert_eq!(block.record(0), [1 << 27, 1 << 16, 1, 2]);
    assert_eq!(block.record(1), [1 << 27, 2 << 16, 2 << 12 | 2, 2 << 12 | 2]);
    // cells only a gate joins are clusters apart
    assert_eq!(block.nodes.iter().map(|n| n.c).collect::<Vec<_>>(), [0, 1, 1]);
    assert_eq!((t.word(0x7C), t.section(0x84)), (2, None));
    let back = TomeSpec::from_tome(&t).unwrap();
    assert_eq!((&back.doors, &back.gates), (&spec.doors, &spec.gates));
    assert_eq!(back.tiles[0].cells[0].faces[..2], spec.tiles[0].cells[0].faces[..2]);
}

#[test]
fn rejects_bad_gates() {
    let bad = |change: &dyn Fn(&mut TomeSpec)| {
        let mut s = gated_room();
        change(&mut s);
        assert!(encode(&s).is_err());
    };
    bad(&|s| s.tiles[0].cells[0].faces[0].gate = Some(2));
    bad(&|s| s.tiles[0].cells[0].faces[2].gate = Some(0));
    bad(&|s| s.gates[0].doors = vec![2]);
    bad(&|s| s.gates[0].doors.clear());
    bad(&|s| s.gates[0].aabb.min[1] = 2000.0);
    bad(&|s| s.doors[0] = 0x0105_CA26);
    // out of the tile
    let mut s = two_tiles();
    s.doors = vec![1];
    s.gates = vec![Gate { doors: vec![0], aabb: AABB }];
    assert!(encode(&s).is_ok());
    s.tiles[0].cells[0].faces[1].gate = Some(0);
    assert!(encode(&s).is_err());
}

fn samples() -> Option<PathBuf> {
    let dir = std::env::var_os("UVD_SAMPLES").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Projects/Scratch/previsibine-generator/data/uvd-samples/vanilla-fallout4/vis/fallout4.esm")
        })
    })?;
    dir.is_dir().then_some(dir)
}

#[test]
fn re_encode_quincy_pd() {
    let Some(dir) = samples() else { return };
    let orig = std::fs::read(dir.join("00149cd2.uvd")).unwrap();
    let ot = Tome::parse(&orig).unwrap();
    let spec = TomeSpec::from_tome(&ot).unwrap();
    let data = encode(&spec).unwrap();
    check_decodes(&spec, &data);
    let nt = Tome::parse(&data).unwrap();

    // byte-identical sections
    for slot in [0x30, 0x3C, 0x98, 0x9C, 0x88, 0x80, 0x44, 0x48, 0x50, 0xA4] {
        assert_eq!(ot.section(slot), nt.section(slot), "section {slot:#x}");
    }
    // header words: the same except offsets, sizes, CRC and the run count
    for w in (0..uvd::HEADER_LEN as u32).step_by(4) {
        let moved = [
            0x4, 0x8, 0x44, 0x48, 0x50, 0x54, 0x58, 0x5C, 0x80, 0xA0, 0xA4, 0xA8,
        ]
        .contains(&w);
        assert!(moved || ot.word(w) == nt.word(w), "header {w:#x}");
    }
    // 0x54: same k and upper bits; bits 5 to 9 are the run length width of the new packing
    let (o54, n54) = (ot.word(0x54), nt.word(0x54));
    assert_eq!((o54 & 15, o54 >> 10), (n54 & 15, n54 >> 10));
    let runs = nt.runs().unwrap().unwrap();
    assert_eq!(n54 >> 5 & 31, runs.width - runs.k);

    // block: node words other than the run range, face records, region A and region C
    let (ob, nb) = (&ot.blocks().unwrap()[0], &nt.blocks().unwrap()[0]);
    for (p, q) in ob.nodes.iter().zip(&nb.nodes) {
        assert_eq!(
            (p.first_record, p.record_count, p.target_count, p.bounds),
            (q.first_record, q.record_count, q.target_count, q.bounds)
        );
    }
    assert_eq!(ob.records, nb.records);
    assert_eq!(ob.region_a, nb.region_a);
    assert_eq!(ob.region_c, nb.region_c);
    assert_eq!(ob.header[0], nb.header[0]);
    assert!(nb.float_count() <= ob.float_count());
    // face trees 1 to 5 are byte-identical in codes and leaves; palettes may be shorter
    let (of, nf) = (ot.face_trees().unwrap(), nt.face_trees().unwrap());
    for f in 1..6 {
        let (p, q) = (of[f].tree.as_ref().unwrap(), nf[f].tree.as_ref().unwrap());
        let codes = |d: &uvd::FaceTreeData| {
            (0..d.shape.len())
                .map(|i| d.shape.code(i))
                .collect::<Vec<_>>()
        };
        assert_eq!((codes(p), &p.leaves), (codes(q), &q.leaves), "face {f}");
        assert_eq!(of[f].record.flags.get(), nf[f].record.flags.get());
    }

    // the decoded result is the original spec
    assert_eq!(TomeSpec::from_tome(&nt).unwrap(), spec);
}

#[test]
fn re_encode_corpus() {
    let Some(dir) = samples() else { return };
    let out = std::env::var_os("UVD_WRITE_DIR").map(PathBuf::from);
    let (mut done, mut skipped) = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let orig = std::fs::read(&path).unwrap();
        let Ok(spec) = Tome::parse(&orig).and_then(|t| TomeSpec::from_tome(&t)) else {
            skipped += 1;
            continue;
        };
        let data = encode(&spec).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        check_decodes(&spec, &data);
        let back = TomeSpec::from_tome(&Tome::parse(&data).unwrap()).unwrap();
        assert_eq!(back, spec, "{}", path.display());
        if let Some(o) = &out {
            std::fs::write(o.join(path.file_name().unwrap()), &data).unwrap();
        }
        done += 1;
    }
    eprintln!("re-encoded {done}, skipped {skipped}");
    assert!(done > 0);
}

/// Two tiles split in X at 512, one cell each, open to each other.
fn two_tiles() -> TomeSpec {
    let full = (0.0, 1024.0);
    let tile = |t: u32| {
        let (x0, x1) = (512.0 * t as f32, 512.0 * (t + 1) as f32);
        let other = CellRef { tile: 1 - t, cell: 0 };
        let mut faces = vec![face(0, 1 - t as u8, None, if t == 0 { 0.0 } else { 1024.0 }, [full, (0.0, 512.0)])];
        let mut across = face(0, t as u8 ^ 1, None, 512.0, [full, (0.0, 512.0)]);
        across.side = if t == 0 { 1 } else { 0 };
        across.neighbour = Some(other);
        faces[0].side = if t == 0 { 0 } else { 1 };
        faces.push(across);
        for (a, hi) in [(1u8, 1024.0), (2u8, 512.0)] {
            let rect = if a == 1 { [(0.0, 512.0), (x0, x1)] } else { [(x0, x1), full] };
            faces.push(face(a, 0, None, 0.0, rect));
            faces.push(face(a, 1, None, hi, rect));
        }
        TileSpec {
            cells: vec![CellSpec { min: [x0, 0.0, 0.0], max: [x1, 1024.0, 512.0], faces, targets: vec![t] }],
            locator: KdTree::Leaf(Some(0)),
            block_scale: 16.0 * (t + 1) as f32,
        }
    };
    TomeSpec {
        aabb: AABB,
        tile_size: 512.0,
        settings: DEFAULT_SETTINGS.to_owned(),
        targets: (0..2)
            .map(|i| Target {
                aabb: Aabb { min: [100.0 + 512.0 * i as f32, 10.0, 10.0], max: [200.0 + 512.0 * i as f32, 50.0, 50.0] },
                id: 0xFD00_0000 + i,
                cull_distance: None,
            })
            .collect(),
        tree: KdTree::Split { axis: 0, pos: 512.0, lo: Box::new(KdTree::Leaf(0)), hi: Box::new(KdTree::Leaf(1)) },
        tiles: vec![tile(0), tile(1)],
        coarse: Vec::new(),
        doors: Vec::new(),
        gates: Vec::new(),
        hints: Hints::default(),
    }
}

#[test]
fn round_trip_two_tiles() {
    let spec = two_tiles();
    let data = encode(&spec).unwrap();
    let t = Tome::parse(&data).unwrap();
    assert_eq!(t.stored_crc(), t.computed_crc());
    assert_eq!((t.items(), t.word(0x8C), t.word(0x90), t.word(0x2C)), (3, 2, 3, 96));
    let regions = t.tile_regions().unwrap();
    assert_eq!(regions[1], Aabb { min: [0.0, 0.0, 0.0], max: [512.0, 1024.0, 512.0] });
    assert_eq!(regions[2], Aabb { min: [512.0, 0.0, 0.0], max: [1024.0, 1024.0, 512.0] });

    let blocks = t.blocks().unwrap();
    assert_eq!(blocks.iter().map(|b| (b.index, b.aabb)).collect::<Vec<_>>(), [(1, regions[1]), (2, regions[2])]);
    for (k, b) in blocks.iter().enumerate() {
        assert_eq!(f32::from_bits(b.header[6]), 16.0 * (k + 1) as f32);
        // one cluster per tile, numbered across tiles
        assert_eq!(b.header[7] >> 16, 1);
        assert_eq!(b.nodes[0].c, k as u32);
        // the face across names the other tile's item and cell 0; the rest are on the tome boundary
        let words: Vec<[u32; 4]> = (0..b.record_count()).map(|i| b.record(i)).collect();
        let across: Vec<_> = words.iter().filter(|w| w[0] >> 28 & 1 == 0).collect();
        assert_eq!(across.len(), 1);
        assert_eq!((across[0][0] & 0x03FF_FFFF, across[0][1] >> 16), (2 - k as u32, 0));
    }
    assert_eq!(t.word(0x7C), 2);
    let sec = |slot: u32| t.sections().iter().find(|s| s.slot == slot).map(|s| s.range.clone()).unwrap();
    let w = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let (r80, r84) = (sec(0x80), sec(0x84));
    // each cluster has one portal record to the other cluster
    assert_eq!([w(r80.start), w(r80.start + 4), w(r80.start + 20), w(r80.start + 24)], [0, 1, 1, 1]);
    assert_eq!([w(r84.start) & 0x1FFF_FFFF, w(r84.start + 16) & 0x1FFF_FFFF], [1, 0]);
    // 0x88 prefix sums and 0x9C sizes: no block at the root
    let r88 = sec(0x88).start;
    assert_eq!([w(r88), w(r88 + 4), w(r88 + 8), w(r88 + 12)], [0, 0, 1, 2]);
    assert_eq!(f32::from_bits(w(sec(0x9C).start)), -1.0);
    // two tree levels; per item a marker bit then its path, left-aligned in 2 bits: 0b10, 0b11, 0b01
    assert_eq!((t.word(0x94), data[sec(0x98).start]), (2, 0x1E));

    let loc = Locator::new(&t).unwrap();
    assert_eq!(loc.locate([100.0, 500.0, 100.0]).unwrap(), Location::Cell { tile: 1, cell: 0 });
    assert_eq!(loc.locate([900.0, 500.0, 100.0]).unwrap(), Location::Cell { tile: 2, cell: 0 });

    // five tome faces per leaf; 0xA4 word 0 is (first record << 3 | count)
    let trees = t.face_trees().unwrap();
    assert_eq!(trees.len(), 10);
    assert!(trees.iter().all(|f| f.tree.is_some()));
    let a4 = sec(0xA4).start;
    assert_eq!([w(a4), w(a4 + 16)], [5, 5 << 3 | 5]);
    let runs = t.runs().unwrap().unwrap();
    assert_eq!(runs.cell_targets(&blocks[1].nodes[0]).unwrap(), [1]);
}

/// [`two_tiles`] with a block on the root of one cell per tile, or of one cell for both.
fn two_tiles_coarse(merged: bool) -> TomeSpec {
    let mut spec = two_tiles();
    let leaf = |t: u32| CellRef { tile: t, cell: 0 };
    let cells: Vec<CellSpec> = (0..2)
        .map(|t| {
            let mut c = spec.tiles[t].cells[0].clone();
            for f in &mut c.faces {
                f.neighbour = f.neighbour.map(|_| CellRef { tile: 2, cell: 1 - t as u16 });
            }
            c
        })
        .collect();
    spec.coarse = vec![if merged {
        let faces = cells.iter().flat_map(|c| c.faces.iter().filter(|f| f.neighbour.is_none()).copied()).collect();
        CoarseSpec {
            region: AABB,
            cells: vec![CellSpec { min: AABB.min, max: AABB.max, faces, targets: vec![0, 1] }],
            covers: vec![vec![leaf(0), leaf(1)]],
            block_scale: 64.0,
            near: 1.0,
        }
    } else {
        CoarseSpec { region: AABB, cells, covers: vec![vec![leaf(0)], vec![leaf(1)]], block_scale: 64.0, near: 1.0 }
    }];
    spec
}

#[test]
fn coarse_block_on_the_root() {
    let u32s = |b: &[u8]| -> Vec<u32> { b.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect() };
    for merged in [false, true] {
        let data = encode(&two_tiles_coarse(merged)).unwrap();
        let t = Tome::parse(&data).unwrap();
        assert_eq!(t.stored_crc(), t.computed_crc());
        let blocks = t.blocks().unwrap();
        assert_eq!(blocks.iter().map(|b| (b.index, b.flag)).collect::<Vec<_>>(), [(0, 0), (1, 1), (2, 1)]);
        let root = &blocks[0];
        assert_eq!((root.aabb, f32::from_bits(root.header[6]), root.header[7] >> 16), (AABB, 64.0, 0));
        assert_eq!(root.header[..5], [0; 5]);
        let prefix = u32s(&t.section(0x88).unwrap()[..16]);
        let words = u32s(t.section(0xA4).unwrap());
        if merged {
            // both clusters as one run of two from cluster 0
            assert_eq!((root.nodes.len(), root.nodes[0].c, root.nodes[0].d), (1, 0, 2));
            assert_eq!((t.word(0x64), t.word(0x54) >> 10), (1, 1 | 2 << 5));
            assert_eq!(t.section(0x60).unwrap()[0], 2 << 1);
            assert_eq!(prefix, [0, 1, 2, 3]);
            // every cell is in coarse cell 0, so the maps need no bits
            assert_eq!((&words[1..4], &words[5..8]), (&[0, 0, 1][..], &[0, 0, 1][..]));
        } else {
            assert_eq!(root.nodes.iter().map(|n| (n.c, n.d)).collect::<Vec<_>>(), [(0, 0), (1, 0)]);
            assert_eq!((t.word(0x64), t.section(0x60)), (0, None));
            assert_eq!(prefix, [0, 2, 3, 4]);
            // the face between the two coarse cells names the root with bit 26 set
            let across: Vec<[u32; 4]> = (0..root.record_count()).map(|i| root.record(i)).filter(|w| w[0] >> 28 & 1 == 0).collect();
            assert_eq!(across.iter().map(|w| (w[0] & 0x07FF_FFFF, w[1] >> 16)).collect::<Vec<_>>(), [(1 << 26, 1), (1 << 26, 0)]);
            // tile 1's cell is coarse cell 1: one bit, stored after its face trees
            assert_eq!(&words[1..4], &[0, 0, 1]);
            assert_eq!((words[6], words[7]), (1, 1));
            assert_eq!(data[words[5] as usize], 1);
        }
        assert_eq!(f32::from_le_bytes(t.section(0x9C).unwrap()[..4].try_into().unwrap()), 4f32.cbrt());
    }
    // walked from half as far
    let mut spec = two_tiles_coarse(true);
    spec.coarse[0].near = 0.5;
    let data = encode(&spec).unwrap();
    assert_eq!(f32::from_le_bytes(Tome::parse(&data).unwrap().section(0x9C).unwrap()[..4].try_into().unwrap()), 4f32.cbrt() * 0.5);
}


#[test]
fn relist_moves_only_the_lists() {
    let data = encode(&two_tiles_coarse(true)).unwrap();
    let t = Tome::parse(&data).unwrap();
    let lists = t.cell_lists().unwrap();
    assert_eq!(lists, [vec![vec![0, 1]], vec![vec![0]], vec![vec![1]]]);
    assert_eq!(t.relist(&lists).unwrap(), data);
    let mut spec = two_tiles_coarse(true);
    for c in spec.tiles.iter_mut().flat_map(|t| &mut t.cells).chain(spec.coarse.iter_mut().flat_map(|c| &mut c.cells)) {
        c.targets.clear();
    }
    let none = t.relist(&[vec![vec![]], vec![vec![]], vec![vec![]]]).unwrap();
    assert_eq!(none, encode(&spec).unwrap());
    assert_eq!(Tome::parse(&none).unwrap().relist(&lists).unwrap(), data);
    assert!(t.relist(&lists[..2]).is_err());
}

#[test]
fn retarget_changes_only_targets_and_lists() {
    let old = two_tiles_coarse(true);
    let data = encode(&old).unwrap();
    let t = Tome::parse(&data).unwrap();
    assert_eq!(t.retarget(&old.targets, &t.cell_lists().unwrap()).unwrap(), data);
    let mut new = two_tiles_coarse(true);
    let mut third = new.targets[0].clone();
    third.id = 0xFD00_0777;
    third.cull_distance = Some(4096.0);
    new.targets = vec![new.targets[1].clone(), third, new.targets[0].clone()];
    new.tiles[0].cells[0].targets = vec![1, 2];
    new.tiles[1].cells[0].targets = vec![0];
    new.coarse[0].cells[0].targets = vec![0, 1, 2];
    let lists = [vec![vec![0, 1, 2]], vec![vec![1, 2]], vec![vec![0]]];
    assert_eq!(t.retarget(&new.targets, &lists).unwrap(), encode(&new).unwrap());
    assert!(t.retarget(&new.targets[..2], &lists).is_err());
}
