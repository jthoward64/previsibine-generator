// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::records::slice_at;
use crate::{BitArray, Block, KdShape, crc32c, invalid, read_f32, read_u32};
use std::io;
use std::ops::Range;
use zerocopy::FromBytes;
use zerocopy::byteorder::little_endian::{F32, U32};

pub const MAGIC: u32 = 0xD600_0012;
/// Bytes before the first section; the first section offset is always this.
pub const HEADER_LEN: usize = 0x150;

/// Header slots that hold section offsets, in the order the sections appear in the file.
pub const SECTION_ORDER: [u32; 18] = [
    0x30, 0x3C, 0x98, 0x9C, 0x88, 0x58, 0x60, 0x80, 0x84, 0x70, 0x78, 0x44, 0x48, 0x50, 0xA0, 0x6C,
    0xA4, 0xA8,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    /// Whether the open boxes share volume on the given axes.
    pub fn overlaps(&self, o: &Aabb, axes: &[usize]) -> bool {
        axes.iter()
            .all(|&k| self.min[k] < o.max[k] && self.max[k] > o.min[k])
    }

    /// Whether `self` lies inside `o` on the given axes, within `tol`.
    pub fn inside(&self, o: &Aabb, axes: &[usize], tol: f32) -> bool {
        axes.iter()
            .all(|&k| self.min[k] >= o.min[k] - tol && self.max[k] <= o.max[k] + tol)
    }

    pub fn center(&self) -> [f32; 3] {
        std::array::from_fn(|k| (self.min[k] + self.max[k]) / 2.0)
    }

    pub fn contains_point(&self, p: [f32; 3], tol: f32) -> bool {
        (0..3).all(|k| p[k] >= self.min[k] - tol && p[k] <= self.max[k] + tol)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub slot: u32,
    pub range: Range<usize>,
}

#[derive(Debug)]
pub struct Tome<'a> {
    data: &'a [u8],
    sections: Vec<Section>,
}

impl<'a> Tome<'a> {
    pub fn parse(data: &'a [u8]) -> io::Result<Self> {
        if read_u32(data, 0)? != MAGIC {
            return Err(invalid("bad magic"));
        }
        if read_u32(data, 8)? as usize != data.len() {
            return Err(invalid("size field does not match file length"));
        }
        let mut present = Vec::new();
        for slot in SECTION_ORDER {
            let off = read_u32(data, slot as usize)? as usize;
            if off != 0 {
                present.push((slot, off));
            }
        }
        let mut sections = Vec::with_capacity(present.len());
        for (i, &(slot, off)) in present.iter().enumerate() {
            let end = present.get(i + 1).map_or(data.len(), |&(_, next)| next);
            if off > end || end > data.len() {
                return Err(invalid(format!(
                    "section {slot:#x} out of order or past end"
                )));
            }
            sections.push(Section {
                slot,
                range: off..end,
            });
        }
        Ok(Self { data, sections })
    }

    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    pub fn word(&self, off: u32) -> u32 {
        read_u32(self.data, off as usize).unwrap_or(0)
    }

    pub fn stored_crc(&self) -> u32 {
        self.word(4)
    }

    pub fn computed_crc(&self) -> u32 {
        crc32c(&self.data[8..])
    }

    pub fn tile_size(&self) -> f32 {
        read_f32(self.data, 0x0C).unwrap_or(0.0)
    }

    pub fn aabb(&self) -> Aabb {
        let f = |i: usize| read_f32(self.data, 0x14 + 4 * i).unwrap_or(0.0);
        Aabb {
            min: [f(0), f(1), f(2)],
            max: [f(3), f(4), f(5)],
        }
    }

    /// Item count, the word at 0x38.
    pub fn items(&self) -> u32 {
        self.word(0x38)
    }

    /// Target count, the word at 0x40.
    pub fn targets(&self) -> u32 {
        self.word(0x40)
    }

