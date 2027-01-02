// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! One cell's visibility structure from its occluders and targets.

use std::collections::HashMap;
use std::path::PathBuf;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::cells::{ListMemo, Node, Partition, Portal, PortalMemo, SolidSum, VBox, WBox, split_boxes, split_tiles, tile_boxes, tile_of};
use crate::gates::{Door, Gates};
use crate::gpu::Gpu;
use crate::scene::{self, Mesh, Placement};
use crate::sight::{Geometry, Sight};
use crate::voxel::{Grid, Heightfield};

pub(crate) const EYES: usize = 262_144;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Voxel edge, the smallest hole that stays open.
    pub voxel: f32,
    /// Voxels below the terrain made solid in each column, sealing gaps in its surface; 0 leaves them.
    pub ground_depth: usize,
    /// Fraction of a voxel face the triangles inside it must cover, along some axis, for it to be solid. Lattices such
    /// as bars stay open.
    pub min_cover: f32,
    /// Occluders whose second-largest extent is below this are ignored, unless closed (see `min_closed_occluder`).
    pub min_occluder: f32,
    /// Occluders smaller than `min_occluder` but with a second-largest extent of at least this are kept when no shape
    /// is see-through and no more than `max_open` of their projection is open ([`Mesh::open_share`]).
    pub min_closed_occluder: f32,
    pub max_open: f32,
    /// An alpha tested material whose diffuse texture has more than this share of its texels below the test reference
    /// is see-through, and its shapes neither occlude nor block oracle rays.
    pub max_cut: f32,
    /// Shapes with holes hide all the same when solid surfaces of their model are close behind those.
    pub backed: bool,
    /// Leave out shapes whose material is marked as no occluder.
    pub non_occluders: bool,
    /// Leave out references whose base is marked as no occluder.
    pub base_non_occluders: bool,
    /// References with physics that can hide something, and so stay put, are listed by their triangles, not about their boxes.
    pub still: bool,
    /// The region is snapped outward to multiples of this.
    pub tile: f32,
    /// Solid voxels a cell may hold inside and still be left open.
    pub speck: u32,
    /// Openings between the same two cells on the same plane are merged into their bounding rect while they lie
    /// within this many voxels of each other; `None` keeps every opening apart.
    pub merge_gap: Option<usize>,
    /// The most of a merged rect that may be closed, as a share of it.
    pub merge_waste: f32,
    /// Openings between two cells grow to their bounding rect inside each square of this many voxels on the plane,
    /// see [`Partition::portals_from`]; `None` leaves them as the voxels have them.
    pub portal_square: Option<usize>,
    /// Written to `f32@B+0x30`, which the runtime grows every portal by; `None` keeps the base tome's.
    pub block_scale: Option<f32>,
    /// Portals are grown by this on each side, within the two cells' shared boundary, to undo the voxels' thickening.
    pub portal_grow: f32,
    /// Cells with more portals than this are halved until none has. The game draws nothing from some views of tomes
    /// whose cells have hundreds of faces; vanilla's largest has 157.
    pub max_portals: usize,
    /// A target is listed in every open cell its box comes within this of, or within a voxel if that is more: a
    /// target inside a solid voxel can be seen from every open cell the voxel borders.
    pub list_margin: f32,
    /// Free components of at most this many voxels enclosed in a cell at most two voxels thick are made solid before
    /// the cells are rebuilt; 0 keeps them.
    pub fill_holes: usize,
    /// Free space thinner than one more than this many voxels is made solid, see [`Grid::seal_thin`]; 0 keeps it.
    pub seal: usize,
    /// Targets whose box is no longer than the first on any side are not drawn from the second away or farther; those
    /// up to the third long, from as much farther as they are longer.
    pub small: Option<(f32, f32, f32)>,
    /// In an interior no target is drawn from farther than the first times the farthest it is seen from, plus the
    /// second, see [`crate::sight::limits`]. Needs a GPU.
    pub sight_limit: Option<(f32, f32)>,
    /// Free space the top of the grid cannot be reached from is made solid, see [`Grid::fill_enclosed`]. For an
    /// exterior only: an interior has no open sky.
    pub fill_enclosed: bool,
    /// Cells are cut at surfaces and into cubes of this many voxels in place of layers, see [`Partition::build`];
    /// `None` keeps the layers.
    pub cube: Option<usize>,
    /// The share of a cube's lines of voxels along one axis that may have solid between free while it stays one cell:
    /// above it something stands across the cube as a wall does, and it is cut.
    pub standing: f32,
    /// Open cells a tile's block may hold. Blocks of about 2050 or more hang the game, and views through tiles of
    /// about 800 or more can draw nothing; CK's tiles hold at most about 100. Small tiles keep the runtime's per-job
    /// coverage pool (1024 units) clear of overflow. Cells at most two voxels thick that hold solid voxels are split
    /// apart while the total stays within this per tile of the first split.
    pub max_cells: usize,
    /// Open cells a block may hold once the sight check has opened cells and portals have halved some: tiles over it
    /// are split. No leaf block of a shipped tome holds more than 95.
    pub cell_cap: usize,
    /// Open cells a tome may hold before refinement, over all its tiles: voxels are coarsened until it fits.
    pub max_total_cells: usize,
    /// Eyes sampled over the floors, and rays cast from each, to check that what they see is drawn; no eyes, no check.
    pub eyes: usize,
    pub eye_rays: usize,
    /// Share of the eyes that are up to how high over the floor in place of at eye height.
    pub eye_high: (f32, f32),
    /// Share of rays passing the back of a one sided surface above which an eye is inside something, and dropped.
    pub eye_back: f32,
    /// Rays each eye casts besides at what eyes near it see and it does not, how many of those it asks and within what
    /// distance, and in how many rounds.
    pub aims: usize,
    pub aim_near: (usize, f32),
    pub aim_rounds: usize,
    /// Least size of a target, over how far off it is, for a ray at it.
    pub aim_size: f32,
    /// Fresh eyes that report what the finished tome hides from them; for tests.
    pub verify: usize,
    /// Where those stand, in place of [`Settings::verify`] spots over the floors.
    pub verify_at: Vec<[f32; 3]>,
    /// Internal tiles get coarse blocks whose cells are no longer than this times the cube root of the tile's
    /// volume, see [`crate::coarse::add`]; `None` writes none.
    pub coarse_side: Option<f32>,
    /// Targets a merged coarse cell may list beyond those of the longer list of the two it is made of.
    pub coarse_extra: usize,
    /// How much of their merged box two cells of a coarse block fill at least: what they leave may be solid, and the
    /// walk takes a cell's whole box for empty.
    pub coarse_fill: f32,
    /// Most a coarse block may hold of the cells of the blocks below it, see [`crate::coarse::add`].
    pub coarse_gain: f32,
    /// Coarse blocks are walked from this share of the distance vanilla's are: the nearer, the fewer cells a far tile
    /// costs and the more its merged cells draw.
    pub coarse_near: f32,
    /// Coarse blocks are walked from no nearer than this many times the runtime's threshold, however small. With a
    /// [`Settings::coarse_near`] of 0 it is the distance of all of them: from there on each view takes the largest blocks it can, and what little more they draw is mostly past what the game has loaded.
    pub coarse_from: f32,
    /// Coarse blocks are walked from no nearer than this many units, whatever [`Settings::threshold`] is: the distances of all
    /// blocks grow alike until the least of them is this. 0 leaves them as they are.
    pub coarse_units: f32,
    /// The highest occlusion threshold the runtime asks the tome with.
    pub threshold: f32,
    /// A closed face is opened when at least this many eye and target pairs are lost behind it; behind one fewer
    /// need, the targets are listed in the cell before it. 1 opens every face a pair needs. What lies past a face
    /// left closed gets no depth written, which hides whatever no tome lists there.
    pub min_pairs: usize,
    /// A closed face a lost pair's eye is within this many units of opens whatever the count.
    pub open_near: f32,
    /// Rays that leave by the tome's sides are checked too, each as a pair of its eye and the square of this many voxels
    /// it leaves by: what they see is in other tomes. 0 opens nothing for them.
    pub outward: usize,
    /// Pairs of an eye count as this many over the eyes in its cell towards [`Settings::min_pairs`], when that is more
    /// than one: few eyes cannot make many pairs. 0 counts every pair once.
    pub few_eyes: usize,
    /// How many pairs one counts as whose eye is in a solid voxel, at least: a camera against a wall. 0 for one.
    pub rock_eyes: usize,
    /// Whether solid cells are opened around the eyes in them: a camera in one starts in some open cell beside it
    /// otherwise, and nothing checks what it sees from there.
    pub rock_cells: bool,
    /// The two counts above are at faces within this many units of the eye.
    pub few_reach: f32,
    /// Whether free voxels someone can stand in, from the floor to the eye, are left by [`Settings::seal`]: a doorway
    /// is thinner than what it seals.
    pub walkable: bool,
    /// [`Settings::min_cover`] of those voxels, when more: someone fits beside what covers less.
    pub walk_cover: f32,
    /// An exit this many rays or fewer aim for is kept whole.
    pub exit_few: u32,
    /// Whether the targets of pairs lost behind exits that stay closed are listed in the cell before the exit.
    pub exit_list: bool,
    /// The most an exit is kept beyond the rays that take it, in units.
    pub exit_margin: f32,
    /// An exit that fewer sample rays than this pass, and under [`Settings::exit_share`] of those aimed at it, is
    /// closed: what so few see through it is too little to walk on for. 1 keeps every exit a ray takes.
    pub exit_rays: u32,
    pub exit_share: f32,
    /// How many standard errors under that share an exit must be to be closed, 0 for none: a few rays say little.
    pub exit_sure: f32,
    /// An exit the two above close is given back when this many eye and target pairs are lost behind it, see
    /// [`crate::repair::reopen`]; 0 gives none back.
    pub exit_need: usize,
    /// Whether solid voxels beside another cell's free ones get a cell of their own, so a camera against a wall
    /// sees the room it is in. Costs about 40% of the tome's bytes.
    pub skins: bool,
    /// Whether the layers of solid voxels at the sides of an open cell are cut off it, see [`Partition::peel`], and a
    /// cell rays then open in solid voxels is one cell of the tome with the cell of its tile it shares the most open
    /// area with: wall voxels go with the side that sees them, not with free voxels behind the wall.
    pub peel: bool,
    /// Open cells longer than this many voxels are halved where the cut leaves both sides alike, see
    /// [`Partition::halve_long`]: the far part of a room is then reached through less of the screen. `None` leaves
    /// them whole.
    pub max_side: Option<usize>,
    /// Open cells are cut while more than this share of the lines between their openings pass through solid inside
    /// them, see [`Partition::cut_blocked`]. `None` leaves them whole.
    pub sight_cut: Option<f32>,
    /// Cells that at least this many rays of a sixteenth of the eyes cross at a surface inside them are cut there, see
    /// [`crate::repair::crossed`], in so many rounds. 0 leaves them whole.
    pub cross_cut: u32,
    pub cross_rounds: usize,
    /// A test of cells of more than one box: [`crate::unions::pair`] merges pairs of neighbouring cells before
    /// encoding, with `true` only those whose union is no box. `None` leaves cells as boxes.
    pub pair_cells: Option<bool>,
    /// Cells of a tile are joined across their openings while the joined cell's box is no longer than this, see
    /// [`crate::unions::rooms`]. `None` leaves cells as boxes.
    pub room_side: Option<f32>,
    /// The least share of the area two cells' boxes share that an opening must be for them to be joined.
    pub room_open: f32,
    /// Targets a joined cell may list beyond those of the longer list of the two it is made of; `None` for any.
    pub room_extra: Option<usize>,
    /// The share of the box around two faces of a joined cell that may be closed when they are made one face.
    pub room_waste: f32,
    /// Sample eyes whose rays say which cells one frame crosses together, for the joining to go by; 0 for none.
    pub room_views: usize,
    /// Targets drawn for nothing that joining two cells may cost per cell it saves walking, see
    /// [`crate::unions::rooms`].
    pub room_cost: f32,
    /// Cells are joined into rooms, over tile planes too, by the views of [`Settings::room_views`] eyes, see
    /// [`crate::knit::knit`]. `None` leaves them.
    pub knit: Option<crate::knit::Knit>,
    /// Cells and portals are joined where sample views walk the tome cheaper for it, see [`crate::meld::meld`]. `None`
    /// leaves them.
    pub meld: Option<crate::meld::Meld>,
    /// Tiles are the boxes [`split_boxes`] makes and cells their connected pieces.
    pub boxes: Option<crate::cells::Boxes>,
    /// Cells are copied by the ways into them, see [`crate::paths::part`], by the rays of the first so many eyes.
    /// `None` leaves each one cell.
    pub paths: Option<(usize, crate::paths::Paths)>,
    /// Whether the ways through doors are gates, shut while the door is closed, see [`crate::gates`].
    pub gates: bool,
    /// The tome is [`crate::fine::build`]'s, and of the rest here only what occluders, targets and coarse blocks go by holds.
    pub fine: Option<crate::fine::Fine>,
    /// Occluders [`crate::fine::build`] leaves out of its voxels, so that cells are cut by the rest alone. `None` for none.
    pub detail: Option<Detail>,
    pub told: Diagnostics,
}

