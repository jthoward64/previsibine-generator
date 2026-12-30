// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What tomes and combined meshes are built with: the defaults of exteriors or interiors, and the environment over them.

use previsibine::knit::Knit;
use previsibine::meld::Meld;
use previsibine::paths::Paths;
use previsibine::precombine::Join;
use previsibine::previs::{Diagnostics, Settings};

use crate::merge;

pub struct Kind {
    /// What `PVB_` stands for in the names of its variables.
    prefix: &'static str,
    tome: fn() -> Settings,
    join: fn() -> Join,
}

const EXTERIOR: Kind = Kind { prefix: "PVB_", tome: Settings::exterior, join: Join::exterior };
const INTERIOR: Kind = Kind { prefix: "PVB_INT_", tome: Settings::interior, join: Join::interior };

impl Kind {
    pub fn of(exterior: bool) -> Self {
        if exterior { EXTERIOR } else { INTERIOR }
    }

    fn var(&self, k: &str) -> Option<String> {
        std::env::var(k.replacen("PVB_", self.prefix, 1)).ok()
    }

    fn num(&self, k: &str) -> Option<f64> {
        self.var(k)?.parse().ok()
    }

    pub fn tome(&self) -> Settings {
        self.over((self.tome)())
    }

    /// `d` with what the environment overrides.
    pub fn over(&self, d: Settings) -> Settings {
        let env = |k: &str| self.num(k);
        Settings {
            speck: env("PVB_SPECK").map_or(d.speck, |v| v as u32),
            min_occluder: env("PVB_MIN_OCCLUDER").map_or(d.min_occluder, |v| v as f32),
            min_closed_occluder: env("PVB_MIN_CLOSED_OCCLUDER").map_or(d.min_closed_occluder, |v| v as f32),
            max_open: env("PVB_MAX_OPEN").map_or(d.max_open, |v| v as f32),
            max_cut: env("PVB_MAX_CUT").map_or(d.max_cut, |v| v as f32),
            backed: env("PVB_BACKED").map_or(d.backed, |v| v != 0.0),
            non_occluders: env("PVB_NON_OCCLUDERS").map_or(d.non_occluders, |v| v != 0.0),
            base_non_occluders: env("PVB_BASE_NON_OCCLUDERS").map_or(d.base_non_occluders, |v| v != 0.0),
            still: env("PVB_STILL").map_or(d.still, |v| v > 0.0),
            min_cover: env("PVB_MIN_COVER").map_or(d.min_cover, |v| v as f32),
            voxel: env("PVB_VOXEL").map_or(d.voxel, |v| v as f32),
            ground_depth: env("PVB_GROUND_DEPTH").map_or(d.ground_depth, |v| v as usize),
            portal_grow: env("PVB_PORTAL_GROW").map_or(d.portal_grow, |v| v as f32),
            max_portals: env("PVB_MAX_PORTALS").map_or(d.max_portals, |v| v as usize),
            list_margin: env("PVB_LIST_MARGIN").map_or(d.list_margin, |v| v as f32),
            block_scale: env("PVB_BLOCK_SCALE").map(|v| v as f32).or(d.block_scale),
            // negative: no merging
            merge_gap: env("PVB_MERGE_GAP").map_or(d.merge_gap, |v| (v >= 0.0).then_some(v as usize)),
            merge_waste: env("PVB_MERGE_WASTE").map_or(d.merge_waste, |v| v as f32),
            portal_square: env("PVB_PORTAL_SQUARE").map_or(d.portal_square, |v| (v > 1.0).then_some(v as usize)),
            cube: env("PVB_CUBE").map_or(d.cube, |v| (v > 0.0).then_some(v as usize)),
            standing: env("PVB_STANDING").map_or(d.standing, |v| v as f32),
            fill_enclosed: env("PVB_FILL_ENCLOSED").map_or(d.fill_enclosed, |v| v > 0.0),
            // not positive: no coarse blocks
            coarse_side: env("PVB_COARSE_SIDE").map_or(d.coarse_side, |v| (v > 0.0).then_some(v as f32)),
            coarse_extra: env("PVB_COARSE_EXTRA").map_or(d.coarse_extra, |v| v as usize),
            coarse_fill: env("PVB_COARSE_FILL").map_or(d.coarse_fill, |v| v as f32),
            coarse_near: env("PVB_COARSE_NEAR").map_or(d.coarse_near, |v| v as f32),
            coarse_from: env("PVB_COARSE_FROM").map_or(d.coarse_from, |v| v as f32),
            coarse_units: env("PVB_COARSE_UNITS").map_or(d.coarse_units, |v| v as f32),
            threshold: env("PVB_THRESHOLD").map_or(d.threshold, |v| v as f32),
            coarse_gain: env("PVB_COARSE_GAIN").map_or(d.coarse_gain, |v| v as f32),
            pair_cells: env("PVB_PAIR_CELLS").map_or(d.pair_cells, |v| Some(v > 0.0)),
            room_side: env("PVB_ROOM_SIDE").map_or(d.room_side, |v| (v > 0.0).then_some(v as f32)),
            room_open: env("PVB_ROOM_OPEN").map_or(d.room_open, |v| v as f32),
            room_extra: env("PVB_ROOM_EXTRA").map_or(d.room_extra, |v| (v >= 0.0).then_some(v as usize)),
            room_waste: env("PVB_ROOM_WASTE").map_or(d.room_waste, |v| v as f32),
            room_views: env("PVB_ROOM_VIEWS").map_or(d.room_views, |v| v as usize),
            room_cost: env("PVB_ROOM_COST").map_or(d.room_cost, |v| v as f32),
            // the longest side of a room; none for no joining
            knit: env("PVB_KNIT").map_or(d.knit, |v| {
                let of = |k: &str, or: f32| env(k).map_or(or, |v| v as f32);
                (v > 0.0).then_some(Knit { side: v as f32, draw: of("PVB_KNIT_DRAW", 1.0), leak: of("PVB_KNIT_LEAK", 0.5), waste: of("PVB_KNIT_WASTE", 0.25), cap: of("PVB_KNIT_CAP", 95.0) as usize, face: of("PVB_KNIT_FACE", 0.0) as f32 })
            }),
            // sample views; none for no joining
            meld: env("PVB_MELD").map_or(d.meld, |v| {
                let of = |k: &str, or: f64| env(k).unwrap_or(or);
                (v > 0.0).then_some(Meld {
                    views: v as usize,
                    draw: of("PVB_MELD_DRAW", 2500.0) as f32,
                    side: of("PVB_MELD_SIDE", 4096.0) as f32,
                    cap: of("PVB_MELD_CAP", 95.0) as usize,
                    rounds: of("PVB_MELD_ROUNDS", 24.0) as usize,
                    whole: of("PVB_MELD_WHOLE", 0.0) > 0.0,
                    far: of("PVB_MELD_FAR", 0.0) > 0.0,
                })
            }),
            boxes: env("PVB_BOX").filter(|v| *v > 0.0).map(|most| previsibine::cells::Boxes {
                step: env("PVB_BOX_STEP").unwrap_or(128.0) as f32,
                most: most as f32,
                blocked: env("PVB_BOX_BLOCKED").unwrap_or(0.1) as f32,
                clear: env("PVB_BOX_CLEAR").unwrap_or(0.25) as f32,
                waste: env("PVB_BOX_WASTE").unwrap_or(1.0) as f32,
            }).or(d.boxes),
            detail: self.var("PVB_DETAIL").map(|v| previsibine::previs::Detail {
                paths: if v == "all" { String::new() } else { v.to_ascii_lowercase() },
                large: env("PVB_DETAIL_LARGE").map_or(f32::INFINITY, |v| v as f32),
                tall: env("PVB_DETAIL_TALL").map_or(f32::INFINITY, |v| v as f32),
                join: env("PVB_DETAIL_JOIN").is_some_and(|v| v > 0.0),
            }).or(d.detail),
            // the voxel; not positive for the other construction
            fine: env("PVB_FINE").or(d.fine.map(|f| f.voxel as f64)).filter(|v| *v > 0.0).map(|voxel| {
                let b = d.fine.unwrap_or_else(previsibine::fine::Fine::exterior);
                let of = |k: &str, or: f64| env(k).unwrap_or(or);
                let on = |k: &str, or: bool| env(k).map_or(or, |v| v > 0.0);
                previsibine::fine::Fine {
                    voxel: voxel as f32,
                    cover: of("PVB_FINE_COVER", b.cover as f64) as f32,
                    flush: of("PVB_FINE_FLUSH", b.flush as f64) as f32,
                    hides: of("PVB_FINE_HIDES", b.hides as f64) as f32,
                    hides_far: of("PVB_FINE_HIDES_FAR", b.hides_far as f64) as f32,
                    waste: of("PVB_FINE_WASTE", b.waste as f64) as f32,
                    cap: of("PVB_FINE_CAP", b.cap as f64) as usize,
                    nodes: of("PVB_FINE_NODES", b.nodes as f64) as usize,
                    halves: on("PVB_FINE_HALVES", b.halves),
                    tile: of("PVB_FINE_TILE", b.tile as f64) as f32,
                    tile_join: of("PVB_FINE_TILE_JOIN", b.tile_join as f64) as f32,
                    crumb: of("PVB_FINE_CRUMB", b.crumb as f64) as u32,
                    gap: of("PVB_FINE_GAP", b.gap as f64) as f32,
                    sealed: of("PVB_FINE_SEALED", b.sealed as f64) as f32,
                    sink: on("PVB_FINE_SINK", b.sink),
                    sealed_room: of("PVB_FINE_SEALED_ROOM", b.sealed_room as f64) as usize,
                    sealed_under: of("PVB_FINE_SEALED_UNDER", b.sealed_under as f64) as f32,
                    sealed_block: of("PVB_FINE_SEALED_BLOCK", b.sealed_block as f64) as usize,
                    sealed_why: on("PVB_FINE_SEALED_WHY", b.sealed_why),
                    crack: of("PVB_FINE_CRACK", b.crack as f64) as usize,
                    through: of("PVB_FINE_THROUGH", b.through as f64) as usize,
                    agree: of("PVB_FINE_AGREE", b.agree as f64) as u32,
                    void: of("PVB_FINE_VOID", b.void as f64) as f32,
                    spots: of("PVB_FINE_SPOTS", b.spots as f64) as usize,
                    seed: of("PVB_FINE_SEED", b.seed as f64) as u64,
                    each: of("PVB_FINE_EACH", b.each as f64) as usize,
                    fill: of("PVB_FINE_FILL", b.fill as f64) as u32,
                    veils: on("PVB_FINE_VEILS", b.veils),
                    slits: on("PVB_FINE_SLITS", b.slits),
                    past: of("PVB_FINE_PAST", b.past as f64) as usize,
                    far: on("PVB_FINE_FAR", b.far),
                    unlisted: on("PVB_FINE_UNLISTED", b.unlisted),
                    worth: of("PVB_FINE_WORTH", b.worth as f64) as f32,
                    back: of("PVB_FINE_BACK", b.back as f64) as f32,
                    near: of("PVB_FINE_NEAR", b.near as f64) as usize,
                    reach: of("PVB_FINE_REACH", b.reach as f64) as usize,
                    skins: of("PVB_FINE_SKINS", b.skins as f64) as usize,
                    list: of("PVB_FINE_LIST", b.list as f64) as f32,
                    gain: on("PVB_FINE_GAIN", b.gain),
                    thin: of("PVB_FINE_THIN", b.thin as f64) as f32,
                    sides: on("PVB_FINE_SIDES", b.sides),
                    behind: of("PVB_FINE_BEHIND", b.behind as f64) as usize,
                    face: on("PVB_FINE_FACE", b.face),
                    loose: of("PVB_FINE_LOOSE", b.loose as f64) as f32,
                    grow: of("PVB_FINE_GROW", b.grow as f64) as f32,
                    open_sides: on("PVB_FINE_OPEN_SIDES", b.open_sides),
                }
            }),
            // eyes whose rays are followed; none for no copies
            paths: env("PVB_PATHS").map_or(d.paths, |v| {
                let of = |k: &str, or: f64| env(k).unwrap_or(or);
                (v > 0.0).then_some((
                    v as usize,
                    Paths {
                        more: of("PVB_PATHS_MORE", 1.0) as f32,
                        few: of("PVB_PATHS_FEW", 64.0) as u32,
                        least: of("PVB_PATHS_LEAST", 1.0) as u32,
                        beyond: of("PVB_PATHS_BEYOND", 1.0) as f32,
                        cap: of("PVB_PATHS_CAP", 95.0) as usize,
                    },
                ))
            }),
            // a number; the emulator's word for which doors are open is none
            gates: env("PVB_GATES").map_or(d.gates, |v| v > 0.0),
            fill_holes: env("PVB_FILL_HOLES").map_or(d.fill_holes, |v| v as usize),
            seal: env("PVB_SEAL").map_or(d.seal, |v| v as usize),
            sight_limit: env("PVB_LIMIT").map_or(d.sight_limit, |v| (v > 0.0).then_some((v as f32, env("PVB_LIMIT_PLUS").unwrap_or(256.0) as f32))),
            small: env("PVB_SMALL").map_or(d.small, |v| (v > 0.0).then_some((v as f32, env("PVB_SMALL_RANGE").unwrap_or(4096.0) as f32, env("PVB_SMALL_MOST").unwrap_or(0.0) as f32))),
            max_cells: env("PVB_MAX_CELLS").map_or(d.max_cells, |v| v as usize),
            cell_cap: env("PVB_CELL_CAP").map_or(d.cell_cap, |v| v as usize),
            max_total_cells: env("PVB_MAX_TOTAL_CELLS").map_or(d.max_total_cells, |v| v as usize),
            eyes: env("PVB_EYES").map_or(d.eyes, |v| v as usize),
            eye_rays: env("PVB_EYE_RAYS").map_or(d.eye_rays, |v| v as usize),
            eye_high: (env("PVB_EYE_HIGH").map_or(d.eye_high.0, |v| v as f32), env("PVB_EYE_TOP").map_or(d.eye_high.1, |v| v as f32)),
            eye_back: env("PVB_EYE_BACK").map_or(d.eye_back, |v| v as f32),
            aims: env("PVB_AIMS").map_or(d.aims, |v| v as usize),
            aim_near: (env("PVB_AIM_EYES").map_or(d.aim_near.0, |v| v as usize), env("PVB_AIM_NEAR").map_or(d.aim_near.1, |v| v as f32)),
            aim_size: env("PVB_AIM_SIZE").map_or(d.aim_size, |v| v as f32),
            aim_rounds: env("PVB_AIM_ROUNDS").map_or(d.aim_rounds, |v| v as usize),
            verify: env("PVB_VERIFY").map_or(d.verify, |v| v as usize),
            verify_at: self.var("PVB_VERIFY_AT").and_then(|p| std::fs::read_to_string(p).ok()).map_or(d.verify_at, |t| {
                let at = |l: &str| {
                    let v: Vec<f32> = l.split(',').filter_map(|x| x.parse().ok()).collect();
                    (v.len() >= 3).then(|| [v[0], v[1], v[2]])
                };
                t.lines().filter_map(at).collect()
            }),
            min_pairs: env("PVB_MIN_PAIRS").map_or(d.min_pairs, |v| v as usize),
            open_near: env("PVB_OPEN_NEAR").map_or(d.open_near, |v| v as f32),
            outward: env("PVB_OUTWARD").map_or(d.outward, |v| v as usize),
            few_eyes: env("PVB_FEW_EYES").map_or(d.few_eyes, |v| v as usize),
            rock_eyes: env("PVB_ROCK_EYES").map_or(d.rock_eyes, |v| v as usize),
            rock_cells: env("PVB_ROCK_CELLS").map_or(d.rock_cells, |v| v > 0.0),
            few_reach: env("PVB_FEW_REACH").map_or(d.few_reach, |v| v as f32),
            walkable: env("PVB_WALKABLE").map_or(d.walkable, |v| v > 0.0),
            walk_cover: env("PVB_WALK_COVER").map_or(d.walk_cover, |v| v as f32),
            exit_list: env("PVB_EXIT_LIST").map_or(d.exit_list, |v| v > 0.0),
            exit_few: env("PVB_EXIT_FEW").map_or(d.exit_few, |v| v as u32),
            exit_margin: env("PVB_EXIT_MARGIN").map_or(d.exit_margin, |v| v as f32),
            exit_rays: env("PVB_EXIT_RAYS").map_or(d.exit_rays, |v| v as u32),
            exit_share: env("PVB_EXIT_SHARE").map_or(d.exit_share, |v| v as f32),
            exit_sure: env("PVB_EXIT_SURE").map_or(d.exit_sure, |v| v as f32),
            exit_need: env("PVB_EXIT_NEED").map_or(d.exit_need, |v| v as usize),
            skins: env("PVB_SKINS").map_or(d.skins, |v| v > 0.0),
            peel: env("PVB_PEEL").map_or(d.peel, |v| v > 0.0),
            max_side: env("PVB_MAX_SIDE").map_or(d.max_side, |v| (v > 0.0).then_some(v as usize)),
            cross_cut: env("PVB_CROSS_CUT").map_or(d.cross_cut, |v| v as u32),
            cross_rounds: env("PVB_CROSS_ROUNDS").map_or(d.cross_rounds, |v| v as usize),
            sight_cut: env("PVB_SIGHT_CUT").map_or(d.sight_cut, |v| (v >= 0.0).then_some(v as f32)),
            told: told(),
            ..d
        }
    }

