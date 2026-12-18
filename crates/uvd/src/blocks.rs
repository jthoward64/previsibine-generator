// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::records::{NodeRecord, slice_at};
use crate::{Aabb, invalid, read_f32, read_u32};
use std::io;

pub const RECORD_SIZE: usize = 16;
const NODE_SIZE: usize = 36;
const NODES_AT: usize = 0x50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub first_record: u32,
    pub record_count: u32,
    pub a: u32,
    pub b: u32,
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
        (f <= 5).then_some(Self {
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
    pub header: [u32; 10],
}

impl<'a> Block<'a> {
    pub(crate) fn parse(index: usize, data: &'a [u8], file_offset: usize) -> io::Result<Self> {
        let h: Vec<u32> = (0..10)
            .map(|i| read_u32(data, 0x18 + 4 * i))
            .collect::<io::Result<_>>()?;
        let header: [u32; 10] = h.try_into().unwrap();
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
                a: r.runs_start.get(),
                b: r.runs_len.get(),
                c: r.c.get(),
                d: r.d.get(),
                bounds: r.bounds.map(|v| v.get()),
            })
            .collect();
        let (rec_end, region_a, region_b, region_c): (usize, &[u8], &[u8], &[u8]) = if flag == 0 {
            (len, &[], &[], &[])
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
            (a, &data[a..b], &data[b..c], &data[c..len])
        };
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

    /// Box of node `i` in world units, from its bounds quantised over the block AABB.
    pub fn node_box(&self, i: usize) -> Aabb {
        let q = self.nodes[i].xyz();
        let (lo, hi) = (self.aabb.min, self.aabb.max);
        let f = |k: usize, v: u16| lo[k] + (hi[k] - lo[k]) * f32::from(v) / 65535.0;
        Aabb {
            min: std::array::from_fn(|k| f(k, q[k].0)),
            max: std::array::from_fn(|k| f(k, q[k].1)),
        }
    }

    /// Float count stored for region B (flag 1 only).
    pub fn float_count(&self) -> u32 {
        self.header[3]
    }
}
