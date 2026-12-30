// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! An interior or exterior cluster as loaded: its scene on the GPU, its previs, and what a view of it shows.

use std::collections::{HashMap, HashSet};

use previsibine::asset::AssetSource;
use previsibine::previs::Settings;
use pvb_scene::cells::{CellLists, Ref, csgs, lib_cell, parse_lists, parse_refs};
use pvb_scene::previs::collection::merge;
use pvb_scene::previs::model::Model;
use pvb_scene::previs::query::{self, Gates, Outcome, View, query};
use pvb_scene::render::{Camera, Counts, Renderer};
use pvb_scene::scene::casters::{self, Rules};
use pvb_scene::scene::{self, Options};
use pvb_scene::show::{Marks, Show, With};
use pvb_scene::wgpu;

use crate::game::{Found, Game, Place};

/// As far as the game draws.
const FAR: f32 = 353_840.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub eye: [f32; 3],
    /// Degrees clockwise from north, and down.
    pub heading: f32,
    pub pitch: f32,
    /// Horizontal field of view in degrees.
    pub angle: f32,
}

/// As it is pasted: x,y,z,heading,pitch.
impl std::fmt::Display for Pose {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [x, y, z] = self.eye;
        write!(f, "{x},{y},{z},{},{}", self.heading, self.pitch)
    }
}

impl Pose {
    pub fn view(&self, (w, h): (u32, u32)) -> View {
        View::shaped(self.eye, self.heading, self.pitch, self.angle, h as f32 / w as f32, FAR)
    }
}

/// The cells whose regions raise the occlusion threshold, none for an interior, with what they raise it to.
struct Fineness(Vec<(Option<(i32, i32)>, f32)>);

impl Fineness {
    fn of<'a>(cells: impl Iterator<Item = &'a CellLists>) -> Self {
        Self(cells.filter_map(|c| Some((c.grid, c.threshold?))).collect())
    }

    /// What `pose` sees, to ask the previs with.
    fn view(&self, pose: &Pose, size: (u32, u32)) -> View {
        let mut v = pose.view(size);
        let at = [0, 1].map(|k| (pose.eye[k] / previsibine::generate::CELL_SIZE).floor() as i32);
        if let Some((_, t)) = self.0.iter().find(|(grid, _)| grid.is_none_or(|g| g == (at[0], at[1]))) {
            v.threshold = *t;
        }
        v
    }
}

/// What becomes of a target, in the order of the colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    Seen,
    Needless,
    Culled,
    /// Hidden by the previs, but nothing drawn hides it.
    Wrong,
}

/// What is selected.
#[derive(Clone)]
pub struct Picked {
    /// The id of a target.
    pub target: Option<u32>,
    /// The point on it that was clicked.
    pub at: Option<[f32; 3]>,
    /// The reference that was asked for.
    pub found: Option<Found>,
}

/// What a view of a cell comes to.
pub struct Seen {
    pub classes: Vec<Class>,
    /// Pixels of each target, see-through ones too.
    pub pixels: Vec<u32>,
    /// None without previs.
    pub query: Option<Outcome>,
}

impl Seen {
    pub fn count(&self, c: Class) -> usize {
        self.classes.iter().filter(|x| **x == c).count()
    }

    /// Targets wrongly hidden, those of most pixels first.
    pub fn wrong(&self) -> Vec<usize> {
        let mut all: Vec<usize> = (0..self.classes.len()).filter(|&i| self.classes[i] == Class::Wrong).collect();
        all.sort_by_key(|&i| std::cmp::Reverse(self.pixels[i]));
        all
    }
}

/// What a cell is loaded with besides what its previs handles.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Extra {
    pub others: bool,
    /// Of exteriors, what the game's shadow passes draw.
    pub casters: bool,
}

/// What the game's shadow passes draw.
pub struct Cast {
    pub renderer: Renderer,
    /// Shapes of combined meshes that it leaves out of them for vertex attributes they lack.
    pub refused: usize,
}