/// What a build tells of itself besides its tome, on stderr or in files.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostics {
    /// The steps of [`crate::fine::build`], with their times and counts.
    pub fine: bool,
    /// Its stages are timed by the CPU time of all threads.
    pub stage_cpu: bool,
    /// Where its voxels are written: a byte each, x fastest, after a line of the origin, voxel side and counts; 1 solid as
    /// rasterised, 2 after the gaps are opened, 4 at the end, and times 8 the [`crate::causes::Cause`]. Then the cell of each in its
    /// tile as a u16, 65535 for none.
    pub voxels: Option<PathBuf>,
    /// The times of [`crate::sight::limits`].
    pub limits: bool,
    /// Eyes whose targets past their limits are printed.
    pub limit_eyes: Vec<[f32; 3]>,
    /// Targets for which what lies between those eyes and them is printed.
    pub limit_ids: Vec<u32>,
    /// Where each target and the bits of its limit are written, in place of building the tome.
    pub limit_list: Option<PathBuf>,
}

/// What stands in rooms and does not part them: furniture, machines, clutter.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Detail {
    /// Lower case starts of model paths, with commas between; empty for every model.
    pub paths: String,
    /// Detail whose second-largest extent is at least this occludes all the same.
    pub large: f32,
    /// As `large`, by its height.
    pub tall: f32,
    /// Whether it stays in the voxels and is left out only of what joining two cells is reckoned to show.
    pub join: bool,
}

impl Detail {
    pub fn has(&self, model: &str, p: &Placement, mesh: &Mesh) -> bool {
        let m = model.to_ascii_lowercase();
        if !self.paths.is_empty() && !self.paths.split(',').any(|s| m.starts_with(s)) {
            return false;
        }
        let mat = p.matrix();
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for v in mesh.tris.iter().flatten().map(|v| p.apply(&mat, *v)) {
            (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(v[k]), hi[k].max(v[k])));
        }
        let tall = hi[2] - lo[2];
        let mut e: [f32; 3] = std::array::from_fn(|k| hi[k] - lo[k]);
        e.sort_by(f32::total_cmp);
        e[1] < self.large && tall < self.tall
    }
}

impl Settings {
    fn need(&self) -> crate::repair::Need {
        crate::repair::Need { pairs: self.min_pairs, near: self.open_near, outward: self.outward, few: self.few_eyes, rock: self.rock_eyes, reach: self.few_reach }
    }

    /// Whether a part hides what is behind it.
    pub fn hides(&self, p: &scene::Part) -> bool {
        scene::opaque(p) || self.backed && p.backed
    }

    /// Whether a part of an occluding mesh fills voxels.
    pub fn solid(&self, p: &scene::Part) -> bool {
        self.hides(p) && !(self.non_occluders && p.non_occluder)
    }

    /// Whether `mesh` placed by `p` is solid enough to occlude.
    pub fn occludes(&self, p: &Placement, mesh: &Mesh) -> bool {
        mesh.bounds().is_some_and(|(lo, hi)| {
            let mut e: [f32; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) * p.scale);
            e.sort_by(f32::total_cmp);
            e[1] >= self.min_occluder || (e[1] >= self.min_closed_occluder
                    && !mesh.parts.iter().any(|p| p.see_through)
                    && mesh.open_share() <= self.max_open)
        })
    }
}

