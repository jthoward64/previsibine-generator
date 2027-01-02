// SPDX-FileCopyrightText: 2026 Asciimov
// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later AND MIT

//! Which combined mesh a reference goes into, by the Creation Kit's rules. Ported from RuntimeBaker's `KeyModel.cpp`.

use std::collections::{HashSet, VecDeque};

use crate::csg::bs_crc32;
use crate::generate::CELL_SIZE;
use crate::scene::Placement;

/// Set in the key of an exterior reference with a bound smaller than [`SMALL`].
pub const SMALL_BIT: u32 = 0x4000_0000;
const SMALL: f64 = 100.0;
/// Set in the key of references whose base is flagged as no occluder.
pub const NON_OCCLUDER_BIT: u32 = 0x8000_0000;

/// A bounding sphere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bound {
    pub centre: [f64; 3],
    pub radius: f64,
}

impl Bound {
    /// The smallest sphere around both; one without a radius counts as empty.
    pub fn merge(self, o: Self) -> Self {
        if self.radius <= 0.0 {
            return o;
        }
        if o.radius <= 0.0 {
            return self;
        }
        let d: [f64; 3] = std::array::from_fn(|k| o.centre[k] - self.centre[k]);
        let dist = d.iter().map(|v| v * v).sum::<f64>().sqrt();
        if dist + o.radius <= self.radius {
            return self;
        }
        if dist + self.radius <= o.radius {
            return o;
        }
        let radius = (dist + self.radius + o.radius) / 2.0;
        let along = (radius - self.radius) / dist;
        Self { centre: std::array::from_fn(|k| self.centre[k] + d[k] * along), radius }
    }
}

/// What decides the keys of a cell's references.
pub enum Place<'a> {
    /// The cell's grid position and its lowest terrain, or the worldspace's default land height where it has none.
    Exterior { grid: (i32, i32), floor: f32 },
    Interior(&'a Rooms),
    /// An interior whose meshes hang on the cell itself.
    Whole,
}

impl Place<'_> {
    /// `room`: the room the reference's record names, which an interior's key follows whatever the bound.
    pub fn key(&self, bound: &Bound, non_occluder: bool, room: Option<u32>) -> u32 {
        match *self {
            Self::Exterior { grid, floor } => exterior(bound, grid, f64::from(floor), non_occluder),
            Self::Whole => flag(non_occluder),
            Self::Interior(rooms) => rooms.named(room).map_or_else(|| interior(bound, rooms, non_occluder), |key| key | flag(non_occluder)),
        }
    }
}

/// The key of a reference in the exterior cell at `grid`, whose lowest terrain is at `floor`: a hash of the boxes its
/// bound touches, of 2 x 2 x 4 that divide the 4096 units above the floor.
fn exterior(bound: &Bound, grid: (i32, i32), floor: f64, non_occluder: bool) -> u32 {
    const HALF: [f64; 3] = [1024.0, 1024.0, 512.0];
    let size = f64::from(CELL_SIZE);
    let origin = [f64::from(grid.0) * size, f64::from(grid.1) * size, floor];
    let touches = |axis: usize, i: usize| {
        let centre = (2 * i + 1) as f64 * HALF[axis];
        (bound.centre[axis] - origin[axis] - centre).abs() <= HALF[axis] + bound.radius
    };
    let mut words = [0u32; 5];
    for (_, word) in words.iter_mut().enumerate().take(4).filter(|&(z, _)| touches(2, z)) {
        for (x, y) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            if touches(0, x) && touches(1, y) {
                *word |= 1 << (3 * x + y);
            }
        }
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let small = if bound.radius < SMALL { SMALL_BIT } else { 0 };
    bs_crc32(&bytes) >> 2 | small | flag(non_occluder)
}

/// A room or portal marker of an interior cell.
#[derive(Debug, Clone)]
pub struct Marker {
    pub form_id: u32,
    pub portal: bool,
    pub placement: Placement,
    pub half_extents: [f32; 3],
    /// Bit 0 of the third byte of its XRMR.
    pub master: bool,
    /// Its XLRM rooms.
    pub linked: Vec<u32>,
}

impl Marker {
    fn contains(&self, p: &[f64; 3]) -> bool {
        let m = self.placement.matrix();
        let d: [f64; 3] = std::array::from_fn(|k| p[k] - f64::from(self.placement.pos[k]));
        (0..3).all(|c| {
            let local = (0..3).map(|r| f64::from(m[r][c]) * d[r]).sum::<f64>() / f64::from(self.placement.scale);
            local.abs() <= f64::from(self.half_extents[c])
        })
    }

    fn volume(&self) -> f32 {
        self.half_extents.iter().product::<f32>() * self.placement.scale.powi(3)
    }
}

/// An interior cell's markers and the key each stands for: a portal or master room its own, another room that of the
/// nearest master its links lead to, either way.
#[derive(Debug, Default)]
pub struct Rooms(Vec<(Marker, u32)>);

