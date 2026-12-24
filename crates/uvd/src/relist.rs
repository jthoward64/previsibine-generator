// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Other target lists for the cells of a tome, everything else of it kept byte for byte.

use std::io;

use crate::blocks::{NODE_SIZE, NODES_AT};
use crate::encode::{bit_length, pack_runs, put};
use crate::{BitArray, HEADER_LEN, SECTION_ORDER, Tome, assemble, invalid, read_u32};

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
        let blocks = self.blocks()?;
        if blocks.len() != lists.len() || blocks.iter().zip(lists).any(|(b, l)| b.nodes.len() != l.len()) {
            return Err(invalid("lists do not match the cells"));
        }
        if lists.iter().flatten().flatten().any(|&t| t >= self.targets()) {
            return Err(invalid("a list names no target"));
        }
        let all: Vec<&[u32]> = lists.iter().flatten().map(Vec::as_slice).collect();
        let (k, values, places) = pack_runs(&all);
        let most = values.iter().max().copied().unwrap_or(0);
        let mut header = self.data()[..HEADER_LEN].to_vec();
        put(&mut header, 0x54, k | bit_length(most).saturating_sub(k) << 5 | self.word(0x54) >> 10 << 10);
        put(&mut header, 0x5C, values.len() as u32);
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
            let Some(sec) = self.sections().iter().find(|s| s.slot == slot) else { continue };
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
