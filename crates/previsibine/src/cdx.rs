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
const ROW_TYPE: u64 = 0x7F;

/// A form by the plugin it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormKey {
    /// Without a load order or master index.
    pub id: u32,
    pub plugin: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Interior,
    Exterior { worldspace: FormKey, grid: (i32, i32) },
}

/// The files of one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub cell: FormKey,
    pub location: Location,
    pub combined: Vec<u32>,
    /// The cell its tome is named for: itself, or the centre of its exterior cluster.
    pub tome: Option<FormKey>,
}

/// An index of `entries` for `plugin`, and those left out: a file can only name cells and worldspaces of Fallout4.esm
/// and its own plugin.
pub fn encode<'a>(entries: &'a [Entry], plugin: &str) -> (Vec<u8>, Vec<&'a Entry>) {
    let mut rows = Vec::new();
    let mut unnamed = Vec::new();
    for e in entries {
        match self::rows(e, plugin) {
            Some(r) => rows.extend(r),
            None => unnamed.push(e),
        }
    }
    rows.sort_unstable();
    rows.dedup();
    let mut out = MAGIC.to_vec();
    out.extend((rows.len() as u32).to_le_bytes());
    out.extend(rows.iter().flat_map(|&(k, v)| [k.to_le_bytes(), v.to_le_bytes()]).flatten());
    (out, unnamed)
}

/// The key and value of each row of `entry` in `plugin`'s file, if it can name the cell.
pub fn rows(entry: &Entry, plugin: &str) -> Option<Vec<(u64, u64)>> {
    // the game puts the plugin's own index in place of any but 0
    let id = |f: &FormKey| {
        let index = if f.plugin.eq_ignore_ascii_case("Fallout4.esm") {
            0
        } else if f.plugin.eq_ignore_ascii_case(plugin) {
            1
        } else {
            return None;
        };
        Some(u64::from(index << 24 | f.id & 0xFF_FFFF))
    };
    let cell = id(&entry.cell)?;
    let at = match &entry.location {
        Location::Interior => cell << 32 | INTERIOR,
        Location::Exterior { worldspace, grid: (x, y) } => {
            id(worldspace)? << 32 | u64::from(*x as u32 & 0xFFF) << 20 | u64::from(*y as u32 & 0xFFF) << 8
        }
    };
    let meshes = entry.combined.iter().map(|&key| (at | COMBINED_MESH, cell << 32 | u64::from(key)));
    let tome = entry.tome.iter().map(|t| {
        let folder = bs_crc32(format!("vis\\{}", t.plugin.to_ascii_lowercase()).as_bytes());
        let file = bs_crc32(format!("{:08x}", t.id & 0xFF_FFFF).as_bytes());
        (at | TOME, u64::from(folder) << 32 | u64::from(file))
    });
    Some(meshes.chain(tome).collect())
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
    Ok(rows.filter(|(k, _)| [COMBINED_MESH, TOME].contains(&(k & ROW_TYPE))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: u32, plugin: &str) -> FormKey {
        FormKey { id, plugin: plugin.to_owned() }
    }

    #[test]
    fn rows_of_the_base_game() {
        let interior = Entry {
            cell: form(0x1E47, "Fallout4.esm"),
            location: Location::Interior,
            combined: vec![0x0F5E_D9F3],
            tome: Some(form(0x1E47, "Fallout4.esm")),
        };
        let rows_of = |e, p| rows(e, p).unwrap();
        assert_eq!(rows_of(&interior, "Mod.esp"), [(0x1E47_0000_0086, 0x1E47_0F5E_D9F3), (0x1E47_0000_0087, 0xD055_7C27_8DE9_89F3)]);
        let exterior = Entry {
            cell: form(0xC002, "Fallout4.esm"),
            location: Location::Exterior { worldspace: form(0x3C, "Fallout4.esm"), grid: (-34, 0) },
            combined: vec![0x01B8_656E],
            tome: None,
        };
        assert_eq!(rows_of(&exterior, "Mod.esp"), [(0x3C_FDE0_0006, 0xC002_01B8_656E)]);
    }

    #[test]
    fn files_name_only_the_base_game_and_their_own_plugin() {
        let entry = |plugin| Entry { cell: form(0x7D21, plugin), location: Location::Interior, combined: vec![0x4A_DB53, 0], tome: None };
        let all = [entry("DLCNukaWorld.esm"), entry("Mod.esp")];
        let (file, unnamed) = encode(&all, "dlcnukaworld.esm");
        assert_eq!(unnamed, vec![&all[1]]);
        assert_eq!(parse(&file).unwrap(), [(0x0100_7D21_0000_0086, 0x0100_7D21_0000_0000), (0x0100_7D21_0000_0086, 0x0100_7D21_004A_DB53)]);
        assert!(parse(&file[..file.len() - 1]).is_err());
    }
}
