// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use crate::{HEADER_LEN, SECTION_ORDER, crc32c};

/// Reassembles a tome from its fixed header and section payloads.
///
/// `header` is the first `HEADER_LEN` bytes of a tome. Offsets for the listed sections, the file size
/// and the checksum are rewritten. Slots not listed are zeroed, which marks the section absent.
/// Each payload is placed back to back in the fixed section order, and must already be padded.
pub fn assemble(header: &[u8], sections: &[(u32, &[u8])]) -> Vec<u8> {
    let mut out = header[..HEADER_LEN].to_vec();
    for slot in SECTION_ORDER {
        out[slot as usize..slot as usize + 4].fill(0);
    }
    for slot in SECTION_ORDER {
        if let Some((_, payload)) = sections.iter().find(|(s, _)| *s == slot) {
            let off = out.len() as u32;
            out[slot as usize..slot as usize + 4].copy_from_slice(&off.to_le_bytes());
            out.extend_from_slice(payload);
        }
    }
    let len = out.len() as u32;
    out[8..12].copy_from_slice(&len.to_le_bytes());
    let crc = crc32c(&out[8..]);
    out[4..8].copy_from_slice(&crc.to_le_bytes());
    out
}
