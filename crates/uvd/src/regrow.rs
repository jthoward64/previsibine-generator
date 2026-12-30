// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Point-location trees of midpoint splits with the fewest nodes. A box can be halved along any axis, and a tree that
//! always takes the longest cuts a wall into cubes.

use crate::Aabb;
use crate::encode::{KdTree, LocatorTree};

/// Side of a tree's region in whole numbers: room for 31 halvings, more than a tile has voxels for.
const SIDE: u32 = 1 << 31;
/// Most boxes looked at together, few enough for a count of leaves to fit past the names. A part of a tree with more keeps
/// its first split.
const BOXES: usize = 1 << 16;
/// A box in solid space, and one past it a box of several names, to which its leaves are added. Lower is the cell's index.
const SOLID: u16 = 1 << 14;
const MIXED: u16 = SOLID + 1;

type Span = [u32; 2];
type Region = [Span; 3];

fn halves(b: &Region, k: usize) -> [Region; 2] {
    let m = b[k][0] + (b[k][1] - b[k][0]) / 2;
    let (mut l, mut h) = (*b, *b);
    l[k][1] = m;
    h[k][0] = m;
    [l, h]
}

fn sides(r: Aabb, k: usize, pos: f32) -> [Aabb; 2] {
    let (mut l, mut h) = (r, r);
    l.max[k] = pos;
    h.min[k] = pos;
    [l, h]
}

/// Whether two nodes that meet across `k`, the first on the low side, name unlike cells anywhere on the rectangle `r`.
fn differ(x: (&LocatorTree, Region), y: (&LocatorTree, Region), k: usize, r: Region) -> bool {
    let (split, first) = match (x.0, y.0) {
        (KdTree::Leaf(p), KdTree::Leaf(q)) => return p != q,
        (KdTree::Split { .. }, _) => (x, true),
        _ => (y, false),
    };
    let KdTree::Split { axis, lo, hi, .. } = split.0 else { unreachable!("two leaves are met above") };
    let a = usize::from(*axis);
    let [l, h] = halves(&split.1, a);
    let go = |part, r| if first { differ(part, y, k, r) } else { differ(x, part, k, r) };
    if a == k {
        return go(if first { (hi, h) } else { (lo, l) }, r);
    }
    [(lo.as_ref(), l), (hi.as_ref(), h)].into_iter().any(|(n, b)| {
        let mut r = r;
        r[a] = [r[a][0].max(b[a][0]), r[a][1].min(b[a][1])];
        r[a][0] < r[a][1] && go((n, b), r)
    })
}

/// The spans of an axis that halving leads to while names change inside, each before its halves.
struct Axis {
    spans: Vec<Span>,
    /// The first half's place, the other's after it; 0 for a span that needs no halving.
    halves: Vec<usize>,
}

impl Axis {
    /// `at`: where names change, in order.
    fn new(whole: Span, at: &[u32]) -> Self {
        let (mut spans, mut halves) = (vec![whole], Vec::new());
        while let Some(&[lo, hi]) = spans.get(halves.len()) {
            let i = at.partition_point(|&v| v <= lo);
            if at.get(i).is_some_and(|&v| v < hi) {
                halves.push(spans.len());
                let m = lo + (hi - lo) / 2;
                spans.extend([[lo, m], [m, hi]]);
            } else {
                halves.push(0);
            }
        }
        Self { spans, halves }
    }

    /// How many spans [`Self::new`] has.
    fn count([lo, hi]: Span, at: &[u32]) -> usize {
        // every span is a power of two long and starts at a multiple of that: one is halved for the first change inside it
        let most = (hi - lo).trailing_zeros();
        let (mut n, mut last) = (1, None);
        for &v in at {
            let known = last.map_or(most, |l: u32| (31 - (l ^ v).leading_zeros()).max(l.trailing_zeros()).min(most));
            n += 2 * known.saturating_sub(v.trailing_zeros()) as usize;
            last = Some(v);
        }
        n
    }
}

/// The leaves of a box.
fn leaves(v: u16) -> u16 {
    if v < MIXED { 1 } else { v - MIXED }
}

/// Of a box, by those of its halves.
fn joined(l: u16, h: u16) -> u16 {
    if l == h && l < MIXED { l } else { MIXED.saturating_add(leaves(l) + leaves(h)) }
}

