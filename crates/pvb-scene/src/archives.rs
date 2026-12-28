// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Game files from archives and data folders.

use previsibine::asset::AssetSource;
use rayon::prelude::*;

use crate::ba2;

/// Archives, then loose folders (data roots holding `meshes\...`), each winning over those before it.
pub struct Archives(pub Vec<ba2::Archive>, Vec<std::path::PathBuf>);

impl Archives {
    pub fn open(paths: &[String]) -> Result<Self, String> {
        let (dirs, files): (Vec<&String>, Vec<&String>) = paths.iter().partition(|p| std::path::Path::new(p).is_dir());
        let archives = files.into_iter().map(|p| ba2::Archive::open(p)).collect::<Result<_, _>>()?;
        Ok(Self(archives, dirs.into_iter().map(std::path::PathBuf::from).collect()))
    }

    fn loose(&self, path: &str) -> Option<Vec<u8>> {
        let rel = path.replace('\\', "/").to_ascii_lowercase();
        self.1.iter().rev().find_map(|d| std::fs::read(d.join(&rel)).ok())
    }
}

impl AssetSource for Archives {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_all(&[path.to_owned()]).pop().flatten()
    }

    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        self.read_textures(paths, u32::MAX)
    }

    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        let mut wanted = ba2::Wanted::default();
        for (i, p) in paths.iter().enumerate() {
            wanted.entry(ba2::hash(p)).or_insert(i);
        }
        // texture archives hold only DDS files
        let dds = paths.iter().any(|p| p.to_ascii_lowercase().ends_with(".dds"));
        let found: Vec<Vec<(usize, ba2::Loc)>> =
            self.0.par_iter().map(|a| if dds || !a.textures() { a.find(&wanted) } else { Vec::new() }).collect();
        let mut at: Vec<Option<(usize, ba2::Loc)>> = vec![None; paths.len()];
        for (ai, hits) in found.iter().enumerate() {
            for &(i, loc) in hits {
                at[i] = Some((ai, loc));
            }
        }
        paths
            .par_iter()
            .map(|p| {
                if !self.1.is_empty()
                    && let Some(b) = self.loose(p)
                {
                    return Some(b);
                }
                let (ai, loc) = at[wanted[&ba2::hash(p)]]?;
                self.0[ai].extract(loc, max_width)
            })
            .collect()
    }
}