    /// `PVB_JOIN` is [`Join::side`].
    pub fn join(&self) -> Join {
        let d = (self.join)();
        let num = |k: &str, d: f32| self.num(k).map_or(d, |v| v as f32);
        let on = |k: &str, d: bool| self.num(k).map_or(d, |v| v > 0.0);
        Join {
            side: num("PVB_JOIN", d.side),
            small: on("PVB_JOIN_SMALL", d.small),
            layered: on("PVB_JOIN_LAYERED", d.layered),
            load: num("PVB_JOIN_LOAD", d.load),
            free: num("PVB_JOIN_FREE", d.free),
            loose: on("PVB_JOIN_LOOSE", d.loose),
            colour: on("PVB_JOIN_COLOUR", d.colour),
            shadows: num("PVB_JOIN_SHADOWS", d.shadows),
            tested: on("PVB_JOIN_TESTED", d.tested),
            slim: on("PVB_JOIN_SLIM", d.slim),
            compact: num("PVB_JOIN_COMPACT", d.compact),
            compact_main: num("PVB_JOIN_COMPACT_MAIN", d.compact_main),
            split: num("PVB_JOIN_SPLIT", d.split),
            shared: on("PVB_JOIN_SHARED", d.shared),
            ps4: on("PVB_JOIN_PS4", d.ps4),
        }
    }

