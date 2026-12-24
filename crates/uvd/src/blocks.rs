// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::records::{BspNode, NodeRecord, Plane, slice_at};
use crate::{Aabb, invalid, read_f32, read_u32};
use std::io;
use std::ops::Range;

pub const RECORD_SIZE: usize = 16;
pub(crate) const NODE_SIZE: usize = 36;
pub(crate) const NODES_AT: usize = 0x50;
/// Header words from `+0x18` to `+0x4C`.
pub const HEADER_WORDS: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub first_record: u32,
    pub record_count: u32,
    /// See [`NodeRecord`](crate::NodeRecord).
    pub first_run: u32,
    pub target_count: u32,
    pub c: u32,
    pub d: u32,
    /// Six u16 values packed in words 6 to 8, low half first.
    pub bounds: [u16; 6],
}

/// A face of a cell, in the model described in `docs/uvd-format.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Face {
    /// Axis 0 to 2 (X, Y, Z) and side 0 (min) or 1 (max), from `word0 >> 29`.
    pub axis: u8,
    pub side: u8,
    /// Set on faces that lie on the block boundary.
    pub boundary: bool,
    /// Neighbour node index across the face.
    pub neighbour: u16,
    pub plane: u16,
    /// (min, max) along axes `(axis + 1) % 3` and `(axis + 2) % 3`.
    pub rect: [(u16, u16); 2],
}

impl Face {
    pub fn from_words(w: [u32; 4]) -> Option<Self> {
        let f = (w[0] >> 29) as u8;
        (f <= 5 && GateFace::from_words(w).is_none()).then_some(Self {
            axis: f >> 1,
            side: f & 1,
            boundary: w[0] >> 28 & 1 != 0,
            neighbour: (w[1] >> 16) as u16,
            plane: w[1] as u16,
            rect: [
                ((w[2] >> 16) as u16, w[2] as u16),
                ((w[3] >> 16) as u16, w[3] as u16),
            ],
        })
    }
}

/// A way through a gate to another cell of the same block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateFace {
    /// Tile item of the block.
    pub item: u32,
    /// Set in flag 0 blocks.
    pub coarse: bool,
    pub neighbour: u16,
    /// Entries of section 0x78, the gates it is bound to.
    pub doors: Range<usize>,
    /// Points of section 0x70, the min and max of a box.
    pub points: Range<usize>,
}

impl GateFace {
    pub fn from_words(w: [u32; 4]) -> Option<Self> {
        let range = |v: u32| (v >> 12) as usize..(v >> 12) as usize + (v & 0xFFF) as usize;
        (w[0] >> 27 & 3 == 1).then(|| Self {
            item: w[0] & 0x03FF_FFFF,
            coarse: w[0] >> 26 & 1 != 0,
            neighbour: (w[1] >> 16) as u16,
            doors: range(w[2]),
            points: range(w[3]),
        })
    }
}

impl Node {
    /// Bounds as (min, max) for X, Y, Z. Y = (u0, u5), X = (u1, u2), Z = (u3, u4).
    pub fn xyz(&self) -> [(u16, u16); 3] {
        let u = self.bounds;
        [(u[1], u[2]), (u[0], u[5]), (u[3], u[4])]
    }
}

#[derive(Debug)]
pub struct Block<'a> {
    pub index: usize,
    pub file_offset: usize,
    pub aabb: Aabb,
    pub flag: u8,
    pub nodes: Vec<Node>,
    pub records: &'a [u8],
    /// Flag 1 trailing regions, empty for flag 0.
    pub region_a: &'a [u8],
    pub region_b: &'a [u8],
    pub region_c: &'a [u8],
    pub header: [u32; HEADER_WORDS],
    /// Plane table of the BSP, empty without one.
    pub planes: &'a [Plane],
    /// BSP nodes after the leaves in region C, empty without a BSP.
    pub bsp: &'a [BspNode],
}

