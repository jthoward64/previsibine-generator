// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::invalid;
use std::io;

/// Fixed-width values packed LSB first, as in section 0x58.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitArray {
    pub width: u32,
    pub values: Vec<u32>,
}

impl BitArray {
    /// Decodes `count` values from `data`, the whole padded section.
    /// The width is not stored: it is the bit length of the largest value, and must agree with
    /// the 16-byte padded length of the section. The smallest consistent width wins, since a wider
    /// one never has zero padding unless the values are small.
    pub fn decode(data: &[u8], count: usize) -> io::Result<Self> {
        if count == 0 {
            return Ok(Self {
                width: 0,
                values: Vec::new(),
            });
        }
        for width in 1..=32u32 {
            let bytes = (count * width as usize).div_ceil(8);
            if bytes.div_ceil(16) * 16 != data.len() {
                continue;
            }
            if !padding_is_zero(data, count * width as usize) {
                continue;
            }
            let values = unpack(data, count, width);
            let max = values.iter().copied().max().unwrap_or(0);
            if (32 - max.leading_zeros()).max(1) == width || (count == 1 && max == 0) {
                return Ok(Self { width, values });
            }
        }
        Err(invalid(format!(
            "no width fits {count} values in {} bytes",
            data.len()
        )))
    }

    pub fn encode(&self) -> Vec<u8> {
        let bits = self.values.len() * self.width as usize;
        let mut out = vec![0u8; bits.div_ceil(8).div_ceil(16) * 16];
        for (i, &v) in self.values.iter().enumerate() {
            for b in 0..self.width as usize {
                if v >> b & 1 != 0 {
                    let pos = i * self.width as usize + b;
                    out[pos / 8] |= 1 << (pos % 8);
                }
            }
        }
        out
    }
}

fn padding_is_zero(data: &[u8], used_bits: usize) -> bool {
    let (byte, bit) = (used_bits / 8, used_bits % 8);
    data.get(byte).is_none_or(|b| b >> bit == 0) && data.iter().skip(byte + 1).all(|&b| b == 0)
}

/// `count` values of `width` bits, least significant first, or None if `data` is too short.
pub(crate) fn unpack_checked(data: &[u8], count: usize, width: u32) -> Option<Vec<u32>> {
    let bits = count.checked_mul(width as usize)?;
    (width <= 32 && bits.div_ceil(8) <= data.len()).then(|| unpack(data, count, width))
}

fn unpack(data: &[u8], count: usize, width: u32) -> Vec<u32> {
    (0..count)
        .map(|i| {
            (0..width as usize).fold(0u32, |v, b| {
                let pos = i * width as usize + b;
                v | u32::from(data[pos / 8] >> (pos % 8) & 1) << b
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::BitArray;

    #[test]
    fn round_trip() {
        let a = BitArray {
            width: 6,
            values: vec![34, 37, 43, 41, 39, 20, 29, 63],
        };
        assert_eq!(BitArray::decode(&a.encode(), 8).unwrap(), a);
    }
}
