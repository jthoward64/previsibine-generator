// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use uvd::{Face, Tome};

/// Largest value of a measure and the file holding it.
#[derive(Default)]
struct Max {
    value: u64,
    file: String,
}

#[derive(Default)]
pub struct Lint {
    max: BTreeMap<&'static str, Max>,
    /// Violation counts, and how many tomes had any.
    found: BTreeMap<&'static str, (u64, u64)>,
}

impl Lint {
    fn max(&mut self, key: &'static str, v: u64, file: &str) {
        let m = self.max.entry(key).or_default();
        if v > m.value || m.file.is_empty() {
            *m = Max { value: v, file: file.to_owned() };
        }
    }

    /// Checks one tome, printing its line when `each`.
    pub fn tome(&mut self, path: &str, each: bool) -> std::io::Result<()> {
        let data = std::fs::read(path)?;
        let t = Tome::parse(&data)?;
        let mut v: BTreeMap<&'static str, u64> = BTreeMap::new();
        let mut add = |k: &'static str| *v.entry(k).or_default() += 1;
        let blocks = t.blocks()?;
        let mut nodes_max = 0;
        let mut faces_max = 0;
        let mut targets_max = 0;
        let mut records_max = 0;
        // the face model holds for flag 1 blocks of one-tile tomes only
        for b in blocks.iter().filter(|b| b.flag == 1 && blocks.len() == 1) {
            nodes_max = nodes_max.max(b.nodes.len());
            records_max = records_max.max(b.record_count());
            let faces: Vec<Vec<Face>> = b
                .nodes
                .iter()
                .map(|n| {
                    let fs = b.faces(n);
                    if fs.iter().any(Option::is_none) {
                        add("non_face_record");
                    }
                    fs.into_iter().flatten().collect()
                })
                .collect();
            for (i, (n, fs)) in b.nodes.iter().zip(&faces).enumerate() {
                faces_max = faces_max.max(fs.len());
                targets_max = targets_max.max(n.target_count as usize);
                let bx = n.xyz();
                for (lo, hi) in bx {
                    if lo >= hi {
                        add("empty_cell_box");
                    }
                }
                for f in fs {
                    let a = f.axis as usize;
                    let (a1, a2) = ((a + 1) % 3, (a + 2) % 3);
                    let side = if f.side == 1 { bx[a].1 } else { bx[a].0 };
                    if f.plane.abs_diff(side) > 1 {
                        add("plane_off_side");
                    }
                    if f.rect[0].0 < bx[a1].0 || f.rect[0].1 > bx[a1].1 || f.rect[1].0 < bx[a2].0 || f.rect[1].1 > bx[a2].1 {
                        add("rect_outside_cell");
                    }
                    if f.rect[0].0 >= f.rect[0].1 || f.rect[1].0 >= f.rect[1].1 {
                        add("degenerate_rect");
                    }
                    if f.boundary {
                        if f.plane != 0 && f.plane != u16::MAX {
                            add("boundary_inside_block");
                        }
                        continue;
                    }
                    let nb = usize::from(f.neighbour);
                    if nb == i {
                        add("self_neighbour");
                    } else if nb >= b.nodes.len() {
                        add("neighbour_out_of_range");
                    } else if !faces[nb].iter().any(|g| {
                        g.axis == f.axis && g.side != f.side && !g.boundary && usize::from(g.neighbour) == i && g.plane == f.plane
                    }) {
                        add("no_reciprocal");
                    }
                }
            }
        }
        self.max("blocks", blocks.len() as u64, path);
        self.max("nodes_per_block", nodes_max as u64, path);
        self.max("records_per_block", records_max as u64, path);
        self.max("faces_per_cell", faces_max as u64, path);
        self.max("targets_per_cell", targets_max as u64, path);
        self.max("targets", u64::from(t.targets()), path);
        self.max("bytes", data.len() as u64, path);
        for (k, n) in &v {
            let e = self.found.entry(k).or_default();
            e.0 += n;
            e.1 += 1;
        }
        if each {
            println!(
                "{path}\tblocks {}\tnodes {nodes_max}\trecords {records_max}\tfaces/cell {faces_max}\ttargets/cell {targets_max}\t{v:?}",
                blocks.len()
            );
        }
        Ok(())
    }

    pub fn report(&self) {
        for (k, m) in &self.max {
            println!("max {k:<18} {:>8}  {}", m.value, m.file);
        }
        for (k, (n, tomes)) in &self.found {
            println!("found {k:<22} {n:>8} in {tomes} tomes");
        }
    }
}
