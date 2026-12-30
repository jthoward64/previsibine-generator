// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Point-location trees rewritten to take fewer bytes. A split at its region's midpoint is not stored, any other costs
//! a palette entry for every node before it in breadth-first order.

use crate::encode::{KdTree, LocatorTree, TomeSpec};
use crate::Aabb;
use rayon::prelude::*;

/// Most leaves a rewritten tree may have.
const MOST_LEAVES: usize = 1 << 14;
/// Levels from the root that may keep splits off the midpoint.
const LEVELS: u32 = 0;

/// How the splits of a tree lie.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Shape {
    /// Each at the middle of its region, with no two leaves of one name siblings.
    Halves,
    /// Each within its region, and so too.
    Plain,
    Any,
}

impl LocatorTree {
    /// The tree of fewest bytes found that names the same cell at every point of `region`; None if this one is.
    pub fn compact(&self, region: Aabb) -> Option<Self> {
        let shape = self.shape(region);
        if shape == Shape::Halves {
            return None;
        }
        let whole = (shape == Shape::Any).then(|| self.rewrite(region, u32::MAX, 0, usize::MAX, &mut 0).expect("no split is added"));
        let old = whole.as_ref().unwrap_or(self);
        let size = old.size(region);
        // of `n` leaves and so 2n - 1 nodes, a tree is no smaller with more
        let most = (size + 1) / (4 + old.width());
        (0..=LEVELS)
            .filter_map(|levels| self.rewrite(region, levels, 0, most, &mut 0))
            .map(|t| (t.size(region), t))
            .min_by_key(|(size, _)| *size)
            .filter(|(least, _)| *least < size)
            .map(|(_, t)| t)
            .or(whole)
    }

    /// Whether every split halves its region and no two leaves of one name are siblings: [`Self::compact`] has nothing for such a tree.
    pub fn is_compact(&self, r: Aabb) -> bool {
        self.shape(r) == Shape::Halves
    }

    fn shape(&self, r: Aabb) -> Shape {
        let KdTree::Split { axis, pos, lo, hi } = self else { return Shape::Halves };
        let a = usize::from(*axis);
        if !(r.min[a] < *pos && *pos < r.max[a]) || matches!((lo.as_ref(), hi.as_ref()), (KdTree::Leaf(x), KdTree::Leaf(y)) if x == y) {
            return Shape::Any;
        }
        let (mut l, mut h) = (r, r);
        l.max[a] = *pos;
        h.min[a] = *pos;
        let own = if (r.min[a] + r.max[a]) / 2.0 == *pos { Shape::Halves } else { Shape::Plain };
        match lo.shape(l) {
            Shape::Any => Shape::Any,
            low => own.max(low).max(hi.shape(h)),
        }
    }

    pub fn nodes(&self) -> usize {
        match self {
            KdTree::Leaf(_) => 1,
            KdTree::Split { lo, hi, .. } => 1 + lo.nodes() + hi.nodes(),
        }
    }

    /// The part of the tree in `r`: below `levels` split at midpoints alone, siblings that name one cell joined. None
    /// when that takes too many leaves, or more than `most`. `above` is how many splits of the new tree lead here.
    fn rewrite(&self, r: Aabb, levels: u32, above: usize, most: usize, leaves: &mut usize) -> Option<Self> {
        let (a, pos, lo, hi) = match self {
            KdTree::Leaf(v) => {
                *leaves += 1;
                // each split above may have one leaf yet to be joined
                return (levels > LEVELS || *leaves <= MOST_LEAVES && *leaves <= most.saturating_add(above)).then_some(KdTree::Leaf(*v));
            }
            KdTree::Split { axis, pos, lo, hi } => (usize::from(*axis), *pos, lo, hi),
        };
        if pos <= r.min[a] {
            return hi.rewrite(r, levels, above, most, leaves);
        }
        if pos >= r.max[a] {
            return lo.rewrite(r, levels, above, most, leaves);
        }
        let mid = (r.min[a] + r.max[a]) / 2.0;
        let (at, low, high) = if levels > 0 || mid == pos { (pos, lo.as_ref(), hi.as_ref()) } else { (mid, self, self) };
        if at <= r.min[a] || at >= r.max[a] {
            return None;
        }
        let (mut l, mut h) = (r, r);
        l.max[a] = at;
        h.min[a] = at;
        let next = if levels == u32::MAX { levels } else { levels.saturating_sub(1) };
        let (lo, hi) = (low.rewrite(l, next, above + 1, most, leaves)?, high.rewrite(h, next, above + 1, most, leaves)?);
        if matches!((&lo, &hi), (KdTree::Leaf(x), KdTree::Leaf(y)) if x == y) {
            *leaves -= 1;
            return Some(lo);
        }
        Some(KdTree::Split { axis: a as u8, pos: at, lo: Box::new(lo), hi: Box::new(hi) })
    }

    /// Bits of a leaf's name.
    fn width(&self) -> usize {
        fn last(n: &LocatorTree) -> u32 {
            match n {
                KdTree::Leaf(v) => v.unwrap_or(0),
                KdTree::Split { lo, hi, .. } => last(lo).max(last(hi)),
            }
        }
        (33 - last(self).leading_zeros()) as usize
    }

