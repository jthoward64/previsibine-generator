// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Section 0xA8: one 2D kd-tree per tome-boundary face of each leaf tile, mapping the face to the
//! cells of that tile's block behind it.

use crate::bits::unpack_checked;
use crate::records::{FaceTreeRecord, slice_at};
use crate::{Aabb, KdShape, LEAF, Tome, invalid, palette_split};
use std::io;
use zerocopy::byteorder::little_endian::F32;

/// Faces in record order: -X, +X, -Y, +Y, -Z, +Z.
pub const FACE_ORDER: [(usize, bool); 6] = [
    (0, false),
    (0, true),
    (1, false),
    (1, true),
    (2, false),
    (2, true),
];

#[derive(Debug)]
pub struct FaceTree<'a> {
    pub tile: usize,
    /// Index into `FACE_ORDER`.
    pub face: usize,
    /// Region of the tile, the tree's root.
    pub region: Aabb,
    pub record: &'a FaceTreeRecord,
    /// None for an empty record (flags 0).
    pub tree: Option<FaceTreeData<'a>>,
}

#[derive(Debug)]
pub struct FaceTreeData<'a> {
    pub shape: KdShape<'a>,
    pub palette: &'a [F32],
    pub width: u32,
    /// One value per leaf in leaf order: a cell of the tile's block, or `2^width - 1` for solid.
    pub leaves: Vec<u32>,
}

impl FaceTree<'_> {
    pub fn axis(&self) -> usize {
        FACE_ORDER[self.face].0
    }

    /// The two axes in the face's plane.
    pub fn plane_axes(&self) -> [usize; 2] {
        let a = self.axis();
        [(a + 1) % 3, (a + 2) % 3]
    }
}

impl FaceTreeData<'_> {
    pub fn sentinel(&self) -> u32 {
        (1u32 << self.width) - 1
    }

    /// Leaf regions in leaf order.
    pub fn leaf_regions(&self, region: Aabb) -> Vec<Aabb> {
        self.shape
            .leaf_regions(region, palette_split(self.palette))
            .into_iter()
            .map(|(_, r)| r)
            .collect()
    }

    /// The leaf value at `p` on the face; `p`'s coordinate on the face axis is ignored.
    pub fn value_at(&self, region: Aabb, p: [f32; 3], prefix: &[u32]) -> u32 {
        let (_, ord, _) = self
            .shape
            .descend(region, p, prefix, palette_split(self.palette));
        self.leaves[ord]
    }
}

impl<'a> Tome<'a> {
    /// The boundary faces of every leaf tile in record order: tiles in index order, faces in
    /// `FACE_ORDER`, keeping those on the tome AABB.
    pub fn boundary_faces(&self) -> Option<Vec<(usize, usize, Aabb)>> {
        let regions = self.tile_regions()?;
        let tree = self.section(0x30)?;
        let shape = KdShape::parse(tree, regions.len()).ok()?;
        let tb = self.aabb();
        let mut out = Vec::new();
        for (t, r) in regions.iter().enumerate() {
            if shape.code(t) != LEAF {
                continue;
            }
            for (f, &(axis, high)) in FACE_ORDER.iter().enumerate() {
                let (mine, bound) = if high {
                    (r.max[axis], tb.max[axis])
                } else {
                    (r.min[axis], tb.min[axis])
                };
                if (mine - bound).abs() < 1e-3 {
                    out.push((t, f, *r));
                }
            }
        }
        Some(out)
    }

    /// Section 0xA8 decoded against the boundary faces. Fails if the record count differs from the
    /// face count or a record's data does not decode.
    pub fn face_trees(&self) -> io::Result<Vec<FaceTree<'a>>> {
        let data = self.data();
        let Some(sec) = self.sections().iter().find(|s| s.slot == 0xA8) else {
            return Ok(Vec::new());
        };
        let k = self.word(0xAC) as usize;
        let records = slice_at::<FaceTreeRecord>(data, sec.range.start, k, "0xA8 records")?;
        let faces = self
            .boundary_faces()
            .ok_or_else(|| invalid("0xA8: tile tree unreadable"))?;
        if faces.len() != k {
            return Err(invalid(format!(
                "0xA8: {k} records for {} boundary faces",
                faces.len()
            )));
        }
        records
            .iter()
            .zip(faces)
            .map(|(record, (tile, face, region))| {
                let tree = decode_tree(data, record)?;
                Ok(FaceTree {
                    tile,
                    face,
                    region,
                    record,
                    tree,
                })
            })
            .collect()
    }
}

fn decode_tree<'a>(data: &'a [u8], r: &FaceTreeRecord) -> io::Result<Option<FaceTreeData<'a>>> {
    let flags = r.flags.get();
    if flags == 0 {
        return Ok(None);
    }
    let internal = (flags >> 6) as usize;
    let width = flags & 7;
    let at = |off: u32, what: &str| {
        data.get(off as usize..)
            .ok_or_else(|| invalid(format!("0xA8 {what} offset {off:#x} past end")))
    };
    let shape = KdShape::parse(at(r.codes.get(), "codes")?, 2 * internal + 1)?;
    if shape.len() != 2 * internal + 1 {
        return Err(invalid(format!(
            "0xA8: tree has {} nodes, flags say {}",
            shape.len(),
            2 * internal + 1
        )));
    }
    let leaves = unpack_checked(at(r.leaves.get(), "leaves")?, internal + 1, width)
        .ok_or_else(|| invalid("0xA8 leaves run past the end"))?;
    let palette = slice_at::<F32>(
        data,
        r.palette.get() as usize,
        r.palette_len.get() as usize,
        "0xA8 palette",
    )?;
    Ok(Some(FaceTreeData {
        shape,
        palette,
        width,
        leaves,
    }))
}
