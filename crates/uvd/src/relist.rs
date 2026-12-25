// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Other target lists for the cells of a tome, everything else of it kept byte for byte.

use std::io;

use crate::blocks::{NODE_SIZE, NODES_AT};
use crate::encode::{bit_length, pack_runs, put, target_sections};
use crate::{BitArray, HEADER_LEN, SECTION_ORDER, Target, Tome, assemble, invalid, read_u32};

impl Tome<'_> {
    /// The targets each cell lists, sorted, per block of [`Tome::blocks`].
    pub fn cell_lists(&self) -> io::Result<Vec<Vec<Vec<u32>>>> {
        let runs = self.runs()?;
        let of = |n| runs.as_ref().map_or(Ok(Vec::new()), |r| r.cell_targets(n));
        self.blocks()?.iter().map(|b| b.nodes.iter().map(of).collect()).collect()
    }

    /// This tome with `lists`, laid out as [`Tome::cell_lists`]. Section 0x58, its widths and count, the cells' places in
    /// it, and the file offsets past it are all that differ.
    pub fn relist(&self, lists: &[Vec<Vec<u32>>]) -> io::Result<Vec<u8>> {
        self.rewritten(None, lists)
    }

    /// This tome with `targets` in place of its own and `lists` of them, laid out as [`Tome::cell_lists`]: its tiles,
    /// cells, portals and locators stay byte for byte. Sections 0x44, 0x48 and 0x50 and the target count differ besides
    /// what [`Tome::relist`] changes.
    pub fn retarget(&self, targets: &[Target], lists: &[Vec<Vec<u32>>]) -> io::Result<Vec<u8>> {
        self.rewritten(Some(targets), lists)
    }

    fn rewritten(&self, targets: Option<&[Target]>, lists: &[Vec<Vec<u32>>]) -> io::Result<Vec<u8>> {
        let blocks = self.blocks()?;
        if blocks.len() != lists.len() || blocks.iter().zip(lists).any(|(b, l)| b.nodes.len() != l.len()) {
            return Err(invalid("lists do not match the cells"));
        }
        let count = targets.map_or(self.targets(), |t| t.len() as u32);
        if lists.iter().flatten().flatten().any(|&t| t >= count) {
            return Err(invalid("a list names no target"));
        }
        let all: Vec<&[u32]> = lists.iter().flatten().map(Vec::as_slice).collect();
        let (k, values, places) = pack_runs(&all);
        let most = values.iter().max().copied().unwrap_or(0);
        let mut header = self.data()[..HEADER_LEN].to_vec();
        put(&mut header, 0x54, k | bit_length(most).saturating_sub(k) << 5 | self.word(0x54) >> 10 << 10);
        put(&mut header, 0x5C, values.len() as u32);
        put(&mut header, 0x40, count);
        let own = targets.filter(|t| !t.is_empty()).map(target_sections);
        let runs = BitArray { width: bit_length(most), values }.encode();

        let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut at = HEADER_LEN;
        for slot in SECTION_ORDER {
            if slot == 0x58 {
                if !places.iter().all(|p| p.1 == 0) {
                    at += runs.len();
                    parts.push((slot, runs.clone()));
                }
                continue;
            }
            if let (Some(i), Some(own)) = ([0x44, 0x48, 0x50].iter().position(|&s| s == slot), &own) {
                at += own[i].len();
                parts.push((slot, own[i].clone()));
                continue;
            }
            let Some(sec) = self.sections().iter().find(|s| s.slot == slot) else { continue };
            if targets.is_some() && [0x44, 0x48, 0x50].contains(&slot) {
                continue;
            }
            let mut p = self.data()[sec.range.clone()].to_vec();
            let shift = |p: &mut [u8], off: usize, by: i64| -> io::Result<()> {
                let v = read_u32(p, off)?;
                if v != 0 {
                    put(p, off, (i64::from(v) + by) as u32);
                }
                Ok(())
            };
            let by = at as i64 - sec.range.start as i64;
            match slot {
                0xA0 => {
                    for i in 0..self.items() as usize {
                        shift(&mut p, 4 * i, by)?;
                    }
                    let mut next = places.iter();
                    for b in &blocks {
                        let node = b.file_offset - sec.range.start + NODES_AT;
                        for i in 0..b.nodes.len() {
                            let &(first, count) = next.next().expect("a place a cell");
                            put(&mut p, node + NODE_SIZE * i + 8, first);
                            put(&mut p, node + NODE_SIZE * i + 12, count);
                        }
                    }
                }
                // into 0xA8, which moves by as much
                0xA4 => (0..self.word(0x8C) as usize).try_for_each(|i| shift(&mut p, 16 * i + 4, by))?,
                0xA8 => {
                    for i in 0..self.word(0xAC) as usize {
                        for off in [4, 8, 16] {
                            shift(&mut p, 20 * i + off, by)?;
                        }
                    }
                }
                _ => {}
            }
            at += p.len();
            parts.push((slot, p));
        }
        let refs: Vec<(u32, &[u8])> = parts.iter().map(|(s, p)| (*s, p.as_slice())).collect();
        Ok(assemble(&header, &refs))
    }
}