pub struct Cell {
    pub renderer: Renderer,
    pub cast: Option<Cast>,
    pub show: Show,
    pub model: Option<Model>,
    pub ids: Vec<u32>,
    pub boxes: Vec<uvd::Aabb>,
    pub triangles: usize,
    pub notes: Vec<String>,
    pub misfit: Option<String>,
    /// How many clusters around have previs that is not here or unread.
    pub unasked: usize,
    pub start: Pose,
    /// Of each target, its place among those of the model.
    in_model: Vec<Option<usize>>,
    meshes: Vec<Option<(u32, usize)>>,
    refs: HashMap<u32, (String, Ref)>,
    merged: HashMap<u32, Vec<(String, Ref)>>,
    /// As in [`Options::placed`].
    placed: u8,
    ground: Ground,
    fineness: Fineness,
}

/// Heights of the terrain by its vertices.
#[derive(Default)]
struct Ground(HashMap<(i32, i32), f32>);

impl Ground {
    const STEP: f32 = 128.0;

    fn new(vertices: &[[f32; 3]]) -> Self {
        Self(vertices.iter().map(|v| (((v[0] / Self::STEP).round() as i32, (v[1] / Self::STEP).round() as i32), v[2])).collect())
    }

    /// Whether it is below a point: every corner of the square the point is over, if there is one.
    fn is_under(&self, p: [f32; 3]) -> bool {
        const CLEAR: f32 = 15.0;
        let (x, y) = ((p[0] / Self::STEP).floor() as i32, (p[1] / Self::STEP).floor() as i32);
        [(0, 0), (1, 0), (0, 1), (1, 1)].iter().all(|(i, j)| self.0.get(&(x + i, y + j)).is_none_or(|z| p[2] > z + CLEAR))
    }
}

pub fn gates(open: bool) -> Gates {
    if open { Gates::Open } else { Gates::Closed }
}

