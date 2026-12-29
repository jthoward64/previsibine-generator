// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reader for Umbra tome files. Layout notes live in `docs/Previs.md`.

mod bits;
mod blocks;
mod blocktree;
mod compact;
mod crc;
mod encode;
mod faces;
mod kdtree;
mod locate;
mod order;
mod records;
mod regrow;
mod relist;
mod runs;
mod tome;
mod write;

pub use bits::BitArray;
pub use blocks::{Block, Face, GateFace, HEADER_WORDS, Node, RECORD_SIZE};
pub use blocktree::{BlockTree, LeafValue};
pub use crc::crc32c;
pub use encode::{
    CellRef, CellSpec, CoarseSpec, DEFAULT_SETTINGS, FaceSpec, Gate, Hints, KdTree, LocatorTree, Target, TileSpec,
    MAX_FACE_CELL, MAX_LOCATOR_NODES, TomeSpec, encode,
};
pub use faces::{FACE_ORDER, FaceTree, FaceTreeData};
pub use kdtree::{KdShape, LEAF, palette_split};
pub use locate::{Location, Locator};
pub use records::{BspNode, FaceRecord, FaceTreeRecord, NodeRecord, Plane};
pub use relist::Above;
pub use runs::{Run, Runs};
pub use tome::{Aabb, HEADER_LEN, SECTION_ORDER, Section, Tome};
pub use write::assemble;

use std::io;

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn read_u32(data: &[u8], off: usize) -> io::Result<u32> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .ok_or_else(|| invalid(format!("read past end at {off:#x}")))
}

fn read_f32(data: &[u8], off: usize) -> io::Result<f32> {
    read_u32(data, off).map(f32::from_bits)
}