/// What [`Settings::exterior`] and [`Settings::interior`] start from.
impl Default for Settings {
    fn default() -> Self {
        Self {
            voxel: 32.0,
            ground_depth: 0,
            min_cover: 0.5,
            min_occluder: 128.0,
            min_closed_occluder: 128.0,
            max_open: 0.15,
            max_cut: 0.05,
            backed: false,
            non_occluders: false,
            base_non_occluders: false,
            still: false,
            tile: 512.0,
            speck: 16,
            merge_gap: None,
            merge_waste: 1.0,
            portal_square: None,
            fill_enclosed: false,
            cube: None,
            standing: 0.0,
            block_scale: Some(0.0),
            portal_grow: 0.0,
            max_portals: 128,
            list_margin: 16.0,
            fill_holes: 16,
            seal: 0,
            small: None,
            sight_limit: None,
            max_cells: 64,
            cell_cap: 95,
            max_total_cells: 7600,
            eyes: EYES,
            eye_rays: 256,
            eye_high: (0.0, 384.0),
            eye_back: 0.15,
            aims: 0,
            aim_near: (32, 128.0),
            aim_rounds: 1,
            aim_size: 0.0,
            verify: 0,
            verify_at: Vec::new(),
            coarse_side: None,
            coarse_extra: 4,
            coarse_fill: 0.9,
            coarse_gain: 0.5,
            coarse_near: 1.0,
            coarse_from: 0.0,
            coarse_units: 0.0,
            threshold: crate::generate::THRESHOLD,
            min_pairs: 2,
            open_near: 0.0,
            outward: 0,
            few_eyes: 0,
            rock_eyes: 0,
            rock_cells: false,
            few_reach: f32::MAX,
            walkable: false,
            walk_cover: 0.5,
            exit_list: false,
            exit_few: 0,
            exit_margin: 8.0,
            exit_rays: 30,
            exit_share: 0.5,
            exit_sure: 0.0,
            exit_need: 0,
            skins: true,
            peel: false,
            max_side: Some(24),
            sight_cut: None,
            cross_cut: 0,
            cross_rounds: 4,
            pair_cells: None,
            room_side: None,
            room_open: 0.0,
            room_extra: None,
            room_waste: 0.0,
            room_views: 0,
            room_cost: 1.0,
            knit: None,
            meld: None,
            boxes: None,
            paths: None,
            gates: true,
            fine: None,
            detail: None,
            told: Diagnostics::default(),
        }
    }
}

impl Settings {
    /// For an exterior cluster: openings kept apart, the terrain sealed, thin cover and small occluders solid but gaps
    /// left open, blocks grown so a camera on a cell plane still sees past it, coarse blocks for the view from afar, a
    /// face opened for 16 lost pairs (fewer are listed before it) or for two of eyes against a wall, and what the sky
    /// cannot reach made solid with cells cut into cubes, which has more cells before refinement than the layers and
    /// about half the portals.
    pub fn exterior() -> Self {
        Self {
            ground_depth: 4,
            min_cover: 0.05,
            min_occluder: 32.0,
            backed: true,
            speck: 4,
            block_scale: Some(2.0),
            coarse_side: Some(1.0),
            fill_enclosed: true,
            skins: false,
            coarse_fill: 0.0,
            cube: Some(16),
            standing: 0.25,
            max_side: None,
            max_total_cells: 1_000_000,
            gates: false,
            coarse_gain: 1.0,
            coarse_extra: 4,
            coarse_near: 0.5,
            coarse_from: 2.0,
            coarse_units: 8192.0,
            min_pairs: 16,
            outward: 8,
            rock_cells: true,
            rock_eyes: 8,
            few_reach: 64.0,
            walkable: true,
            walk_cover: 0.0,
            exit_list: true,
            exit_few: 64,
            room_side: Some(1024.0),
            room_extra: Some(0),
            room_waste: 0.25,
            exit_rays: 0,
            exit_share: 0.95,
            exit_need: 24,
            small: Some((102.4, 8192.0, 256.0)),
            base_non_occluders: true,
            fine: Some(crate::fine::Fine::exterior()),
            ..Self::default()
        }
    }

    /// Scale of a coarse block whose region is `size` tiles across: it is walked from this many times its size times the threshold.
    pub fn block_scale(&self, size: f32) -> f32 {
        let least = self.coarse_from * self.threshold;
        let more = if least > 0.0 { (self.coarse_units / least).max(1.0) } else { 1.0 };
        self.coarse_near.max(self.coarse_from / size) * more
    }

    pub fn interior() -> Self {
        Self {
            fill_holes: 0,
            speck: 4,
            exit_need: 4,
            exit_list: true,
            min_occluder: 32.0,
            coarse_side: Some(1.0),
            coarse_fill: 0.0,
            coarse_gain: 1.0,
            coarse_extra: 4,
            coarse_from: 2.0,
            coarse_near: 0.5,
            base_non_occluders: true,
            fine: Some(crate::fine::Fine::interior()),
            sight_limit: Some((1.5, 256.0)),
            ..Self::default()
        }
    }
}

