// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Point location: tile tree to a leaf tile, its block tree to a leaf, then the BSP if the leaf
//! is shared by several cells.

use crate::{Aabb, Block, BlockTree, BspSide, KdShape, LeafValue, Tome, invalid};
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
    side: BspSide,
}

impl<'a> Locator<'a> {
    pub fn new(t: &Tome<'a>, side: BspSide) -> io::Result<Self> {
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
            side,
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

    pub fn locate(&self, p: [f32; 3]) -> io::Result<Location> {
        let Some((tile, _)) = self.tile(p) else {
            return Ok(Location::Outside);
        };
        let Some(tb) = &self.tiles[tile] else {
            return Ok(Location::NoBlock { tile });
        };
        let v = tb.tree.value_at(&tb.block, p, &tb.prefix);
        Ok(match tb.tree.classify(v) {
            LeafValue::Solid => Location::Solid { tile },
            LeafValue::Cell(cell) => Location::Cell { tile, cell },
            LeafValue::Bsp(root) => Location::Cell {
                tile,
                cell: tb.block.resolve_bsp(root, p, self.side)?,
            },
        })
    }
}