/// Every box of the spans of three axes: its one name, or [`MIXED`] and the fewest leaves it takes.
struct Table {
    axes: [Axis; 3],
    of: Vec<u16>,
}

impl Table {
    fn index(&self, i: [usize; 3]) -> usize {
        i[0] + self.axes[0].spans.len() * (i[1] + self.axes[1].spans.len() * i[2])
    }

    fn new(n: &LocatorTree, b: Region, axes: [Axis; 3]) -> Self {
        let [w, d, h] = [0, 1, 2].map(|k| axes[k].spans.len());
        let ends = [0, 1, 2].map(|k| {
            let a = &axes[k];
            let mut v: Vec<(u32, usize)> = (0..a.spans.len()).filter(|&i| a.halves[i] == 0).map(|i| (a.spans[i][0], i)).collect();
            v.sort_unstable();
            v
        });
        // more than any box takes until its halves are known
        let mut t = Self { axes, of: vec![u16::MAX; w * d * h] };
        t.name(n, b, &ends);
        for z in (0..h).rev() {
            for y in (0..d).rev() {
                t.row(y, z);
            }
        }
        t
    }

    /// The boxes of one span along Y and one along Z, those of their halves known.
    fn row(&mut self, y: usize, z: usize) {
        let [w, d] = [0, 1].map(|k| self.axes[k].spans.len());
        let row = self.index([0, y, z]);
        let (yh, zh) = (self.axes[1].halves[y], self.axes[2].halves[z]);
        // where the first half's row is, and how far on the other's
        let y_halves = (yh > 0).then(|| (self.index([0, yh, z]), w));
        let z_halves = (zh > 0).then(|| (self.index([0, y, zh]), w * d));
        for (at, step) in y_halves.into_iter().chain(z_halves) {
            let (of, under) = self.of.split_at_mut(at);
            for ((v, &l), &h) in of[row..row + w].iter_mut().zip(&under[..w]).zip(&under[step..step + w]) {
                *v = (*v).min(joined(l, h));
            }
        }
        let of = &mut self.of[row..row + w];
        for (x, &i) in self.axes[0].halves.iter().enumerate().rev().filter(|h| *h.1 > 0) {
            of[x] = of[x].min(joined(of[i], of[i + 1]));
        }
    }

    /// Writes the names of the boxes that no axis halves.
    fn name(&mut self, n: &LocatorTree, b: Region, ends: &[Vec<(u32, usize)>; 3]) {
        match n {
            KdTree::Leaf(v) => {
                let [x, y, z] = [0, 1, 2].map(|k| &ends[k][ends[k].partition_point(|e| e.0 < b[k][0])..ends[k].partition_point(|e| e.0 < b[k][1])]);
                for &(_, z) in z {
                    for &(_, y) in y {
                        let row = self.index([0, y, z]);
                        x.iter().for_each(|&(_, x)| self.of[row + x] = v.map_or(SOLID, |v| v as u16));
                    }
                }
            }
            KdTree::Split { axis, lo, hi, .. } => {
                let [l, h] = halves(&b, usize::from(*axis));
                self.name(lo, l, ends);
                self.name(hi, h, ends);
            }
        }
    }

    fn tree(&self, i: [usize; 3], r: Aabb) -> LocatorTree {
        let at = self.index(i);
        let v = self.of[at];
        if v < MIXED {
            return KdTree::Leaf((v != SOLID).then_some(u32::from(v)));
        }
        let half = |k: usize| {
            let j = self.axes[k].halves[i[k]];
            let (mut l, mut h) = (i, i);
            l[k] = j;
            h[k] = j + 1;
            [l, h]
        };
        let k = (0..3)
            .filter(|&k| self.axes[k].halves[i[k]] > 0)
            .find(|&k| {
                let [l, h] = half(k).map(|i| self.of[self.index(i)]);
                joined(l, h) == v
            })
            .expect("a split of the count");
        let [l, h] = half(k);
        let pos = (r.min[k] + r.max[k]) / 2.0;
        let [lo, hi] = sides(r, k, pos);
        KdTree::Split { axis: k as u8, pos, lo: Box::new(self.tree(l, lo)), hi: Box::new(self.tree(h, hi)) }
    }
}

/// Where along each axis names change in a part of a tree, in order.
type Changes = [Vec<u32>; 3];