pub struct Previs {
    pub grid: Grid,
    pub partition: Partition,
    /// The tile tree the partition was built with, in voxels; leaves name tiles.
    pub tiles: Node,
    pub portals: Vec<Portal>,
    pub lists: Vec<Vec<u32>>,
    /// Wall time of each stage of [`Previs::build`], in order.
    pub stages: Vec<(&'static str, std::time::Duration)>,
    pub portal_grow: f32,
    /// Most cells a tile's block may hold.
    pub cell_cap: usize,
    pub skins: bool,
    pub peel: bool,
    /// Whether [`Settings::boxes`] is set.
    pub boxed: bool,
    /// What each portal's exits need, down its axis then up; empty when every exit is kept whole.
    pub used: Vec<[Option<crate::repair::Rect>; 2]>,
    /// Per portal, down its axis then up: the sample rays aimed at the exit and those through it.
    pub exit_rays: Vec<[[u32; 2]; 2]>,
    /// Each round of checks against what is seen.
    pub checks: Vec<crate::repair::Found>,
    /// What the first round found hidden.
    pub glimpses: Vec<crate::repair::Glimpse>,
    /// Where the sample eyes that were kept stood.
    pub eyes: Vec<[f32; 3]>,
    /// Rays of the first of them, see [`Settings::room_views`].
    pub glances: Vec<crate::sight::Glance>,
}

impl Previs {
    /// Of nothing, for a tome not made of it.
    pub(crate) fn none() -> Self {
        let grid = Grid::new([0.0; 3], [1.0; 3], 1.0);
        let partition = Partition::build(&SolidSum::new(&grid), VBox { lo: [0; 3], hi: grid.dims }, 0, None);
        Self {
            grid,
            partition,
            tiles: Node::Leaf { cell: 0 },
            portals: Vec::new(),
            lists: Vec::new(),
            stages: Vec::new(),
            portal_grow: 0.0,
            cell_cap: 0,
            skins: false,
            peel: false,
            boxed: false,
            used: Vec::new(),
            exit_rays: Vec::new(),
            checks: Vec::new(),
            glimpses: Vec::new(),
            eyes: Vec::new(),
            glances: Vec::new(),
        }
    }
}

/// Rounds of checking and opening, each on the portals the last one left.
const CHECKS: usize = 4;

impl Previs {
    /// `region` is grown to whole tiles and must hold every target and occluder of interest. `ground` is terrain, see
    /// [`Settings::ground_depth`]. `doors` get gates. Fixed targets are listed where their triangles in `shapes` are,
    /// others by their boxes. `spots` are where someone could stand. What `sight` sees is kept in view; it is asked for once needed. Voxels are filled on `gpu` when given.
    #[allow(clippy::too_many_arguments)] // the inputs of one tome
    pub fn build<'g>(
        occluders: &[(Placement, &Mesh)],
        targets: &[WBox],
        region: WBox,
        ground: &[Heightfield],
        doors: &[Door],
        shapes: Option<&Geometry>,
        spots: &[crate::sight::Spot],
        sight: impl FnOnce() -> Option<(Sight, &'g Gpu)>,
        gpu: Option<&Gpu>,
        s: &Settings,
    ) -> Self {
        let mut t = std::time::Instant::now();
        let placed: Vec<(Placement, &Mesh)> = occluders
            .par_iter()
            .filter(|(p, m)| s.occludes(p, m))
            .copied()
            .collect();
        let mut stages = Vec::new();
        let mut lap = |name: &'static str| {
            stages.push((name, t.elapsed()));
            t = std::time::Instant::now();
        };
        let tris = scene::world_tris(&placed, |p| s.solid(p));
        lap("triangles");
        let lo = region.min.map(|v| (v / s.tile).floor() * s.tile);
        let hi = region.max.map(|v| (v / s.tile).ceil() * s.tile);
        // voxels are coarsened until the tome's unrefined cells fit max_total_cells; tiles are then split until each
        // block holds at most max_cells, first on unrefined counts, then again if refinement or portal splits overflow
        let mut voxel = s.voxel;
        let (grid, mut partition, mut from, mut tiles, mut memo, sum, gates) = 'voxels: loop {
            let coarser = voxel * 2.0 <= s.tile;
            let grid = Grid::new(lo, hi, voxel);
            grid.rasterise(&tris, s.min_cover, gpu);
            let stood = s.walkable && s.walk_cover > s.min_cover;
            let mut walk = vec![0u64; if s.walkable && (s.seal > 0 || stood) { (grid.dims.iter().product::<usize>()).div_ceil(64) } else { 0 }];
            for p in spots.iter().take(if walk.is_empty() { 0 } else { spots.len() }) {
                let v = |k: usize, w: f32| (((w - grid.origin[k]) / grid.size).max(0.0) as usize).min(grid.dims[k] - 1);
                let (x, y) = (v(0, p.at[0]), v(1, p.at[1]));
                for z in v(2, p.at[2] - p.above)..=v(2, p.at[2] - (p.above - 160.0).max(0.0) + 16.0) {
                    let i = x + grid.dims[0] * (y + grid.dims[1] * z);
                    walk[i / 64] |= 1 << (i % 64);
                }
            }
            if stood {
                let strict = Grid::new(lo, hi, voxel);
                strict.rasterise(&tris, s.walk_cover, gpu);
                grid.free_as(&strict, &walk);
            }
            grid.fill_below(&grid.below(ground), s.ground_depth);
            grid.seal_thin(s.seal, &walk);
            if s.fill_enclosed {
                grid.fill_enclosed();
            }
            lap("rasterise");
            let full = VBox { lo: [0; 3], hi: grid.dims };
            let step = (s.tile / voxel) as usize;
            let mut sum = SolidSum::new(&grid);
            lap("sum");
            let mut tiles = Node::Leaf { cell: 0 };
            let mut partition = Partition::build(&sum, full, s.speck, s.cube.map(|c| (c, s.standing)));
            if s.fill_holes > 0 {
                for v in partition.small_holes(&grid, s.fill_holes) {
                    grid.set(v);
                }
                sum = SolidSum::new(&grid);
                partition = Partition::build(&sum, full, s.speck, s.cube.map(|c| (c, s.standing)));
            }
            if coarser && partition.open_cells() > s.max_total_cells {
                voxel *= 2.0;
                continue;
            }
            let gates = Gates::new(doors, &grid);
            // each tile is partitioned on its own, once per box
            let mut built: HashMap<VBox, Partition> = HashMap::from([(full, partition)]);
            let mut memo = PortalMemo::default();
            let mut parts = |tiles: &Node| -> Vec<Partition> {
                let boxes = tile_boxes(tiles, full);
                let new: Vec<VBox> = boxes.iter().copied().filter(|b| !built.contains_key(b)).collect();
                built.par_extend(new.into_par_iter().map(|b| (b, Partition::build(&sum, b, s.speck, s.cube.map(|c| (c, s.standing))))));
                boxes.iter().map(|b| built[b].clone()).collect()
            };
            // thin cells are refined up to `room` per tile, which leaves some for halves
            let room = s.max_cells - s.max_cells / 10;
            let over = |n: &[usize], most: usize| -> Vec<usize> { (0..n.len()).filter(|&t| n[t] > most).collect() };
            if let Some(by) = &s.boxes {
                tiles = split_boxes(&sum, &grid, full, by, &gates);
            }
            let mut base = parts(&tiles);
            loop {
                let n: Vec<usize> = base.iter().map(Partition::open_cells).collect();
                if !split_tiles(&mut tiles, full, &over(&n, room), step, &gates) {
                    break;
                }
                base = parts(&tiles);
            }
            lap("partition");
            let mut budget = vec![room; base.len()];
            loop {
                let refined = base
                    .par_iter()
                    .zip(&budget)
                    .map(|(p, &budget)| {
                        let mut p = p.clone();
                        p.refine_thin(&grid, &sum, budget);
                        p
                    })
                    .collect();
                let mut p = Partition::join(&tiles, refined);
                let from = portals_capped(&grid, &mut p, &mut memo, s);
                lap("partition and portals");
                let mut n = vec![0usize; base.len()];
                for c in p.cells.iter().filter(|c| !c.solid) {
                    n[tile_of(&tiles, c.bounds.lo)] += 1;
                }
                let mut full_up = Vec::new();
                for t in over(&n, s.max_cells) {
                    let least = base[t].open_cells();
                    if budget[t] <= least {
                        full_up.push(t);
                    }
                    // halving adds about as many cells again, so aim a little under
                    let over = n[t] - s.max_cells;
                    budget[t] = budget[t].saturating_sub(over + over / 8 + 1).max(least);
                }
                if n.iter().all(|&n| n <= s.max_cells) {
                    fill_tiles(&mut p, &tiles, &n);
                    break 'voxels (grid, p, from, tiles, memo, sum, gates);
                }
                if full_up.is_empty() {
                    continue;
                }
                let old = tile_boxes(&tiles, full);
                if !split_tiles(&mut tiles, full, &full_up, step, &gates) {
                    if coarser {
                        voxel *= 2.0;
                        continue 'voxels;
                    }
                    break 'voxels (grid, p, from, tiles, memo, sum, gates);
                }
                // tiles that were not split keep theirs
                let kept: HashMap<VBox, usize> = old.into_iter().zip(budget).collect();
                budget = tile_boxes(&tiles, full).iter().map(|b| kept.get(b).copied().unwrap_or(room)).collect();
                base = parts(&tiles);
            }
        };
        partition.gates = std::sync::Arc::new(gates);
        if s.max_side.is_some() || s.sight_cut.is_some() || !partition.gates.is_empty() {
            partition.cut_gates(&sum);
            if !partition.gates.is_empty() {
                // its portals are from before the gates
                memo = PortalMemo::default();
            }
            if let Some(limit) = s.sight_cut {
                partition.cut_blocked(&sum, limit);
            }
            if s.peel {
                partition.peel(&sum);
            }
            if let Some(most) = s.max_side {
                partition.halve_long(&sum, most);
            }
            from = portals_capped(&grid, &mut partition, &mut memo, s);
            recap(&grid, &mut partition, &mut tiles, &mut from, s, s.max_cells);
            lap("halve");
        }
        let margin = s.list_margin.max(grid.size);
        let mut list_memo = ListMemo::default();
        let mut list = |p: &Partition| p.lists(&grid, &sum, targets, shapes, margin, &mut list_memo);
        let mut lists = list(&partition);
        lap("lists");
        let mut checks = Vec::new();
        let mut glimpses = Vec::new();
        let mut used = Vec::new();
        let mut exit_rays = Vec::new();
        let sight = sight();
        lap("sight");
        if let Some((sight, gpu)) = &sight {
            if s.cross_cut > 0 {
                let mut n = 0;
                for _ in 0..s.cross_rounds {
                    let over = crate::repair::crossed(&grid, &partition, &from, sight, s.eyes / 16, gpu);
                    let which: Vec<usize> = (0..over.len()).filter(|&c| over[c] >= s.cross_cut).collect();
                    let cut = partition.cut_at_blocks(&sum, &which);
                    if cut == 0 {
                        break;
                    }
                    n += cut;
                    from = portals_capped(&grid, &mut partition, &mut memo, s);
                    recap(&grid, &mut partition, &mut tiles, &mut from, s, s.max_cells);
                }
                if n > 0 {
                    lists = list(&partition);
                }
                lap("cross cut");
            }
            if s.rock_cells && partition.open_around(sight.eyes.iter().filter_map(|e| grid.at(e.at))) > 0 {
                from = portals_capped(&grid, &mut partition, &mut memo, s);
                recap(&grid, &mut partition, &mut tiles, &mut from, s, s.cell_cap);
                lists = list(&partition);
                lap("rock cells");
            }
            let mut left = crate::repair::Check::all(sight.eyes.len());
            for _ in 0..CHECKS {
                let (found, lost) = crate::repair::repair(
                    &grid, &mut partition, &from, &mut lists, sight, &mut left, targets.len(), s.portal_grow, s.need(), gpu,
                );
                if checks.is_empty() {
                    glimpses = lost;
                }
                checks.push(found);
                if found.opened == 0 {
                    break;
                }
                let before = partition.cells.len();
                partition.cut_gates(&sum);
                from = portals_capped(&grid, &mut partition, &mut memo, s);
                recap(&grid, &mut partition, &mut tiles, &mut from, s, s.cell_cap);
                if found.cells == 0 && partition.cells.len() == before {
                    continue;
                }
                let mut fresh = list(&partition);
                for (f, old) in fresh.iter_mut().zip(&lists[..before]) {
                    f.extend(old);
                    f.sort_unstable();
                    f.dedup();
                }
                lists = fresh;
            }
            lap("check");
            let open;
            (used, exit_rays, open) =
                crate::repair::used(&grid, &partition, &from, sight, s.portal_grow, s.exit_margin, crate::repair::Keep { rays: s.exit_rays, share: s.exit_share, sure: s.exit_sure }, s.exit_few, margin, gpu);
            lap("used");
            if s.exit_need > 0 {
                crate::repair::reopen(&grid, &partition, &from, &mut lists, sight, &mut used, &open, targets.len(), s.portal_grow, s.need(), s.exit_need, s.exit_list, gpu);
                lap("reopen");
            }
        }
        let portals: Vec<Portal> = from.into_iter().flatten().collect();
        let views = s.paths.map_or(0, |p| p.0).max(if s.room_side.is_some() || s.knit.is_some() { s.room_views } else { 0 });
        let glances = sight.as_ref().filter(|_| views > 0).map(|(sight, gpu)| sight.glances(gpu, views)).unwrap_or_default();
        let eyes = sight.map(|(sight, _)| sight.eyes.iter().map(|e| e.at).collect()).unwrap_or_default();
        Self { grid, partition, tiles, portals, lists, stages, portal_grow: s.portal_grow, cell_cap: s.cell_cap, skins: s.skins, peel: s.peel, boxed: s.boxes.is_some(), used, exit_rays, checks, glimpses, eyes, glances }
    }
}

