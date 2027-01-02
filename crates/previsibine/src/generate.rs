// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A tome from cells' references, terrain and assets: one interior cell, or the cells around an exterior cluster.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use rayon::prelude::*;

use crate::asset::{PassedOver, Trouble};
use crate::failure::Failure;
use crate::asset::AssetSource;
use crate::cells::WBox;
use crate::csg::Csg;
use crate::gates::Door;
use crate::gpu::Gpu;
use crate::previs::{Previs, Settings};
use crate::scene::{self, Mesh, Part, Placement, Tri};
use crate::sight::{self, Geometry, Loose, Sampling, Surfaces};
use crate::targets;
use crate::voxel::Heightfield;

/// What a reference's base object is, as far as previs cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseKind {
    Static,
    StaticCollection,
    Furniture,
    Door,
    Other,
}

#[derive(Debug, Clone)]
pub struct Reference {
    pub form_id: u32,
    pub kind: BaseKind,
    pub model: scene::Model,
    pub placement: Placement,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: Option<[f32; 6]>,
    /// [`crate::precombine::RefFacts::permanent`]: only such a reference can hide anything.
    pub permanent: bool,
    /// [`crate::precombine::RefFacts::non_occluder`]
    pub non_occluder: bool,
    /// [`crate::precombine::RefFacts::shuts`], for a door.
    pub shuts: bool,
}

impl Reference {
    pub fn occludes(&self) -> bool {
        let m = self.model.path.to_ascii_lowercase();
        self.permanent
            && matches!(self.kind, BaseKind::Static | BaseKind::StaticCollection)
            && !m.starts_with("effects\\")
            && !m.starts_with("marker")
    }
}

/// Exterior cell edge length.
pub const CELL_SIZE: f32 = 4096.0;
/// Terrain vertices along a cell edge.
pub const LAND_GRID: usize = 33;
/// How far outside an exterior region targets are looked for, and how far their boxes reach while its tome is built.
pub const REGION_MARGIN: f32 = 32.0;
/// The widest a target may be and still stretch the box of an interior's tome.
const WIDEST: f32 = 4.0 * CELL_SIZE;

/// A cell's terrain.
pub struct Land {
    pub form_id: u32,
    /// World heights of the [`LAND_GRID`] square of vertices, x fastest.
    pub heights: Vec<f32>,
}

pub struct Cell<'a> {
    pub form_id: u32,
    /// File name of the plugin the cell's form id belongs to.
    pub plugin: &'a str,
    /// Exterior grid position.
    pub grid: Option<(i32, i32)>,
    pub land: Option<Land>,
    pub refs: &'a [Reference],
    /// Physics references (XPRI), none of them combined ([`crate::precombine::Precombines::uncombined`]).
    pub physics: &'a [u32],
    /// Combined mesh hashes (XCRI).
    pub combined: &'a [u32],
}

/// What a cell's record has to say for a tome to be used. The game draws a listed reference only where the tome has it.
#[derive(Debug, PartialEq, Eq)]
pub struct CellPrevis {
    pub cell: u32,
    /// References the tome culls one by one.
    pub refs: Vec<u32>,
}

/// Data-relative path of the tome of an interior cell of `plugin`, or of the cluster it is the centre of.
pub fn tome_path(plugin: &str, cell: u32) -> String {
    format!("vis\\{}\\{:08x}.uvd", plugin.to_ascii_lowercase(), cell & 0xFF_FFFF)
}

pub struct Output {
    pub tome: Vec<u8>,
    /// Each cell the tome is for; not the ones around an exterior cluster.
    pub cells: Vec<CellPrevis>,
    /// What the tome holds. Its targets are numbered as in `previs`, not as in the tome.
    pub spec: uvd::TomeSpec,
    pub previs: Previs,
    /// Wall time of each stage, in order.
    pub stages: Vec<(&'static str, Duration)>,
    /// What [`Settings::verify`] eyes found.
    pub hidden: Option<crate::repair::Hidden>,
    /// What they saw that the tome hides.
    pub missed: Vec<crate::repair::Glimpse>,
    /// What each round of [`Settings::meld`] left.
    pub melded: String,
    /// The files it went on without, each with the form id of the cell that asked for it.
    pub passed_over: Vec<(u32, PassedOver)>,
}

impl Cell<'_> {
    /// Tome id of the `n`th shape of the cell's combined meshes.
    pub fn combined_id(&self, n: u32) -> u32 {
        match self.grid {
            None => targets::combined_id(n),
            Some((x, y)) => 0xFD00_0000 | (x as u32 & 31) << 19 | (y as u32 & 31) << 14 | n,
        }
    }

    /// Whether all of the cell is in `region`.
    fn inside(&self, (lo, hi): ([f32; 2], [f32; 2])) -> bool {
        self.origin().is_some_and(|o| (0..2).all(|k| o[k] >= lo[k] && o[k] + CELL_SIZE <= hi[k]))
    }

    fn origin(&self) -> Option<[f32; 2]> {
        self.grid.map(|(x, y)| [x as f32 * CELL_SIZE, y as f32 * CELL_SIZE])
    }

