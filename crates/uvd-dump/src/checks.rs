// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::stats::Stats;
use uvd::{Aabb, Block, FACE_ORDER, LEAF, LeafValue, Location, Locator, Tome, palette_split};

fn bit_length(v: u32) -> u32 {
    32 - v.leading_zeros()
}

/// Checks of section 0xA8 against the blocks; returns false on a structural failure.
pub fn faces(t: &Tome, blocks: &[Block], st: &mut Stats, file: &str) -> bool {
    let trees = match t.face_trees() {
        Ok(trees) => trees,
        Err(e) => {
            println!("  0xA8 ERROR {e}");
            return st.check("0xA8 decodes (record count = boundary faces)", false, file);
        }
    };
    st.check("0xA8 decodes (record count = boundary faces)", true, file);
    let mut ok = true;
    for ft in &trees {
        let Some(tree) = &ft.tree else {
            st.check("0xA8 record non-empty", false, file);
            continue;
        };
        st.check("0xA8 record non-empty", true, file);
        let s = tree.sentinel();
        let real: Vec<u32> = tree.leaves.iter().copied().filter(|&v| v != s).collect();
        if let Some(&max) = real.iter().max() {
            st.check(
                "0xA8 width = bit_length(max cell + 1)",
                tree.width == bit_length(max + 1),
                file,
            );
        }
        let shape = &tree.shape;
        st.check(
            "0xA8 palette 0.0 at leaf positions",
            (0..tree.palette.len().min(shape.len()))
                .all(|i| shape.code(i) != LEAF || tree.palette[i].get() == 0.0),
            file,
        );
        if !tree.palette.is_empty() {
            st.check(
                "0xA8 palette ends at an internal node",
                tree.palette.len() <= shape.len() && shape.code(tree.palette.len() - 1) != LEAF,
                file,
            );
        }
        let Some(block) = blocks.iter().find(|b| b.index == ft.tile) else {
            ok &= st.check("0xA8 tile has a block", false, file);
            continue;
        };
        let n = block.nodes.len() as u32;
        ok &= st.check(
            "0xA8 leaf values are cells or solid",
            tree.leaves.iter().all(|&v| v < n || v == s),
            file,
        );
        let rects = tree.leaf_regions(ft.region);
        let axes = ft.plane_axes();
        let mut all_inside = true;
        for (r, &v) in rects
            .iter()
            .zip(&tree.leaves)
            .filter(|&(_, &v)| v < n && v != s)
        {
            let cell = block.node_box(v as usize);
            let inside = r.inside(&cell, &axes, 1.0);
            all_inside &= inside;
            st.check(
                "0xA8 leaf rect inside its cell (in plane, 1 unit)",
                inside,
                file,
            );
        }
        st.check(
            "0xA8 record: every leaf rect inside its cell",
            all_inside,
            file,
        );
        let prefix = shape.internal_prefix();
        st.check(
            "0xA8 descend to each leaf centre finds that leaf",
            rects.iter().enumerate().all(|(ord, r)| {
                shape
                    .descend(ft.region, r.center(), &prefix, palette_split(tree.palette))
                    .1
                    == ord
            }),
            file,
        );
    }
    ok
}

