// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

use previsibine::cells::WBox;
use previsibine::previs::{Previs, Settings};
use previsibine::scene::{Mesh, Placement, Tri};

/// Two triangles covering the axis-aligned rect `lo..hi` (one extent zero).
fn quad(lo: [f32; 3], hi: [f32; 3]) -> [Tri; 2] {
    let flat = (0..3).find(|&k| lo[k] == hi[k]).expect("a flat rect");
    let (u, w) = ((flat + 1) % 3, (flat + 2) % 3);
    let p = |a: f32, b: f32| {
        let mut v = lo;
        v[u] = a;
        v[w] = b;
        v
    };
    let (a, b, c, d) = (
        p(lo[u], lo[w]),
        p(hi[u], lo[w]),
        p(hi[u], hi[w]),
        p(lo[u], hi[w]),
    );
    [[a, b, c], [a, c, d]]
}

/// A wall on the plane x = 512 from y 0 to 512, z 0 to 256, with a doorway at y 192..320, z 0..192.
fn wall_with_door() -> Mesh {
    let mut tris = Vec::new();
    for (lo, hi) in [
        ([512.0, 0.0, 0.0], [512.0, 192.0, 256.0]),
        ([512.0, 320.0, 0.0], [512.0, 512.0, 256.0]),
        ([512.0, 192.0, 192.0], [512.0, 320.0, 256.0]),
    ] {
        tris.extend(quad(lo, hi));
    }
    Mesh::from_tris(tris)
}

#[test]
fn a_wall_is_a_cell_boundary_and_the_doorway_its_only_portal() {
    let wall = wall_with_door();
    let at = Placement {
        pos: [0.0; 3],
        rot: [0.0; 3],
        scale: 1.0,
    };
    let region = WBox {
        min: [0.0, 0.0, 0.0],
        max: [1024.0, 512.0, 256.0],
    };
    let s = Settings {
        min_occluder: 0.0,
        tile: 256.0,
        ..Settings::default()
    };
    let p = Previs::build(&[(at, &wall)], &[], region, &[], None, || None, None, &s);
    let g = &p.grid;
    let plane = ((512.0 - g.origin[0]) / g.size) as usize;
    // no open cell may straddle the wall plane
    for (i, c) in p
        .partition
        .cells
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.solid)
    {
        let b = p.partition.world_box(g, i);
        let inside_door =
            b.min[1] >= 192.0 - 16.0 && b.max[1] <= 320.0 + 16.0 && b.max[2] <= 192.0 + 16.0;
        assert!(
            !(b.min[0] < 512.0 - 16.0 && b.max[0] > 512.0 + 16.0) || inside_door,
            "cell {i} {:?} crosses the wall",
            c.bounds
        );
    }
    let across: Vec<_> = p
        .portals
        .iter()
        .filter(|q| q.axis == 0 && q.at.abs_diff(plane) <= 1)
        .collect();
    assert!(!across.is_empty(), "the doorway has a portal");
    for q in &across {
        // rect axes are y then z
        let y0 = g.origin[1] + q.lo[0] as f32 * g.size;
        let y1 = g.origin[1] + q.hi[0] as f32 * g.size;
        let z1 = g.origin[2] + q.hi[1] as f32 * g.size;
        assert!(
            y0 >= 192.0 && y1 <= 320.0 && z1 <= 192.0,
            "portal outside the doorway: y {y0}..{y1}, z top {z1}"
        );
    }
    let open_area: f32 = across
        .iter()
        .map(|q| ((q.hi[0] - q.lo[0]) * (q.hi[1] - q.lo[1])) as f32 * g.size * g.size)
        .sum();
    // the doorway is 128 x 192; padding narrows it by up to one voxel on each side
    assert!(open_area >= 96.0 * 160.0, "doorway portal area {open_area}");
}

#[test]
fn cells_over_the_block_cap_split_into_tiles_that_locate_every_cell() {
    // three rooms along x, walls with doorways at x = 512 and 1024
    let wall = wall_with_door();
    let meshes = [
        Placement {
            pos: [0.0; 3],
            rot: [0.0; 3],
            scale: 1.0,
        },
        Placement {
            pos: [512.0, 0.0, 0.0],
            rot: [0.0; 3],
            scale: 1.0,
        },
    ];
    let occluders: Vec<_> = meshes.iter().map(|&at| (at, &wall)).collect();
    let region = WBox {
        min: [0.0, 0.0, 0.0],
        max: [1536.0, 512.0, 256.0],
    };
    let s = Settings {
        min_occluder: 0.0,
        tile: 512.0,
        max_cells: 2,
        // a tile cannot hold the halves of a room in two cells
        max_side: None,
        ..Settings::default()
    };
    let p = Previs::build(&occluders, &[], region, &[], None, || None, None, &s);
    let spec = p.tome_spec(uvd::TomeSpec::for_targets(Vec::new(), s.tile));
    assert!(
        spec.tiles.len() > 1,
        "{} tiles, {} cells, voxel {}",
        spec.tiles.len(),
        spec.tiles[0].cells.len(),
        p.grid.size
    );
    assert!(spec.tiles.iter().all(|t| t.cells.len() <= s.max_cells));
    let data = uvd::encode(&spec).unwrap();
    let t = uvd::Tome::parse(&data).unwrap();
    let loc = uvd::Locator::new(&t).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for c in spec.tiles.iter().flat_map(|t| &t.cells) {
        let centre = std::array::from_fn(|k| (c.min[k] + c.max[k]) * 0.5);
        match loc.locate(centre).unwrap() {
            uvd::Location::Cell { tile, cell } => {
                assert!(seen.insert((tile, cell)), "{centre:?} located twice")
            }
            other => panic!("{centre:?} located as {other:?}"),
        }
    }
    // the far rooms reach each other only through cross-tile faces
    let cross = spec.tiles.iter().enumerate().flat_map(|(i, t)| {
        t.cells.iter().flat_map(move |c| {
            c.faces
                .iter()
                .filter(move |f| f.neighbour.is_some_and(|n| n.tile as usize != i))
        })
    });
    assert!(cross.count() > 0);
}
