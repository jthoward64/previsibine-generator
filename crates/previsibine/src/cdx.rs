// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! `<plugin>.cdx`, the index the game loads a cell's files by when it is about to be entered: a combined mesh of an
//! interior that is missing here stays unloaded. The game reads those of all plugins as one, adding up their rows.

use std::io;

use crate::csg::bs_crc32;

const MAGIC: &[u8; 4] = b"bcdx";
const INTERIOR: u64 = 0x80;
const COMBINED_MESH: u64 = 6;
const TOME: u64 = 7;
/// Of an interior without a tome.
const NO_TOME: u64 = 8;
const ROW_TYPE: u64 = 0x7F;

/// A form by the plugin it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FormKey {
    /// Without a load order or master index.
    pub id: u32,
    pub plugin: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Interior,
    /// The worldspace's form id as the plugin's records have it.
    Exterior { worldspace: u32, grid: (i32, i32) },
}

/// The files of one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its form id as the plugin's records have it: the top byte is the place of its plugin among the masters.
    pub cell: u32,
    pub location: Location,
    pub combined: Vec<u32>,
    /// The cell its tome is named for: itself, or the centre of its exterior cluster.
    pub tome: Option<FormKey>,
}

/// An index of `entries`.
pub fn encode(entries: &[Entry]) -> Vec<u8> {
    let mut rows: Vec<(u64, u64)> = entries.iter().flat_map(rows).collect();
    rows.sort_unstable();
    rows.dedup();
    let mut out = MAGIC.to_vec();
    out.extend((rows.len() as u32).to_le_bytes());
    out.extend(rows.iter().flat_map(|&(k, v)| [k.to_le_bytes(), v.to_le_bytes()]).flatten());
    out
}

/// The key and value of each row of `entry`.
pub fn rows(entry: &Entry) -> Vec<(u64, u64)> {
    let cell = u64::from(entry.cell);
    let at = match entry.location {
        Location::Interior => cell << 32 | INTERIOR,
        Location::Exterior { worldspace, grid: (x, y) } => u64::from(worldspace) << 32 | u64::from(x as u32 & 0xFFF) << 20 | u64::from(y as u32 & 0xFFF) << 8,
    };
    let meshes = entry.combined.iter().map(|&key| (at | COMBINED_MESH, cell << 32 | u64::from(key)));
    let tome = match &entry.tome {
        Some(t) => {
            let folder = bs_crc32(format!("vis\\{}", t.plugin.to_ascii_lowercase()).as_bytes());
            let file = bs_crc32(format!("{:08x}", t.id & 0xFF_FFFF).as_bytes());
            Some((at | TOME, u64::from(folder) << 32 | u64::from(file)))
        }
        None => (entry.location == Location::Interior).then(|| (at | NO_TOME, u64::from(bs_crc32(b"vis")) << 32)),
    };
    meshes.chain(tome).collect()
}

/// The rows of the kinds [`rows`] makes in a file, in order.
pub fn parse(data: &[u8]) -> io::Result<Vec<(u64, u64)>> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a cdx");
    let (n, rest) = data.strip_prefix(MAGIC).and_then(|d| d.split_first_chunk()).ok_or_else(bad)?;
    let (words, left) = rest.as_chunks();
    let (rows, odd) = words.as_chunks::<2>();
    if !left.is_empty() || !odd.is_empty() || rows.len() != u32::from_le_bytes(*n) as usize {
        return Err(bad());
    }
    let rows = rows.iter().map(|&[k, v]| (u64::from_le_bytes(k), u64::from_le_bytes(v)));
    Ok(rows.filter(|(k, _)| [COMBINED_MESH, TOME, NO_TOME].contains(&(k & ROW_TYPE))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: u32, plugin: &str) -> FormKey {
        FormKey { id, plugin: plugin.to_owned() }
    }

    #[test]
    fn rows_of_the_base_game() {
        let interior = Entry { cell: 0x1E47, location: Location::Interior, combined: vec![0x0F5E_D9F3], tome: Some(form(0x1E47, "Fallout4.esm")) };
        assert_eq!(rows(&interior), [(0x1E47_0000_0086, 0x1E47_0F5E_D9F3), (0x1E47_0000_0087, 0xD055_7C27_8DE9_89F3)]);
        let without = Entry { tome: None, ..interior };
        assert_eq!(rows(&without)[1], (0x1E47_0000_0088, 0x2D4F_E48A_0000_0000));
        let exterior = Entry { cell: 0xC002, location: Location::Exterior { worldspace: 0x3C, grid: (-34, 0) }, combined: vec![0x01B8_656E], tome: None };
        assert_eq!(rows(&exterior), [(0x3C_FDE0_0006, 0xC002_01B8_656E)]);
    }

    #[test]
    fn cells_are_named_by_the_place_of_their_plugin_among_the_masters() {
        let entry = |cell| Entry { cell, location: Location::Interior, combined: vec![0x4A_DB53, 0], tome: Some(form(cell, "a.esp")) };
        let file = encode(&[entry(0x0700_7D21), entry(0x0100_7D21)]);
        let of = |i: u64| [(i << 56 | 0x7D21_0000_0086, i << 56 | 0x7D21_0000_0000), (i << 56 | 0x7D21_0000_0086, i << 56 | 0x7D21_004A_DB53)];
        let meshes: Vec<_> = parse(&file).unwrap().into_iter().filter(|(k, _)| k & ROW_TYPE == COMBINED_MESH).collect();
        assert_eq!(meshes, [of(1), of(7)].concat());
        assert!(parse(&file[..file.len() - 1]).is_err());
    }
}