/// Portals from each cell's high side, halving cells with more than `max_portals` until none has.
/// Splits the tiles holding more than `most` open cells or more on the tome's faces than a face tree can name, and
/// the cells the new tile planes cross. False if no tile was split.
fn cap_tiles(grid: &Grid, partition: &mut Partition, tiles: &mut Node, s: &Settings, most: usize) -> bool {
    let full = VBox { lo: [0; 3], hi: grid.dims };
    let count = |partition: &Partition, tiles: &Node| {
        let mut n = vec![[0usize; 2]; tile_boxes(tiles, full).len()];
        for c in partition.cells.iter().filter(|c| !c.solid) {
            let b = c.bounds;
            let t = &mut n[tile_of(tiles, b.lo)];
            t[0] += 1;
            // a peeled partition names its sealed cells for others
            t[1] += usize::from(!(s.peel && c.sealed) && (0..3).any(|k| b.lo[k] == 0 || b.hi[k] == grid.dims[k]));
        }
        n
    };
    let n = count(partition, tiles);
    let over: Vec<usize> = (0..n.len()).filter(|&t| n[t][0] > most || n[t][1] > uvd::MAX_FACE_CELL as usize + 1).collect();
    if over.is_empty() || !split_tiles(tiles, full, &over, (s.tile / grid.size) as usize, &partition.gates.clone()) {
        return false;
    }
    partition.conform(tiles);
    let n: Vec<usize> = count(partition, tiles).iter().map(|n| n[0]).collect();
    fill_tiles(partition, tiles, &n);
    true
}

/// A tile needs a cell: one with none of its `n` open, solid throughout, gets one nothing leads to.
fn fill_tiles(partition: &mut Partition, tiles: &Node, n: &[usize]) {
    let mut empty: Vec<bool> = n.iter().map(|&n| n == 0).collect();
    for c in &mut partition.cells {
        if std::mem::take(&mut empty[tile_of(tiles, c.bounds.lo)]) {
            (c.solid, c.sealed) = (false, true);
        }
    }
}

fn merge(p: Vec<Portal>, s: &Settings) -> Vec<Portal> {
    // merging never joins portals of different low cells, so it is per list
    match s.merge_gap {
        Some(gap) => merged(p, gap, s.merge_waste),
        None => p,
    }
}

fn portals_capped(grid: &Grid, partition: &mut Partition, memo: &mut PortalMemo, s: &Settings) -> Vec<Vec<Portal>> {
    let mut from: Vec<Vec<Portal>> = partition.portals_memo(grid, memo, s.portal_square).into_par_iter().map(|p| merge(p, s)).collect();
    cap_portals(grid, partition, &mut from, s);
    from
}

/// Halves cells with over `s.max_portals` portals in `from` until none has, keeping `from` up to date.
fn cap_portals(grid: &Grid, partition: &mut Partition, from: &mut Vec<Vec<Portal>>, s: &Settings) {
    loop {
        let mut count = vec![0usize; partition.cells.len()];
        for p in from.iter().flatten() {
            count[p.cells[0]] += 1;
            count[p.cells[1]] += 1;
        }
        let before = partition.cells.len();
        let mut halved = vec![false; before];
        for c in 0..before {
            halved[c] = count[c] > s.max_portals && partition.halve(c);
        }
        if !halved.contains(&true) {
            return;
        }
        // the halves, and cells with portals into a halved cell, get new portals
        let mut dirty = halved.clone();
        for (a, list) in from.iter().enumerate() {
            dirty[a] |= list.iter().any(|p| halved[p.cells[1]]);
        }
        dirty.resize(partition.cells.len(), true);
        redo(grid, partition, from, &dirty, s);
    }
}

/// The portals of cells marked `dirty` in `from`, which grows to every cell.
fn redo(grid: &Grid, partition: &Partition, from: &mut Vec<Vec<Portal>>, dirty: &[bool], s: &Settings) {
    from.resize(partition.cells.len(), Vec::new());
    let redo: Vec<usize> = (0..dirty.len()).filter(|&c| dirty[c]).collect();
    let fresh: Vec<Vec<Portal>> = redo.par_iter().map(|&c| merge(partition.portals_from(grid, c, s.portal_square), s)).collect();
    for (c, list) in redo.into_iter().zip(fresh) {
        from[c] = list;
    }
}

/// [`cap_tiles`] and [`cap_portals`] until no tile has over `most` open cells, keeping `from` up to date: a cell's
/// portals are on its high faces, so only cells cut or opened and those across their low faces get new ones.
fn recap(grid: &Grid, partition: &mut Partition, tiles: &mut Node, from: &mut Vec<Vec<Portal>>, s: &Settings, most: usize) {
    loop {
        let was: Vec<(VBox, bool)> = partition.cells.iter().map(|c| (c.bounds, c.solid)).collect();
        if !cap_tiles(grid, partition, tiles, s, most) {
            return;
        }
        let cells = &partition.cells;
        let changed: Vec<usize> =
            (0..cells.len()).into_par_iter().filter(|&c| was.get(c).is_none_or(|&(b, solid)| b != cells[c].bounds || solid != cells[c].solid)).collect();
        let mut dirty = vec![false; cells.len()];
        let mut below = Vec::new();
        for &c in &changed {
            dirty[c] = true;
            let b = cells[c].bounds;
            for k in (0..3).filter(|&k| b.lo[k] > 0) {
                below.clear();
                partition.cells_in(&b.with(k, b.lo[k] - 1, b.lo[k]), &mut below);
                for &nb in &below {
                    dirty[nb] = true;
                }
            }
        }
        redo(grid, partition, from, &dirty, s);
        cap_portals(grid, partition, from, s);
    }
}