/// The cells of the blocks above a leaf tile that its cells are under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Above {
    /// The leaf tile's block, as indexed in [`Tome::blocks`].
    pub block: usize,
    /// The blocks above it, nearest first.
    pub blocks: Vec<usize>,
    /// Per cell of the leaf tile, its cell in each of `blocks`.
    pub cells: Vec<Vec<u32>>,
}

impl Tome<'_> {
    /// Every leaf tile's blocks above, with its cells' places in them where section 0xA4 has them (the tiles on the
    /// tome's sides); `cells` is empty where it has not.
    pub fn above(&self) -> io::Result<Vec<Above>> {
        let (shape, _) = self.tile_tree().ok_or_else(|| invalid("tile tree missing"))?;
        let prefix = shape.internal_prefix();
        let mut parent = vec![usize::MAX; shape.len()];
        for i in (0..shape.len()).filter(|&i| shape.code(i) != crate::LEAF) {
            let child = 2 * prefix[i] as usize + 1;
            for c in [child, child + 1] {
                *parent.get_mut(c).ok_or_else(|| invalid("tile tree child past its end"))? = i;
            }
        }
        let blocks = self.blocks()?;
        let mut of = vec![None; shape.len()];
        for (k, b) in blocks.iter().enumerate() {
            *of.get_mut(b.index).ok_or_else(|| invalid("block index past the tile tree"))? = Some(k);
        }
        let a4 = self.section(0xA4).unwrap_or_default();
        let mut out = Vec::new();
        for (n, leaf) in (0..shape.len()).filter(|&i| shape.code(i) == crate::LEAF).enumerate() {
            let Some(block) = of[leaf] else { continue };
            let mut above = Vec::new();
            let mut a = parent[leaf];
            while a != usize::MAX {
                above.extend(of[a]);
                a = parent[a];
            }
            if above.is_empty() {
                continue;
            }
            let word = |k: usize| read_u32(a4, 16 * n + 4 * k).unwrap_or(0) as usize;
            let (y, z, w) = (word(1), word(2), word(3));
            let cells = if w == above.len() {
                (0..blocks[block].nodes.len())
                    .map(|i| {
                        (0..w)
                            .map(|j| {
                                let bit = z * (w * i + j);
                                (0..z).fold(0u32, |v, k| {
                                    let p = bit + k;
                                    v | u32::from(self.data().get(y + p / 8).copied().unwrap_or(0) >> (p % 8) & 1) << k
                                })
                            })
                            .collect()
                    })
                    .collect()
            } else {
                Vec::new()
            };
            out.push(Above { block, blocks: above, cells });
        }
        Ok(out)
    }
}
