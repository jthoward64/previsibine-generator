// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Point location: tile tree to a leaf tile, its block tree to a leaf, then the BSP if the leaf
//! is shared by several cells.

use crate::{Aabb, Block, BlockTree, KdShape, LeafValue, Tome, invalid};
use std::io;
use zerocopy::byteorder::little_endian::F32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// Outside the tome AABB.
    Outside,
    /// A leaf tile with no block.
    NoBlock {
        tile: usize,
    },
    Solid {
        tile: usize,
    },
    Cell {
        tile: usize,
        cell: u32,
    },
}

struct TileBlock<'a> {
    block: Block<'a>,
    tree: BlockTree<'a>,
    prefix: Vec<u32>,
}

pub struct Locator<'a> {
    aabb: Aabb,
    shape: KdShape<'a>,
    splits: &'a [F32],
    prefix: Vec<u32>,
    /// Indexed by tile; only leaf tiles with a flag 1 block are filled.
    tiles: Vec<Option<TileBlock<'a>>>,
}

impl<'a> Locator<'a> {
    pub fn new(t: &Tome<'a>) -> io::Result<Self> {
        let (shape, splits) = t
            .tile_tree()
            .ok_or_else(|| invalid("tile tree missing or inconsistent"))?;
        let mut tiles: Vec<Option<TileBlock>> = (0..shape.len()).map(|_| None).collect();
        for block in t.blocks()? {
            let Some(tree) = block.tree()? else {
                continue;
            };
            let prefix = tree.shape.internal_prefix();
            let slot = tiles
                .get_mut(block.index)
                .ok_or_else(|| invalid("block index past the tile tree"))?;
            *slot = Some(TileBlock {
                block,
                tree,
                prefix,
            });
        }
        Ok(Self {
            aabb: t.aabb(),
            prefix: shape.internal_prefix(),
            shape,
            splits,
            tiles,
        })
    }

    /// The leaf tile holding `p`, with its region.
    pub fn tile(&self, p: [f32; 3]) -> Option<(usize, Aabb)> {
        self.aabb.contains_point(p, 0.0).then(|| {
            let (i, _, r) = self
                .shape
                .descend(self.aabb, p, &self.prefix, |i, _, _| self.splits[i].get());
            (i, r)
        })
    }

    /// The leaf tile and block tree leaf value at `p`, before any BSP is followed. None outside
    /// the tome or in a tile with no block.
    pub fn leaf_value(&self, p: [f32; 3]) -> Option<(usize, LeafValue)> {
        self.leaf(p).map(|(tile, _, _, v)| (tile, v))
    }

    /// `(tile, block tree node, leaf ordinal, value)` at `p`.
    pub fn leaf(&self, p: [f32; 3]) -> Option<(usize, usize, usize, LeafValue)> {
        let (tile, _) = self.tile(p)?;
        let tb = self.tiles[tile].as_ref()?;
        let (node, ord, _) =
            tb.tree
                .shape
                .descend(tb.block.aabb, p, &tb.prefix, crate::kdtree::palette_split(tb.tree.palette));
        Some((tile, node, ord, tb.tree.classify(tb.tree.leaves[ord])))
    }

    pub fn locate(&self, p: [f32; 3]) -> io::Result<Location> {
        let Some((tile, _)) = self.tile(p) else {
            return Ok(Location::Outside);
        };
        let Some((_, value)) = self.leaf_value(p) else {
            return Ok(Location::NoBlock { tile });
        };
        Ok(match value {
            LeafValue::Solid => Location::Solid { tile },
            LeafValue::Cell(cell) => Location::Cell { tile, cell },
            LeafValue::Bsp(root) => Location::Cell {
                tile,
                cell: self.tiles[tile]
                    .as_ref()
                    .map(|tb| tb.block.resolve_bsp(root, p))
                    .transpose()?
                    .ok_or_else(|| invalid("BSP leaf in a tile with no block"))?,
            },
        })
    }
}