    /// The terrain as world vertices, x fastest, and triangles over them.
    pub fn land_grid(&self) -> Option<(Vec<[f32; 3]>, Vec<[u16; 3]>)> {
        let (land, [ox, oy]) = (self.land.as_ref()?, self.origin()?);
        let step = CELL_SIZE / (LAND_GRID - 1) as f32;
        let vertices = (0..LAND_GRID * LAND_GRID)
            .map(|k| {
                let (i, j) = (k % LAND_GRID, k / LAND_GRID);
                [ox + i as f32 * step, oy + j as f32 * step, land.heights[k]]
            })
            .collect();
        let at = |i: usize, j: usize| (j * LAND_GRID + i) as u16;
        let mut triangles = Vec::with_capacity(2 * (LAND_GRID - 1) * (LAND_GRID - 1));
        for j in 0..LAND_GRID - 1 {
            for i in 0..LAND_GRID - 1 {
                triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
        Some((vertices, triangles))
    }

    fn heightfield(&self) -> Option<Heightfield> {
        let (land, origin) = (self.land.as_ref()?, self.origin()?);
        Some(Heightfield { origin, step: CELL_SIZE / (LAND_GRID - 1) as f32, n: LAND_GRID, heights: land.heights.clone() })
    }

    fn land_mesh(&self) -> Option<Mesh> {
        let (v, t) = self.land_grid()?;
        let tris: Vec<Tri> = t.iter().map(|t| t.map(|i| v[usize::from(i)])).collect();
        let part = Part { triangles: tris.len(), tris: 0..tris.len(), ..Default::default() };
        Some(Mesh { tris, parts: vec![part] })
    }

    /// The terrain's target: the cell's square by the terrain's height range.
    fn land_target(&self) -> Option<uvd::Target> {
        let (land, [ox, oy]) = (self.land.as_ref()?, self.origin()?);
        let lo = land.heights.iter().copied().fold(f32::INFINITY, f32::min);
        let hi = land.heights.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        Some(uvd::Target {
            aabb: uvd::Aabb { min: [ox, oy, lo], max: [ox + CELL_SIZE, oy + CELL_SIZE, hi] },
            id: land.form_id,
            cull_distance: None,
        })
    }
}

impl Land {
    /// Heights from a LAND record's VHGT: the offset and the [`LAND_GRID`] square of deltas, x fastest.
    pub fn from_vhgt(form_id: u32, offset: f32, deltas: &[i8]) -> Option<Self> {
        if deltas.len() != LAND_GRID * LAND_GRID {
            return None;
        }
        let mut heights = Vec::with_capacity(deltas.len());
        let mut row = offset;
        for d in deltas.chunks(LAND_GRID) {
            row += f32::from(d[0]);
            let mut v = row;
            heights.push(8.0 * v);
            for &x in &d[1..] {
                v += f32::from(x);
                heights.push(8.0 * v);
            }
        }
        Some(Self { form_id, heights })
    }
}

/// The centre of the exterior cluster a cell is in.
pub fn cluster_centre((x, y): (i32, i32)) -> (i32, i32) {
    ((x + 1).div_euclid(3) * 3, (y + 1).div_euclid(3) * 3)
}

/// An exterior cluster's region: the 3x3 cells around `centre` in x and y.
pub fn cluster_region(centre: (i32, i32)) -> ([f32; 2], [f32; 2]) {
    let lo = [(centre.0 - 1) as f32 * CELL_SIZE, (centre.1 - 1) as f32 * CELL_SIZE];
    (lo, lo.map(|v| v + 3.0 * CELL_SIZE))
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// A target and what it draws.
struct Owned {
    target: uvd::Target,
    /// The box a cluster's tome is written with, while the target's is cut at the cluster's sides: whole past a side whose
    /// neighbour does not read the target's cell. Such a neighbour has no box for the rest.
    whole: uvd::Aabb,
    /// Which part of which of the cell's references each piece of it is (no part: all of them).
    parts: Vec<(usize, Option<usize>)>,
    /// What of its combined mesh no reference is known to draw for it alone.
    own: Vec<Tri>,
    /// It stays where those are, and they are all of it. References listed whole have physics and can move.
    fixed: bool,
    /// Only shadow passes draw it: no cell lists it.
    shadow: bool,
}

/// The cell's tome targets, each with the references it draws: its combined mesh shapes, then its physics references, then its terrain. `csgs` hold the
/// geometry of shared combined objects; a shape's box covers only its geometry inside `clip`.
fn targets(
    cell: &Cell,
    clip: Option<targets::Clip>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    meshes: &scene::Meshes,
) -> io::Result<(Vec<Owned>, Vec<PassedOver>)> {
    let names: Vec<String> =
        cell.combined.iter().map(|&h| crate::precombine::oc_path(cell.plugin, cell.form_id, h)).collect();
    let nifs = src.read_all(&names);
    // a combined mesh the cell lists but no archive holds draws nothing, so it gets no target
    let mut passed: Vec<PassedOver> = (names.iter().zip(&nifs))
        .filter_map(|(name, nif)| {
            let why = match nif {
                None => Trouble::Missing,
                Some(nif) if targets::lacks_geometry(nif, csgs).map_err(invalid).ok()? => Trouble::NoGeometry,
                Some(_) => return None,
            };
            Some(PassedOver { path: name.clone(), why })
        })
        .collect();
    let nifs: Vec<&[u8]> = nifs.iter().filter_map(Option::as_deref).collect();
    let (of, sources): (Vec<usize>, Vec<targets::Source>) = cell
        .refs
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some((i, targets::Source { placement: r.placement, mesh: meshes.get(&r.model)?.as_ref().ok()? })))
        .unzip();
    let shadow = targets::shadow_only(&nifs).map_err(invalid)?;
    let mut out: Vec<Owned> = targets::combined(&nifs, &sources, csgs, clip, &shadow)
        .map_err(invalid)?
        .into_iter()
        .map(|(target, whole, parts, own)| match shadow[(target.id & 0xFF_FFFF) as usize] {
            true => Owned { target, whole, fixed: false, parts: Vec::new(), own: Vec::new(), shadow: true },
            false => Owned {
                target,
                whole,
                fixed: parts.iter().all(Option::is_some),
                parts: parts.into_iter().flatten().map(|(i, j)| (of[i], Some(j))).collect(),
                own,
                shadow: false,
            },
        })
        .collect();
    if out.iter().any(|o| !o.own.is_empty()) {
        let two_sided = targets::two_sided(&nifs, src).map_err(invalid)?;
        for o in out.iter_mut().filter(|o| two_sided[(o.target.id & 0xFF_FFFF) as usize]) {
            o.own.extend_from_within(..);
            let half = o.own.len() / 2;
            o.own[half..].iter_mut().for_each(|t| t.swap(1, 2));
        }
    }
    for Owned { target: t, .. } in &mut out {
        t.id = cell.combined_id(t.id & 0xFF_FFFF);
    }
    // a physics reference placed in another cell gets no target, so it is never culled
    for (n, r) in cell.physics.iter().filter_map(|&id| cell.refs.iter().enumerate().find(|(_, r)| r.form_id == id)) {
        let id = r.form_id;
        let target = targets::physics(&targets::PhysicsRef {
            form_id: r.form_id,
            placement: r.placement,
            obnd: r.obnd.ok_or_else(|| Failure::Input.error(format!("physics reference {id:08x} has no object bounds")))?,
            furniture: r.kind == BaseKind::Furniture,
            mesh: meshes.get(&r.model).and_then(|m| m.as_ref().ok()),
        });
        out.push(Owned { whole: target.aabb, target, parts: vec![(n, None)], own: Vec::new(), fixed: false, shadow: false });
    }
    out.extend(cell.land_target().map(|target| Owned { whole: target.aabb, target, parts: Vec::new(), own: Vec::new(), fixed: true, shadow: false }));
    passed.dedup();
    Ok((out, passed))
}

/// Targets of `cells` for a tome over `region` (x and y), or of the one cell when there is none: everything of the
/// cells inside it, and what reaches within [`REGION_MARGIN`] of it from the cells around, all clipped to that; the tome is written with [`Owned::whole`].
pub fn scene_targets(
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    meshes: &scene::Meshes,
) -> io::Result<Vec<uvd::Target>> {
    Ok(owned_targets(cells, region, src, csgs, meshes)?.0.into_iter().map(|(_, o)| o.target).collect())
}

/// Targets with the index of their cell, and what was passed over in looking for them, with the form id of its cell.
type OwnedTargets = (Vec<(usize, Owned)>, Vec<(u32, PassedOver)>);

/// [`scene_targets`], each with its cell's index.
fn owned_targets(
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    meshes: &scene::Meshes,
) -> io::Result<OwnedTargets> {
    let clip = region.map(|(lo, hi)| (lo.map(|v| v - REGION_MARGIN), hi.map(|v| v + REGION_MARGIN)));
    let per_cell = cells.par_iter().enumerate().map(|(ci, c)| {
        let (mut ts, passed) = targets(c, clip, src, csgs, meshes)?;
        if let Some((lo, hi)) = clip.filter(|_| c.grid.is_some()) {
            let inside = c.inside((lo, hi));
            ts.retain(|Owned { target: t, .. }| {
                (inside || c.land.as_ref().is_none_or(|l| t.id != l.form_id))
                    && (0..2).all(|k| t.aabb.max[k] >= lo[k] && t.aabb.min[k] <= hi[k])
            });
            // cells between this one and each side, a neighbour reads those next to it
            let far = c.origin().zip(region).map(|(at, (lo, hi))| [0, 1].map(|k| [at[k] > lo[k], at[k] + CELL_SIZE < hi[k]])).unwrap_or_default();
            for Owned { target: t, whole, .. } in &mut ts {
                let mut past = false;
                for k in 0..2 {
                    t.aabb.min[k] = t.aabb.min[k].max(lo[k]);
                    t.aabb.max[k] = t.aabb.max[k].min(hi[k]);
                    let keep = [far[k][0] && whole.min[k] < lo[k], far[k][1] && whole.max[k] > hi[k]];
                    whole.min[k] = if keep[0] { whole.min[k] } else { t.aabb.min[k] };
                    whole.max[k] = if keep[1] { whole.max[k] } else { t.aabb.max[k] };
                    past |= keep[0] || keep[1];
                }
                if !past {
                    *whole = t.aabb;
                }
            }
        }
        Ok((ts.into_iter().map(|t| (ci, t)).collect::<Vec<_>>(), passed.into_iter().map(|p| (c.form_id, p)).collect::<Vec<_>>()))
    });
    let (targets, passed): (Vec<_>, Vec<_>) = per_cell.collect::<io::Result<Vec<(Vec<_>, Vec<_>)>>>()?.into_iter().unzip();
    let mut all: Vec<(usize, Owned)> = targets.into_iter().flatten().collect();
    if region.is_none() {
        fit(all.iter_mut().map(|(_, o)| &mut o.target.aabb));
    }
    Ok((all, passed.into_iter().flatten().collect()))
}

/// Clips every box to the box of those no wider than [`WIDEST`], as a cluster's region clips an exterior's: a shell
/// around an interior, such as a sky, would make its tome as large as the shell.
fn fit<'a>(boxes: impl Iterator<Item = &'a mut uvd::Aabb>) {
    let mut boxes: Vec<&mut uvd::Aabb> = boxes.collect();
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for b in boxes.iter().filter(|b| (0..3).all(|k| b.max[k] - b.min[k] <= WIDEST)) {
        for k in 0..3 {
            lo[k] = lo[k].min(b.min[k] - REGION_MARGIN);
            hi[k] = hi[k].max(b.max[k] + REGION_MARGIN);
        }
    }
    if lo[0] > hi[0] {
        return;
    }
    for b in &mut boxes {
        for k in 0..3 {
            b.min[k] = b.min[k].clamp(lo[k], hi[k]);
            b.max[k] = b.max[k].clamp(lo[k], hi[k]);
        }
    }
}

/// The triangles of `cells` as drawn, with the target each belongs to.
fn geometry(cells: &[Cell], meshes: &scene::Meshes, targets: &[(usize, Owned)], hides: impl Fn(&scene::Part) -> bool, still: bool) -> Geometry {
    let stays = |(c, o): &(usize, Owned)| matches!(o.parts[..], [(r, None)] if cells[*c].refs[r].occludes());
    let mut fixed: Vec<bool> = targets.iter().map(|(_, o)| o.fixed).collect();
    let still = if still { targets.iter().map(stays).collect() } else { Vec::new() };
    let mut owner: HashMap<(usize, usize, Option<usize>), u32> = HashMap::new();
    let mut land = HashMap::new();
    for (i, (c, Owned { target: t, parts, .. })) in targets.iter().enumerate() {
        if parts.is_empty() && cells[*c].land.as_ref().is_some_and(|l| l.form_id == t.id) {
            land.insert(*c, i as u32);
        }
        for &(r, p) in parts {
            // of targets matched to the same part, all but one miss their own
            if let Some(other) = owner.insert((*c, r, p), i as u32).filter(|&o| o != i as u32) {
                (fixed[i], fixed[other as usize]) = (false, false);
            }
        }
    }
    enum Piece<'a> {
        Part(&'a Placement, &'a [Tri], bool),
        Land(Vec<Tri>),
        Own(&'a [Tri]),
    }
    // opaque, sheets and soft ones, as [`Geometry::surfaces`]
    let mut pieces: [Vec<(Piece, u32)>; 3] = Default::default();
    for (ci, c) in cells.iter().enumerate() {
        for (ri, r) in c.refs.iter().enumerate() {
            let Some(Ok(mesh)) = meshes.get(&r.model) else { continue };
            let whole = owner.get(&(ci, ri, None)).copied();
            for (pi, p) in mesh.parts.iter().enumerate() {
                let target = owner.get(&(ci, ri, Some(pi))).copied().or(whole).unwrap_or(sight::NONE);
                // a ray would credit the surface a decal lies on or the decal, whichever it meets first
                let to = if r.occludes() && hides(p) && !p.decal {
                    usize::from(p.two_sided)
                } else if target != sight::NONE {
                    2
                } else {
                    continue;
                };
                pieces[to].push((Piece::Part(&r.placement, &mesh.tris[p.tris.clone()], p.two_sided), target));
            }
        }
        if let Some((v, t)) = c.land_grid() {
            let tris = t.iter().map(|t| t.map(|i| v[usize::from(i)])).collect();
            pieces[0].push((Piece::Land(tris), land.get(&ci).copied().unwrap_or(sight::NONE)));
        }
    }
    pieces[2].extend(targets.iter().zip(0..).filter(|((_, o), _)| !o.own.is_empty()).map(|((_, o), i)| (Piece::Own(&o.own), i)));
    let [opaque, sheets, soft] = pieces.map(|pieces| {
        let size = |p: &Piece| match p {
            Piece::Part(_, tris, two_sided) => tris.len() * if *two_sided { 2 } else { 1 },
            Piece::Land(tris) => tris.len(),
            Piece::Own(tris) => tris.len(),
        };
        let n = pieces.iter().map(|p| size(&p.0)).sum();
        let mut out = Surfaces { tris: vec![[[0.0; 3]; 3]; n], target: Vec::with_capacity(n) };
        let mut parts = Vec::with_capacity(pieces.len());
        let mut rest = out.tris.as_mut_slice();
        for (p, target) in &pieces {
            let (part, tail) = rest.split_at_mut(size(p));
            out.target.resize(out.target.len() + part.len(), *target);
            parts.push((p, part));
            rest = tail;
        }
        parts.into_par_iter().for_each(|(p, part)| match p {
            Piece::Part(at, tris, two_sided) => {
                let m = at.matrix();
                for (to, t) in part.chunks_exact_mut(if *two_sided { 2 } else { 1 }).zip(*tris) {
                    let t = t.map(|v| at.apply(&m, v));
                    to[0] = t;
                    if let Some(back) = to.get_mut(1) {
                        *back = [t[0], t[2], t[1]];
                    }
                }
            }
            Piece::Land(tris) => part.copy_from_slice(tris),
            Piece::Own(tris) => part.copy_from_slice(tris),
        });
        out
    });
    Geometry { opaque, sheets, soft, fixed, still, ..Default::default() }
}

/// The solid shapes of references that none of `targets` draws.
fn loose(cells: &[Cell], meshes: &scene::Meshes, targets: &[(usize, Owned)], hides: impl Fn(&scene::Part) -> bool + Sync) -> Vec<Loose> {
    let drawn: HashSet<(usize, usize)> = targets.iter().flat_map(|(c, o)| o.parts.iter().map(|p| (*c, p.0))).collect();
    let refs: Vec<(usize, usize)> = cells.iter().enumerate().flat_map(|(c, cell)| (0..cell.refs.len()).map(move |r| (c, r))).filter(|r| !drawn.contains(r)).collect();
    refs.into_par_iter()
        .filter_map(|(c, r)| {
            let r = &cells[c].refs[r];
            let marker = r.model.path.to_ascii_lowercase().starts_with("marker");
            Some((r, meshes.get(&r.model).filter(|_| !marker)?.as_ref().ok()?))
        })
        .flat_map_iter(|(r, mesh)| {
            let m = r.placement.matrix();
            let hides = &hides;
            mesh.parts.iter().filter(move |p| hides(p) && !p.decal).filter_map(move |p| Loose::new(mesh.tris[p.tris.clone()].iter().map(|t| t.map(|v| r.placement.apply(&m, v))), p.two_sided))
        })
        .collect()
}

/// A target with the triangles it draws, placed.
pub struct Drawn {
    pub target: uvd::Target,
    /// It stays where its triangles are, and they are all of it.
    pub fixed: bool,
    /// Only shadow passes draw it.
    pub shadow: bool,
    pub tris: Vec<Tri>,
}

/// The targets of `cells` (no cluster region), each with what it draws.
pub fn drawn(meshes: &scene::Meshes, cells: &[Cell], src: &dyn AssetSource, csgs: &[Csg]) -> io::Result<Vec<Drawn>> {
    let (owned, _) = owned_targets(cells, None, src, csgs, meshes)?;
    let shapes = geometry(cells, meshes, &owned, scene::opaque, false);
    let mut tris: Vec<Vec<Tri>> = vec![Vec::new(); owned.len()];
    for s in shapes.surfaces() {
        for (t, &o) in s.tris.iter().zip(&s.target).filter(|(_, o)| **o != sight::NONE) {
            tris[o as usize].push(*t);
        }
    }
    Ok(owned.into_iter().zip(tris).zip(&shapes.fixed).map(|(((_, o), tris), &fixed)| Drawn { target: o.target, fixed, shadow: o.shadow, tris }).collect())
}

/// Which of the targets of `cells` each of `boxes`, free space as cells of a tome are, lists by the rule of
/// [`crate::cells::Partition::lists`], all of a box taken as free, as object ids.
pub fn listed(meshes: &scene::Meshes, cells: &[Cell], src: &dyn AssetSource, csgs: &[Csg], boxes: &[WBox], margin: f32) -> io::Result<(Vec<Vec<u32>>, Vec<u32>)> {
    let (owned, _) = owned_targets(cells, None, src, csgs, meshes)?;
    let shapes = geometry(cells, meshes, &owned, scene::opaque, false);
    let mut tris: Vec<Vec<&scene::Tri>> = vec![Vec::new(); owned.len()];
    for s in shapes.surfaces() {
        for (t, &o) in s.tris.iter().zip(&s.target).filter(|(_, o)| **o != sight::NONE && shapes.fixed[**o as usize]) {
            tris[o as usize].push(t);
        }
    }
    let reaches = |b: &WBox, t: &scene::Tri| {
        let n = sight::normal(t);
        let faces = (0..3).map(|k| n[k] * (if n[k] > 0.0 { b.max[k] } else { b.min[k] } - t[0][k])).sum::<f32>() > 0.0;
        let g = b.grown(margin);
        let half: [f32; 3] = std::array::from_fn(|k| (g.max[k] - g.min[k]) / 2.0);
        faces && crate::voxel::tri_box_overlap(std::array::from_fn(|k| g.min[k] + half[k]), half, t)
    };
    let per: Vec<Vec<usize>> = owned
        .par_iter()
        .zip(&tris)
        .map(|((_, o), tris)| {
            if o.shadow {
                return Vec::new();
            }
            let own = WBox { min: o.target.aabb.min, max: o.target.aabb.max }.grown(margin);
            let near: Vec<usize> = (0..boxes.len()).filter(|&c| own.overlaps(&boxes[c])).collect();
            let hit: Vec<usize> = near.iter().copied().filter(|&c| tris.iter().any(|t| reaches(&boxes[c], t))).collect();
            if !hit.is_empty() {
                return hit;
            }
            if !near.is_empty() {
                return near;
            }
            let gap = |b: &WBox| (0..3).map(|k| (b.min[k] - own.max[k]).max(own.min[k] - b.max[k]).max(0.0).powi(2)).sum::<f32>();
            (0..boxes.len()).min_by(|&a, &b| gap(&boxes[a]).total_cmp(&gap(&boxes[b]))).into_iter().collect()
        })
        .collect();
    let mut lists = vec![Vec::new(); boxes.len()];
    for ((_, o), cells) in owned.iter().zip(per) {
        cells.into_iter().for_each(|c| lists[c].push(o.target.id));
    }
    Ok((lists, owned.iter().map(|(_, o)| o.target.id).collect()))
}

/// The tome of `cells` over `region` (an exterior cluster's x and y, see [`cluster_region`]) or of the one interior
/// cell. `base`, when given, supplies targets, bounds and hints in place of derived ones, and
/// leaves nothing to check the result with. Without a `gpu` nothing is checked.
pub fn tome(
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    s: &Settings,
    base: Option<uvd::TomeSpec>,
    gpu: Option<&Gpu>,
) -> io::Result<Output> {
    let t = Instant::now();
    let (meshes, noted) = scene::load_meshes_noting(cells.iter().flat_map(|c| c.refs).map(|r| &r.model), src, s.max_cut);
    let loaded = t.elapsed();
    let mut o = tome_with(Cow::Owned(meshes), cells, region, src, csgs, s, base, gpu)?;
    let of_models = cells.iter().flat_map(|c| c.refs.iter().filter_map(|r| noted.get(&r.model)).flatten().map(|p| (c.form_id, p.clone())));
    o.passed_over.extend(of_models);
    o.stages.insert(0, ("meshes", loaded));
    Ok(o)
}

/// [`tome`] with models already loaded: `meshes` holds every model of `cells`, loaded with `s.max_cut`. Those given away are
/// dropped once the voxels are to be filled.
#[allow(clippy::too_many_arguments)] // tome's inputs and the models
pub fn tome_with(
    meshes: Cow<scene::Meshes>,
    cells: &[Cell],
    region: Option<([f32; 2], [f32; 2])>,
    src: &dyn AssetSource,
    csgs: &[Csg],
    s: &Settings,
    base: Option<uvd::TomeSpec>,
    gpu: Option<&Gpu>,
) -> io::Result<Output> {
    let mut stages = Vec::new();
    let mut t = Instant::now();
    let mut lap = |name, stages: &mut Vec<_>| {
        let now = Instant::now();
        stages.push((name, now - t));
        t = now;
    };
    let (mut owned, mut passed_over) = (Vec::new(), Vec::new());
    let base = match base {
        Some(b) => b,
        None => {
            (owned, passed_over) = owned_targets(cells, region, src, csgs, &meshes)?;
            let targets = owned.iter().map(|(_, o)| uvd::Target { cull_distance: draw_range(s.small, &o.target.aabb), ..o.target.clone() });
            let mut b = uvd::TomeSpec::for_targets(targets.collect(), s.tile);
            if let Some((lo, hi)) = region {
                b.aabb.min[..2].copy_from_slice(&lo);
                b.aabb.max[..2].copy_from_slice(&hi);
            }
            b
        }
    };
    lap("targets", &mut stages);
    let lands: Vec<Mesh> = cells.iter().filter_map(Cell::land_mesh).collect();
    let flat = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
    let (occluders, models): (Vec<_>, Vec<&str>) = cells
        .iter()
        .flat_map(|c| c.refs)
        .filter(|r| r.occludes() && !(s.base_non_occluders && r.non_occluder))
        .filter_map(|r| meshes.get(&r.model)?.as_ref().ok().map(|m| ((r.placement, m), &*r.model.path)))
        .chain(lands.iter().map(|m| ((flat, m), "")))
        .unzip();
    let shadow = |i: usize| owned.get(i).is_some_and(|(_, o)| o.shadow);
    let boxes: Vec<WBox> = base.targets.iter().enumerate().map(|(i, t)| if shadow(i) { WBox::NONE } else { WBox { min: t.aabb.min, max: t.aabb.max } }).collect();
    let enclosed = region.is_none();
    let inside: Vec<&Cell> = cells.iter().filter(|c| region.is_none_or(|r| c.inside(r))).collect();
    let region = WBox { min: base.aabb.min, max: base.aabb.max };
    let limit = s.sight_limit.filter(|_| enclosed);
    let mut shapes = gpu.filter(|_| s.eyes > 0 && !owned.is_empty()).map(|gpu| {
        let loose = if s.fine.as_ref().is_some_and(|f| f.unlisted) { loose(cells, &meshes, &owned, |p| s.hides(p)) } else { Vec::new() };
        (gpu, Geometry { loose, ..geometry(cells, &meshes, &owned, |p| s.hides(p), s.still) })
    });
    // no limits to work out beside the build: its own, to drop
    let given = shapes.take_if(|_| s.fine.is_some() && limit.is_none());
    lap("shapes", &mut stages);
    let ground: Vec<Heightfield> = cells.iter().filter_map(Cell::heightfield).collect();
    let doors: Vec<Door> = cells
        .iter()
        .flat_map(|c| c.refs)
        .filter(|r| s.gates && r.kind == BaseKind::Door && r.shuts)
        .filter_map(|r| Some(Door::new(r.form_id, &r.placement, r.obnd?)))
        .collect();
    let mut base = base;
    let own;
    let limited = match (limit, gpu.filter(|_| !owned.is_empty())) {
        (Some(by), Some(gpu)) => {
            let g = match &shapes {
                Some((_, g)) => g,
                None => {
                    own = geometry(cells, &meshes, &owned, |p| s.hides(p), s.still);
                    &own
                }
            };
            Some((by, g, gpu.scene(g)))
        }
        _ => None,
    };
    // whichever of two threads at this tome holds scenes besides the ones both keep: each would wait for memory the other has
    let alone = Mutex::new(());
    let limits = || {
        limited.as_ref().map(|((times, plus), g, drawn)| {
            let _alone = alone.lock().unwrap_or_else(PoisonError::into_inner);
            sight::limits(drawn, g, &boxes, &region, *times, *plus, s.told.limits)
        })
    };
    let limit_by = |targets: &mut [uvd::Target], far: Vec<Option<f32>>| {
        for (t, far) in targets.iter_mut().zip(far) {
            t.cull_distance = far.map(|f| t.cull_distance.map_or(f, |c| c.min(f))).or(t.cull_distance);
        }
        let Some((_, g, drawn)) = &limited else { return };
        for &e in &s.told.limit_eyes {
            let (seen, text) = sight::probe(drawn.gpu(), g, &boxes, &region, e);
            eprintln!("{text}");
            let which: Vec<usize> = s.told.limit_ids.iter().filter_map(|i| targets.iter().position(|t| t.id == *i)).collect();
            let asked: Vec<WBox> = which.iter().map(|&i| WBox { min: targets[i].aabb.min, max: targets[i].aabb.max }).collect();
            for (&i, (through, by)) in which.iter().zip(sight::blockers(drawn.gpu(), g, &asked, e)) {
                let by: Vec<String> = by.iter().map(|(t, n, d)| format!("{}:{n}@{d:.0}", targets.get(*t as usize).map_or("none".into(), |t| format!("{:08x}", t.id)))).collect();
                eprintln!("  to {:08x} met {} aimed {} fixed {} shadow {}: {through} of 125 through; in the way {}", targets[i].id, seen[i].0, seen[i].1, g.fixed[i], shadow(i), by.join(" "));
            }
            for ((t, b), (met, aimed)) in targets.iter().zip(&boxes).zip(seen) {
                let d = (0..3).map(|k| (e[k].clamp(b.min[k], b.max[k]) - e[k]).powi(2)).sum::<f32>().sqrt();
                if (met || aimed) && t.cull_distance.is_some_and(|c| c <= d) {
                    eprintln!("  {:08x} met {met} aimed {aimed} at {d:.0} limit {:.0}", t.id, t.cull_distance.unwrap_or(0.0));
                }
            }
        }
    };
    // not from one of the pool's threads, which would keep the pool from what it waits for; and dumped limits leave nothing to build
    let beside = s.fine.is_some() && limited.is_some() && s.told.limit_list.is_none() && rayon::current_thread_index().is_none();
    let mut before = (!beside).then(&limits).flatten();
    if before.is_some() {
        lap("limits", &mut stages);
    }
    // the build may yet raise them
    if let Some(far) = before.take_if(|_| s.fine.is_none() || s.told.limit_list.is_some()) {
        limit_by(&mut base.targets, far);
        if let Some(f) = &s.told.limit_list {
            let text: String = base.targets.iter().map(|t| format!("{:08x}\t{}\n", t.id, t.cull_distance.map_or(0, f32::to_bits))).collect();
            std::fs::write(f, text)?;
            return Err(io::Error::other("limits dumped"));
        }
    }
    // the GPU looks around while the cells are built
    let pv = if let Some(by) = &s.fine {
        let parts = |(p, m): &(Placement, &Mesh), model: &str| s.occludes(p, m) && !s.detail.as_ref().is_some_and(|d| !model.is_empty() && d.has(model, p, m));
        let world = move |keep: &(dyn Fn(&(Placement, &Mesh), &str) -> bool + Sync)| {
            let placed: Vec<(Placement, &Mesh)> = occluders.par_iter().zip(&models).filter(|(o, m)| keep(o, m)).map(|(o, _)| *o).collect();
            if by.thin > 0.0 {
                // a thin layer goes by which way a surface faces
                scene::world_sides(&placed, |p| s.solid(p))
            } else {
                scene::world_tris(&placed, |p| s.solid(p))
            }
        };
        let join = s.detail.as_ref().is_some_and(|d| d.join);
        let structure = join.then(|| world(&parts));
        let tris = if join { world(&|(p, m), _| s.occludes(p, m)) } else { world(&parts) };
        drop(world);
        drop(meshes);
        lap("world", &mut stages);
        let (far, seen, took, built) = std::thread::scope(|scope| {
            let far = beside.then(|| scope.spawn(|| { crate::threads::begun(); let t = Instant::now(); (limits(), t.elapsed()) }));
            let scene = crate::fine::Scene { region, ground: &ground, ground_depth: s.ground_depth, enclosed: s.fill_enclosed, inside: enclosed, targets: &boxes, shapes: given.map(|(_, g)| Cow::Owned(g)).or(shapes.as_ref().map(|(_, g)| Cow::Borrowed(g))), drawn: limited.as_ref().map(|l| (&l.2, &alone)), structure, told: &s.told };
            let (laps, seen) = crate::fine::build(&mut base, tris, scene, by, gpu);
            stages.extend(laps);
            let built = Instant::now();
            let (far, took) = far.map(|f| f.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).unwrap_or_default();
            (far, seen, took, built)
        });
        if far.is_some() {
            // the whole of it, beside the stages before, and what of it they waited for
            stages.extend([("limits", took), ("limits after", built.elapsed())]);
        }
        if let Some(mut far) = far.or(before) {
            let (times, plus) = limit.unwrap_or_default();
            far.iter_mut().zip(seen).filter(|(_, s)| *s > 0.0).for_each(|(f, s)| *f = f.map(|f| f.max(s * times + plus)));
            limit_by(&mut base.targets, far);
        }
        Previs::none()
    } else { std::thread::scope(|scope| {
        let (found, spots) = std::sync::mpsc::channel();
        let looking = shapes.as_ref().map(|(gpu, g)| {
            let sampling = Sampling { eyes: s.eyes, rays: s.eye_rays, seed: 0, enclosed, high: s.eye_high, back: s.eye_back, aims: s.aims, near: s.aim_near, size: s.aim_size, rounds: s.aim_rounds };
            scope.spawn(move || {
                crate::threads::begun();
                let scene = gpu.scene(g);
                let spots = sight::stand(&scene, g, &region, &sampling);
                found.send(spots.clone()).expect("the build waits");
                sight::look(&scene, g, &spots, &sampling)
            })
        });
        let spots = looking.as_ref().map(|_| spots.recv().expect("spots before rays")).unwrap_or_default();
        let sight = || looking.zip(shapes.as_ref()).map(|(l, (gpu, _))| (l.join().unwrap_or_else(|p| std::panic::resume_unwind(p)), *gpu));
        Previs::build(&occluders, &boxes, region, &ground, &doors, shapes.as_ref().map(|(_, g)| g), &spots, sight, gpu, s)
    }) };
    drop(limited);
    stages.extend(pv.stages.iter().copied());
    let (hidden, missed) = shapes.as_ref().filter(|_| s.fine.is_none()).filter(|_| s.verify > 0 || !s.verify_at.is_empty()).map(|(gpu, g)| {
        let sampling = Sampling { eyes: s.verify, rays: Settings::default().eye_rays, seed: 1, enclosed, high: s.eye_high, back: s.eye_back, aims: 0, near: s.aim_near, size: s.aim_size, rounds: 0 };
        let scene = gpu.scene(g);
        let spots = match &s.verify_at[..] {
            [] => sight::stand(&scene, g, &region, &sampling),
            at => at.iter().map(|&at| sight::Spot { at, above: 0.0 }).collect(),
        };
        crate::repair::hidden(&pv, &sight::look(&scene, g, &spots, &sampling), boxes.len(), !s.verify_at.is_empty(), gpu)
    })
    .unzip();
    t = Instant::now();
    let mut spec = if s.fine.is_some() { base } else { pv.tome_spec(base) };
    if let Some(v) = s.block_scale.filter(|_| s.fine.is_none()) {
        for t in &mut spec.tiles {
            t.block_scale = v;
        }
    }
    if let Some(by) = &s.boxes {
        spec.tiles.par_iter_mut().flat_map(|t| &mut t.cells).for_each(|c| crate::unions::fused(&mut c.faces, by.waste));
        crate::meld::tiles(&mut spec, s.max_cells);
    }
    if let Some(side) = s.room_side.filter(|_| s.fine.is_none()) {
        let seen = (s.room_views > 0 && !pv.glances.is_empty()).then(|| crate::unions::crossed(&spec, &pv.glances, pv.grid.size));
        crate::unions::rooms(&mut spec, side, s.room_open, s.room_extra, s.room_waste, seen.as_deref().map(|v| (v, s.room_cost)));
    }
    if let Some(by) = s.knit {
        let seen = crate::unions::crossed(&spec, &pv.glances, pv.grid.size);
        stages.push(("crossed", t.elapsed()));
        t = Instant::now();
        crate::knit::knit(&mut spec, &seen, by);
        stages.push(("knit", t.elapsed()));
        t = Instant::now();
    }
    let mut melded = String::new();
    if let Some(by) = &s.meld {
        melded = crate::meld::meld(&mut spec, &pv.eyes, by);
        stages.push(("meld", t.elapsed()));
        t = Instant::now();
    }
    if let Some(only_concave) = s.pair_cells {
        crate::unions::pair(&mut spec, only_concave);
    }
    if let Some((_, p)) = s.paths.filter(|_| !pv.glances.is_empty()) {
        crate::paths::part(&mut spec, &pv.glances, &p);
    }
    if let Some(side) = s.coarse_side {
        let tile = spec.tile_size;
        let near = |r: &uvd::Aabb| {
            let size = (0..3).map(|k| (r.max[k] - r.min[k]) / tile).product::<f32>().cbrt();
            size * s.block_scale(size) * s.threshold
        };
        let copy = s.meld.filter(|m| m.far).map(|m| (spec.clone(), m));
        let far = copy.as_ref().map(|(c, m)| crate::meld::Far::new(c, &pv.eyes, *m, &near));
        crate::coarse::add(&mut spec, side, s.coarse_extra, s.coarse_fill, s.coarse_gain, s.cell_cap, far.as_ref());
        drop(far);
        stages.push(("coarse", t.elapsed()));
        t = Instant::now();
        for c in &mut spec.coarse {
            // in tiles, what the encoder scales
            let size = (0..3).map(|k| (c.region.max[k] - c.region.min[k]) / tile).product::<f32>().cbrt();
            c.near = s.block_scale(size);
        }
    }
    spec.compact_locators();
    spec.hints.regrow = true;
    let mut written = spec.clone();
    written.order_targets();
    if !enclosed {
        let whole: HashMap<u32, uvd::Aabb> = owned.iter().map(|(_, o)| (o.target.id, o.whole)).collect();
        written.targets.iter_mut().for_each(|t| t.aabb = whole.get(&t.id).copied().unwrap_or(t.aabb));
    }
    let tome = uvd::encode(&written)?;
    drop(written);
    stages.push(("encode", t.elapsed()));
    let known: HashSet<u32> = spec.targets.iter().map(|t| t.id).collect();
    let cells = inside
        .into_iter()
        .map(|c| CellPrevis { cell: c.form_id, refs: c.physics.iter().copied().filter(|r| known.contains(r)).collect() })
        .collect();
    Ok(Output { tome, cells, spec, previs: pv, stages, hidden, missed: missed.unwrap_or_default(), melded, passed_over })
}

/// World units per unit of a block's distance scale inside, what the game sets where no region says otherwise.
pub const THRESHOLD: f32 = 768.0;

/// How far a target with this box is drawn from under [`Settings::small`], if that limits it.
fn draw_range(small: Option<(f32, f32, f32)>, b: &uvd::Aabb) -> Option<f32> {
    let long = (0..3).map(|k| b.max[k] - b.min[k]).fold(0.0, f32::max);
    small.filter(|&(side, _, most)| long <= side.max(most)).map(|(side, far, _)| far * (long / side).max(1.0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_shell_around_an_interior_does_not_stretch_its_box() {
        let b = |lo: f32, hi: f32| uvd::Aabb { min: [lo; 3], max: [hi; 3] };
        let mut boxes = [b(-100.0, 0.0), b(0.0, 300.0), b(-35000.0, 35000.0)];
        super::fit(boxes.iter_mut());
        assert_eq!((boxes[0].min, boxes[1].max), ([-100.0; 3], [300.0; 3]));
        assert_eq!((boxes[2].min, boxes[2].max), ([-132.0; 3], [332.0; 3]));
        let mut alone = [b(-35000.0, 35000.0)];
        super::fit(alone.iter_mut());
        assert_eq!(alone[0].min, [-35000.0; 3]);
    }

    use super::*;

    #[test]
    fn small_targets_are_limited_and_longer_ones_from_farther() {
        let b = |long: f32| uvd::Aabb { min: [0.0; 3], max: [8.0, long, 16.0] };
        let small = Some((100.0, 4000.0, 250.0));
        assert_eq!(draw_range(small, &b(50.0)), Some(4000.0));
        assert_eq!(draw_range(small, &b(200.0)), Some(8000.0));
        assert_eq!(draw_range(small, &b(251.0)), None);
        assert_eq!(draw_range(Some((100.0, 4000.0, 0.0)), &b(101.0)), None);
        assert_eq!(draw_range(None, &b(50.0)), None);
    }
    use crate::precombine::RefFacts;

    #[test]
    fn clusters() {
        for (cell, centre) in [((0, 0), (0, 0)), ((1, -1), (0, 0)), ((2, -2), (3, -3)), ((-34, -8), (-33, -9))] {
            assert_eq!(cluster_centre(cell), centre);
        }
        assert_eq!(tome_path("DLCCoast.esm", 0x0100_ABCD), "vis\\dlccoast.esm\\0000abcd.uvd");
    }

    #[test]
    fn decals_block_no_sight() {
        let placement = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
        let model = scene::Model { path: "wall.nif".into(), ..Default::default() };
        let mut mesh = scene::Mesh::from_tris(vec![[[0.0; 3], [64.0, 0.0, 0.0], [0.0, 0.0, 64.0]]; 2]);
        mesh.parts[0].tris = 0..1;
        mesh.parts.push(Part { tris: 1..2, decal: true, ..Default::default() });
        let refs = [Reference { form_id: 1, kind: BaseKind::Static, model: model.clone(), placement, obnd: None, permanent: true, non_occluder: false, shuts: false }];
        let cell = Cell { form_id: 1, plugin: "a.esm", grid: None, land: None, refs: &refs, physics: &[], combined: &[] };
        let aabb = uvd::Aabb { min: [0.0; 3], max: [64.0; 3] };
        let owned = |n| Owned { target: uvd::Target { aabb, id: 0, cull_distance: None }, whole: aabb, parts: vec![(0, Some(n))], own: Vec::new(), fixed: true, shadow: false };
        let g = geometry(&[cell], &[(model, Ok(mesh))].into(), &[(0, owned(0)), (0, owned(1))], scene::opaque, false);
        assert_eq!((g.opaque.target, g.sheets.target, g.soft.target), (vec![0], vec![], vec![1]));
    }

    struct Files(HashMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    /// A wall 400 wide at `placement` combined with a copy of it for cell 1 of a.esm: the files, the model and the combined meshes.
    fn copies(placement: Placement) -> (Files, scene::Model, Vec<u32>) {
        use crate::keys::{Place, Rooms};
        use crate::precombine::{Join, Placed, combine};
        use nifly::prelude::*;
        let mut nif = NifFile::create(NifVersion::FALLOUT_4);
        let corners = [[-200.0, 0.0], [200.0, 0.0], [200.0, 400.0], [-200.0, 400.0]].map(|[x, z]| vec3(x, 0.0, z));
        for (name, decal) in [("wall", 0), ("copy", 1 << 26)] {
            let shape = nif.create_shape(name, &corners, &[[0, 1, 2], [0, 2, 3]], Some(&[[0.0; 2]; 4]), None).unwrap();
            let shader = nif.edit::<NiShape>(shape).unwrap().shader().unwrap().index();
            let mut shader = nif.edit::<nifly::shaders::BsShaderProperty>(shader).unwrap();
            shader.set_raw_flags_1(decal);
            shader.set_raw_flags_2(0);
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        nif.save(&mut bytes, None).unwrap();
        let mut src = Files([("meshes\\wall.nif".to_owned(), bytes.into_inner())].into());
        let model = scene::Model { path: "wall.nif".into(), ..Default::default() };
        let placed = [Placed { form_id: 5, facts: RefFacts { static_base: true, ..Default::default() }, placement, model: &model, remap: None, leaf: None, listed: false }];
        let (made, _) = combine(1, "a.esm", &Place::Interior(&Rooms::default()), &placed, &src, None, &Join::default());
        let combined: Vec<u32> = made.meshes.iter().map(|m| m.key).collect();
        src.0.extend(made.meshes.into_iter().map(|m| (m.file.path, m.file.bytes)));
        (src, model, combined)
    }

    /// The triangles each target has of a wall combined with a copy of it, of which the reference there is now has the one or neither.
    fn drawn_of_copies(there: bool) -> Vec<usize> {
        let placement = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
        let (src, model, combined) = copies(placement);
        let mut meshes = scene::load_meshes([&model], &src, 0.05);
        meshes.values_mut().for_each(|m| m.as_mut().unwrap().parts.truncate(1));
        let refs = [Reference { form_id: 5, kind: BaseKind::Static, model, placement, obnd: None, permanent: true, non_occluder: false, shuts: false }];
        let cell = Cell { form_id: 1, plugin: "a.esm", grid: None, land: None, refs: if there { &refs } else { &[] }, physics: &[], combined: &combined };
        drawn(&meshes, &[cell], &src, &[]).unwrap().iter().map(|d| d.tris.len()).collect()
    }

    #[test]
    fn what_no_reference_draws_for_a_target_alone_it_has_from_its_mesh() {
        assert_eq!(drawn_of_copies(false), [2, 2]);
        // the one has the reference's besides
        let mut both = drawn_of_copies(true);
        both.sort_unstable();
        assert_eq!(both, [2, 4]);
    }

    #[test]
    fn a_box_is_written_whole_past_a_side_whose_neighbour_has_not_the_target() {
        let region = Some(cluster_region((0, 0)));
        // walls from 8150 to 8550 and a slab from 5144 to 10144, over the side at 8192, and the slab in the cell at that side too
        let (src, _, combined) = copies(Placement { pos: [8350.0, 0.0, 0.0], rot: [0.0; 3], scale: 1.0 });
        let model = scene::Model { path: "none.nif".into(), ..Default::default() };
        let placement = Placement { pos: [6144.0, 0.0, 0.0], rot: [0.0; 3], scale: 1.0 };
        let obnd = Some([-1000.0, 0.0, 0.0, 4000.0, 16.0, 512.0]);
        let refs = [7, 8].map(|form_id| [Reference { form_id, kind: BaseKind::Other, model: model.clone(), placement, obnd, permanent: true, non_occluder: false, shuts: false }]);
        let cell = |form_id, x, refs, physics, combined| Cell { form_id, plugin: "a.esm", grid: Some((x, 0)), land: None, refs, physics, combined };
        let cells = [cell(1, 0, &refs[0], &[7], &combined), cell(2, 1, &refs[1], &[8], &[])];
        let across = |t: &[uvd::Target]| t.iter().map(|t| (t.id, (t.aabb.min[0], t.aabb.max[0]))).collect::<HashMap<_, _>>();
        let [a, b] = [0, 1].map(|n| cells[0].combined_id(n));
        let (cut, slab) = ((8150.0, 8224.0), (5144.0, 8224.0));
        assert_eq!(across(&scene_targets(&cells, region, &src, &[], &HashMap::new()).unwrap()), [(a, cut), (b, cut), (7, slab), (8, slab)].into());

        let o = tome(&cells, region, &src, &[], &Settings { eyes: 0, fine: None, ..Default::default() }, None, None).unwrap();
        let t = uvd::TomeSpec::shell(&uvd::Tome::parse(&o.tome).unwrap()).unwrap();
        let whole = (8150.0, 8550.0);
        assert_eq!((across(&t.targets), t.aabb.max[0]), ([(a, whole), (b, whole), (7, (5144.0, 10144.0)), (8, slab)].into(), 8192.0));
        let listed: HashSet<u32> = o.spec.tiles.iter().flat_map(|t| &t.cells).flat_map(|c| &c.targets).copied().collect();
        assert_eq!(listed.len(), 4);
    }

    #[test]
    fn of_references_with_physics_those_that_occlude_are_still() {
        let placement = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
        let model = scene::Model { path: "wall.nif".into(), ..Default::default() };
        let mesh = scene::Mesh::from_tris(vec![[[0.0; 3], [64.0, 0.0, 0.0], [0.0, 0.0, 64.0]]]);
        let refs = [(BaseKind::Static, true), (BaseKind::Static, false), (BaseKind::Other, true)]
            .map(|(kind, permanent)| Reference { form_id: 1, kind, model: model.clone(), placement, obnd: None, permanent, non_occluder: false, shuts: false });
        let cells = [Cell { form_id: 1, plugin: "a.esm", grid: None, land: None, refs: &refs, physics: &[], combined: &[] }];
        let aabb = uvd::Aabb { min: [0.0; 3], max: [64.0; 3] };
        let owned: Vec<_> = (0..3).map(|r| (0, Owned { target: uvd::Target { aabb, id: 0, cull_distance: None }, whole: aabb, parts: vec![(r, None)], own: Vec::new(), fixed: false, shadow: false })).collect();
        let g = |still| geometry(&cells, &[(model.clone(), Ok(mesh.clone()))].into(), &owned, scene::opaque, still);
        assert_eq!((g(true).still, g(true).fixed), (vec![true, false, false], vec![false; 3]));
        assert!(g(false).still.is_empty());
    }

    #[test]
    fn what_no_target_draws_is_loose() {
        let model = |path: &str| scene::Model { path: path.into(), ..Default::default() };
        let mesh = scene::Mesh::from_tris(vec![[[0.0; 3], [64.0, 0.0, 0.0], [0.0, 0.0, 64.0]]]);
        let refs = [("wall.nif", 0.0), ("chair.nif", 100.0), ("MarkerX.nif", 200.0), ("missing.nif", 300.0)].map(|(path, x)| {
            let placement = Placement { pos: [x, 0.0, 0.0], rot: [0.0; 3], scale: 1.0 };
            Reference { form_id: 1, kind: BaseKind::Other, model: model(path), placement, obnd: None, permanent: true, non_occluder: false, shuts: false }
        });
        let cells = [Cell { form_id: 1, plugin: "a.esm", grid: None, land: None, refs: &refs, physics: &[], combined: &[] }];
        let aabb = uvd::Aabb { min: [0.0; 3], max: [64.0; 3] };
        let owned = (0, Owned { target: uvd::Target { aabb, id: 0, cull_distance: None }, whole: aabb, parts: vec![(0, None)], own: Vec::new(), fixed: false, shadow: false });
        let meshes = ["wall.nif", "chair.nif", "MarkerX.nif"].map(|p| (model(p), Ok(mesh.clone()))).into();
        let l = loose(&cells, &meshes, &[owned], scene::opaque);
        assert_eq!(l.iter().map(|l| (l.aabb.min[0], l.aabb.max[0])).collect::<Vec<_>>(), [(100.0, 164.0)]);
    }

    #[test]
    fn only_permanent_references_occlude() {
        let occludes = |facts: RefFacts| {
            let placement = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
            let model = scene::Model { path: "Architecture\\Wall.nif".into(), ..Default::default() };
            Reference { form_id: 1, kind: BaseKind::Static, model, placement, obnd: None, permanent: facts.permanent(), non_occluder: false, shuts: false }.occludes()
        };
        assert!(occludes(RefFacts { ref_flags: 0x400, linked: vec![0], ..Default::default() }));
        for facts in [
            RefFacts { ref_flags: 0x20, ..Default::default() },
            RefFacts { ref_flags: 0x800, ..Default::default() },
            RefFacts { base_flags: 0x80_0000, ..Default::default() },
            RefFacts { enable_parent: true, ..Default::default() },
            RefFacts { attach: true, ..Default::default() },
            RefFacts { scripted: true, ..Default::default() },
            RefFacts { workshop: true, ..Default::default() },
        ] {
            assert!(!occludes(facts.clone()), "{facts:?}");
        }
    }
}