    /// Bits of the encoded tree, but for the rank directory's.
    fn size(&self, region: Aabb) -> usize {
        let mut level = vec![(self, region)];
        let (mut nodes, mut leaves, mut palette, mut most) = (0, 0, 0, 0);
        while !level.is_empty() {
            let mut next = Vec::new();
            for (n, r) in level {
                nodes += 1;
                match n {
                    KdTree::Leaf(v) => {
                        leaves += 1;
                        most = most.max(v.unwrap_or(0));
                    }
                    KdTree::Split { axis, pos, lo, hi } => {
                        let a = usize::from(*axis);
                        if (r.min[a] + r.max[a]) / 2.0 != *pos {
                            palette = nodes;
                        }
                        let (mut l, mut h) = (r, r);
                        l.max[a] = *pos;
                        h.min[a] = *pos;
                        next.extend([(lo.as_ref(), l), (hi.as_ref(), h)]);
                    }
                }
            }
            level = next;
        }
        32 * palette + 2 * nodes + leaves * (33 - most.leading_zeros()) as usize
    }
}

impl TomeSpec {
    /// [`LocatorTree::compact`] on every tile.
    pub fn compact_locators(&mut self) {
        fn regions(n: &KdTree<u32>, r: Aabb, out: &mut [Aabb]) {
            match n {
                KdTree::Leaf(t) => out[*t as usize] = r,
                KdTree::Split { axis, pos, lo, hi } => {
                    let a = usize::from(*axis);
                    let (mut l, mut h) = (r, r);
                    l.max[a] = *pos;
                    h.min[a] = *pos;
                    regions(lo, l, out);
                    regions(hi, h, out);
                }
            }
        }
        let mut of = vec![self.aabb; self.tiles.len()];
        regions(&self.tree, self.aabb, &mut of);
        self.tiles.par_iter_mut().zip(of).for_each(|(t, r)| {
            if let Some(c) = t.locator.compact(r) {
                t.locator = c;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(mut n: &LocatorTree, p: [f32; 3]) -> Option<u32> {
        loop {
            match n {
                KdTree::Leaf(v) => return *v,
                KdTree::Split { axis, pos, lo, hi } => n = if p[usize::from(*axis)] < *pos { lo } else { hi },
            }
        }
    }

    fn split(axis: u8, pos: f32, lo: LocatorTree, hi: LocatorTree) -> LocatorTree {
        KdTree::Split { axis, pos, lo: Box::new(lo), hi: Box::new(hi) }
    }

    #[test]
    fn a_compact_tree_names_the_same_cells() {
        let leaf = |v| KdTree::Leaf(Some(v));
        let region = Aabb { min: [0.0; 3], max: [8.0; 3] };
        let deep = split(1, 2.0, leaf(3), split(2, 7.0, split(0, 1.0, leaf(0), leaf(1)), KdTree::Leaf(None)));
        let tree = split(0, 3.0, split(1, 4.0, deep.clone(), deep), split(2, 4.0, leaf(2), leaf(2)));
        let compact = tree.compact(region).expect("a split off the middle");
        assert!(compact.size(region) < tree.size(region));
        assert!(compact.is_compact(region) && !tree.is_compact(region));
        assert_eq!(compact.compact(region), None);
        for v in 0..512 {
            let p = [v % 8, v / 8 % 8, v / 64].map(|c| c as f32);
            assert_eq!(at(&tree, p), at(&compact, p), "at {p:?}");
        }
    }

    #[test]
    fn a_tree_given_up_early_is_one_that_would_not_be_smaller() {
        fn random(r: Aabb, depth: u32, next: &mut impl FnMut(u32) -> u32) -> LocatorTree {
            let a = next(3) as usize;
            let side = (r.max[a] - r.min[a]) as u32;
            if depth == 0 || side < 2 || next(6) == 0 {
                return KdTree::Leaf(Some(next(5)).filter(|&v| v > 0));
            }
            let pos = r.min[a] + if next(3) == 0 { 1 + next(side - 1) } else { side / 2 } as f32;
            let (mut l, mut h) = (r, r);
            l.max[a] = pos;
            h.min[a] = pos;
            split(a as u8, pos, random(l, depth - 1, next), random(h, depth - 1, next))
        }
        let mut state = 1u64;
        let mut next = |n: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32 % n
        };
        let region = Aabb { min: [0.0; 3], max: [32.0; 3] };
        let (mut kept, mut made) = (0, 0);
        for round in 0..3000 {
            let tree = random(region, round % 10, &mut next);
            let whole = tree.rewrite(region, u32::MAX, 0, usize::MAX, &mut 0).unwrap();
            let want = tree.rewrite(region, 0, 0, usize::MAX, &mut 0).filter(|t| t.size(region) < whole.size(region));
            *if want.is_some() { &mut made } else { &mut kept } += 1;
            assert_eq!(tree.compact(region).unwrap_or(tree), want.unwrap_or(whole), "round {round}");
        }
        assert!(kept > 100 && made > 100, "{kept} {made}");
    }

    #[test]
    fn a_split_no_midpoint_reaches_is_kept() {
        let region = Aabb { min: [0.0; 3], max: [8.0; 3] };
        let tree = split(0, 0.1, KdTree::Leaf(Some(0)), KdTree::Leaf(Some(1)));
        assert_eq!(tree.compact(region), None);
        assert!(!tree.is_compact(region));
    }
}