    pub fn settings(&self) -> &'a str {
        let tail = self.data.get(0xBC..).unwrap_or_default();
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        std::str::from_utf8(&tail[..end]).unwrap_or("")
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub fn section(&self, slot: u32) -> Option<&'a [u8]> {
        self.sections
            .iter()
            .find(|s| s.slot == slot)
            .map(|s| &self.data[s.range.clone()])
    }

    /// Section 0x58, a bit array of `u32@0x5C` values.
    pub fn bit_array(&self) -> io::Result<Option<BitArray>> {
        let Some(sec) = self.section(0x58) else {
            return Ok(None);
        };
        BitArray::decode(sec, self.word(0x5C) as usize).map(Some)
    }

    /// Section 0x44: one AABB per target.
    pub fn target_boxes(&self) -> io::Result<Vec<Aabb>> {
        let sec = self.section(0x44).unwrap_or_default();
        let boxes = slice_at::<[F32; 6]>(sec, 0, self.targets() as usize, "0x44 target boxes")?;
        Ok(boxes
            .iter()
            .map(|b| Aabb {
                min: std::array::from_fn(|k| b[k].get()),
                max: std::array::from_fn(|k| b[k + 3].get()),
            })
            .collect())
    }

    /// Section 0x48's distance limit per target: the square root of its last word, None for FLT_MAX or
    /// when the section is absent.
    pub fn target_cull_distances(&self) -> io::Result<Vec<Option<f32>>> {
        let n = self.targets() as usize;
        let Some(sec) = self.section(0x48) else {
            return Ok(vec![None; n]);
        };
        let recs = slice_at::<[F32; 8]>(sec, 0, n, "0x48 target records")?;
        Ok(recs.iter().map(|r| Some(r[7].get()).filter(|&w| w < f32::MAX).map(f32::sqrt)).collect())
    }

    /// Section 0x50: the scene object id of each target.
    pub fn target_ids(&self) -> io::Result<&'a [U32]> {
        let sec = self.section(0x50).unwrap_or_default();
        slice_at::<U32>(sec, 0, self.targets() as usize, "0x50 target ids")
    }

    /// Section 0x6C: per gate, `0xFE000000` plus the low 24 bits of the form ID of its door's reference.
    pub fn gate_ids(&self) -> io::Result<&'a [U32]> {
        slice_at::<U32>(self.section(0x6C).unwrap_or_default(), 0, self.word(0x68) as usize, "0x6C gate ids")
    }

    /// Section 0x78, indices into [`Self::gate_ids`], with the padding at its end.
    pub fn gate_list(&self) -> io::Result<&'a [U32]> {
        let sec = self.section(0x78).unwrap_or_default();
        slice_at::<U32>(sec, 0, sec.len() / 4, "0x78 gate list")
    }

    /// Section 0x70.
    pub fn points(&self) -> io::Result<&'a [[F32; 3]]> {
        slice_at::<[F32; 3]>(self.section(0x70).unwrap_or_default(), 0, self.word(0x74) as usize, "0x70 points")
    }

    /// Regions of every tile tree item, breadth first from the root. None if the tree sections are
    /// missing or inconsistent.
    pub fn tile_regions(&self) -> Option<Vec<Aabb>> {
        let (shape, splits) = self.tile_tree()?;
        Some(shape.regions(self.aabb(), |i, _, _| splits[i].get()))
    }

    /// The tile tree (0x30) and its per-item splits (0x3C), if both are present and consistent.
    pub fn tile_tree(&self) -> Option<(KdShape<'a>, &'a [F32])> {
        let n = self.items() as usize;
        let tree = self.section(0x30)?;
        let splits = <[F32]>::ref_from_bytes(self.section(0x3C)?.get(..4 * n)?).ok()?;
        let shape = KdShape::parse(tree, n).ok()?;
        (n > 0 && shape.len() == n).then_some((shape, splits))
    }

    /// Per-item blocks of section 0xA0, in table order. Zero table entries are skipped.
    pub fn blocks(&self) -> io::Result<Vec<Block<'a>>> {
        let Some(range) = self
            .sections
            .iter()
            .find(|s| s.slot == 0xA0)
            .map(|s| s.range.clone())
        else {
            return Ok(Vec::new());
        };
        let mut offsets = Vec::new();
        for i in 0..self.items() as usize {
            let off = read_u32(self.data, range.start + 4 * i)? as usize;
            if off != 0 {
                offsets.push((i, off));
            }
        }
        let mut out = Vec::with_capacity(offsets.len());
        for (k, &(index, off)) in offsets.iter().enumerate() {
            let end = offsets.get(k + 1).map_or(range.end, |&(_, next)| next);
            out.push(Block::parse(
                index,
                &self.data[off..end.min(self.data.len())],
                off,
            )?);
        }
        Ok(out)
    }
}
