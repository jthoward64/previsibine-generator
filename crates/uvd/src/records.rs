// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Fixed-size little-endian records, viewed in place over the file bytes.

use crate::invalid;
use std::io;
use zerocopy::byteorder::little_endian::{F32, U16, U32};
use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

/// A cell (node) of an 0xA0 block, 36 bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C)]
pub struct NodeRecord {
    pub first_record: U32,
    pub record_count: U32,
    /// First of this cell's runs in section 0x58.
    pub first_run: U32,
    /// Targets the cell draws: runs from `first_run` whose lengths add up to this.
    pub target_count: U32,
    pub c: U32,
    pub d: U32,
    /// Six u16 bounds quantised over the block AABB: Y = (0, 5), X = (1, 2), Z = (3, 4).
    pub bounds: [U16; 6],
}

/// A face record of an 0xA0 block, 16 bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C)]
pub struct FaceRecord {
    pub words: [U32; 4],
}

/// An 0xA8 boundary face tree, 20 bytes. Offsets are absolute file offsets.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C)]
pub struct FaceTreeRecord {
    /// Internal node count in bits 6 and up, bit 5 set when non-empty, leaf width in bits 0 to 2.
    pub flags: U32,
    pub codes: U32,
    pub leaves: U32,
    pub palette_len: U32,
    pub palette: U32,
}

/// A node of a flag 1 block's plane BSP, 8 bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C)]
pub struct BspNode {
    pub plane: U16,
    /// Bit 14: `left` is a cell index. Bit 15: `right` is a cell index. Otherwise a node index.
    pub flags: U16,
    pub left: U16,
    pub right: U16,
}

/// A plane `n . p + d = 0` with a unit normal, 16 bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C)]
pub struct Plane {
    pub normal: [F32; 3],
    pub d: F32,
}

/// `count` records of `T` at `off` in `data`.
pub(crate) fn slice_at<'a, T>(
    data: &'a [u8],
    off: usize,
    count: usize,
    what: &str,
) -> io::Result<&'a [T]>
where
    T: FromBytes + KnownLayout + Immutable + Unaligned,
{
    let len = count
        .checked_mul(size_of::<T>())
        .ok_or_else(|| invalid(format!("{what}: count {count} overflows")))?;
    let bytes = off
        .checked_add(len)
        .and_then(|end| data.get(off..end))
        .ok_or_else(|| {
            invalid(format!(
                "{what}: {count} records at {off:#x} run past the end"
            ))
        })?;
    <[T]>::ref_from_bytes(bytes).map_err(|_| invalid(format!("{what}: bad record slice")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_of::<NodeRecord>(), 36);
        assert_eq!(size_of::<FaceRecord>(), 16);
        assert_eq!(size_of::<FaceTreeRecord>(), 20);
        assert_eq!(size_of::<BspNode>(), 8);
        assert_eq!(size_of::<Plane>(), 16);
    }

    #[test]
    fn slice_bounds() {
        let data = [0u8; 40];
        assert_eq!(slice_at::<BspNode>(&data, 8, 4, "t").unwrap().len(), 4);
        assert!(slice_at::<BspNode>(&data, 16, 4, "t").is_err());
        assert!(slice_at::<BspNode>(&data, usize::MAX, 1, "t").is_err());
    }
}