/// Checks of the flag 1 block trees; returns false on a structural failure.
pub fn block_trees(blocks: &[Block], st: &mut Stats, file: &str) -> bool {
    let mut ok = true;
    for b in blocks {
        let tree = match b.tree() {
            Ok(Some(tree)) => tree,
            Ok(None) => continue,
            Err(e) => {
                println!("  block {} tree ERROR {e}", b.index);
                ok &= st.check("block tree decodes", false, file);
                continue;
            }
        };
        st.check("block tree decodes", true, file);
        let shape = &tree.shape;
        let n = b.nodes.len() as u32;
        let r = b.bsp.len() as u32;
        let (sup, sub) = tree.expected_directory();
        ok &= st.check(
            "block rank directory matches the codes",
            sup == tree.superblocks && sub == tree.subblocks,
            file,
        );
        ok &= st.check(
            "block region A = codes + rank directory, padded to 16",
            tree.layout_len == b.region_a.len(),
            file,
        );
        st.check(
            "block palette 0.0 at leaf positions",
            (0..tree.palette.len().min(shape.len()))
                .all(|i| !tree.is_leaf(i) || tree.palette[i].get() == 0.0),
            file,
        );
        if !tree.palette.is_empty() {
            st.check(
                "block palette ends at an internal node",
                tree.palette.len() <= shape.len() && !tree.is_leaf(tree.palette.len() - 1),
                file,
            );
        }
        let leaf_bytes = (tree.leaves.len() * tree.width as usize)
            .div_ceil(8)
            .next_multiple_of(16);
        let region_c_ok = if b.bsp.is_empty() {
            b.region_c.len() == leaf_bytes
        } else {
            b.header[10] == b.header[2] + leaf_bytes as u32
                && b.region_c
                    .get(leaf_bytes + 8 * b.bsp.len()..)
                    .is_some_and(|rest| rest.iter().all(|&x| x == 0))
        };
        ok &= st.check(
            "block region C = leaves padded to 16, then BSP nodes and zeros",
            region_c_ok,
            file,
        );
        let values: Vec<LeafValue> = tree.leaves.iter().map(|&v| tree.classify(v)).collect();
        ok &= st.check(
            "block leaf values are cells, solid or BSP roots in range",
            values.iter().all(|v| match *v {
                LeafValue::Cell(c) => c < n,
                LeafValue::Solid => true,
                LeafValue::Bsp(root) => root < r,
            }),
            file,
        );
        st.check(
            "block u32@B+0x18 >> 4 = 2 * tree nodes (code bits)",
            b.header[0] >> 4 == 2 * tree.shape.len() as u32,
            file,
        );
        st.check(
            "block width = max(bit_length(2n - 1), bit_length(BSP nodes) + 1)",
            tree.width
                == bit_length((2 * n).saturating_sub(1)).max(if r == 0 {
                    0
                } else {
                    bit_length(r) + 1
                }),
            file,
        );
        if !b.bsp.is_empty() {
            let planes = b.planes.len() as u32;
            let refs_ok = b.bsp.iter().all(|node| {
                let f = node.flags.get();
                let child = |v: u16, cell: bool| {
                    if cell {
                        u32::from(v) < n
                    } else {
                        u32::from(v) < r
                    }
                };
                u32::from(node.plane.get()) < planes
                    && f & 0x3FFF == 0
                    && child(node.left.get(), f & 0x4000 != 0)
                    && child(node.right.get(), f & 0x8000 != 0)
            });
            ok &= st.check("BSP references in range", refs_ok, file);
            if refs_ok {
                ok &= st.check("BSP is acyclic", bsp_acyclic(b), file);
            }
            st.check(
                "BSP plane normals have unit length",
                b.planes.iter().all(|p| {
                    let v = p.normal.map(|x| x.get());
                    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] - 1.0).abs() < 1e-3
                }),
                file,
            );
        }
        let regions = shape.leaf_regions(b.aabb, palette_split(tree.palette));
        let mut named = vec![false; n as usize];
        for ((_, region), v) in regions.iter().zip(&values) {
            match *v {
                LeafValue::Cell(c) if c < n => {
                    named[c as usize] = true;
                    let cell = b.node_box(c as usize);
                    st.check(
                        "block leaf box overlaps its cell box",
                        region.overlaps(&cell, &[0, 1, 2]),
                        file,
                    );
                    st.check(
                        "block leaf box inside its cell box (1 unit)",
                        region.inside(&cell, &[0, 1, 2], 1.0),
                        file,
                    );
                }
                LeafValue::Bsp(root) if root < r => mark_bsp(b, root, &mut named),
                _ => {}
            }
        }
        st.check(
            "block every cell named by a leaf or the BSP",
            named.iter().all(|&x| x),
            file,
        );
        let prefix = shape.internal_prefix();
        st.check(
            "block descend to each leaf centre finds that leaf",
            regions.iter().enumerate().all(|(ord, (_, reg))| {
                shape
                    .descend(b.aabb, reg.center(), &prefix, palette_split(tree.palette))
                    .1
                    == ord
            }),
            file,
        );
    }
    ok
}

fn bsp_acyclic(b: &Block) -> bool {
    // 0 unvisited, 1 on the stack, 2 done
    let mut state = vec![0u8; b.bsp.len()];
    for start in 0..b.bsp.len() {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, false)];
        while let Some((i, done)) = stack.pop() {
            if done {
                state[i] = 2;
                continue;
            }
            match state[i] {
                1 => return false,
                2 => continue,
                _ => {}
            }
            state[i] = 1;
            stack.push((i, true));
            let node = &b.bsp[i];
            let f = node.flags.get();
            for (v, cell) in [
                (node.left.get(), f & 0x4000 != 0),
                (node.right.get(), f & 0x8000 != 0),
            ] {
                if cell {
                    continue;
                }
                match state[v as usize] {
                    1 => return false,
                    0 => stack.push((v as usize, false)),
                    _ => {}
                }
            }
        }
    }
    true
}