/// What a target is, for a person to read.
pub struct About {
    pub title: String,
    pub lines: Vec<(&'static str, String)>,
}

pub fn load(game: &mut Game, place: &Place, extra: Extra, device: &wgpu::Device, queue: &wgpu::Queue, say: &dyn Fn(&str)) -> Result<Cell, String> {
    say("Reading plugins");
    let dumps = game.cells(place)?;
    let (mut cells, mut all) = (Vec::new(), Vec::new());
    let (mut refs, mut merged) = (HashMap::new(), HashMap::<u32, Vec<_>>::new());
    for (name, text) in &dumps {
        let lists = parse_lists(text, name)?;
        let (own, ids) = parse_refs(text, name)?;
        for r in &own {
            let named = (ids.name(r.form_id), r.clone());
            if let Some(hash) = r.precombined {
                merged.entry(hash).or_default().push(named.clone());
            }
            refs.insert(r.form_id, named);
        }
        cells.push((lists, own.iter().map(Ref::for_library).collect::<Vec<_>>()));
        all.push(own);
    }
    let first = &cells.first().ok_or("no cells")?.0;
    let mut notes = Vec::new();
    let path = previsibine::generate::tome_path(&first.plugin, first.cell);
    let tome = game.files.read(&path);
    if tome.is_none() {
        notes.push(format!("missing: {path}, so nothing here is culled"));
    }
    let mut unasked = Vec::new();
    let model = match &tome {
        Some(own) => {
            let own = Model::load(own).map_err(|e| format!("{path}: {e}"))?;
            let (around, not) = around(&game.files, &first.around);
            unasked = not;
            Some(merge(std::iter::once(own).chain(around).collect(), None))
        }
        None => None,
    };
    let parsed = tome.as_deref().map(uvd::Tome::parse).transpose().map_err(|e| format!("{path}: {e}"))?;
    say("Reading meshes");
    let region = match place {
        Place::Interior(_) => None,
        Place::Cluster(_, at) => Some(previsibine::generate::cluster_region(*at)),
    };
    let settings = if region.is_some() { Settings::exterior() } else { Settings::interior() };
    let placed = if extra.others { 3 } else { 2 };
    let opt = Options { own: true, doors: true, placed, ..Options::new(region, settings) };
    let shared = csgs(&game.shared)?;
    let sc = scene::load(&cells, &all, parsed.as_slice(), &game.files, &shared, &opt)?;
    let size = (64, 64);
    let cast = if extra.casters && region.is_some() {
        say("Reading what casts shadows");
        let c = casters::load(&cells, &all, &game.files, &shared, Rules::Game, false, opt.max_texture)?;
        Some(Cast { renderer: Renderer::new(device.clone(), queue.clone(), &c.combined, size.0, size.1)?, refused: c.lacking.len() })
    } else {
        None
    };
    say("Sending the cell to the GPU");
    let renderer = Renderer::new(device.clone(), queue.clone(), &sc, size.0, size.1)?;
    let show = Show::new(&renderer, size);
    notes.extend(sc.notes.iter().filter(|n| n.starts_with("missing: ")).cloned());
    notes.extend(unasked.iter().cloned());
    let by_id: HashMap<u32, usize> = model.iter().flat_map(|m| m.targets.iter().enumerate()).map(|(i, t)| (t.id, i)).collect();
    let ground = cells.iter().filter_map(|(l, r)| lib_cell(l, r).land_grid()).flat_map(|g| g.0).collect::<Vec<_>>();
    let fineness = Fineness::of(cells.iter().map(|(l, _)| l));
    Ok(Cell {
        in_model: sc.ids.iter().map(|id| by_id.get(id).copied()).collect(),
        start: start(model.as_ref(), &fineness, all.iter().flatten(), region, &ground),
        renderer,
        cast,
        show,
        model,
        ids: sc.ids,
        boxes: sc.boxes,
        triangles: (sc.indices.len() + sc.through.len()) / 3,
        notes,
        misfit: sc.misfit,
        unasked: unasked.len(),
        ground: Ground::new(&ground),
        fineness,
        meshes: sc.meshes,
        refs,
        merged,
        placed,
    })
}

/// The previs of the clusters centred on `cells`, which the game asks together with a cluster's own, and what keeps some from being asked.
fn around(files: &dyn AssetSource, cells: &[(String, u32)]) -> (Vec<Model>, Vec<String>) {
    let (mut models, mut not) = (Vec::new(), Vec::new());
    for path in cells.iter().map(|(plugin, cell)| previsibine::generate::tome_path(plugin, *cell)) {
        match files.read(&path).map(|b| Model::load(&b)) {
            Some(Ok(m)) => models.push(m),
            Some(Err(e)) => not.push(format!("{path}: {e}")),
            None => not.push(format!("missing: {path}, the previs of a cluster next to this one")),
        }
    }
    (models, not)
}

/// A place to stand from which the previs shows much: over a reference, where no solid is.
fn start<'a>(model: Option<&Model>, fineness: &Fineness, refs: impl Iterator<Item = &'a Ref>, region: Option<scene::Region>, ground: &[[f32; 3]]) -> Pose {
    const EYES: f32 = 120.0;
    const TRIED: usize = 48;
    let inside = |p: &[f32; 3]| region.is_none_or(|(lo, hi)| (0..2).all(|k| p[k] > lo[k] && p[k] < hi[k]));
    let mut at: Vec<[f32; 3]> = refs.filter(|r| r.facts.permanent()).map(|r| r.pos).filter(inside).collect();
    if region.is_some() {
        at = ground.iter().copied().filter(inside).collect();
    }
    let every = at.len().div_ceil(TRIED).max(1);
    let poses = at.iter().step_by(every).flat_map(|p| {
        [45.0, 135.0, 225.0, 315.0].map(|heading| Pose { eye: [p[0], p[1], p[2] + EYES], heading, pitch: 0.0, angle: 80.0 })
    });
    let first = Pose { eye: at.first().map_or([0.0; 3], |p| [p[0], p[1], p[2] + EYES]), heading: 0.0, pitch: 0.0, angle: 80.0 };
    let Some(m) = model else { return first };
    let drawn = |p: &Pose| {
        let o = query(m, &fineness.view(p, (16, 9)), &Default::default());
        (o.fail.is_none()).then(|| o.visible.iter().filter(|v| **v).count())
    };
    poses.filter_map(|p| Some((drawn(&p)?, p))).max_by_key(|(n, _)| *n).map_or(first, |(_, p)| p)
}