impl<'a> Block<'a> {
    pub(crate) fn parse(index: usize, data: &'a [u8], file_offset: usize) -> io::Result<Self> {
        let h: Vec<u32> = (0..HEADER_WORDS)
            .map(|i| read_u32(data, 0x18 + 4 * i))
            .collect::<io::Result<_>>()?;
        let header: [u32; HEADER_WORDS] = h.try_into().unwrap();
        let len = (header[5] >> 8) as usize;
        let flag = (header[5] & 0xFF) as u8;
        if len != data.len() {
            return Err(invalid(format!(
                "block {index}: length {len} != span {}",
                data.len()
            )));
        }
        let f = |i: usize| read_f32(data, 4 * i);
        let aabb = Aabb {
            min: [f(0)?, f(1)?, f(2)?],
            max: [f(3)?, f(4)?, f(5)?],
        };
        let node_count = (header[7] & 0xFFFF) as usize;
        if header[8] as usize != NODES_AT {
            return Err(invalid(format!(
                "block {index}: node table at {:#x}",
                header[8]
            )));
        }
        let rec_start = NODES_AT + (node_count * NODE_SIZE).div_ceil(16) * 16;
        if header[9] as usize != rec_start {
            return Err(invalid(format!(
                "block {index}: record array at {:#x}, expected {rec_start:#x}",
                header[9]
            )));
        }
        let nodes = slice_at::<NodeRecord>(data, NODES_AT, node_count, "node table")?
            .iter()
            .map(|r| Node {
                first_record: r.first_record.get(),
                record_count: r.record_count.get(),
                first_run: r.first_run.get(),
                target_count: r.target_count.get(),
                c: r.c.get(),
                d: r.d.get(),
                bounds: r.bounds.map(|v| v.get()),
            })
            .collect();
        let flag1 = |w: u32| if flag == 0 { 0 } else { w as usize };
        let (planes_at, plane_count) = (flag1(header[12]), flag1(header[13]));
        let (bsp_at, bsp_count) = (flag1(header[10]), flag1(header[11]));
        let (rec_end, region_a, region_b, region_c) = if flag == 0 {
            (len, &data[len..], &data[len..], &data[len..])
        } else {
            let (a, c) = (header[1] as usize, header[2] as usize);
            let b = if header[3] == 0 {
                c
            } else {
                header[4] as usize
            };
            if !(rec_start <= a && a <= b && b <= c && c <= len) {
                return Err(invalid(format!(
                    "block {index}: region offsets out of order"
                )));
            }
            let rec_end = if plane_count == 0 { a } else { planes_at };
            if plane_count != 0 && planes_at + 16 * plane_count != a {
                return Err(invalid(format!(
                    "block {index}: plane table does not end at region A"
                )));
            }
            (rec_end, &data[a..b], &data[b..c], &data[c..len])
        };
        let planes = slice_at::<Plane>(data, planes_at, plane_count, "plane table")?;
        let bsp = slice_at::<BspNode>(data, bsp_at, bsp_count, "BSP nodes")?;
        if rec_end < rec_start || !(rec_end - rec_start).is_multiple_of(RECORD_SIZE) {
            return Err(invalid(format!(
                "block {index}: record array is not a multiple of 16 bytes"
            )));
        }
        Ok(Self {
            index,
            file_offset,
            aabb,
            flag,
            nodes,
            records: &data[rec_start..rec_end],
            region_a,
            region_b,
            region_c,
            header,
            planes,
            bsp,
        })
    }

    pub fn record_count(&self) -> usize {
        self.records.len() / RECORD_SIZE
    }

    /// The four words of record `i`.
    pub fn record(&self, i: usize) -> [u32; 4] {
        let r = &self.records[i * RECORD_SIZE..][..RECORD_SIZE];
        std::array::from_fn(|k| u32::from_le_bytes(r[4 * k..][..4].try_into().unwrap()))
    }

    /// Records of `node` decoded as faces, or None where the record is not a face.
    pub fn faces(&self, node: &Node) -> Vec<Option<Face>> {
        (node.first_record..node.first_record + node.record_count)
            .filter(|&i| (i as usize) < self.record_count())
            .map(|i| Face::from_words(self.record(i as usize)))
            .collect()
    }

    /// Records of `node` that lead through gates.
    pub fn gate_faces(&self, node: &Node) -> Vec<GateFace> {
        (node.first_record..node.first_record + node.record_count)
            .filter(|&i| (i as usize) < self.record_count())
            .filter_map(|i| GateFace::from_words(self.record(i as usize)))
            .collect()
    }

    /// Box of node `i` in world units, from its bounds quantised over the block AABB.
    pub fn node_box(&self, i: usize) -> Aabb {
        let q = self.nodes[i].xyz();
        let (lo, hi) = (self.aabb.min, self.aabb.max);
        let f = |k: usize, v: u16| {
            f64::from(lo[k]) + (f64::from(hi[k]) - f64::from(lo[k])) * f64::from(v) / 65535.0
        };
        // rounded outward so the f32 box never shrinks below the quantised one
        let down = |x: f64| {
            let y = x as f32;
            if f64::from(y) > x { y.next_down() } else { y }
        };
        let up = |x: f64| {
            let y = x as f32;
            if f64::from(y) < x { y.next_up() } else { y }
        };
        Aabb {
            min: std::array::from_fn(|k| down(f(k, q[k].0))),
            max: std::array::from_fn(|k| up(f(k, q[k].1))),
        }
    }

    /// Float count stored for region B (flag 1 only).
    pub fn float_count(&self) -> u32 {
        self.header[3]
    }
}
