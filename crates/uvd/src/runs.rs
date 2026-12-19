// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Section 0x58: runs of consecutive targets, `len * 2^k + start` with `k = u32@0x54 & 15`.

use crate::{BitArray, Node, Tome, invalid};
use std::io;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub start: u32,
    /// 0 means up to the last target.
    pub len: u32,
}

#[derive(Debug, Clone)]
pub struct Runs {
    pub k: u32,
    pub width: u32,
    pub runs: Vec<Run>,
    pub targets: u32,
    /// Other widths whose values also form valid runs.
    pub other_widths: Vec<u32>,
}

impl Run {
    pub fn targets(&self, total: u32) -> std::ops::Range<u32> {
        let end = if self.len == 0 {
            total
        } else {
            self.start + self.len
        };
        self.start..end.min(total)
    }
}

impl Runs {
    fn split(a: &BitArray, k: u32) -> Vec<Run> {
        let mask = (1u32 << k) - 1;
        a.values
            .iter()
            .map(|&v| Run {
                start: v & mask,
                len: v >> k,
            })
            .collect()
    }

    fn valid(runs: &[Run], targets: u32) -> bool {
        runs.iter()
            .all(|r| r.len >= 1 && r.start.checked_add(r.len).is_some_and(|e| e <= targets))
    }

    /// The runs a cell draws: from its first run until their lengths add up to its target count.
    pub fn cell_runs(&self, node: &Node) -> io::Result<&[Run]> {
        let first = node.first_run as usize;
        let mut sum = 0u64;
        if node.target_count == 0 {
            return Ok(&[]);
        }
        for (j, r) in self.runs.iter().enumerate().skip(first) {
            sum += u64::from(r.len);
            if sum == u64::from(node.target_count) {
                return Ok(&self.runs[first..=j]);
            }
            if sum > u64::from(node.target_count) {
                break;
            }
        }
        Err(invalid(format!(
            "runs from {first} do not add up to {} targets",
            node.target_count
        )))
    }

    /// The targets a cell draws, sorted.
    pub fn cell_targets(&self, node: &Node) -> io::Result<Vec<u32>> {
        let mut seen = vec![false; self.targets as usize];
        for r in self.cell_runs(node)? {
            for t in r.targets(self.targets) {
                seen[t as usize] = true;
            }
        }
        Ok((0..self.targets).filter(|&t| seen[t as usize]).collect())
    }
}

impl Tome<'_> {
    /// Section 0x58 as runs, or None if absent. Of the widths the section length allows, the
    /// narrowest whose values all form runs inside the targets is taken.
    pub fn runs(&self) -> io::Result<Option<Runs>> {
        let Some(sec) = self.section(0x58) else {
            return Ok(None);
        };
        let k = self.word(0x54) & 15;
        let targets = self.targets();
        let mut fits = BitArray::candidates(sec, self.word(0x5C) as usize)
            .into_iter()
            .map(|a| (a.width, Runs::split(&a, k)))
            .filter(|(_, r)| Runs::valid(r, targets));
        let (width, runs) = fits
            .next()
            .ok_or_else(|| invalid("0x58: no width gives valid runs"))?;
        Ok(Some(Runs {
            k,
            width,
            runs,
            targets,
            other_widths: fits.map(|(w, _)| w).collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Run, Runs};
    use crate::Node;

    fn node(first_run: u32, target_count: u32) -> Node {
        Node {
            first_record: 0,
            record_count: 0,
            first_run,
            target_count,
            c: 0,
            d: 0,
            bounds: [0; 6],
        }
    }

    #[test]
    fn runs_add_up_to_target_count() {
        let r = Runs {
            k: 3,
            width: 5,
            runs: vec![Run { start: 0, len: 2 }, Run { start: 4, len: 1 }],
            targets: 5,
            other_widths: Vec::new(),
        };
        assert_eq!(r.cell_targets(&node(0, 3)).unwrap(), [0, 1, 4]);
        assert_eq!(r.cell_targets(&node(0, 2)).unwrap(), [0, 1]);
        assert!(r.cell_targets(&node(0, 1)).is_err());
        assert!(r.cell_targets(&node(1, 2)).is_err());
        assert!(r.cell_targets(&node(9, 0)).unwrap().is_empty());
    }
}