/// How many pixels show a surface in a box, how many see through it, and which of the targets `by` most of the first are of.
fn in_box(seen: &[(u32, f32)], v: &View, (w, h): (u32, u32), (lo, hi): ([f32; 3], [f32; 3]), by: &[usize]) -> (usize, usize, Option<usize>) {
    const LOOSE: f32 = 1.0;
    let (mut inside, mut past) = (0, 0);
    let mut of = HashMap::<usize, usize>::new();
    for (i, &(id, depth)) in seen.iter().enumerate() {
        let (x, y) = ((i as u32 % w) as f32 + 0.5, (i as u32 / w) as f32 + 0.5);
        let (nx, ny) = ((2.0 * x / w as f32 - 1.0) * v.tx, (1.0 - 2.0 * y / h as f32) * v.ty);
        let ray: [f32; 3] = std::array::from_fn(|k| v.fwd[k] + nx * v.right[k] + ny * v.up[k]);
        let (mut from, mut to) = (0.0f32, f32::INFINITY);
        for k in 0..3 {
            let (a, b) = ((lo[k] - LOOSE - v.eye[k]) / ray[k], (hi[k] + LOOSE - v.eye[k]) / ray[k]);
            (from, to) = (from.max(a.min(b)), to.min(a.max(b)));
        }
        if from > to || depth < from {
            continue;
        }
        if depth > to {
            past += 1;
            continue;
        }
        if by.is_empty() {
            inside += 1;
        } else if by.contains(&(id as usize)) {
            inside += 1;
            *of.entry(id as usize).or_default() += 1;
        }
    }
    (inside, past, of.into_iter().max_by_key(|&(i, n)| (n, std::cmp::Reverse(i))).map(|(i, _)| i))
}

impl Cell {
    pub fn camera(&self, pose: &Pose, size: (u32, u32), open: bool) -> Camera {
        Camera::new(&pose.view(size), size.0, size.1, 0.0).with_open_doors(open)
    }

    /// What `pose` sees, as the game would ask the previs.
    pub fn query_view(&self, pose: &Pose, size: (u32, u32)) -> View {
        self.fineness.view(pose, size)
    }

    /// What `pose` sees of the whole cell, and what the previs draws of it.
    pub fn see(&mut self, pose: &Pose, size: (u32, u32), open: bool) -> Result<Seen, String> {
        self.renderer.resize(size.0, size.1);
        let camera = self.camera(pose, size, open);
        let Counts { mut pixels, through } = self.renderer.counts(&camera)?;
        pixels.resize(self.ids.len(), 0);
        pixels.iter_mut().zip(through).for_each(|(p, t)| *p += t);
        let options = query::Options { gates: gates(open), ..Default::default() };
        let outcome = self.model.as_ref().map(|m| query(m, &self.query_view(pose, size), &options));
        let drawn = |i: usize| match (&outcome, self.in_model[i]) {
            (None, _) => true,
            (Some(o), at) => o.fail.is_none() && at.is_some_and(|t| o.visible[t]),
        };
        let classes = pixels
            .iter()
            .enumerate()
            .map(|(i, &n)| match (drawn(i), n > 0) {
                (true, true) => Class::Seen,
                (true, false) => Class::Needless,
                (false, false) => Class::Culled,
                (false, true) => Class::Wrong,
            })
            .collect();
        Ok(Seen { classes, pixels, query: outcome })
    }