impl Rooms {
    pub fn new(mut markers: Vec<Marker>) -> Self {
        // portals before rooms, larger rooms before smaller
        markers.sort_by(|a, b| b.portal.cmp(&a.portal).then(if a.portal { std::cmp::Ordering::Equal } else { b.volume().total_cmp(&a.volume()) }));
        let rooms: Vec<&Marker> = markers.iter().filter(|m| !m.portal).collect();
        let key = |m: &Marker| {
            if m.portal {
                return m.form_id;
            }
            let (mut seen, mut next) = (HashSet::from([m.form_id]), VecDeque::from([m]));
            while let Some(at) = next.pop_front() {
                if at.master {
                    return at.form_id;
                }
                let links = |o: &Marker| at.linked.contains(&o.form_id) || o.linked.contains(&at.form_id);
                next.extend(rooms.iter().filter(|o| links(o) && seen.insert(o.form_id)));
            }
            m.form_id
        };
        let keys: Vec<u32> = markers.iter().map(key).collect();
        Self(markers.into_iter().zip(keys).collect())
    }

    /// The key of the room with that form id.
    fn named(&self, room: Option<u32>) -> Option<u32> {
        self.0.iter().find(|(m, _)| !m.portal && Some(m.form_id) == room).map(|&(_, key)| key)
    }

    /// Whether `key` stands for a room or portal rather than a place outside them.
    pub fn has(&self, key: u32) -> bool {
        self.0.iter().any(|(_, k)| *k == key & !NON_OCCLUDER_BIT)
    }
}

/// The key of a reference in an interior cell: the marker its bound's centre is in, else a hash of the 512 unit cube the
/// centre is in.
fn interior(bound: &Bound, rooms: &Rooms, non_occluder: bool) -> u32 {
    if let Some((_, key)) = rooms.0.iter().find(|(m, _)| m.contains(&bound.centre)) {
        return key | flag(non_occluder);
    }
    // the corner as an unsigned number, so negative ones wrap
    let corner = bound.centre.map(|v| (v.floor() as i64 as u32 & !0x1FF) as f32);
    let bytes: Vec<u8> = corner.iter().flat_map(|v| v.to_le_bytes()).collect();
    bs_crc32(&bytes) >> 2 | flag(non_occluder)
}

fn flag(non_occluder: bool) -> u32 {
    if non_occluder { NON_OCCLUDER_BIT } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(centre: [f64; 3], radius: f64) -> Bound {
        Bound { centre, radius }
    }

    #[test]
    fn exterior_keys_of_diamond_city() {
        let place = Place::Exterior { grid: (0, 0), floor: -2048.0 };
        assert_eq!(place.key(&at([1547.767, 1882.938, -1509.746], 37.253), false, None), 0x5959_CED1);
        assert_eq!(place.key(&at([818.545, 377.833, -1522.253], 85.254), true, None), 0xD959_CED1);
        assert_eq!(place.key(&at([2369.051, 2408.678, -1468.797], 86.43), true, None), 0xF831_AAC9);
    }

    #[test]
    fn interior_keys_of_trinity_tower() {
        let rooms = Rooms::default();
        let place = Place::Interior(&rooms);
        assert_eq!(place.key(&at([-573.394, 3275.422, 1560.354], 39.785), false, None), 0x1E35_6B5B);
        assert_eq!(place.key(&at([1280.0, 2816.0, 1774.104], 198.937), true, None), 0x9223_F6F0);
    }

    #[test]
    fn interior_keys_of_rooms() {
        let marker = |form_id, x: f32, half: f32, linked: &[u32]| Marker {
            form_id,
            portal: false,
            placement: Placement { pos: [x, 0.0, 0.0], rot: [0.0; 3], scale: 1.0 },
            half_extents: [half; 3],
            master: false,
            linked: linked.to_vec(),
        };
        let rooms = Rooms::new(vec![
            marker(1, 0.0, 10.0, &[2]),
            marker(2, 100.0, 10.0, &[]),
            Marker { master: true, ..marker(3, 200.0, 10.0, &[2]) },
            marker(4, 300.0, 10.0, &[]),
            marker(5, 300.0, 40.0, &[]),
            Marker { portal: true, ..marker(6, 210.0, 5.0, &[]) },
        ]);
        assert_eq!([false, true].map(|n| Place::Whole.key(&at([9.0, 0.0, 0.0], 50.0), n, None)), [0, NON_OCCLUDER_BIT]);
        let named = |x: f64, room| Place::Interior(&rooms).key(&at([x, 0.0, 0.0], 50.0), false, room);
        let key = |x: f64| named(x, None);
        assert_eq!(key(0.0), 3, "through room 2 to its master");
        assert_eq!(key(200.0), 3);
        assert_eq!(key(207.0), 6, "a portal before the room it opens");
        assert_eq!(key(300.0), 5, "the larger of two rooms");
        assert!(!rooms.has(key(500.0)));
        assert_eq!(named(300.0, Some(1)), 3, "the room its record names, through to its master");
        assert_eq!(named(500.0, Some(4)), 4);
        assert_eq!(named(207.0, Some(6)), 6, "a portal named is not a room: by the bound");
        assert_eq!(named(300.0, Some(9)), 5, "a room the cell has not: by the bound");
    }

    #[test]
    fn merged_bounds() {
        let (a, b) = (at([0.0; 3], 1.0), at([4.0, 0.0, 0.0], 1.0));
        assert_eq!(a.merge(b), at([2.0, 0.0, 0.0], 3.0));
        assert_eq!(a.merge(at([0.5, 0.0, 0.0], 0.25)), a);
        assert_eq!(at([9.0; 3], 0.0).merge(b), b);
    }
}