/// A part of a tree with where its names change, or once those are too many the best tree for it.
enum Part<'a> {
    Small(&'a LocatorTree, Region, Aabb, Changes),
    Done(LocatorTree),
}

impl Part<'_> {
    fn tree(self) -> LocatorTree {
        match self {
            Part::Small(KdTree::Leaf(v), ..) => KdTree::Leaf(*v),
            Part::Small(n, b, r, at) => Table::new(n, b, std::array::from_fn(|k| Axis::new(b[k], &at[k]))).tree([0; 3], r),
            Part::Done(n) => n,
        }
    }
}

/// `n`, a tree of midpoint splits over `b`, which is `r` in whole numbers, with the best axis at each split.
fn order(n: &LocatorTree, b: Region, r: Aabb) -> Part<'_> {
    let KdTree::Split { axis, pos, lo, hi } = n else { return Part::Small(n, b, r, Changes::default()) };
    let k = usize::from(*axis);
    let ([l, h], [rl, rh]) = (halves(&b, k), sides(r, k, *pos));
    let (x, y) = (order(lo, l, rl), order(hi, h, rh));
    if let (Part::Small(_, _, _, p), Part::Small(_, _, _, q)) = (&x, &y) {
        let mut at: Changes = std::array::from_fn(|a| if a == k { [&p[a][..], &q[a]].concat() } else { merged(&p[a], &q[a]) });
        if differ((lo, l), (hi, h), k, b) {
            at[k].insert(p[k].len(), l[k][1]);
        }
        // no fewer spans than twice the changes less one
        let least = |a: usize| 2 * at[a].len() + 1;
        if least(0) * least(1) * least(2) <= BOXES && (0..3).map(|a| Axis::count(b[a], &at[a])).product::<usize>() <= BOXES {
            return Part::Small(n, b, r, at);
        }
    }
    Part::Done(KdTree::Split { axis: *axis, pos: *pos, lo: Box::new(x.tree()), hi: Box::new(y.tree()) })
}

/// Two ordered lists as one, without repeats.
fn merged(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    while i < a.len() || j < b.len() {
        let v = a.get(i).copied().unwrap_or(u32::MAX).min(b.get(j).copied().unwrap_or(u32::MAX));
        i += usize::from(a.get(i) == Some(&v));
        j += usize::from(b.get(j) == Some(&v));
        out.push(v);
    }
    out
}

