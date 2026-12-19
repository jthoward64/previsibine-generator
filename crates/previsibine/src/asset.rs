// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

/// Game files by data-relative path (`meshes\...`), resolved as the game resolves them.
pub trait AssetSource: Sync {
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}