    /// The place of a target among those of the model.
    pub fn model_target(&self, target: usize) -> Option<u32> {
        self.in_model.get(target).copied().flatten().map(|t| t as u32)
    }

    /// Why the query did not draw a target.
    pub fn reason(&self, seen: &Seen, target: usize) -> String {
        use query::Reason;
        let (Some(o), Some(t)) = (&seen.query, self.in_model[target]) else { return "There is no previs here".into() };
        if o.fail.is_some() {
            return "The query failed, so nothing is drawn".into();
        }
        let why: HashSet<&str> = o
            .why
            .iter()
            .filter_map(|w| w.get(t))
            .map(|r| match r {
                Reason::Unflushed => "no previs cell the query reached lists it",
                Reason::Distance => "past its draw distance",
                Reason::Frustum => "its box is out of view",
                Reason::Rect => "its box is out of view of the cells that list it",
                Reason::Covered => "what is in front covers its box",
                Reason::Visible => "drawn",
            })
            .collect();
        if why.contains("drawn") {
            return "Drawn".into();
        }
        // that of the quadrants the box is in says most
        ["what is in front covers its box", "its box is out of view of the cells that list it", "past its draw distance", "its box is out of view"]
            .into_iter()
            .find(|w| why.contains(w))
            .unwrap_or("no previs cell the query reached lists it")
            .to_owned()
    }

    /// The form ID that `key` has here, with what is known of the reference.
    fn reference(&self, key: &str) -> Option<(u32, &Ref)> {
        self.refs.iter().find(|(_, (k, _))| k.eq_ignore_ascii_case(key)).map(|(id, (_, r))| (*id, r))
    }

    /// The box around a reference: of its target if it is one, else by its base.
    pub fn extent(&self, found: &Found) -> ([f32; 3], [f32; 3]) {
        const LEAST: f32 = 16.0;
        let r = self.reference(&found.key);
        if let Some(i) = r.and_then(|(id, _)| self.ids.iter().position(|&i| i == id)) {
            return (self.boxes[i].min, self.boxes[i].max);
        }
        let own = r.and_then(|(_, r)| Some((r.placement(), r.obnd.filter(|b| (0..3).any(|k| b[k] < b[k + 3]))?)));
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        if let Some((at, b)) = own {
            let m = at.matrix();
            for i in 0..8 {
                let v = at.apply(&m, std::array::from_fn(|k| b[k + 3 * (i >> k & 1)]));
                (lo, hi) = (std::array::from_fn(|k| lo[k].min(v[k])), std::array::from_fn(|k| hi[k].max(v[k])));
            }
        } else {
            (lo, hi) = (found.pos, found.pos);
        }
        // something flat is still to be seen
        for k in 0..3 {
            let more = (LEAST - (hi[k] - lo[k])).max(0.0) / 2.0;
            (lo[k], hi[k]) = (lo[k] - more, hi[k] + more);
        }
        (lo, hi)
    }