fn merged(portals: Vec<Portal>, gap: usize, waste: f32) -> Vec<Portal> {
    let area = |lo: [usize; 2], hi: [usize; 2]| (hi[0] - lo[0]) * (hi[1] - lo[1]);
    // with the open area of each, which stays exact as the openings of a cell never overlap
    let mut by: std::collections::BTreeMap<([usize; 2], usize, usize, Option<u32>), Vec<(Portal, usize)>> = Default::default();
    for p in portals {
        by.entry((p.cells, p.axis, p.at, p.gate)).or_default().push((p, area(p.lo, p.hi)));
    }
    let near = |a: &Portal, b: &Portal| {
        (0..2).all(|i| a.lo[i].saturating_sub(b.hi[i]) <= gap && b.lo[i].saturating_sub(a.hi[i]) <= gap)
    };
    let mut out = Vec::new();
    for mut group in by.into_values() {
        let mut i = 0;
        while i < group.len() {
            let joined = (i + 1..group.len()).find_map(|j| {
                let ((p, a), (q, b)) = (&group[i], &group[j]);
                let (lo, hi) = (std::array::from_fn(|k| p.lo[k].min(q.lo[k])), std::array::from_fn(|k| p.hi[k].max(q.hi[k])));
                let whole = area(lo, hi);
                (near(p, q) && (whole - (a + b)) as f32 <= waste * whole as f32).then_some((j, lo, hi, a + b))
            });
            match joined {
                Some((j, lo, hi, open)) => {
                    group.swap_remove(j);
                    let (p, a) = &mut group[i];
                    (p.lo, p.hi, *a) = (lo, hi, open);
                    i = 0;
                }
                None => i += 1,
            }
        }
        out.extend(group.into_iter().map(|(p, _)| p));
    }
    out
}

impl Previs {
    /// Per cell, the cell its cell of the tome is named for, see [`Settings::peel`] and [`Settings::boxes`].
    fn joined(&self) -> Vec<usize> {
        let cells = &self.partition.cells;
        let mut name: Vec<usize> = (0..cells.len()).collect();
        if self.boxed {
            fn top(name: &mut [usize], mut c: usize) -> usize {
                while name[c] != c {
                    name[c] = name[name[c]];
                    c = name[c];
                }
                c
            }
            // sealed cells are cut out of walls: joined, they would let one side of a wall into the other
            let free = |i: usize| !cells[i].solid && !cells[i].sealed;
            for p in self.portals.iter().filter(|p| p.gate.is_none()) {
                let [a, b] = p.cells;
                if free(a) && free(b) && tile_of(&self.tiles, cells[a].bounds.lo) == tile_of(&self.tiles, cells[b].bounds.lo) {
                    let (a, b) = (top(&mut name, a), top(&mut name, b));
                    name[a.max(b)] = a.min(b);
                }
            }
            name = (0..cells.len()).map(|c| top(&mut name, c)).collect();
        }
        if !self.peel && !self.boxed {
            return name;
        }
        let tile = |i: usize| tile_of(&self.tiles, cells[i].bounds.lo);
        let open = |i: usize| !cells[i].solid;
        let carved: Vec<bool> = cells.iter().map(|c| !c.solid && c.sealed).collect();
        let mut shared: HashMap<(usize, usize), usize> = HashMap::new();
        for (i, p) in self.portals.iter().enumerate() {
            let [a, b] = p.cells;
            if p.gate.is_some() || !open(a) || !open(b) || tile(a) != tile(b) || self.used.get(i).is_some_and(|u| u[0].is_none() && u[1].is_none()) {
                continue;
            }
            let area = (p.hi[0] - p.lo[0]) * (p.hi[1] - p.lo[1]);
            for (c, d) in [(a, b), (b, a)] {
                if carved[c] {
                    *shared.entry((c, d)).or_default() += area;
                }
            }
        }
        let mut best: HashMap<usize, (bool, usize, usize)> = HashMap::new();
        for ((c, d), area) in shared {
            let key = (!carved[d], area, d);
            let e = best.entry(c).or_insert(key);
            *e = (*e).max(key);
        }
        fn find(name: &mut [usize], mut c: usize) -> usize {
            while name[c] != c {
                name[c] = name[name[c]];
                c = name[c];
            }
            c
        }
        let mut links: Vec<(usize, usize)> = best.into_iter().map(|(c, (_, _, d))| (c, d)).collect();
        links.sort_unstable();
        for (c, d) in links {
            let (c, d) = (find(&mut name, c), find(&mut name, d));
            // a cell with free voxels names the group
            match (carved[c], c == d) {
                (_, true) => {}
                (true, _) => name[c] = d,
                (false, _) => name[d] = c,
            }
        }
        (0..cells.len()).map(|c| find(&mut name, c)).collect()
    }

