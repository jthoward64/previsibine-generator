// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::stats::Stats;
use uvd::{Block, FACE_ORDER, LEAF, Tome, palette_split};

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
        for (r, &v) in rects.iter().zip(&tree.leaves).filter(|&(_, &v)| v < n) {
            let cell = block.node_box(v as usize);
            let inside = r.inside(&cell, &axes, 1.0);
            all_inside &= inside;
            st.check(
                "0xA8 leaf rect inside its cell (in plane, 1 unit)",
                inside,
                file,
            );
            if !inside {
                st.check(
                    "0xA8 outside leaf overlaps its cell in plane",
                    r.overlaps(&cell, &axes),
                    file,
                );
                let area = (r.max[axes[0]] - r.min[axes[0]]) * (r.max[axes[1]] - r.min[axes[1]]);
                st.check(
                    "0xA8 outside leaf is small (area <= 64 x 64)",
                    area <= 4096.0,
                    file,
                );
                let side = if FACE_ORDER[ft.face].1 {
                    cell.max[ft.axis()]
                } else {
                    cell.min[ft.axis()]
                };
                let face_at = if FACE_ORDER[ft.face].1 {
                    ft.region.max[ft.axis()]
                } else {
                    ft.region.min[ft.axis()]
                };
                st.check(
                    "0xA8 outside leaf's cell touches the face",
                    (side - face_at).abs() <= 1.0,
                    file,
                );
            }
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