    /// A pose of this field of view from which most of a reference is seen, and the target that draws it. It leaves the states and marks of
    /// [`Self::show`] empty.
    pub fn frame(&mut self, found: &Found, angle: f32, open: bool) -> Result<(Pose, Option<u32>), String> {
        const SIZE: (u32, u32) = (96, 54);
        const LEAST: f32 = 60.0;
        let (lo, hi) = self.extent(found);
        let centre: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        let radius = (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f32>().sqrt() / 2.0;
        let own = self.reference(&found.key);
        let drawn_by: Vec<usize> = match own {
            Some((id, _)) if self.ids.contains(&id) => (0..self.ids.len()).filter(|&i| self.ids[i] == id).collect(),
            Some((_, Ref { precombined: Some(hash), .. })) => (0..self.ids.len()).filter(|&i| self.meshes[i].is_some_and(|m| m.0 == *hash)).collect(),
            _ => Vec::new(),
        };
        let mut poses = Vec::new();
        for (closer, worth) in [(1.0, 1.0), (0.6, 0.85), (1.7, 0.9)] {
            for pitch in [15.0, 40.0, -15.0] {
                for heading in (0..8).map(|i| 45.0 * i as f32 + 22.5) {
                    let mut pose = Pose { eye: centre, heading, pitch, angle };
                    let v = pose.view(SIZE);
                    let far = (closer * 1.15 * radius / v.ty.min(v.tx)).max(LEAST);
                    pose.eye = std::array::from_fn(|k| centre[k] - far * v.fwd[k]);
                    poses.push((pose, far, worth));
                }
            }
        }
        let mut keep = |stands: &dyn Fn(&Pose) -> bool| {
            let (of, not): (Vec<_>, Vec<_>) = std::mem::take(&mut poses).into_iter().partition(|(p, ..)| stands(p));
            poses = if of.is_empty() { not } else { of };
        };
        keep(&|p| self.ground.is_under(p.eye));
        // where the query fails the camera is in a wall or outside
        if let Some(m) = &self.model {
            keep(&|p| query(m, &self.query_view(p, SIZE), &Default::default()).fail.is_none());
        }
        self.show.set_states(&self.renderer, &vec![0; self.ids.len()]);
        self.show.set_marks(&self.renderer, &Marks::default());
        self.show.resize(&self.renderer, SIZE);
        let mut best = (f32::NEG_INFINITY, poses[0].0, None);
        for (pose, far, worth) in poses {
            self.show.draw(&self.renderer, &self.camera(&pose, SIZE, open), &[[0.0; 4]; 8], [0.0; 3], With { effects: true, ..Default::default() });
            let (inside, past, by) = in_box(&self.show.seen(&self.renderer)?, &pose.view(SIZE), SIZE, (lo, hi), &drawn_by);
            // as if all were seen from equally far
            let score = (inside as f32 + 0.1 * past as f32) * worth * (far / (radius + LEAST)).powi(2);
            if score > best.0 {
                best = (score, pose, by);
            }
        }
        let nearest = || {
            let size = |i: &usize| (0..3).map(|k| self.boxes[*i].max[k] - self.boxes[*i].min[k]).product::<f32>();
            drawn_by.iter().copied().filter(|&i| (0..3).all(|k| self.boxes[i].min[k] <= centre[k] && centre[k] <= self.boxes[i].max[k])).min_by(|a, b| size(a).total_cmp(&size(b)))
        };
        Ok((best.1, best.2.or_else(nearest).map(|i| self.ids[i])))
    }

    /// What a reference that is no target is. `open`: doors are.
    pub fn about_found(&self, found: &Found, open: bool) -> About {
        let r = self.reference(&found.key).map(|r| r.1);
        let title = r.map_or_else(|| found.base.clone(), |r| r.model.path.to_string());
        let what = match r {
            None => "nothing to draw: its base has no model",
            Some(r) if open && r.base_type == "DOOR" && !r.facts.load_door => "no target; not drawn while doors are open",
            Some(Ref { precombined: Some(_), .. }) => "in a combined mesh that is no target here",
            Some(r) if !r.occludes() && !scene::stands(r, self.placed) => "no target, and not drawn in this view",
            Some(_) => "no target, so the previs does not hide it",
        };
        let at = found.pos.map(|v| format!("{v:.1}")).join(", ");
        About { title, lines: vec![("Reference", found.key.clone()), ("Base", found.base.clone()), ("Position", at), ("Previs", what.into())] }
    }

    /// The point clicked, or the reference asked for, tells which reference of a combined mesh is meant.
    pub fn about(&self, target: usize, picked: Option<&Picked>) -> About {
        let at = picked.and_then(|p| p.at);
        let found = picked.and_then(|p| p.found.as_ref());
        let id = self.ids[target];
        if let Some((hash, shape)) = self.meshes[target] {
            let mut lines = vec![("Combined mesh", format!("{hash:08X}, shape {shape}"))];
            let near = |r: &Ref| at.map_or(0.0, |p| (0..3).map(|k| (r.pos[k] - p[k]).powi(2)).sum::<f32>());
            let of = self.merged.get(&hash);
            if let Some(f) = found {
                lines.push(("Reference", f.key.clone()));
                lines.push(("Base", f.base.clone()));
            } else if let Some((key, r)) = of.and_then(|of| of.iter().min_by(|a, b| near(&a.1).total_cmp(&near(&b.1)))) {
                lines.push(("Nearest of its references", format!("{key}, {}", r.base)));
            }
            lines.push(("References in the mesh", of.map_or_else(|| "not listed by the plugin".into(), |of| of.len().to_string())));
            return About { title: format!("Combined mesh {hash:08X}"), lines };
        }
        match self.refs.get(&id) {
            Some((key, r)) => About { title: r.model.path.to_string(), lines: vec![("Reference", key.clone()), ("Base", r.base.clone())] },
            None => About { title: "Terrain, or a reference the plugins no longer have".into(), lines: vec![("Form ID", format!("{id:08X}"))] },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_stands_on_the_ground_and_not_in_it() {
        let flat: Vec<[f32; 3]> = [(0.0, 0.0), (128.0, 0.0), (0.0, 128.0), (128.0, 128.0)].map(|(x, y)| [x, y, x]).to_vec();
        let ground = Ground::new(&flat);
        let at = |x: f32, z: f32| ground.is_under([x, 64.0, z]);
        assert_eq!([at(64.0, 200.0), at(64.0, 100.0), at(64.0, -50.0), at(500.0, -50.0)], [true, false, false, true]);
        assert!(Ground::default().is_under([0.0; 3]));
    }

    #[test]
    fn previs_is_asked_as_finely_as_the_eyes_cell_says() {
        let at = |x: f32| Pose { eye: [x, 10.0, 0.0], heading: 0.0, pitch: 0.0, angle: 90.0 };
        let outside = Fineness(vec![(Some((-1, 0)), 4096.0), (Some((1, 0)), 2048.0)]);
        assert_eq!([-1.0, 0.0, 4095.0, 4096.0].map(|x| outside.view(&at(x), (16, 9)).threshold), [4096.0, 768.0, 768.0, 2048.0]);
        assert_eq!(Fineness(vec![(None, 2048.0)]).view(&at(9000.0), (16, 9)).threshold, 2048.0);
    }

    #[test]
    fn previs_around_that_cannot_be_asked_is_named() {
        struct One(&'static str);
        impl AssetSource for One {
            fn read(&self, path: &str) -> Option<Vec<u8>> {
                (path == self.0).then(|| vec![0; 64])
            }
        }
        let (models, not) = around(&One("vis\\a.esm\\00000001.uvd"), &[("A.esm".into(), 1), ("B.esp".into(), 0x0200_0002)]);
        assert!(models.is_empty());
        assert!(not[0].starts_with("vis\\a.esm\\00000001.uvd: "));
        assert_eq!(not[1..], ["missing: vis\\b.esp\\00000002.uvd, the previs of a cluster next to this one"]);
    }

    #[test]
    fn pixels_count_by_where_their_surface_is() {
        let pose = Pose { eye: [0.0; 3], heading: 0.0, pitch: 0.0, angle: 90.0 };
        let size = (4, 4);
        let of = |depth: f32, id: u32, by: &[usize]| in_box(&[(id, depth); 16], &pose.view(size), size, ([-500.0, 100.0, -500.0], [500.0, 200.0, 500.0]), by);
        assert_eq!(of(150.0, 3, &[]), (16, 0, None));
        assert_eq!(of(150.0, 3, &[2, 3]), (16, 0, Some(3)));
        assert_eq!(of(150.0, 3, &[2]), (0, 0, None));
        assert_eq!(of(50.0, 3, &[3]), (0, 0, None));
        assert_eq!(of(400.0, 3, &[3]), (0, 16, None));
    }
}
