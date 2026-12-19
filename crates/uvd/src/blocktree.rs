// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The point-location tree of a flag 1 block: codes and rank directory in region A, split palette
//! in region B, leaf values in region C, and the plane BSP for leaves several cells share.

use crate::bits::unpack_checked;
use crate::{Block, KdShape, LEAF, invalid, palette_split};
use std::io;
use zerocopy::FromBytes;
use zerocopy::byteorder::little_endian::F32;

const SUPERBLOCK: usize = 256;
const SUBBLOCK: usize = 16;

/// What a leaf value names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafValue {
    Cell(u32),
    Solid,
    /// Root node of the block's BSP.
    Bsp(u32),
}

/// Which side of a BSP plane is the left child. Unconfirmed; `NegativeLeft` fits better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BspSide {
    #[default]
    NegativeLeft,
    PositiveLeft,
}

#[derive(Debug)]
pub struct BlockTree<'a> {
    pub shape: KdShape<'a>,
    pub palette: &'a [F32],
    pub width: u32,
    pub leaves: Vec<u32>,
    /// Internal nodes before code `256 * (k + 1)`.
    pub superblocks: Vec<u16>,
    /// Internal nodes from the start of the superblock to each 16-code boundary inside it.
    pub subblocks: &'a [u8],
    /// Bytes of region A the codes and directory account for, padded to 16.
    pub layout_len: usize,
}

impl<'a> Block<'a> {
    /// The point-location tree, or None for a flag 0 block.
    pub fn tree(&self) -> io::Result<Option<BlockTree<'a>>> {
        if self.flag == 0 {
            return Ok(None);
        }
        let a = self.region_a;
        let shape = KdShape::parse(a, a.len().saturating_mul(4))?;
        let n = shape.len();
        let mut at = shape.len().div_ceil(16) * 4;
        let sup_count = n.saturating_sub(1) / SUPERBLOCK;
        let superblocks = (0..sup_count)
            .map(|k| {
                a.get(at + 2 * k..at + 2 * k + 2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| invalid("rank directory runs past region A"))?;
        at = (at + 2 * sup_count).next_multiple_of(4);
        let sub_count = (SUBBLOCK..n)
            .step_by(SUBBLOCK)
            .filter(|p| p % SUPERBLOCK != 0)
            .count();
        let subblocks = a
            .get(at..at + sub_count)
            .ok_or_else(|| invalid("rank directory runs past region A"))?;
        let layout_len = (at + sub_count).next_multiple_of(16);
        let count = self.float_count() as usize;
        let palette = <[F32]>::ref_from_bytes(
            self.region_b
                .get(..4 * count)
                .ok_or_else(|| invalid("palette runs past region B"))?,
        )
        .map_err(|_| invalid("bad palette slice"))?;
        let width = self.header[0] & 15;
        let leaves = unpack_checked(self.region_c, shape.leaf_count(), width)
            .ok_or_else(|| invalid("leaves run past region C"))?;
        Ok(Some(BlockTree {
            shape,
            palette,
            width,
            leaves,
            superblocks,
            subblocks,
            layout_len,
        }))
    }

    /// Follows the BSP from `root` to a cell. Fails on a bad reference or a cycle.
    pub fn resolve_bsp(&self, root: u32, p: [f32; 3], side: BspSide) -> io::Result<u32> {
        let mut i = root as usize;
        for _ in 0..=self.bsp.len() {
            let node = self
                .bsp
                .get(i)
                .ok_or_else(|| invalid(format!("BSP node {i} out of range")))?;
            let plane = self
                .planes
                .get(node.plane.get() as usize)
                .ok_or_else(|| invalid("BSP plane out of range"))?;
            let n = plane.normal.map(|v| v.get());
            let dist = n[0] * p[0] + n[1] * p[1] + n[2] * p[2] + plane.d.get();
            let left = (dist < 0.0) == (side == BspSide::NegativeLeft);
            let flags = node.flags.get();
            let (child, is_cell) = if left {
                (node.left.get(), flags & 0x4000 != 0)
            } else {
                (node.right.get(), flags & 0x8000 != 0)
            };
            if is_cell {
                return Ok(u32::from(child));
            }
            i = child as usize;
        }
        Err(invalid("BSP walk does not end"))
    }
}

impl BlockTree<'_> {
    pub fn sentinel(&self) -> u32 {
        (1u32 << self.width) - 1
    }

    pub fn classify(&self, v: u32) -> LeafValue {
        let half = 1u32 << (self.width.max(1) - 1);
        if v == self.sentinel() {
            LeafValue::Solid
        } else if v >= half {
            LeafValue::Bsp(v - half)
        } else {
            LeafValue::Cell(v)
        }
    }

    /// The rank directory recomputed from the codes, to compare with the stored one.
    pub fn expected_directory(&self) -> (Vec<u16>, Vec<u8>) {
        let prefix = self.shape.internal_prefix();
        let n = self.shape.len();
        let sup = (SUPERBLOCK..n)
            .step_by(SUPERBLOCK)
            .map(|p| prefix[p] as u16)
            .collect();
        let sub = (SUBBLOCK..n)
            .step_by(SUBBLOCK)
            .filter(|p| p % SUPERBLOCK != 0)
            .map(|p| (prefix[p] - prefix[p - p % SUPERBLOCK]) as u8)
            .collect();
        (sup, sub)
    }

    /// The leaf value at `p`, which must lie in the block's AABB.
    pub fn value_at(&self, block: &Block, p: [f32; 3], prefix: &[u32]) -> u32 {
        let (_, ord, _) = self
            .shape
            .descend(block.aabb, p, prefix, palette_split(self.palette));
        self.leaves[ord]
    }

    /// Whether node `i` is a leaf.
    pub fn is_leaf(&self, i: usize) -> bool {
        self.shape.code(i) == LEAF
    }
}
