// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The kd-tree shape shared by the tile tree (0x30), the 0xA8 face trees and the flag 1 block
//! trees: 2-bit codes, least significant bits first, in breadth-first order. Codes 0 to 2 split
//! along X, Y, Z and 3 is a leaf. Each internal node's children are the next two unused nodes,
//! low side first.

use crate::{Aabb, invalid};
use std::io;
use zerocopy::byteorder::little_endian::F32;

pub const LEAF: u8 = 3;

#[derive(Debug, Clone, Copy)]
pub struct KdShape<'a> {
    codes: &'a [u8],
    nodes: usize,
}

impl<'a> KdShape<'a> {
    /// Reads codes until every branch has ended. Fails if that takes more than `max_nodes` codes or
    /// runs past `codes`.
    pub fn parse(codes: &'a [u8], max_nodes: usize) -> io::Result<Self> {
        let limit = max_nodes.min(codes.len().saturating_mul(4));
        let mut open = 1usize;
        let mut i = 0usize;
        while open > 0 {
            if i >= limit {
                return Err(invalid(format!(
                    "kd-tree does not end within {limit} codes"
                )));
            }
            open -= 1;
            if code_at(codes, i) != LEAF {
                open += 2;
            }
            i += 1;
        }
        Ok(Self { codes, nodes: i })
    }

    pub fn len(&self) -> usize {
        self.nodes
    }

    pub fn is_empty(&self) -> bool {
        self.nodes == 0
    }

    pub fn code(&self, i: usize) -> u8 {
        code_at(self.codes, i)
    }

    pub fn leaf_count(&self) -> usize {
        self.nodes.div_ceil(2)
    }

    /// Bytes the codes occupy.
    pub fn code_bytes(&self) -> usize {
        self.nodes.div_ceil(4)
    }

    /// Region of every node from the root's, with `split(node, axis, region)` giving the split
    /// coordinate of an internal node.
    pub fn regions(
        &self,
        root: Aabb,
        mut split: impl FnMut(usize, usize, &Aabb) -> f32,
    ) -> Vec<Aabb> {
        let mut out = Vec::with_capacity(self.nodes);
        out.push(root);
        for i in 0..self.nodes {
            let axis = self.code(i) as usize;
            if axis == LEAF as usize {
                continue;
            }
            let r = out[i];
            let s = split(i, axis, &r);
            let (mut lo, mut hi) = (r, r);
            lo.max[axis] = s;
            hi.min[axis] = s;
            out.push(lo);
            out.push(hi);
        }
        out
    }

    /// `(node, region)` of every leaf, in leaf order.
    pub fn leaf_regions(
        &self,
        root: Aabb,
        split: impl FnMut(usize, usize, &Aabb) -> f32,
    ) -> Vec<(usize, Aabb)> {
        let regions = self.regions(root, split);
        (0..self.nodes)
            .filter(|&i| self.code(i) == LEAF)
            .map(|i| (i, regions[i]))
            .collect()
    }
}

impl KdShape<'_> {
    /// Internal nodes before each node, `len() + 1` entries. Node `i`'s children are
    /// `2 * prefix[i] + 1` and the next one, and a leaf's ordinal is `i - prefix[i]`.
    pub fn internal_prefix(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.nodes + 1);
        let mut n = 0u32;
        out.push(0);
        for i in 0..self.nodes {
            n += u32::from(self.code(i) != LEAF);
            out.push(n);
        }
        out
    }

    /// Walks from the root to the leaf holding `p` and returns `(node, leaf ordinal, region)`.
    /// A point on a split goes to the high side.
    pub fn descend(
        &self,
        root: Aabb,
        p: [f32; 3],
        prefix: &[u32],
        mut split: impl FnMut(usize, usize, &Aabb) -> f32,
    ) -> (usize, usize, Aabb) {
        let (mut i, mut r) = (0usize, root);
        loop {
            let axis = self.code(i) as usize;
            if axis == LEAF as usize {
                return (i, i - prefix[i] as usize, r);
            }
            let s = split(i, axis, &r);
            let child = 2 * prefix[i] as usize + 1;
            if p[axis] < s {
                r.max[axis] = s;
                i = child;
            } else {
                r.min[axis] = s;
                i = child + 1;
            }
        }
    }
}

fn code_at(codes: &[u8], i: usize) -> u8 {
    codes[i / 4] >> (2 * (i % 4)) & 3
}

/// Split rule of the 0xA8 and block trees: `palette[node]` while the palette lasts, else the
/// midpoint of the node's region.
pub fn palette_split(palette: &[F32]) -> impl FnMut(usize, usize, &Aabb) -> f32 + '_ {
    move |i, axis, r| match palette.get(i) {
        Some(v) => v.get(),
        None => (r.min[axis] + r.max[axis]) / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit() -> Aabb {
        Aabb {
            min: [0.0; 3],
            max: [8.0; 3],
        }
    }

    #[test]
    fn single_leaf() {
        let t = KdShape::parse(&[0x03], 16).unwrap();
        assert_eq!((t.len(), t.leaf_count()), (1, 1));
    }

    #[test]
    fn split_then_leaves() {
        // root splits Z, low child splits X, then three leaves: codes 2, 0, 3, 3, 3
        let t = KdShape::parse(&[0b1111_0010, 0b11], 16).unwrap();
        assert_eq!(t.len(), 5);
        let leaves = t.leaf_regions(unit(), palette_split(&[]));
        let boxes: Vec<_> = leaves.iter().map(|(i, r)| (*i, r.min, r.max)).collect();
        assert_eq!(
            boxes,
            [
                (2, [0.0, 0.0, 4.0], [8.0, 8.0, 8.0]),
                (3, [0.0, 0.0, 0.0], [4.0, 8.0, 4.0]),
                (4, [4.0, 0.0, 0.0], [8.0, 8.0, 4.0]),
            ]
        );
    }

    #[test]
    fn palette_by_position() {
        // node 0 splits at palette[0]; node 1 is past the palette and splits at its midpoint
        let pal = [F32::new(1.0)];
        let t = KdShape::parse(&[0b1111_0000, 0b11], 16).unwrap();
        let r = t.regions(unit(), palette_split(&pal));
        assert_eq!(r[1].max[0], 1.0);
        assert_eq!(r[3].max[0], 0.5);
    }

    #[test]
    fn descend_matches_regions() {
        let t = KdShape::parse(&[0b1111_0010, 0b11], 16).unwrap();
        let prefix = t.internal_prefix();
        let leaves = t.leaf_regions(unit(), palette_split(&[]));
        for (ord, (node, r)) in leaves.iter().enumerate() {
            let (n, o, got) = t.descend(unit(), r.center(), &prefix, palette_split(&[]));
            assert_eq!((n, o, got), (*node, ord, *r));
        }
    }

    #[test]
    fn unterminated() {
        assert!(KdShape::parse(&[0x00], 16).is_err());
        assert!(KdShape::parse(&[0x00; 4], 3).is_err());
    }
}
