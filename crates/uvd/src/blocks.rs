// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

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
        let mut nodes = Vec::with_capacity(node_count);
        for i in 0..node_count {
            let o = NODES_AT + i * NODE_SIZE;
            let w = |k: usize| read_u32(data, o + 4 * k);
            let mut bounds = [0u16; 6];
            for k in 0..3 {
                let v = w(6 + k)?;
                bounds[2 * k] = v as u16;
                bounds[2 * k + 1] = (v >> 16) as u16;
            }
            nodes.push(Node {
                first_record: w(0)?,
                record_count: w(1)?,
                a: w(2)?,
                b: w(3)?,
                c: w(4)?,
                d: w(5)?,
                bounds,
            });
        }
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

    /// Float count stored for region B (flag 1 only).
    pub fn float_count(&self) -> u32 {
        self.header[3]
    }
}