    /// The tome for this structure, one tile per leaf of [`Previs::tiles`]. `base` supplies targets (in list order),
    /// settings, hints and its first tile's block scale; its tile tree and tiles are replaced.
    pub fn tome_spec(&self, mut base: uvd::TomeSpec) -> uvd::TomeSpec {
        let g = &self.grid;
        let cells = &self.partition.cells;
        let n_tiles = tile_boxes(&self.tiles, VBox { lo: [0; 3], hi: g.dims }).len();
        let tile = |i: usize| tile_of(&self.tiles, cells[i].bounds.lo);
        // per tile, cells on the tome boundary first: 0xA8 face trees name cells in at most 7 bits
        let on_edge = |i: usize| (0..3).any(|k| cells[i].bounds.lo[k] == 0 || cells[i].bounds.hi[k] == g.dims[k]);
        let name = self.joined();
        let mut parts: Vec<Vec<usize>> = vec![Vec::new(); cells.len()];
        for i in (0..cells.len()).filter(|&i| !cells[i].solid) {
            parts[name[i]].push(i);
        }
        let on_edge = |i: usize| parts[i].iter().any(|&j| on_edge(j));
        let mut open: Vec<Vec<usize>> = vec![Vec::new(); n_tiles];
        for i in (0..cells.len()).filter(|&i| !parts[i].is_empty() && on_edge(i)) {
            open[tile(i)].push(i);
        }
        for i in (0..cells.len()).filter(|&i| !parts[i].is_empty() && !on_edge(i)) {
            open[tile(i)].push(i);
        }
        let mut index = vec![None; cells.len()];
        for (t, list) in open.iter().enumerate() {
            for (n, &i) in list.iter().enumerate() {
                for &j in &parts[i] {
                    index[j] = Some(uvd::CellRef { tile: t as u32, cell: n as u16 });
                }
            }
        }
        let w = |k: usize, v: usize| g.origin[k] + v as f32 * g.size;
        let mut specs: Vec<Vec<uvd::CellSpec>> = open
            .par_iter()
            .map(|list| {
                list.iter()
                    .map(|&i| {
                        let b = self.partition.world_box(g, i);
                        let mut spec = uvd::CellSpec { min: b.min, max: b.max, faces: Vec::new(), targets: self.lists[i].clone() };
                        for &j in parts[i].iter().filter(|&&j| j != i) {
                            let b = self.partition.world_box(g, j);
                            spec.min = std::array::from_fn(|k| spec.min[k].min(b.min[k]));
                            spec.max = std::array::from_fn(|k| spec.max[k].max(b.max[k]));
                            spec.targets.extend(&self.lists[j]);
                        }
                        if parts[i].len() > 1 {
                            spec.targets.sort_unstable();
                            spec.targets.dedup();
                        }
                        spec
                    })
                    .collect()
            })
            .collect();
        let mut gates: Vec<uvd::Gate> = Vec::new();
        let mut doors: Vec<u32> = Vec::new();
        let mut known: HashMap<(u32, [[u32; 3]; 2]), u32> = HashMap::new();
        for (i, p) in self.portals.iter().enumerate() {
            let (Some(a), Some(b)) = (index[p.cells[0]], index[p.cells[1]]) else { continue };
            if a == b {
                continue;
            }
            let k = p.axis;
            let (u, v) = ((k + 1) % 3, (k + 2) % 3);
            let (lo, hi) = p.world(g, &cells[p.cells[0]].bounds, &cells[p.cells[1]].bounds, [u, v], self.portal_grow);
            let plane = w(k, p.at);
            let rect = |(lo, hi): crate::repair::Rect| [(lo[0], hi[0]), (lo[1], hi[1])];
            for (from, to, side) in [(a, b, 1u8), (b, a, 0u8)] {
                let used = self.used.get(i).map_or(Some((lo, hi)), |u| u[usize::from(side)]).map(rect);
                let faces = &mut specs[from.tile as usize][usize::from(from.cell)].faces;
                let face = |rect| uvd::FaceSpec { axis: k as u8, side, neighbour: Some(to), plane, rect, gate: None };
                debug_assert!(p.gate.is_none() || from.tile == to.tile, "a tile ends at a door");
                let Some(set) = p.gate.filter(|_| from.tile == to.tile) else {
                    faces.extend(used.map(face));
                    continue;
                };
                // kept however few rays take it: it costs nothing while the door is closed
                let (shut, left) = self.partition.gates.parts(set, rect((lo, hi)), used);
                for (id, rect) in shut {
                    let mut aabb = uvd::Aabb { min: [plane; 3], max: [plane; 3] };
                    for (a, r) in [u, v].into_iter().zip(rect) {
                        (aabb.min[a], aabb.max[a]) = r;
                    }
                    let id = id & 0xFF_FFFF;
                    let gate = *known.entry((id, [aabb.min, aabb.max].map(|p| p.map(f32::to_bits)))).or_insert_with(|| {
                        let door = doors.iter().position(|&d| d == id).unwrap_or_else(|| {
                            doors.push(id);
                            doors.len() - 1
                        });
                        gates.push(uvd::Gate { doors: vec![door as u32], aabb });
                        gates.len() as u32 - 1
                    });
                    faces.push(uvd::FaceSpec { gate: Some(gate), ..face(rect) });
                }
                faces.extend(left.into_iter().map(face));
            }
        }
        for (t, list) in open.iter().enumerate() {
            for (ci, i) in list.iter().enumerate().flat_map(|(ci, &i)| parts[i].iter().map(move |&j| (ci, j))) {
                let b = cells[i].bounds;
                for k in 0..3 {
                    let (u, v) = ((k + 1) % 3, (k + 2) % 3);
                    let rect = [(w(u, b.lo[u]), w(u, b.hi[u])), (w(v, b.lo[v]), w(v, b.hi[v]))];
                    for (side, at, edge) in [(0u8, b.lo[k], 0), (1u8, b.hi[k], g.dims[k])] {
                        if at == edge {
                            specs[t][ci].faces.push(uvd::FaceSpec {
                                axis: k as u8,
                                side,
                                neighbour: None,
                                plane: w(k, at),
                                rect,
                                gate: None,
                            });
                        }
                    }
                }
            }
        }
        // A camera by a surface can stand in a solid voxel whose free neighbours are another cell's. Each cell's such
        // voxels are a cell of their own that nothing leads into: it leads to the cells of those neighbours and lists
        // what they and the cell list.
        let skin = Grid::new(g.origin, std::array::from_fn(|k| g.origin[k] + g.dims[k] as f32 * g.size), g.size);
        let mut skins: Vec<Option<u32>> = vec![None; cells.len()];
        let skin = {
            let labels = if self.skins { self.partition.labels(g.dims) } else { Vec::new() };
            let at = |v: [usize; 3]| v[0] + g.dims[0] * (v[1] + g.dims[1] * v[2]);
            // per cell, the box of its skin and per (cell led to, axis, side, plane) the bounds of the voxel faces
            type Exits = std::collections::BTreeMap<(usize, usize, u8, usize), [usize; 4]>;
            type Found = std::collections::BTreeMap<usize, (VBox, Exits)>;
            let around = |a: VBox, b: VBox| VBox { lo: std::array::from_fn(|k| a.lo[k].min(b.lo[k])), hi: std::array::from_fn(|k| a.hi[k].max(b.hi[k])) };
            let layer = |z: usize| {
                let mut found = Found::default();
                for y in 0..g.dims[1] {
                    for x in (0..g.dims[0]).filter(|&x| g.get([x, y, z])) {
                        let v = [x, y, z];
                        let c = labels[at(v)] as usize;
                        let free: Vec<(usize, u8, usize)> = (0..6)
                            .filter_map(|f| {
                                let (k, side) = (f / 2, (f % 2) as u8);
                                let mut u = v;
                                u[k] = if side == 1 { v[k] + 1 } else { v[k].checked_sub(1)? };
                                let d = (u[k] < g.dims[k] && !g.get(u)).then(|| labels[at(u)] as usize)?;
                                (index[d].is_some() && !cells[d].sealed).then_some((k, side, d))
                            })
                            .collect();
                        if free.iter().all(|&(_, _, d)| name[d] == name[c]) {
                            continue;
                        }
                        skin.set(v);
                        let (b, exits) = found.entry(c).or_insert((VBox { lo: v, hi: v.map(|c| c + 1) }, Exits::new()));
                        *b = around(*b, VBox { lo: v, hi: v.map(|c| c + 1) });
                        for (k, side, d) in free {
                            let (i, j) = (v[(k + 1) % 3], v[(k + 2) % 3]);
                            let r = exits.entry((d, k, side, v[k] + usize::from(side))).or_insert([i, i, j, j]);
                            *r = [r[0].min(i), r[1].max(i), r[2].min(j), r[3].max(j)];
                        }
                    }
                }
                found
            };
            // bounds alone, so in any order
            let found = (0..if self.skins { g.dims[2] } else { 0 }).into_par_iter().map(layer).reduce(Found::default, |a, b| {
                let (mut a, b) = if a.len() < b.len() { (b, a) } else { (a, b) };
                for (c, (b, exits)) in b {
                    let Some((all, to)) = a.get_mut(&c) else {
                        a.insert(c, (b, exits));
                        continue;
                    };
                    *all = around(*all, b);
                    for (key, r) in exits {
                        let m = to.entry(key).or_insert(r);
                        *m = [m[0].min(r[0]), m[1].max(r[1]), m[2].min(r[2]), m[3].max(r[3])];
                    }
                }
                a
            });
            // a tile's skins share the cells its block has left
            // of what the cells led to list, a skin lists what reaches its own voxels: the rest is drawn from them
            let sum = if self.skins { SolidSum::new(&skin) } else { SolidSum::free(g.dims) };
            let near = |c: usize, t: u32| {
                let (a, b) = (&base.targets[t as usize].aabb, &cells[c].bounds);
                let lo: [usize; 3] = std::array::from_fn(|k| (((a.min[k] - g.origin[k]) / g.size).floor() as isize - 1).max(b.lo[k] as isize) as usize);
                let hi: [usize; 3] = std::array::from_fn(|k| (((a.max[k] - g.origin[k]) / g.size).ceil() as isize + 1).min(b.hi[k] as isize).max(0) as usize);
                (0..3).all(|k| lo[k] < hi[k]) && sum.count(&VBox { lo, hi }) > 0
            };
            let mut by_tile: Vec<Vec<(usize, VBox, Exits, Vec<u32>)>> = vec![Vec::new(); n_tiles];
            let listed: Vec<Vec<u32>> = found
                .par_iter()
                .map(|(&c, (_, exits))| {
                    let mut targets: Vec<u32> = exits.keys().map(|&(d, ..)| d).chain([c]).flat_map(|d| self.lists[d].iter().copied()).collect();
                    targets.sort_unstable();
                    targets.dedup();
                    targets.retain(|&t| near(c, t));
                    targets
                })
                .collect();
            for ((c, (b, exits)), targets) in found.into_iter().zip(listed) {
                by_tile[tile(c)].push((c, b, exits, targets));
            }
            for (t, found) in by_tile.into_iter().enumerate() {
                // the skins of one cell are one
                let mut whose: Vec<usize> = found.iter().map(|f| name[f.0]).collect();
                whose.sort_unstable();
                whose.dedup();
                let slots = self.cell_cap.saturating_sub(specs[t].len()).min(whose.len());
                let mut merged: Vec<Option<(VBox, Exits, Vec<u32>)>> = vec![None; slots];
                for (c, b, exits, targets) in found.iter().take(if slots == 0 { 0 } else { usize::MAX }) {
                    let slot = whose.partition_point(|&w| w < name[*c]) * slots / whose.len();
                    skins[*c] = Some((specs[t].len() + slot) as u32);
                    let (mb, me, mt) = merged[slot].get_or_insert((*b, Exits::new(), Vec::new()));
                    mt.extend(targets);
                    *mb = VBox { lo: std::array::from_fn(|k| mb.lo[k].min(b.lo[k])), hi: std::array::from_fn(|k| mb.hi[k].max(b.hi[k])) };
                    for (key, r) in exits {
                        let m = me.entry(*key).or_insert(*r);
                        *m = [m[0].min(r[0]), m[1].max(r[1]), m[2].min(r[2]), m[3].max(r[3])];
                    }
                }
                for (b, exits, mut targets) in merged.into_iter().flatten() {
                    targets.sort_unstable();
                    targets.dedup();
                    let faces = exits
                        .iter()
                        .map(|(&(d, k, side, plane), r)| uvd::FaceSpec {
                            axis: k as u8,
                            side,
                            neighbour: index[d],
                            plane: w(k, plane),
                            rect: [(w((k + 1) % 3, r[0]), w((k + 1) % 3, r[1] + 1)), (w((k + 2) % 3, r[2]), w((k + 2) % 3, r[3] + 1))],
                            gate: None,
                        })
                        .collect();
                    specs[t].push(uvd::CellSpec { min: std::array::from_fn(|k| w(k, b.lo[k])), max: std::array::from_fn(|k| w(k, b.hi[k])), faces, targets });
                }
            }
            sum
        };
        // a camera in a solid or sealed cell starts in the open cell of its tile that shares the most of a face with it
        let index: Vec<_> = index.into_iter().zip(cells).map(|(i, c)| i.filter(|_| !c.sealed)).collect();
        let shared = |a: &VBox, b: &VBox| {
            let o: [usize; 3] = std::array::from_fn(|k| a.hi[k].min(b.hi[k]).saturating_sub(a.lo[k].max(b.lo[k])));
            // the area of the face they share, 0 unless they meet on one
            (0..3)
                .filter(|&k| a.hi[k] == b.lo[k] || b.hi[k] == a.lo[k])
                .map(|k| o[(k + 1) % 3] * o[(k + 2) % 3])
                .max()
                .unwrap_or(0)
        };
        let index: Vec<_> = (0..cells.len())
            .into_par_iter()
            .map(|i| {
                index[i].or_else(|| {
                    let b = cells[i].bounds;
                    let around = VBox { lo: b.lo.map(|v| v.saturating_sub(1)), hi: std::array::from_fn(|k| (b.hi[k] + 1).min(g.dims[k])) };
                    let mut near = Vec::new();
                    self.partition.cells_in(&around, &mut near);
                    near.into_iter()
                        .filter(|&j| index[j].is_some() && tile(j) == tile(i) && shared(&b, &cells[j].bounds) > 0)
                        .max_by_key(|&j| shared(&b, &cells[j].bounds))
                        .and_then(|j| index[j])
                })
            })
            .collect();
        struct Locate<'a> {
            g: &'a Grid,
            cells: &'a [crate::cells::Cell],
            index: &'a [Option<uvd::CellRef>],
            skins: &'a [Option<u32>],
            skin: &'a SolidSum,
        }
        impl Locate<'_> {
            fn split(&self, axis: usize, at: usize, lo: uvd::LocatorTree, hi: uvd::LocatorTree) -> uvd::LocatorTree {
                uvd::KdTree::Split { axis: axis as u8, pos: self.g.origin[axis] + at as f32 * self.g.size, lo: Box::new(lo), hi: Box::new(hi) }
            }