fn mark_bsp(b: &Block, root: u32, named: &mut [bool]) {
    let mut seen = vec![false; b.bsp.len()];
    let mut stack = vec![root as usize];
    while let Some(i) = stack.pop() {
        let (Some(s), Some(node)) = (seen.get_mut(i), b.bsp.get(i)) else {
            continue;
        };
        if std::mem::replace(s, true) {
            continue;
        }
        let f = node.flags.get();
        for (v, cell) in [
            (node.left.get(), f & 0x4000 != 0),
            (node.right.get(), f & 0x8000 != 0),
        ] {
            if cell {
                if let Some(x) = named.get_mut(v as usize) {
                    *x = true;
                }
            } else {
                stack.push(v as usize);
            }
        }
    }
}

/// Checks of section 0x58 against the cells; returns false on a structural failure.
pub fn runs(t: &Tome, blocks: &[Block], st: &mut Stats, file: &str) -> bool {
    let runs = match t.runs() {
        Ok(Some(r)) => r,
        Ok(None) => return true,
        Err(e) => {
            println!("  0x58 runs ERROR {e}");
            return st.check(
                "0x58 decodes as runs inside the targets, length >= 1",
                false,
                file,
            );
        }
    };
    st.check(
        "0x58 decodes as runs inside the targets, length >= 1",
        true,
        file,
    );
    st.check(
        "0x58 only one width gives valid runs",
        runs.other_widths.is_empty(),
        file,
    );
    let max_len = runs.runs.iter().map(|r| r.len).max().unwrap_or(0);
    st.check(
        "0x58 width = k + bit_length(longest run)",
        runs.width == runs.k + bit_length(max_len),
        file,
    );
    st.check(
        "u32@0x54 bits 5-9 = 0x58 width - k, bit 4 clear",
        t.word(0x54) >> 4 & 63 == 2 * (runs.width - runs.k),
        file,
    );
    let mut covered = vec![false; runs.targets as usize];
    for r in &runs.runs {
        for x in r.targets(runs.targets) {
            covered[x as usize] = true;
        }
    }
    st.check(
        "0x58 runs cover every target",
        covered.iter().all(|&x| x),
        file,
    );
    let mut ok = true;
    let mut used = vec![false; runs.runs.len()];
    for b in blocks {
        for (i, node) in b.nodes.iter().enumerate() {
            let cell_runs = match runs.cell_runs(node) {
                Ok(r) => r,
                Err(e) => {
                    ok = false;
                    st.check("cell runs add up to its target count", false, file);
                    println!("  block {} node {i}: {e}", b.index);
                    continue;
                }
            };
            st.check("cell runs add up to its target count", true, file);
            let first = node.first_run as usize;
            for u in &mut used[first..first + cell_runs.len()] {
                *u = true;
            }
            st.check(
                "cell draws at least one target",
                node.target_count > 0,
                file,
            );
            if node.target_count > 0 {
                st.check(
                    "cell's runs are disjoint (target count = distinct targets)",
                    runs.cell_targets(node)
                        .is_ok_and(|t| t.len() == node.target_count as usize),
                    file,
                );
            }
        }
    }
    st.check("every run used by some cell", used.iter().all(|&x| x), file);
    ok
}

/// Whether each cell's 0x58 set holds every target whose box its box touches (1 unit).
pub fn touching(t: &Tome, blocks: &[Block], st: &mut Stats, file: &str) {
    let (Ok(Some(runs)), Ok(boxes)) = (t.runs(), t.target_boxes()) else {
        return;
    };
    let touch = |a: &Aabb, b: &Aabb| {
        (0..3).all(|k| a.min[k] <= b.max[k] + 1.0 && b.min[k] <= a.max[k] + 1.0)
    };
    for b in blocks {
        let near: Vec<u32> = (0..boxes.len() as u32)
            .filter(|&i| touch(&b.aabb, &boxes[i as usize]))
            .collect();
        for (i, node) in b.nodes.iter().enumerate() {
            let cell = b.node_box(i);
            let touched: Vec<u32> = near
                .iter()
                .copied()
                .filter(|&x| touch(&cell, &boxes[x as usize]))
                .collect();
            let Ok(seen) = runs.cell_targets(node) else {
                continue;
            };
            if !seen.is_empty() {
                let near_by = |pad: f32| {
                    seen.iter().all(|&x| {
                        let t = &boxes[x as usize];
                        (0..3)
                            .all(|k| cell.min[k] <= t.max[k] + pad && t.min[k] <= cell.max[k] + pad)
                    })
                };
                st.check(
                    "INFO cell's targets all touch its box (1 unit)",
                    near_by(1.0),
                    file,
                );
                for (name, pad) in [
                    ("INFO cell's targets all within 16 units of its box", 16.0),
                    ("INFO cell's targets all within 32 units of its box", 32.0),
                    ("INFO cell's targets all within 64 units of its box", 64.0),
                ] {
                    st.check(name, near_by(pad), file);
                }
            }
            if touched.is_empty() {
                continue;
            }
            st.check(
                "INFO cell touching targets sees all of them",
                touched.iter().all(|x| seen.binary_search(x).is_ok()),
                file,
            );
            st.check(
                "INFO cell touching targets has a non-empty set",
                !seen.is_empty(),
                file,
            );
        }
    }
}

