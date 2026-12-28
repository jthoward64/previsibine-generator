// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! An interior or exterior cluster as loaded: its scene on the GPU, its previs, and what a view of it shows.

use std::collections::{HashMap, HashSet};

use previsibine::previs::Settings;
use pvb_scene::cells::{Ref, csgs, lib_cell, parse_lists, parse_refs};
use pvb_scene::previs::model::Model;
use pvb_scene::previs::query::{self, Gates, Outcome, View, query};
use pvb_scene::render::{Camera, Counts, Renderer};
use pvb_scene::scene::{self, Options};
use pvb_scene::show::Show;
use pvb_scene::wgpu;

use crate::game::{Game, Place};

/// As far as the game draws.
const FAR: f32 = 353_840.0;

#[derive(Clone, Copy, PartialEq)]
pub struct Pose {
    pub eye: [f32; 3],
    /// Degrees clockwise from north, and down.
    pub heading: f32,
    pub pitch: f32,
    /// Horizontal field of view in degrees.
    pub angle: f32,
}

impl Pose {
    pub fn view(&self, (w, h): (u32, u32)) -> View {
        View::shaped(self.eye, self.heading, self.pitch, self.angle, h as f32 / w as f32, FAR)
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

pub struct Cell {
    pub renderer: Renderer,
    pub show: Show,
    pub model: Option<Model>,
    pub ids: Vec<u32>,
    pub boxes: Vec<uvd::Aabb>,
    pub triangles: usize,
    pub notes: Vec<String>,
    pub misfit: Option<String>,
    pub start: Pose,
    /// Of each target, its place among those of the model.
    in_model: Vec<Option<usize>>,
    meshes: Vec<Option<(u32, usize)>>,
    refs: HashMap<u32, (String, Ref)>,
    merged: HashMap<u32, Vec<(String, Ref)>>,
}

/// What a target is, for a person to read.
pub struct About {
    pub title: String,
    pub lines: Vec<(&'static str, String)>,
}

pub fn load(game: &mut Game, place: &Place, device: &wgpu::Device, queue: &wgpu::Queue, say: &dyn Fn(&str)) -> Result<Cell, String> {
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
    use previsibine::asset::AssetSource;
    let tome = game.files.read(&path);
    if tome.is_none() {
        notes.push(format!("missing: {path}, so nothing here is culled"));
    }
    let model = tome.as_deref().map(Model::load).transpose().map_err(|e| format!("{path}: {e}"))?;
    let parsed = tome.as_deref().map(uvd::Tome::parse).transpose().map_err(|e| format!("{path}: {e}"))?;
    say("Reading meshes");
    let region = match place {
        Place::Interior(_) => None,
        Place::Cluster(_, at) => Some(previsibine::generate::cluster_region(*at)),
    };
    let settings = if region.is_some() { Settings::exterior() } else { Settings::interior() };
    let opt = Options { own: true, doors: true, placed: 2, ..Options::new(region, settings) };
    let sc = scene::load(&cells, &all, parsed.as_ref(), &game.files, &csgs(&game.shared)?, &opt)?;
    say("Sending the cell to the GPU");
    let size = (64, 64);
    let renderer = Renderer::new(device.clone(), queue.clone(), &sc, size.0, size.1)?;
    let show = Show::new(&renderer, size);
    notes.extend(sc.notes.iter().filter(|n| n.starts_with("missing: ")).cloned());
    let by_id: HashMap<u32, usize> = model.iter().flat_map(|m| m.targets.iter().enumerate()).map(|(i, t)| (t.id, i)).collect();
    let ground = cells.iter().filter_map(|(l, r)| lib_cell(l, r).land_grid()).flat_map(|g| g.0).collect::<Vec<_>>();
    Ok(Cell {
        in_model: sc.ids.iter().map(|id| by_id.get(id).copied()).collect(),
        start: start(model.as_ref(), all.iter().flatten(), region, &ground),
        renderer,
        show,
        model,
        ids: sc.ids,
        boxes: sc.boxes,
        triangles: (sc.indices.len() + sc.through.len()) / 3,
        notes,
        misfit: sc.misfit,
        meshes: sc.meshes,
        refs,
        merged,
    })
}

/// A place to stand from which the previs shows much: over a reference, where no solid is.
fn start<'a>(model: Option<&Model>, refs: impl Iterator<Item = &'a Ref>, region: Option<scene::Region>, ground: &[[f32; 3]]) -> Pose {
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
        let o = query(m, &p.view((16, 9)), &Default::default());
        (o.fail.is_none()).then(|| o.visible.iter().filter(|v| **v).count())
    };
    poses.filter_map(|p| Some((drawn(&p)?, p))).max_by_key(|(n, _)| *n).map_or(first, |(_, p)| p)
}

impl Cell {
    pub fn camera(&self, pose: &Pose, size: (u32, u32), open: bool) -> Camera {
        Camera::new(&pose.view(size), size.0, size.1, 0.0).with_open_doors(open)
    }

    /// What `pose` sees of the whole cell, and what the previs draws of it.
    pub fn see(&mut self, pose: &Pose, size: (u32, u32), open: bool) -> Result<Seen, String> {
        self.renderer.resize(size.0, size.1);
        let camera = self.camera(pose, size, open);
        let Counts { mut pixels, through } = self.renderer.counts(&camera)?;
        pixels.resize(self.ids.len(), 0);
        pixels.iter_mut().zip(through).for_each(|(p, t)| *p += t);
        let options = query::Options { gates: if open { Gates::Open } else { Gates::Closed }, ..Default::default() };
        let outcome = self.model.as_ref().map(|m| query(m, &pose.view(size), &options));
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

    /// `at` is a point on it, to tell the reference in a combined mesh by.
    pub fn about(&self, target: usize, at: Option<[f32; 3]>) -> About {
        let id = self.ids[target];
        if let Some((hash, shape)) = self.meshes[target] {
            let mut lines = vec![("Combined mesh", format!("{hash:08X}, shape {shape}"))];
            let near = |r: &Ref| at.map_or(0.0, |p| (0..3).map(|k| (r.pos[k] - p[k]).powi(2)).sum::<f32>());
            let of = self.merged.get(&hash);
            if let Some((key, r)) = of.and_then(|of| of.iter().min_by(|a, b| near(&a.1).total_cmp(&near(&b.1)))) {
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