impl LocatorTree {
    /// A tree with the fewest nodes found that names the same cell at every point of `region` as this one. Splits off the
    /// midpoint stay, and those above them.
    pub fn regrow(&self, region: Aabb) -> Self {
        let KdTree::Split { axis, pos, lo, hi } = self else { return self.clone() };
        if self.is_compact(region) {
            return order(self, [[0, SIDE]; 3], region).tree();
        }
        let [l, h] = sides(region, usize::from(*axis), *pos);
        KdTree::Split { axis: *axis, pos: *pos, lo: Box::new(lo.regrow(l)), hi: Box::new(hi.regrow(h)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Name = Option<u32>;

    fn at(mut n: &LocatorTree, p: [f32; 3]) -> Name {
        loop {
            match n {
                KdTree::Leaf(v) => return *v,
                KdTree::Split { axis, pos, lo, hi } => n = if p[usize::from(*axis)] < *pos { lo } else { hi },
            }
        }
    }

    /// The tree of `name` over the voxels of `r`, halved along the longest axis.
    fn grid(r: Aabb, name: &impl Fn([f32; 3]) -> Name) -> LocatorTree {
        let side = |k: usize| r.max[k] - r.min[k];
        let k = (0..3).max_by(|&a, &b| side(a).total_cmp(&side(b))).unwrap();
        if side(k) == 1.0 {
            return KdTree::Leaf(name(r.min));
        }
        let pos = (r.min[k] + r.max[k]) / 2.0;
        let [l, h] = sides(r, k, pos);
        match (grid(l, name), grid(h, name)) {
            (KdTree::Leaf(x), KdTree::Leaf(y)) if x == y => KdTree::Leaf(x),
            (lo, hi) => KdTree::Split { axis: k as u8, pos, lo: Box::new(lo), hi: Box::new(hi) },
        }
    }

    fn voxels(r: Aabb) -> impl Iterator<Item = [f32; 3]> {
        let n = [0, 1, 2].map(|k| (r.max[k] - r.min[k]) as usize);
        (0..n.iter().product()).map(move |i: usize| [i % n[0], i / n[0] % n[1], i / n[0] / n[1]]).map(move |v| std::array::from_fn(|k| r.min[k] + v[k] as f32))
    }

    /// Fewest nodes, by trying every order.
    fn fewest(r: Aabb, name: &impl Fn([f32; 3]) -> Name) -> usize {
        let first = name(r.min);
        if voxels(r).all(|v| name(v) == first) {
            return 1;
        }
        (0..3)
            .filter(|&k| r.max[k] - r.min[k] > 1.0)
            .map(|k| 1 + sides(r, k, (r.min[k] + r.max[k]) / 2.0).into_iter().map(|h| fewest(h, name)).sum::<usize>())
            .min()
            .unwrap()
    }

    #[test]
    fn spans_are_counted_as_they_are_made() {
        let mut state = 3u64;
        let mut next = |n: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32 % n
        };
        for round in 0..2000 {
            let (part, most) = (1 << next(5), 1 + next(9));
            let whole = [SIDE / 64 * part * next(4), 0];
            let whole = [whole[0], whole[0] + SIDE / 64 * part];
            let mut at: Vec<u32> = (0..next(12)).map(|_| whole[0] + (SIDE / 64 * part >> most) * (1 + next((1 << most) - 1).min((1 << most) - 2))).filter(|&v| v < whole[1]).collect();
            at.sort_unstable();
            at.dedup();
            assert_eq!(Axis::count(whole, &at), Axis::new(whole, &at).spans.len(), "round {round}: {whole:?} {at:?}");
        }
    }

    #[test]
    fn a_wall_is_cut_across_alone() {
        let r = Aabb { min: [0.0; 3], max: [64.0; 3] };
        let tree = grid(r, &|v| (v[2] != 32.0).then_some(u32::from(v[2] > 32.0)));
        let new = tree.regrow(r);
        assert!(tree.nodes() > 1000);
        assert_eq!(new.nodes(), 13);
        assert!(voxels(r).all(|v| at(&tree, v) == at(&new, v)));
    }

    #[test]
    fn a_regrown_tree_has_the_fewest_nodes_and_the_same_names() {
        let mut state = 7u64;
        let mut next = |n: u32| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as u32 % n
        };
        for round in 0..300 {
            let r = Aabb { min: [-4.0, 0.0, 8.0], max: [[0.0, 4.0][next(2) as usize], 4.0, 8.0 + [1.0, 2.0, 4.0][next(3) as usize]] };
            let (cells, by) = (1 + next(4), [1, 2, 4].map(|_| 1 + next(3)));
            let names: Vec<Name> = (0..512).map(|_| Some(next(cells + 1)).filter(|&v| v > 0)).collect();
            let name = |v: [f32; 3]| names[(0..3).map(|k| ((v[k] - r.min[k]) as usize / by[k] as usize) << (3 * k)).sum::<usize>()];
            let tree = grid(r, &name);
            let new = tree.regrow(r);
            assert_eq!(new.nodes(), fewest(r, &name), "round {round}");
            assert!(new.is_compact(r));
            assert!(voxels(r).all(|v| at(&new, v) == name(v)), "round {round}");
        }
    }

    #[test]
    fn a_large_tree_and_one_off_the_midpoint_keep_their_names() {
        let r = Aabb { min: [0.0; 3], max: [64.0; 3] };
        let name = |v: [f32; 3]| Some((v[0] * 7.0 + v[1] * v[1] + v[2] * 13.0) as u32 / 40 % 5).filter(|&v| v > 0);
        let tree = grid(r, &name);
        let new = tree.regrow(r);
        assert!(new.nodes() <= tree.nodes());
        assert!(voxels(r).all(|v| at(&new, v) == name(v)));

        let [l, h] = sides(Aabb { min: [0.0; 3], max: [96.0, 64.0, 64.0] }, 0, 64.0);
        let off = |lo, hi| KdTree::Split { axis: 0, pos: 64.0, lo: Box::new(lo), hi: Box::new(hi) };
        let whole = Aabb { min: l.min, max: h.max };
        let new = off(grid(l, &name), grid(h, &name)).regrow(whole);
        assert!(matches!(&new, KdTree::Split { axis: 0, pos, .. } if *pos == 64.0));
        assert!(voxels(whole).all(|v| at(&new, v) == name(v)));
    }
}