/// Checks of point location against the trees it walks, and of 0xA8 against point location.
pub fn locate(t: &Tome, blocks: &[Block], st: &mut Stats, file: &str) -> bool {
    let loc = match Locator::new(t) {
        Ok(l) => l,
        Err(e) => {
            println!("  locator ERROR {e}");
            return st.check("locator builds", false, file);
        }
    };
    st.check("locator builds", true, file);
    if let (Some(regions), Some((shape, _))) = (t.tile_regions(), t.tile_tree()) {
        st.check(
            "locate: each leaf tile's centre is in that tile",
            regions
                .iter()
                .enumerate()
                .filter(|&(i, _)| shape.code(i) == LEAF)
                .all(|(i, r)| loc.tile(r.center()).is_some_and(|(j, _)| j == i)),
            file,
        );
    }
    let mut ok = true;
    for b in blocks {
        let Ok(Some(tree)) = b.tree() else {
            continue;
        };
        let regions = tree.shape.leaf_regions(b.aabb, palette_split(tree.palette));
        let mut all = true;
        for ((_, r), &v) in regions.iter().zip(&tree.leaves) {
            let got = match loc.locate(r.center()) {
                Ok(g) => g,
                Err(e) => {
                    println!("  block {} locate ERROR {e}", b.index);
                    ok = false;
                    all = false;
                    break;
                }
            };
            all &= match tree.classify(v) {
                LeafValue::Cell(c) => {
                    got == Location::Cell {
                        tile: b.index,
                        cell: c,
                    }
                }
                LeafValue::Solid => got == Location::Solid { tile: b.index },
                LeafValue::Bsp(_) => matches!(got, Location::Cell { tile, .. } if tile == b.index),
            };
        }
        st.check(
            "locate: each block leaf centre gives that leaf's value",
            all,
            file,
        );
    }
    let Ok(faces) = t.face_trees() else {
        return ok;
    };
    for ft in &faces {
        let Some(tree) = &ft.tree else {
            continue;
        };
        let axis = ft.axis();
        let inward = if FACE_ORDER[ft.face].1 { -0.25 } else { 0.25 };
        let n = blocks
            .iter()
            .find(|b| b.index == ft.tile)
            .map_or(0, |b| b.nodes.len() as u32);
        for (r, &v) in tree.leaf_regions(ft.region).iter().zip(&tree.leaves) {
            let mut p = r.center();
            p[axis] = if inward > 0.0 {
                ft.region.min[axis]
            } else {
                ft.region.max[axis]
            } + inward;
            let got = loc.locate(p);
            st.check("INFO 0xA8 locate inside succeeds", got.is_ok(), file);
            let Ok(got) = got else {
                continue;
            };
            if v == tree.sentinel() {
                st.check(
                    "INFO 0xA8 solid leaf: locate inside is solid",
                    matches!(got, Location::Solid { .. }),
                    file,
                );
            } else if v < n {
                let same = got
                    == Location::Cell {
                        tile: ft.tile,
                        cell: v,
                    };
                if matches!(loc.leaf_value(p), Some((_, LeafValue::Bsp(_)))) {
                    st.check(
                        "INFO 0xA8 cell leaf through a BSP: locate gives that cell",
                        same,
                        file,
                    );
                }
                st.check(
                    "INFO 0xA8 cell leaf: locate inside gives that cell",
                    same,
                    file,
                );
                if !same {
                    st.check(
                        "INFO 0xA8 cell leaf, locate differs: locate is solid",
                        matches!(got, Location::Solid { .. }),
                        file,
                    );
                }
            }
        }
    }
    ok
}