    /// `PVB_MERGE=<sample views>` joins the cells of a tome built with `s` where the emulator's walk gets cheaper;
    /// `PVB_MERGE_DRAW` is the portal records one drawn target is worth.
    pub fn merge(&self, s: &Settings) -> Option<merge::Settings> {
        self.num("PVB_MERGE").filter(|v| *v > 0.0).map(|v| merge::Settings {
            views: v as usize,
            draw: self.num("PVB_MERGE_DRAW").unwrap_or(30.0),
            side: s.coarse_side,
            extra: s.coarse_extra,
            fill: s.coarse_fill,
            gain: s.coarse_gain,
            cell_cap: s.cell_cap,
        })
    }
}

/// The same variables for exteriors and interiors.
fn told() -> Diagnostics {
    let on = |k: &str| std::env::var_os(k).is_some();
    let path = |k: &str| std::env::var_os(k).map(Into::into);
    let list = |k: &str| std::env::var(k).unwrap_or_default();
    let eye = |at: &str| {
        let v: Vec<f32> = at.split(',').filter_map(|c| c.parse().ok()).collect();
        v.first_chunk().copied()
    };
    Diagnostics {
        fine: on("PVB_FINE_WHY"),
        stage_cpu: on("PVB_STAGE_CPU"),
        voxels: path("PVB_FINE_DUMP"),
        limits: on("PVB_LIMIT_WHY"),
        limit_eyes: list("PVB_LIMIT_EYE").split(';').filter_map(eye).collect(),
        limit_ids: list("PVB_LIMIT_IDS").split(',').filter_map(|i| u32::from_str_radix(i, 16).ok()).collect(),
        limit_list: path("PVB_LIMIT_DUMP"),
    }
}
