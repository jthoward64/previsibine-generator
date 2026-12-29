// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The order of a tome's targets. Cells hold their lists as runs of consecutive ones, so targets that share cells go
//! side by side.

use rayon::prelude::*;
use rustc_hash::FxHashSet;

use crate::TomeSpec;

/// `n` targets, each beside those it shares the most of `lists` with.
fn order(n: usize, lists: &[&[u32]]) -> Vec<u32> {
    let mut of: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (i, l) in lists.iter().enumerate() {
        l.iter().for_each(|&t| of[t as usize].push(i as u32));
    }
    let mut pairs: Vec<(u32, u32, u32)> = (0..n)
        .into_par_iter()
        .map_init(
            || vec![0u32; n],
            |shared, t| {
                let mut met = Vec::new();
                for &u in of[t].iter().flat_map(|&l| lists[l as usize]).filter(|&&u| u as usize > t) {
                    if shared[u as usize] == 0 {
                        met.push(u);
                    }
                    shared[u as usize] += 1;
                }
                met.into_iter().map(|u| (std::mem::take(&mut shared[u as usize]), t as u32, u)).collect::<Vec<_>>()
            },
        )
        .flatten_iter()
        .collect();
    pairs.par_sort_unstable_by_key(|&(shared, t, u)| (std::cmp::Reverse(shared), t, u));

    // chains grow by the pairs that share most, as long as both are ends of different ones
    let mut beside = vec![[u32::MAX; 2]; n];
    let mut other: Vec<u32> = (0..n as u32).collect();
    for (_, t, u) in pairs {
        let (a, b) = (t as usize, u as usize);
        if beside[a][1] != u32::MAX || beside[b][1] != u32::MAX || other[a] == u {
            continue;
        }
        for (x, y) in [(a, u), (b, t)] {
            let free = usize::from(beside[x][0] != u32::MAX);
            beside[x][free] = y;
        }
        let (p, q) = (other[a], other[b]);
        other[p as usize] = q;
        other[q as usize] = p;
    }
    let mut out = Vec::with_capacity(n);
    let mut done = vec![false; n];
    for t in 0..n {
        if done[t] || beside[t][1] != u32::MAX {
            continue;
        }
        let (mut at, mut from) = (t as u32, u32::MAX);
        while at != u32::MAX {
            done[at as usize] = true;
            out.push(at);
            let [x, y] = beside[at as usize];
            (at, from) = (if x == from { y } else { x }, at);
        }
    }
    out
}

impl TomeSpec {
    /// Puts the targets in an order that lets the cells' lists be written in few runs. The game takes them in any.
    pub fn order_targets(&mut self) {
        let blocks = || self.tiles.iter().map(|t| &t.cells).chain(self.coarse.iter().map(|c| &c.cells));
        let mut lists: Vec<&[u32]> = blocks().flatten().map(|c| c.targets.as_slice()).collect::<FxHashSet<_>>().into_iter().collect();
        lists.par_sort_unstable();
        let order = order(self.targets.len(), &lists);
        let mut to = vec![0; order.len()];
        for (i, &t) in order.iter().enumerate() {
            to[t as usize] = i as u32;
        }
        self.targets = order.iter().map(|&t| self.targets[t as usize].clone()).collect();
        for c in self.tiles.iter_mut().map(|t| &mut t.cells).chain(self.coarse.iter_mut().map(|c| &mut c.cells)).flatten() {
            c.targets.iter_mut().for_each(|t| *t = to[*t as usize]);
            c.targets.sort_unstable();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs of consecutive numbers the lists take under `order`.
    fn runs(order: &[u32], lists: &[&[u32]]) -> usize {
        let near = |l: &&[u32]| order.windows(2).filter(|w| l.contains(&w[0]) && l.contains(&w[1])).count();
        lists.iter().map(|l| l.len() - near(l)).sum()
    }

    #[test]
    fn targets_of_the_same_cells_stand_together() {
        let lists: [&[u32]; 3] = [&[0, 2, 4], &[1, 3, 5], &[4, 1]];
        let got = order(7, &lists);
        assert_eq!(runs(&got, &lists), 3, "{got:?}");
        let mut all = got;
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn every_target_keeps_its_place_once() {
        let lists: Vec<Vec<u32>> = (0..40u32).map(|i| (0..50).filter(|t| (t * 7 + i * i) % 11 < 4).collect()).collect();
        let lists: Vec<&[u32]> = lists.iter().map(Vec::as_slice).collect();
        let mut got = order(60, &lists);
        assert!(runs(&got, &lists) < runs(&(0..60).collect::<Vec<_>>(), &lists));
        got.sort_unstable();
        assert_eq!(got, (0..60).collect::<Vec<_>>());
        assert_eq!(order(3, &[]), [0, 1, 2]);
    }
}