            fn tree(&self, n: &Node) -> uvd::LocatorTree {
                match n {
                    Node::Leaf { cell } => {
                        let own = self.index[*cell].map(|r| u32::from(r.cell));
                        self.skins[*cell].map_or(uvd::KdTree::Leaf(own), |skin| self.part(self.cells[*cell].bounds, own, skin))
                    }
                    Node::Split { axis, at, children } => self.split(*axis, *at, self.tree(&children[0]), self.tree(&children[1])),
                }
            }

            /// `b` of a cell `own`, its skin voxels parted off as cell `skin`: cut where the larger side is all one.
            fn part(&self, b: VBox, own: Option<u32>, skin: u32) -> uvd::LocatorTree {
                let whole = |v: &VBox| [0, v.volume()].contains(&(self.skin.count(v) as usize));
                if whole(&b) {
                    return uvd::KdTree::Leaf(if self.skin.count(&b) == 0 { own } else { Some(skin) });
                }
                let sides = |&(k, at): &(usize, usize)| [b.with(k, b.lo[k], at), b.with(k, at, b.hi[k])];
                let (k, at) = (0..3)
                    .flat_map(|k| (b.lo[k] + 1..b.hi[k]).map(move |at| (k, at)))
                    .max_by_key(|cut| {
                        let (k, at) = *cut;
                        let one = sides(cut).iter().filter(|v| whole(v)).map(VBox::volume).max().unwrap_or(0);
                        (one, b.extent(k), (at - b.lo[k]).min(b.hi[k] - at))
                    })
                    .expect("a box of both is over a voxel");
                let [lo, hi] = sides(&(k, at));
                self.split(k, at, self.part(lo, own, skin), self.part(hi, own, skin))
            }
        }
        let locate = Locate { g, cells, index: &index, skins: &skins, skin: &skin };
        fn tree(n: &Node, g: &Grid) -> uvd::KdTree<u32> {
            match n {
                Node::Leaf { cell } => uvd::KdTree::Leaf(*cell as u32),
                Node::Split { axis, at, children } => uvd::KdTree::Split {
                    axis: *axis as u8,
                    pos: g.origin[*axis] + *at as f32 * g.size,
                    lo: Box::new(tree(&children[0], g)),
                    hi: Box::new(tree(&children[1], g)),
                },
            }
        }
        base.aabb = uvd::Aabb {
            min: g.origin,
            max: std::array::from_fn(|k| g.origin[k] + g.dims[k] as f32 * g.size),
        };
        let block_scale = base.tiles.first().map_or(16.0, |t| t.block_scale);
        (base.doors, base.gates) = (doors, gates);
        base.tree = tree(&self.tiles, g);
        base.tiles = self
            .partition
            .tile_roots(&self.tiles)
            .into_par_iter()
            .zip(specs)
            .map(|(root, cells)| uvd::TileSpec { cells, locator: locate.tree(root), block_scale })
            .collect();
        base
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;

    #[test]
    fn blocks_begin_at_the_same_distance_whatever_the_threshold() {
        let near = |s: &Settings, size: f32| size * s.block_scale(size) * s.threshold;
        let of = |threshold: f32, coarse_units: f32| Settings { threshold, coarse_units, ..Settings::exterior() };
        for (threshold, units, least) in [(768.0, 0.0, 1536.0), (768.0, 4096.0, 4096.0), (768.0, 8192.0, 8192.0), (2048.0, 8192.0, 8192.0), (4096.0, 8192.0, 8192.0), (8192.0, 8192.0, 16384.0)] {
            let s = of(threshold, units);
            let got = [1.0, 2.0, 4.0, 16.0].map(|size| near(&s, size));
            let want = [least, least, least, 4.0 * least];
            assert!(got.iter().zip(want).all(|(a, b)| (a / b - 1.0).abs() < 1e-5), "{threshold} {units}: {got:?}");
        }
        assert_eq!(of(4096.0, 8192.0).block_scale(1.0), of(4096.0, 0.0).block_scale(1.0));
    }

    #[test]
    fn blocks_inside_are_by_the_threshold_alone() {
        let s = Settings::interior();
        assert_eq!([1.0, 4.0, 16.0].map(|size| s.block_scale(size)), [2.0, 0.5, 0.5]);
    }
}
