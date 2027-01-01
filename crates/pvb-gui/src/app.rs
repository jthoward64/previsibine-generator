// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window: the view of a cell on the left, its controls on the right.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::{egui, egui_wgpu};
use egui::{Color32, Key, RichText, Sense, Ui, vec2};
use pvb_scene::previs::query::Fail;
use pvb_scene::scene::NONE;
use pvb_scene::show::{HIDDEN, Marks, PICKED, REST, With};
use pvb_scene::wgpu;

use crate::Args;
use crate::build::{Count, End, Order, Run, Task, What};
use crate::cell::{Cast, Cell, Class, Extra, Picked, Pose, Seen, gates};
use crate::find::{self, Install};
use crate::game::{self, Found, Index, Place, Plugin, Profile, Source};
use crate::loader::{Ask, Loader, SIDES, Told};
use crate::marks;

const PANEL: Color32 = Color32::from_rgb(0x34, 0x38, 0x3b);
const WELL: Color32 = Color32::from_rgb(0x27, 0x2a, 0x2d);
const RAISED: Color32 = Color32::from_rgb(0x47, 0x4c, 0x50);
const TEXT: Color32 = Color32::from_rgb(0xe7, 0xe9, 0xe8);
const DIM: Color32 = Color32::from_rgb(0xad, 0xb4, 0xb6);
const SKY: Color32 = Color32::from_rgb(0xb9, 0xc1, 0xc3);
const PICK: Color32 = Color32::from_rgb(0xf2, 0xc2, 0x30);
const WRONG: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);
/// By [`Class`], then for what is no target.
const COLOURS: [Color32; 5] =
    [Color32::from_rgb(0xc9, 0xcf, 0xca), Color32::from_rgb(0x86, 0x8e, 0x8b), Color32::from_rgb(0x5b, 0x8f, 0xd6), WRONG, Color32::from_rgb(0xb0, 0xab, 0x9f)];
const CLASSES: [(Class, &str); 4] = [
    (Class::Seen, "Drawn and visible"),
    (Class::Needless, "Drawn but not visible"),
    (Class::Wrong, "Wrongly hidden"),
    (Class::Culled, "Culled"),
];

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(default)]
struct Settings {
    source: Source,
    /// Instances of Mod Organizer 2 chosen here, by their `ModOrganizer.ini`.
    instances: Vec<String>,
    compare: String,
    order: Order,
    angle: f32,
    speed: f32,
    everything: bool,
    others: bool,
    hide_effects: bool,
    mark: bool,
    boxes: bool,
    cells: bool,
    edges: bool,
    closed: bool,
    sun: bool,
    /// Whether all that is drawn casts shadows, not what does in the game.
    all_cast: bool,
    /// Where it stands: degrees from north, clockwise, and over the ground.
    sun_at: [f32; 2],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Source::default(),
            instances: Vec::new(),
            compare: String::new(),
            order: Order::default(),
            angle: 80.0,
            speed: 700.0,
            everything: false,
            others: true,
            hide_effects: true,
            mark: true,
            boxes: false,
            cells: false,
            edges: false,
            closed: false,
            sun: false,
            all_cast: false,
            sun_at: [135.0, 40.0],
        }
    }
}

/// The way light from a sun at these degrees falls.
fn falling([around, over]: [f32; 2]) -> [f32; 3] {
    let ((x, y), (z, flat)) = (around.to_radians().sin_cos(), over.to_radians().sin_cos());
    [-x * flat, -y * flat, -z]
}

#[derive(Clone, Copy)]
enum Field {
    Data,
    Plugins,
    Mo2,
    Compare,
    Pvb,
    Out,
}

/// A run of `pvb` that the view makes room for until its page is closed.
struct Work {
    task: Task,
    /// None until it is started, or why it could not be.
    run: Option<Result<Run, String>>,
}

type Channel<T> = (Sender<T>, Receiver<T>);

/// What the counts of a view hold for.
type Counted = (Pose, (u32, u32), bool);

pub struct App {
    set: Settings,
    installs: Vec<Install>,
    profiles: Channel<Result<Vec<Profile>, String>>,
    /// Chosen instances that cannot be read, and why.
    unread: Vec<(String, String)>,
    /// The game files are not of a choice made here or before.
    unchosen: bool,
    gpu: egui_wgpu::RenderState,
    loader: Loader,
    chosen: Channel<(Field, PathBuf)>,
    index: [Option<Index>; SIDES],
    cells: [Option<Box<Cell>>; SIDES],
    seen: [Option<Seen>; SIDES],
    seen_at: Option<Counted>,
    failed: [Option<String>; SIDES],
    busy: Option<String>,
    work: Option<Work>,
    side: usize,
    place: Option<Place>,
    pose: Pose,
    frozen: Option<Pose>,
    picked: Option<Picked>,
    /// The target under the mouse, where it gets a box.
    hovered: Option<usize>,
    find: String,
    find_plugin: String,
    /// The list of interiors is to be scrolled to the one chosen.
    reveal: bool,
    /// The reference to go to as typed, why it cannot be, and the one whose cell is being read.
    wanted: String,
    unfound: Option<String>,
    sought: Option<Found>,
    exterior: bool,
    world: usize,
    go: (i32, i32),
    texture: Option<egui::TextureId>,
    /// Lines and colours are to be made again.
    stale: bool,
    asked: Args,
    /// Frames drawn since what was asked for is there.
    settled: u32,
    /// Pictures written
    shots: usize,
    shot: Channel<Arc<egui::ColorImage>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, mut args: Args) -> Result<Self, String> {
        let gpu = cc.wgpu_render_state.clone().ok_or("no GPU with Vulkan")?;
        style(&cc.egui_ctx);
        let mut set: Settings = cc.storage.and_then(|s| eframe::get_value(s, "settings")).unwrap_or_default();
        if args.shot.is_some() {
            set = Settings::default();
        }
        let mut frozen = None;
        if args.data.is_some() || args.mo2.is_some() {
            set.source = Source { pvb: set.source.pvb, plugins: if args.mo2.is_some() { String::new() } else { set.source.plugins }, ..Source::default() };
        }
        for (to, from) in [
            (&mut set.source.data, args.data.take()),
            (&mut set.source.plugins, args.plugins.take()),
            (&mut set.source.mo2, args.mo2.take()),
            (&mut set.source.profile, args.profile.take()),
            (&mut set.source.pvb, args.pvb.take()),
            (&mut set.compare, args.compare.take()),
        ] {
            if let Some(v) = from {
                *to = v;
            }
        }
        let installs = find::installs();
        let unchosen = set.source.is_empty();
        if let Some(i) = installs.first().filter(|_| unchosen) {
            set.source.data = i.data.clone();
            if set.source.plugins.is_empty() {
                set.source.plugins = i.plugins.clone();
            }
        }
        let pose = Pose { eye: [0.0; 3], heading: 0.0, pitch: 0.0, angle: set.angle };
        for s in &args.show {
            match s.as_str() {
                "all" => set.everything = true,
                "boxes" => set.boxes = true,
                "cells" => set.cells = true,
                "edges" => set.edges = true,
                "effects" => set.hide_effects = false,
                "closed" => set.closed = true,
                "sun" => set.sun = true,
                "sun-all" => (set.sun, set.all_cast) = (true, true),
                "freeze" => frozen = Some(pose),
                "second" => {}
                s => return Err(format!("--show {s}: not known; see --help")),
            }
        }
        let loader = Loader::start(cc.egui_ctx.clone(), gpu.device.clone(), gpu.queue.clone());
        let mut app = Self {
            side: usize::from(args.show.iter().any(|s| s == "second")),
            set,
            installs,
            profiles: channel(),
            unread: Vec::new(),
            unchosen,
            gpu,
            loader,
            chosen: channel(),
            index: Default::default(),
            cells: Default::default(),
            seen: Default::default(),
            seen_at: None,
            failed: Default::default(),
            busy: None,
            work: None,
            place: None,
            pose,
            frozen,
            picked: None,
            hovered: None,
            find: String::new(),
            find_plugin: String::new(),
            reveal: false,
            wanted: String::new(),
            unfound: None,
            sought: None,
            exterior: args.cluster.is_some(),
            world: 0,
            go: (0, 0),
            texture: None,
            stale: true,
            asked: args,
            settled: 0,
            shots: 0,
            shot: channel(),
        };
        app.open(0);
        app.open(1);
        app.list_profiles(&cc.egui_ctx);
        Ok(app)
    }

    /// Has `pvb` say which profiles there are.
    fn list_profiles(&mut self, ctx: &egui::Context) {
        // what an earlier run says no longer counts
        self.profiles = channel();
        let (chosen, pvb) = (self.set.instances.clone(), self.set.source.pvb.clone());
        let (tell, ctx) = (self.profiles.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut all = find::instances();
            all.extend(chosen.into_iter().filter(|c| !all.contains(c)).collect::<Vec<_>>());
            if !all.is_empty() {
                let _ = tell.send(game::profiles(&pvb, &all));
                ctx.request_repaint();
            }
        });
    }

    fn take_profiles(&mut self, all: Vec<Profile>) {
        self.installs.retain(|i| i.mo2.is_empty());
        self.unread.clear();
        for (ini, profile) in all {
            match profile {
                Ok(name) => self.installs.push(Install::of_profile(&ini, &name)),
                // those found may be for other games
                Err(why) if self.set.instances.contains(&ini) => self.unread.push((ini, why)),
                Err(_) => {}
            }
        }
        // the one last used comes first
        let (source, installs) = (&mut self.set.source, &self.installs);
        if source.profile.is_empty()
            && let Some(i) = installs.iter().find(|i| !i.mo2.is_empty() && i.mo2 == source.mo2)
        {
            source.profile = i.profile.clone();
        }
    }

    fn ask(&mut self, a: Ask) {
        self.loader.ask(a);
    }

    fn open(&mut self, side: usize) {
        (self.index[side], self.cells[side], self.seen[side], self.failed[side]) = (None, None, None, None);
        self.stale = true;
        let source = if side == 0 { self.set.source.clone() } else { Source { over: self.set.compare.clone(), ..self.set.source.clone() } };
        if source.is_empty() || side == 1 && source.over.is_empty() {
            self.side = 0;
            self.ask(Ask::Close(side));
        } else {
            self.busy = Some("Reading the load order".into());
            self.ask(Ask::Open(side, source));
        }
    }

    fn extra(&self) -> Extra {
        Extra { others: self.set.others, casters: self.set.sun && !self.set.all_cast }
    }

    fn go_to(&mut self, place: Place) {
        self.cells = Default::default();
        self.seen = Default::default();
        self.failed = Default::default();
        (self.picked, self.frozen, self.stale) = (None, self.frozen.filter(|_| self.place.is_none()), true);
        self.sought = None;
        self.busy = Some("Reading plugins".into());
        self.place = Some(place.clone());
        self.ask(Ask::Load(place, self.extra()));
    }

    fn seek(&mut self, id: String) {
        self.unfound = None;
        self.busy = Some("Looking for the reference".into());
        self.ask(Ask::Find(id));
    }

    /// Shows a reference, in its cell once that is there.
    fn show(&mut self, found: Found) {
        if self.place.as_ref() == Some(&found.place) && self.cells[0].is_some() {
            self.focus(found);
            return;
        }
        match &found.place {
            Place::Interior(_) => {
                self.find.clear();
                (self.exterior, self.reveal) = (false, true);
            }
            Place::Cluster(world, at) => {
                self.exterior = true;
                self.go = *at;
                self.world = self.index[0].as_ref().and_then(|x| x.worlds.iter().position(|w| w.key == *world)).unwrap_or(self.world);
            }
        }
        self.go_to(found.place.clone());
        self.sought = Some(found);
    }

    fn focus(&mut self, found: Found) {
        let Some(cell) = &mut self.cells[0] else { return };
        self.stale = true;
        match cell.frame(&found, self.set.angle, !self.set.closed) {
            Ok((pose, target)) => {
                self.pose = pose;
                self.picked = Some(Picked { target, at: None, found: Some(found) });
            }
            Err(e) => self.failed[0] = Some(e),
        }
    }

    fn start(&mut self, task: Task) {
        let Ok(args) = self.set.order.args(task, &self.set.source, self.place.as_ref()) else { return };
        let mut command = game::command(&self.set.source.pvb);
        command.args(args);
        if task == Task::Build {
            // a build needs the GPU's memory, and Windows replaces no open file
            (self.index, self.cells, self.seen, self.failed) = Default::default();
            (self.seen_at, self.picked, self.sought, self.busy) = (None, None, None, None);
            (0..SIDES).for_each(|side| self.ask(Ask::Close(side)));
        }
        self.work = Some(Work { task, run: None });
        self.ask(Ask::Start(command));
    }

    /// Closes the page of a run, and has the view as it was before.
    fn close(&mut self) {
        if self.work.take().is_some_and(|w| w.task == Task::Build) {
            self.asked.pose = self.place.is_some().then(|| self.pose.to_string());
            self.open(0);
            self.open(1);
        }
    }

    fn hear(&mut self, ctx: &egui::Context) {
        while let Ok(all) = self.profiles.1.try_recv() {
            match all {
                Ok(all) => self.take_profiles(all),
                Err(why) => self.unread = self.set.instances.iter().map(|i| (i.clone(), why.clone())).collect(),
            }
        }
        if let Some(Work { run: Some(Ok(run)), .. }) = &mut self.work {
            run.hear();
        }
        while let Ok(t) = self.loader.told.try_recv() {
            // of files that are closed again
            if self.work.as_ref().is_some_and(|w| w.task == Task::Build) && !matches!(t, Told::Started(_)) {
                continue;
            }
            match t {
                Told::Started(run) => {
                    if let Some(w) = &mut self.work {
                        w.run = Some(run);
                    }
                }
                Told::Busy(s) => self.busy = Some(s),
                Told::Idle => self.busy = None,
                Told::Opened(side, Ok(index)) => {
                    (self.index[side], self.failed[side]) = (Some(index), None);
                    match (self.place.clone(), side) {
                        (Some(p), _) => self.ask(Ask::Load(p, self.extra())),
                        (None, 0) => self.first_place(),
                        _ => {}
                    }
                }
                Told::Opened(side, Err(e)) => (self.index[side], self.failed[side]) = (None, Some(e)),
                Told::Found(Ok(found)) => self.show(found),
                Told::Found(Err(e)) => self.unfound = Some(e),
                Told::Loaded(side, place, cell) if self.place.as_ref() == Some(&place) => {
                    match cell {
                        Ok(c) => {
                            let first = side == 0 && self.cells.iter().all(Option::is_none);
                            if first {
                                self.pose = Pose { angle: self.set.angle, ..c.start };
                                if let Some(p) = self.asked.pose.take().and_then(|p| parse(&p, self.set.angle)) {
                                    self.pose = p;
                                }
                            }
                            self.cells[side] = Some(c);
                            if side == 0
                                && let Some(found) = self.sought.take()
                            {
                                self.focus(found);
                            }
                            if first {
                                self.frozen = self.frozen.map(|_| self.pose);
                            }
                        }
                        Err(e) => self.failed[side] = Some(e),
                    }
                    (self.seen_at, self.stale) = (None, true);
                }
                Told::Loaded(..) => {}
            }
        }
        while let Ok((field, path)) = self.chosen.1.try_recv() {
            let path = path.to_string_lossy().into_owned();
            match field {
                Field::Out => {
                    self.set.order.out = path;
                    continue;
                }
                Field::Data => {
                    if let Some(i) = self.installs.iter().find(|i| Path::new(&i.data) == Path::new(&path) && !i.plugins.is_empty()) {
                        self.set.source.plugins = i.plugins.clone();
                    }
                    (self.set.source.data, self.set.source.mo2, self.set.source.profile) = (path, String::new(), String::new());
                }
                Field::Mo2 => {
                    self.set.source.choose(Install { mo2: path.clone(), ..Install::default() });
                    if !self.set.instances.contains(&path) {
                        self.set.instances.push(path);
                    }
                    self.list_profiles(ctx);
                }
                Field::Plugins => self.set.source.plugins = path,
                Field::Pvb => {
                    self.set.source.pvb = path;
                    self.list_profiles(ctx);
                }
                Field::Compare => self.set.compare = path,
            }
            if !matches!(field, Field::Compare) {
                self.open(0);
            }
            self.open(1);
        }
    }

    /// The place the arguments name.
    fn first_place(&mut self) {
        if let Some(id) = self.asked.reference.take() {
            self.seek(id);
            return;
        }
        let Some(index) = &self.index[0] else { return };
        let is = |name: &str, key: &str, id: &str| id.eq_ignore_ascii_case(name) || id.eq_ignore_ascii_case(key);
        let place = if let Some(id) = &self.asked.cell {
            index.interiors.iter().find(|i| is(&i.name, &i.key, id)).map(|i| Place::Interior(i.key.clone())).ok_or(id)
        } else if let Some((id, at)) = &self.asked.cluster {
            let world = index.worlds.iter().position(|w| is(&w.name, &w.key, id));
            self.world = world.unwrap_or(0);
            world.map(|w| Place::Cluster(index.worlds[w].key.clone(), centre(*at))).ok_or(id)
        } else {
            return;
        };
        match place {
            Ok(p) => self.go_to(p),
            Err(id) => self.failed[0] = Some(format!("{id}: no such cell or worldspace")),
        }
    }

    fn choose(&self, field: Field, ctx: &egui::Context) {
        let (tell, ctx) = (self.chosen.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let d = rfd::FileDialog::new();
            let path = match field {
                Field::Data | Field::Compare | Field::Out => d.pick_folder(),
                Field::Plugins => d.add_filter("Load order", &["txt"]).pick_file(),
                Field::Mo2 => d.set_title("Choose the ModOrganizer.ini of an instance").add_filter("Mod Organizer 2", &["ini"]).pick_file(),
                Field::Pvb => d.pick_file(),
            };
            if let Some(p) = path {
                let _ = tell.send((field, p));
                ctx.request_repaint();
            }
        });
    }

    fn target(&self, id: u32) -> Option<usize> {
        self.cells[self.side].as_ref()?.ids.iter().position(|&i| i == id)
    }

    /// Where the shown cell has the selected target.
    fn picked_target(&self) -> Option<usize> {
        self.target(self.picked.as_ref()?.target?)
    }

    fn pick(&mut self, picked: Option<Picked>) {
        (self.picked, self.stale) = (picked, true);
    }

    // the view

    fn view(&mut self, ui: &mut Ui) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let scale = ui.ctx().pixels_per_point();
        let size = ((rect.width() * scale).clamp(16.0, 7680.0) as u32, (rect.height() * scale).clamp(16.0, 4320.0) as u32);
        ui.painter().rect_filled(rect, 0.0, SKY);
        if steer(ui, &response, &mut self.pose, &mut self.set.speed) {
            ui.input(|i| {
                if i.key_pressed(Key::C) && !i.modifiers.command && self.cells.iter().all(Option::is_some) {
                    (self.side, self.stale) = (1 - self.side, true);
                }
                if i.key_pressed(Key::F) && !i.modifiers.command {
                    self.frozen = if self.frozen.is_some() { None } else { Some(self.pose) };
                    self.stale = true;
                }
            });
        }
        if let Err(e) = self.draw(ui, rect, size) {
            self.failed[self.side] = Some(e);
        }
        let under = response.hover_pos().filter(|_| self.set.boxes).map(|p| (p - rect.min) * scale);
        let hovered = under.and_then(|p| {
            let cell = self.cells[self.side].as_ref()?;
            let id = cell.show.id_at(&cell.renderer, p.x as u32, p.y as u32).ok()?;
            Some(id as usize).filter(|&i| i < cell.ids.len())
        });
        if hovered != self.hovered {
            (self.hovered, self.stale) = (hovered, true);
            ui.ctx().request_repaint();
        }
        if response.clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            let (x, y) = ((p.x - rect.left()) / rect.width(), (p.y - rect.top()) / rect.height());
            self.click(x, y, size);
        }
        if self.settled == 3
            && let Some((x, y)) = self.asked.pick.take()
        {
            self.click(x, y, size);
        }
        self.over(ui, rect);
    }

    fn draw(&mut self, ui: &Ui, rect: egui::Rect, size: (u32, u32)) -> Result<(), String> {
        let open = !self.set.closed;
        let from = self.frozen.unwrap_or(self.pose);
        // a frozen view keeps the size it was counted in
        let at = match self.seen_at {
            Some((pose, size, o)) if self.frozen == Some(pose) && o == open => (pose, size, open),
            _ => (from, size, open),
        };
        if self.seen_at != Some(at) {
            for (cell, seen) in self.cells.iter_mut().zip(&mut self.seen) {
                *seen = cell.as_mut().map(|c| c.see(&at.0, at.1, open)).transpose()?;
            }
            (self.seen_at, self.stale) = (Some(at), true);
        }
        if self.stale {
            self.colour(at.1);
            self.stale = false;
        }
        let Some(cell) = &mut self.cells[self.side] else { return Ok(()) };
        cell.show.resize(&cell.renderer, size);
        let mut colours = [[0.0; 4]; 8];
        COLOURS.iter().enumerate().for_each(|(i, c)| colours[i] = plain(*c));
        colours[7] = plain(PICK);
        let [r, g, b, _] = plain(SKY);
        let outside = matches!(self.place, Some(Place::Cluster(..)));
        let with = With { edges: self.set.edges, effects: !self.set.hide_effects, sun: (self.set.sun && outside).then(|| falling(self.set.sun_at)), casters: cell.cast.as_ref().filter(|_| !self.set.all_cast).map(|c| &c.renderer) };
        cell.show.draw(&cell.renderer, &cell.camera(&self.pose, size, open), &colours, [r, g, b], with);
        let mut to = self.gpu.renderer.write();
        let picture = cell.show.picture();
        let id = match self.texture {
            Some(id) => {
                to.update_egui_texture_from_wgpu_texture(&self.gpu.device, &picture, wgpu::FilterMode::Nearest, id);
                id
            }
            None => to.register_native_texture(&self.gpu.device, &picture, wgpu::FilterMode::Nearest),
        };
        self.texture = Some(id);
        ui.painter().image(id, rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        Ok(())
    }

    /// Gives the shown cell the colours and lines of what was counted.
    fn colour(&mut self, size: (u32, u32)) {
        let picked = self.picked_target();
        let (Some(cell), Some(seen)) = (&mut self.cells[self.side], &self.seen[self.side]) else { return };
        // with none drawn there is nothing to tell apart
        let failed = seen.query.as_ref().is_some_and(|q| q.fail.is_some());
        let states: Vec<u32> = seen
            .classes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let shown = self.set.everything || failed || matches!(c, Class::Seen | Class::Needless) || c == Class::Wrong && self.set.mark;
                let colour = match c {
                    _ if failed => Class::Culled as u32,
                    Class::Wrong if !self.set.mark => Class::Culled as u32,
                    c => c as u32,
                };
                colour | if shown { 0 } else { HIDDEN } | if Some(i) == picked { PICKED } else { 0 }
            })
            .collect();
        debug_assert_eq!(REST as usize, COLOURS.len() - 1);
        cell.show.set_states(&cell.renderer, &states);
        let mut marks = Marks::default();
        if self.set.boxes {
            let wrong = (0..cell.boxes.len()).filter(|&i| !failed && seen.classes[i] == Class::Wrong).map(|i| (i, WRONG));
            for (b, c) in wrong.chain(self.hovered.map(|i| (i, Color32::WHITE))).filter_map(|(i, c)| Some((cell.boxes.get(i)?, c))) {
                marks::edges(&mut marks.lines_over, b.min, b.max, c.to_array());
            }
        }
        let from = self.frozen.unwrap_or(self.pose);
        if let Some(m) = cell.model.as_ref().filter(|_| self.set.cells) {
            marks::previs(&mut marks, m, &cell.query_view(&from, size), gates(!self.set.closed), picked.and_then(|t| cell.model_target(t)));
        }
        if let Some((lo, hi)) = match self.picked.as_ref().and_then(|p| p.found.as_ref()) {
            Some(f) => Some(cell.extent(f)),
            None => picked.map(|i| (cell.boxes[i].min, cell.boxes[i].max)),
        } {
            marks::edges(&mut marks.lines_over, lo, hi, PICK.to_array());
        }
        if self.frozen.is_some() {
            marks::camera(&mut marks.lines, &from.view(size), 600.0, PICK.to_array());
        }
        cell.show.set_marks(&cell.renderer, &marks);
    }

    fn click(&mut self, x: f32, y: f32, size: (u32, u32)) {
        let Some(cell) = &self.cells[self.side] else { return };
        let Ok((id, depth)) = cell.show.pick(&cell.renderer, (x * size.0 as f32) as u32, (y * size.1 as f32) as u32) else { return };
        let v = self.pose.view(size);
        let (nx, ny) = ((2.0 * x - 1.0) * v.tx, (1.0 - 2.0 * y) * v.ty);
        let at = std::array::from_fn(|k| v.eye[k] + depth * (v.fwd[k] + nx * v.right[k] + ny * v.up[k]));
        let picked = (id != NONE).then(|| cell.ids.get(id as usize)).flatten().map(|&id| Picked { target: Some(id), at: Some(at), found: None });
        self.pick(picked);
    }

    /// What is written over the view.
    fn over(&mut self, ui: &mut Ui, rect: egui::Rect) {
        let frame = egui::Frame::new().fill(WELL.gamma_multiply(0.94)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(10, 8));
        let area = |name: &'static str, corner: egui::Align2| {
            let at = corner.align_size_within_rect(egui::Vec2::ZERO, rect.shrink(12.0)).min;
            egui::Area::new(egui::Id::unique(name)).pivot(corner).fixed_pos(at).order(egui::Order::Middle)
        };
        let ctx = ui.ctx().clone();
        let mut messages: Vec<(Color32, String)> = Vec::new();
        for (side, e) in self.failed.iter().enumerate() {
            messages.extend(e.iter().map(|e| (WRONG, if side == 1 { format!("Second folder: {e}") } else { e.clone() })));
        }
        if let (Some(seen), Some(cell)) = (&self.seen[self.side], &self.cells[self.side]) {
            match seen.query.as_ref().and_then(|q| q.fail) {
                Some((_, Fail::NoStart)) => messages.push((
                    PICK,
                    "No previs cell holds the camera: it is outside the cell or inside something solid. The game would draw nothing that previs handles here.".into(),
                )),
                Some((_, Fail::Budget { .. })) => {
                    messages.push((WRONG, "The query runs out of room here. The game draws nothing that previs handles in such a frame.".into()));
                }
                None => {}
            }
            if let Some(m) = &cell.misfit {
                messages.push((WRONG, format!("The combined meshes and the previs were not made for each other: {m}")));
            }
            if cell.unasked > 0 {
                messages.push((WRONG, format!("Clusters around this one whose previs is missing or unread: {}. The game would ask it too, and may draw what is wrongly hidden here.", cell.unasked)));
            }
        }
        if self.index[0].is_none() && self.busy.is_none() && messages.is_empty() {
            messages.push((TEXT, "Choose the game's Data folder or a profile under Game files.".into()));
        } else if self.place.is_none() && self.busy.is_none() && messages.is_empty() {
            messages.push((TEXT, "Choose a cell on the right.".into()));
        }
        messages.extend(self.busy.iter().map(|b| (DIM, format!("{b}..."))));
        if self.frozen.is_some() || !messages.is_empty() {
            area("messages", egui::Align2::LEFT_TOP).show(&ctx, |ui| {
                ui.set_max_width((rect.width() - 24.0).min(560.0));
                if self.frozen.is_some() {
                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Culling is frozen at the yellow camera");
                            if ui.button("Return to it").clicked()
                                && let Some(p) = self.frozen
                            {
                                self.pose = p;
                            }
                        });
                    });
                }
                for (colour, m) in messages {
                    frame.show(ui, |ui| ui.colored_label(colour, m));
                }
            });
        }
        if let Some(picked) = self.picked.clone() {
            area("picked", egui::Align2::LEFT_BOTTOM).show(&ctx, |ui| {
                ui.set_max_width((rect.width() - 24.0).min(460.0));
                frame.show(ui, |ui| self.about(ui, &picked));
            });
        }
        if self.asked.shot.is_none() {
            area("keys", egui::Align2::RIGHT_BOTTOM).show(&ctx, |ui| {
                frame.show(ui, |ui| ui.colored_label(DIM, "Drag or arrow keys to look, WASD to fly, Q and E for height, Shift for speed, click to select"));
            });
        }
    }

    fn about(&mut self, ui: &mut Ui, picked: &Picked) {
        let target = self.picked_target();
        let (Some(cell), Some(seen)) = (&self.cells[self.side], &self.seen[self.side]) else { return };
        let mut clear = false;
        let row = |ui: &mut Ui, name: &str, value: String| {
            ui.colored_label(DIM, name);
            ui.add(egui::Label::new(value).wrap());
            ui.end_row();
        };
        let about = target.map(|t| cell.about(t, Some(picked))).or_else(|| Some(cell.about_found(picked.found.as_ref()?, !self.set.closed)));
        ui.horizontal(|ui| {
            ui.label(RichText::new(about.as_ref().map_or("Not a target of this previs", |a| &a.title)).size(14.5));
            clear = ui.small_button("Clear").clicked();
        });
        egui::Grid::new("about").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
            if let Some(id) = picked.target {
                row(ui, "Target", format!("{id:08X}"));
            }
            about.into_iter().flat_map(|a| a.lines).for_each(|(n, v)| row(ui, n, v));
            if let Some(t) = target {
                let name = CLASSES.iter().find(|c| c.0 == seen.classes[t]).map_or("", |c| c.1);
                row(ui, "Previs", name.into());
                row(ui, "Reason", cell.reason(seen, t));
                row(ui, "Visible pixels", thousands(seen.pixels[t] as usize));
            }
        });
        if clear {
            self.pick(None);
        }
    }

    // the panel

    fn panel(&mut self, ui: &mut Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            section(ui, "Game files", self.unchosen, |ui| self.files(ui));
            section(ui, "Cell", true, |ui| self.choice(ui));
            section(ui, "Build", false, |ui| self.build(ui));
            section(ui, "Camera", true, |ui| self.camera(ui));
            section(ui, "Statistics", true, |ui| self.statistics(ui));
            section(ui, "View", true, |ui| self.options(ui));
        });
    }

    fn file(&mut self, ui: &mut Ui, field: Field, value: &str, empty: &str, button: &str) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(button).clicked() {
                    self.choose(field, ui.ctx());
                }
                if !value.is_empty() && !matches!(field, Field::Data | Field::Mo2) && ui.button("Clear").clicked() {
                    let _ = self.chosen.0.send((field, PathBuf::new()));
                    ui.ctx().request_repaint();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = if value.is_empty() { RichText::new(empty).color(DIM) } else { RichText::new(tail(value)) };
                    let shown = ui.add(egui::Label::new(text).truncate());
                    if !value.is_empty() {
                        shown.on_hover_text(value);
                    }
                });
            });
        });
    }

    fn files(&mut self, ui: &mut Ui) {
        let source = &self.set.source;
        let mut chosen = None;
        if !self.installs.is_empty() {
            let now = self.installs.iter().find(|i| source.is(i)).map_or_else(|| if source.mo2.is_empty() { "Another folder".into() } else { Install::of_profile(&source.mo2, &source.profile).name }, |i| i.name.clone());
            egui::ComboBox::from_id_salt("installs").width(ui.available_width()).truncate().selected_text(now).show_ui(ui, |ui| {
                for i in &self.installs {
                    if ui.selectable_label(source.is(i), &i.name).on_hover_text([&i.data, &i.plugins, &i.mo2].map(String::as_str).join("\n").trim()).clicked() {
                        chosen = Some(i.clone());
                    }
                }
            });
        }
        if let Some(i) = chosen.filter(|i| !source.is(i)) {
            self.set.source.choose(i);
            self.open(0);
            self.open(1);
        }
        let s = self.set.source.clone();
        self.file(ui, Field::Data, &s.data, "Data folder", "Choose folder");
        if s.mo2.is_empty() {
            self.file(ui, Field::Plugins, &s.plugins, "plugins.txt, else every plugin", "Choose file");
        }
        self.file(ui, Field::Mo2, &s.mo2, "ModOrganizer.ini", "Choose file");
        let mut forget = None;
        for (ini, why) in &self.unread {
            ui.horizontal(|ui| {
                if ui.button("Forget").clicked() {
                    forget = Some(ini.clone());
                }
                ui.add(egui::Label::new(RichText::new(format!("{} cannot be read", tail(ini))).color(WRONG)).truncate()).on_hover_text(why);
            });
        }
        if let Some(ini) = forget {
            self.set.instances.retain(|i| *i != ini);
            self.unread.retain(|(i, _)| *i != ini);
        }
        self.file(ui, Field::Pvb, &s.pvb, "pvb beside this program", "Choose file");
        if let Some(i) = &self.index[0] {
            ui.colored_label(DIM, format!("{} active plugins. For each cell the last one that changes it counts.", i.plugins.iter().filter(|p| p.active).count()));
            if !i.unread.is_empty() {
                ui.colored_label(WRONG, format!("{} archives cannot be read", i.unread.len())).on_hover_text(i.unread.join("\n"));
            }
        }
    }

    fn reference(&mut self, ui: &mut Ui) {
        let go = ui
            .horizontal(|ui| {
                let width = ui.available_width() - 60.0;
                let field = egui::TextEdit::singleline(&mut self.wanted).hint_text("Reference form ID").desired_width(width);
                let field = ui.add(field).on_hover_text("As xEdit shows it, 0001BAE5, or 01BAE5:Fallout4.esm");
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_enabled(!self.wanted.trim().is_empty(), egui::Button::new("Go to")).clicked() || entered
            })
            .inner;
        if go && !self.wanted.trim().is_empty() {
            self.seek(self.wanted.trim().to_owned());
        }
        if let Some(e) = &self.unfound {
            ui.colored_label(WRONG, e);
        }
    }

    fn choice(&mut self, ui: &mut Ui) {
        if self.index[0].is_some() {
            self.reference(ui);
        }
        segments(ui, &mut self.exterior, &[(false, "Interior"), (true, "Exterior")]);
        let Some(index) = &self.index[0] else { return };
        let mut go = None;
        if self.exterior {
            let Some(w) = index.worlds.get(self.world) else { return };
            let name = |w: &crate::game::World| if w.name.is_empty() { w.key.clone() } else { w.name.clone() };
            egui::ComboBox::from_id_salt("world").width(ui.available_width()).selected_text(name(w)).show_ui(ui, |ui| {
                for (i, w) in index.worlds.iter().enumerate() {
                    ui.selectable_value(&mut self.world, i, name(w));
                }
            });
            let here = match &self.place {
                Some(Place::Cluster(key, at)) if *key == w.key => Some(*at),
                _ => None,
            };
            if let Some(at) = map(ui, &w.clusters, here) {
                go = Some(Place::Cluster(w.key.clone(), at));
            }
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut self.go.0).prefix("Cell X  "));
                ui.add(egui::DragValue::new(&mut self.go.1).prefix("Y  "));
                if ui.button("Go").clicked() {
                    go = Some(Place::Cluster(w.key.clone(), centre(self.go)));
                }
            });
            ui.colored_label(DIM, "Each square is a cluster of 3 by 3 cells. Dark ones have no previs.");
        } else {
            ui.add(egui::TextEdit::singleline(&mut self.find).hint_text("Find by name or form ID").desired_width(f32::INFINITY));
            let find = self.find.trim().to_lowercase();
            let found: Vec<_> = index.interiors.iter().filter(|i| i.name.to_lowercase().contains(&find) || i.key.to_lowercase().contains(&find)).collect();
            egui::Frame::new().fill(WELL).corner_radius(3.0).inner_margin(4.0).show(ui, |ui| {
                let height = compact(ui);
                let mut list = egui::ScrollArea::vertical().max_height(132.0).min_scrolled_height(132.0).auto_shrink(false);
                if std::mem::take(&mut self.reveal)
                    && let Some(n) = found.iter().position(|i| matches!(&self.place, Some(Place::Interior(k)) if *k == i.key))
                {
                    list = list.vertical_scroll_offset((n as f32 - 2.0).max(0.0) * (height + ui.spacing().item_spacing.y));
                }
                list.show_rows(ui, height, found.len(), |ui, rows| {
                    for i in &found[rows] {
                        let here = matches!(&self.place, Some(Place::Interior(k)) if *k == i.key);
                        let name = if i.name.is_empty() { &i.key } else { &i.name };
                        let text = RichText::new(if i.previs.is_empty() { format!("{name}  (no previs)") } else { name.clone() });
                        let text = if i.previs.is_empty() { text.color(DIM) } else { text };
                        if ui.selectable_label(here, text).on_hover_text(&i.key).clicked() {
                            go = Some(Place::Interior(i.key.clone()));
                        }
                    }
                });
            });
            if let Some(Place::Interior(key)) = &self.place
                && let Some(i) = self.index[self.side].as_ref().and_then(|x| x.interiors.iter().find(|i| i.key == *key))
            {
                let or = |s: &str| if s.is_empty() { "None".to_owned() } else { s.to_owned() };
                pairs(ui, "from", [("Combined meshes from", or(&i.meshes)), ("Previs from", or(&i.previs))]);
            }
        }
        if let Some(p) = go {
            self.go_to(p);
        }
    }

    fn build(&mut self, ui: &mut Ui) {
        ui.colored_label(DIM, "Output folder");
        let out = self.set.order.out.clone();
        self.file(ui, Field::Out, &out, "Nothing chosen", "Choose folder");
        let order = &mut self.set.order;
        ui.horizontal(|ui| {
            let name = ui.label("Patch plugin").id;
            ui.add(egui::TextEdit::singleline(&mut order.plugin).hint_text("Previsibines.esp").desired_width(f32::INFINITY)).labelled_by(name);
        });
        ui.colored_label(DIM, "What to build");
        segments(ui, &mut order.what, &[(What::All, "All"), (What::Interiors, "Interiors"), (What::Exteriors, "Exteriors"), (What::Shown, "This cell")]);
        let plugins = self.index[0].as_ref().map(|i| i.plugins.as_slice());
        only_plugins(ui, &mut order.only_plugins, plugins, &order.plugin, &mut self.find_plugin);
        ui.checkbox(&mut order.only_broken, "Only cells that do not work").on_hover_text("Those that Check names, and the clusters they are in");
        ui.checkbox(&mut order.new, "Also cells that have none yet").on_hover_text("Cells no plugin gives combined meshes or previs, as those of a mod made without them");
        let part = order.in_part(self.place.as_ref());
        ui.add_enabled(part, egui::Checkbox::new(&mut order.around, "Also previs of the clusters around"))
            .on_hover_text("Theirs can otherwise hide parts of the clusters built. They keep their combined meshes")
            .on_disabled_hover_text("Only for exteriors built in part: this cell, those of chosen plugins, or only cells that do not work");
        ui.checkbox(&mut order.rebuild, "Build all of it again").on_hover_text("Also what an earlier build left that would come out the same");
        ui.checkbox(&mut order.loose_copies, "Loose copies").on_hover_text("Also writes loose the files that loose ones of mods would win over. Install them over those mods");
        ui.checkbox(&mut order.load_order_ids, "Load order IDs").on_hover_text("Makes previs of references that mods add work too, for this load order alone. Needs a plugins.txt");
        ui.checkbox(&mut order.ps4, "Build PS4 files (alpha)").on_hover_text("Also writes PS4/<patch> - Main.ba2, to be used on a PS4 in place of the archive for the PC. Not tested on a console");
        let name = ui.colored_label(DIM, "Settings").id;
        ui.add(egui::TextEdit::multiline(&mut order.settings).code_editor().hint_text("exterior.tome.fine.voxel=32").desired_rows(2).desired_width(f32::INFINITY))
            .labelled_by(name)
            .on_hover_text("name=value, one on a line, as docs/Settings.md has them");
        let mut start = None;
        ui.columns(2, |c| {
            for (c, (task, name)) in c.iter_mut().zip([(Task::Check, "Check"), (Task::Build, "Build")]) {
                let ready = self.set.order.args(task, &self.set.source, self.place.as_ref());
                let button = c.add_enabled_ui(ready.is_ok(), |ui| ui.add_sized([ui.available_width(), 26.0], egui::Button::new(name))).inner;
                if button.clicked() {
                    start = Some(task);
                }
                match (ready, task) {
                    (Err(e), _) => button.on_disabled_hover_text(e),
                    (_, Task::Check) => button.on_hover_text("Names the cells whose combined meshes or previs do not work, and builds nothing"),
                    (_, Task::Build) => button.on_hover_text("Closes the cell in view until the build is done"),
                };
            }
        });
        if let Some(task) = start {
            self.start(task);
        }
    }

    /// How a run of `pvb` goes, in place of the view.
    fn page(&mut self, ui: &mut Ui) {
        let Some(Work { task, run }) = &mut self.work else { return };
        let task = *task;
        let (mut close, mut again, mut compare) = (false, false, false);
        egui::Frame::new().fill(WELL).inner_margin(24.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let run = match run {
                None => {
                    ui.label(RichText::new("Closing game files").size(20.0));
                    return;
                }
                Some(Err(e)) => {
                    ui.colored_label(WRONG, e.as_str());
                    close = ui.button("Back to the view").clicked();
                    return;
                }
                Some(Ok(run)) => run,
            };
            let (title, colour) = match (run.ended.map(|e| e.0), task) {
                (None, _) => (run.stage(task), TEXT),
                (Some(End::Done), Task::Build) => ("The build is done", TEXT),
                (Some(End::Done), Task::Check) => ("The check is done", TEXT),
                (Some(End::Stopped), _) => ("Stopped", PICK),
                (Some(End::Failed), _) => ("Failed", WRONG),
            };
            ui.label(RichText::new(title).size(20.0).color(colour));
            ui.colored_label(DIM, clock(run.took().as_secs()));
            if run.ended.is_none() {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            for (name, count) in [("Combined meshes of cells", run.cells), ("Previs", run.tomes)] {
                if let Some((n, of)) = count.filter(|c: &Count| c.1 > 0) {
                    ui.label(format!("{name}: {} of {}", thousands(n), thousands(of)));
                    ui.add(egui::ProgressBar::new(n as f32 / of as f32).desired_height(10.0).fill(COLOURS[Class::Culled as usize]));
                }
            }
            ui.horizontal(|ui| match (run.ended.map(|e| e.0), task) {
                (None, _) => {
                    if ui.button("Cancel").clicked() {
                        run.stop();
                    }
                }
                (Some(end), Task::Build) => {
                    if end == End::Done {
                        let out = std::path::Path::new(&self.set.order.out).canonicalize().ok();
                        if out.is_some() && out != std::path::Path::new(&self.set.source.data).canonicalize().ok() {
                            compare = ui.button("Compare with the result").on_hover_text("Lays the output folder over the Data folder as a mod. C switches between the two").clicked();
                        }
                    } else {
                        again = ui.button("Go on").on_hover_text("Builds the same again from what is finished").clicked();
                    }
                    close = ui.button("Back to the view").clicked();
                }
                (Some(_), Task::Check) => close = ui.button("Back to the view").clicked(),
            });
            if run.ended.is_some_and(|e| e.0 != End::Done) && task == Task::Build {
                ui.colored_label(DIM, "What is finished is kept in the output folder, and the same build goes on from it.");
            }
            egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut run.log.as_str()).code_editor().desired_width(f32::INFINITY));
            });
        });
        if compare {
            self.set.compare = self.set.order.out.clone();
        }
        if close || compare {
            self.close();
        } else if again {
            self.start(task);
        }
    }

    fn camera(&mut self, ui: &mut Ui) {
        ui.columns(3, |c| {
            for (k, name) in ["X  ", "Y  ", "Z  "].into_iter().enumerate() {
                c[k].add_sized([c[k].available_width(), 24.0], egui::DragValue::new(&mut self.pose.eye[k]).prefix(name).max_decimals(1).speed(4.0));
            }
        });
        let wide = (ui.available_width() - 150.0).max(60.0);
        egui::Grid::new("camera").num_columns(2).spacing([10.0, 7.0]).show(ui, |ui| {
            ui.spacing_mut().slider_width = wide;
            let mut row = |name: &str, s: egui::Slider| {
                let name = ui.label(name).id;
                ui.add(s.max_decimals(1)).labelled_by(name);
                ui.end_row();
            };
            row("Heading", egui::Slider::new(&mut self.pose.heading, 0.0..=360.0));
            row("Pitch", egui::Slider::new(&mut self.pose.pitch, -89.0..=89.0));
            row("View angle", egui::Slider::new(&mut self.set.angle, 40.0..=120.0));
            row("Fly speed", egui::Slider::new(&mut self.set.speed, 50.0..=8000.0).logarithmic(true));
        });
        self.pose.angle = self.set.angle;
        ui.horizontal(|ui| {
            if ui.button("Copy pose").clicked() {
                ui.ctx().copy_text(self.pose.to_string());
            }
            if ui.button("Paste pose").on_hover_text("x,y,z,heading[,pitch]").clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            if ui.button("Reset").clicked()
                && let Some(c) = &self.cells[self.side]
            {
                self.pose = Pose { angle: self.set.angle, ..c.start };
            }
        });
        if let Some(p) = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Paste(s) = e { parse(s, self.set.angle) } else { None }))
        {
            self.pose = p;
        }
    }

    fn statistics(&mut self, ui: &mut Ui) {
        let both = self.seen.iter().all(Option::is_some);
        if both {
            let mut side = self.side;
            segments(ui, &mut side, &[(0, "First"), (1, "Second")]);
            if side != self.side {
                (self.side, self.stale) = (side, true);
            }
        }
        let Some(seen) = &self.seen[self.side] else {
            ui.colored_label(DIM, "No cell is loaded.");
            return;
        };
        let all = seen.classes.len().max(1) as f32;
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
        let mut x = bar.left();
        for (c, _) in CLASSES {
            let w = bar.width() * seen.count(c) as f32 / all;
            ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(x, bar.top()), vec2(w, bar.height())), 0.0, COLOURS[c as usize]);
            x += w;
        }
        let numbers = |seen: &Seen, c| RichText::new(thousands(seen.count(c)));
        egui::Grid::new("tally").num_columns(if both { 4 } else { 3 }).min_col_width(0.0).spacing([10.0, 4.0]).show(ui, |ui| {
            if both {
                ui.label("");
                ui.label("");
                ui.colored_label(DIM, "First");
                ui.colored_label(DIM, "Second");
                ui.end_row();
            }
            for (c, name) in CLASSES {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(dot, 1.0, COLOURS[c as usize]);
                ui.label(name);
                for s in if both { &self.seen[..] } else { std::slice::from_ref(&self.seen[self.side]) }.iter().flatten() {
                    let n = numbers(s, c);
                    ui.label(if c == Class::Wrong && s.count(c) > 0 { n.color(WRONG).strong() } else { n });
                }
                ui.end_row();
            }
        });
        let Some(cell) = &self.cells[self.side] else { return };
        let wrong = seen.wrong();
        let mut pick = None;
        if !wrong.is_empty() && seen.query.as_ref().is_none_or(|q| q.fail.is_none()) {
            egui::Frame::new().fill(WELL).corner_radius(3.0).inner_margin(6.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.colored_label(DIM, "Wrongly hidden, by visible pixels");
                compact(ui);
                egui::ScrollArea::vertical().id_salt("wrong").max_height(120.0).show(ui, |ui| {
                    for &t in wrong.iter().take(100) {
                        let id = cell.ids[t];
                        let title = cell.about(t, None).title;
                        let text = format!("{}  {}", thousands(seen.pixels[t] as usize), tail(&title));
                        if ui.selectable_label(self.picked.as_ref().is_some_and(|p| p.target == Some(id)), text).on_hover_text(format!("{title}\n{id:08X}")).clicked() {
                            pick = Some(Picked { target: Some(id), at: None, found: None });
                        }
                    }
                });
            });
        }
        let query = match &seen.query {
            None => "No previs".into(),
            Some(q) => match q.fail {
                None => "Succeeded".to_owned(),
                Some((_, Fail::NoStart)) => "Failed: no start cell".into(),
                Some((_, Fail::Budget { .. })) => "Failed: out of room".into(),
            },
        };
        let sum = |f: fn(&pvb_scene::previs::query::Stats) -> u32| seen.query.as_ref().map_or(0, |q| q.stats.iter().map(f).sum::<u32>());
        pairs(
            ui,
            "query",
            [
                ("Query", query),
                ("Previs cells walked", thousands(sum(|s| s.cells_walked) as usize)),
                ("Evictions", thousands(sum(|s| s.evictions) as usize)),
                ("Targets", thousands(seen.classes.len())),
                ("Triangles in the cell", thousands(cell.triangles)),
            ],
        );
        if !cell.notes.is_empty() {
            ui.collapsing(RichText::new(format!("{} files or parts are missing", cell.notes.len())).color(WRONG), |ui| {
                for n in &cell.notes {
                    ui.label(n.strip_prefix("missing: ").unwrap_or(n));
                }
            });
        }
        if pick.is_some() {
            self.pick(pick);
        }
    }

    fn options(&mut self, ui: &mut Ui) {
        let before = (self.set.everything, self.set.mark, self.set.boxes, self.set.cells, self.frozen.is_some());
        let mut frozen = self.frozen.is_some();
        let button = egui::Button::new(if frozen { "Unfreeze culling" } else { "Freeze culling here" });
        if ui.add_sized([ui.available_width(), 26.0], button.selected(frozen)).on_hover_text("F").clicked() {
            frozen = !frozen;
            self.frozen = frozen.then_some(self.pose);
        }
        ui.colored_label(DIM, "Show");
        segments(ui, &mut self.set.everything, &[(false, "As in game"), (true, "Everything")]);
        let others = ui.checkbox(&mut self.set.others, "Things previs does not handle");
        if others.on_hover_text("Furniture, containers and whatever a quest can switch off, such as the ground of Diamond City. Some of it may be off in the game").changed()
            && let Some(p) = self.place.clone()
        {
            self.busy = Some("Reading plugins".into());
            self.ask(Ask::Load(p, self.extra()));
        }
        ui.checkbox(&mut self.set.hide_effects, "Hide fog, light beams and glows").on_hover_text("They cover what is behind them and take its clicks. They still count in the statistics");
        ui.checkbox(&mut self.set.mark, "Mark wrongly hidden in red");
        ui.colored_label(DIM, "Overlays");
        let edges = self.cells[self.side].as_ref().is_none_or(|c| c.show.has_edges());
        ui.columns(2, |c| {
            c[0].checkbox(&mut self.set.cells, "Previs cells")
                .on_hover_text("Green: the cell the camera is in and its portals. Blue: those one portal on. Orange: the way to the selected target. Red: the cells that list it, if the previs does not get there");
            c[1].add_enabled(edges, egui::Checkbox::new(&mut self.set.edges, "Outlines"));
        });
        ui.checkbox(&mut self.set.boxes, "Boxes on hovered and wrongly hidden").on_hover_text("White on the target under the mouse, red on those wrongly hidden, also behind walls");
        if let Some(p @ Place::Cluster(..)) = self.place.clone() {
            ui.checkbox(&mut self.set.sun, "Sun").on_hover_text("With shadows of what is up to two cells away");
            if self.set.sun {
                segments(ui, &mut self.set.all_cast, &[(false, "Shadows as in game"), (true, "Everything casts")]);
                let [around, over] = &mut self.set.sun_at;
                ui.add(egui::Slider::new(around, 0.0..=360.0).suffix("°").text("Direction"));
                ui.add(egui::Slider::new(over, 5.0..=90.0).suffix("°").text("Height"));
            }
            let there = self.cells.iter().flatten().all(|c| c.cast.is_some());
            if self.extra().casters && !there && self.busy.is_none() && self.failed.iter().all(Option::is_none) {
                self.busy = Some("Reading plugins".into());
                self.ask(Ask::Load(p, self.extra()));
            }
            if let Some(Cast { refused: n @ 1.., .. }) = self.cells[self.side].as_ref().filter(|_| self.extra().casters).and_then(|c| c.cast.as_ref()) {
                ui.colored_label(WRONG, format!("{n} combined shapes cast no shadow")).on_hover_text("They lack vertex attributes that the game's shaders ask for");
            }
        }
        ui.colored_label(DIM, "Doors");
        segments(ui, &mut self.set.closed, &[(false, "Open"), (true, "Closed")]);
        ui.colored_label(DIM, "Compare with");
        let compare = self.set.compare.clone();
        self.file(ui, Field::Compare, &compare, "Nothing chosen", "Choose folder");
        if !compare.is_empty() {
            ui.colored_label(DIM, "Laid over the Data folder as a mod. C switches between the two.");
        }
        if before != (self.set.everything, self.set.mark, self.set.boxes, self.set.cells, self.frozen.is_some()) {
            self.stale = true;
        }
    }

    /// Whether nothing asked for is still to come.
    fn there(&self) -> bool {
        let wanted = self.asked.cell.is_some() || self.asked.cluster.is_some() || self.place.is_some();
        let failed = self.failed.iter().chain([&self.unfound]).any(Option::is_some);
        self.busy.is_none() && (failed || (0..SIDES).all(|s| self.index[s].is_none() || !wanted || self.cells[s].is_some()))
    }

    /// Prints what the window shows.
    fn tell(&self) {
        let size = self.seen_at.map(|s| s.1);
        for (side, (seen, cell)) in self.seen.iter().zip(&self.cells).enumerate() {
            if let (Some(s), Some(c)) = (seen, cell) {
                let n: Vec<String> = CLASSES.iter().map(|(c, name)| format!("{name} {}", s.count(*c))).collect();
                let fail = s.query.as_ref().map(|q| q.fail);
                println!("{side}\t{:?}\t{size:?}\t{}\tfail {fail:?}\t{} missing\tmisfit {:?}", self.pose.eye, n.join(", "), c.notes.len(), c.misfit);
                c.notes.iter().for_each(|n| println!("  {n}"));
                c.cast.iter().for_each(|c| println!("  {} combined shapes cast no shadow", c.refused));
                s.wrong().iter().for_each(|&t| println!("  wrong\t{:08x}\t{}\t{}", c.ids[t], s.pixels[t], c.reason(s, t)));
            }
        }
        if let (Some(p), Some(c), Some(s)) = (&self.picked, &self.cells[self.side], &self.seen[self.side]) {
            if let Some(t) = self.picked_target() {
                let about = c.about(t, Some(p));
                println!("picked\t{:08X}\t{}\t{:?}\t{}\t{} pixels", c.ids[t], about.title, about.lines, c.reason(s, t), s.pixels[t]);
            } else if let Some(f) = &p.found {
                let about = c.about_found(f, !self.set.closed);
                println!("picked\tno target\t{}\t{:?}", about.title, about.lines);
            }
        }
        self.failed.iter().chain([&self.unfound]).flatten().for_each(|e| println!("failed: {e}"));
    }

    /// Writes the picture asked for once everything is there, one for each pose asked for, and ends.
    fn shoot(&mut self, ctx: &egui::Context) {
        let Some(mut path) = self.asked.shot.clone() else { return };
        if self.shots > 0 || !self.asked.poses.is_empty() {
            path.set_extension(format!("{}.{}", self.shots + 1, path.extension().and_then(|e| e.to_str()).unwrap_or("png")));
        }
        ctx.request_repaint();
        if let Ok(image) = self.shot.1.try_recv() {
            let [w, h] = image.resolution();
            let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
            let written = std::fs::File::create(&path).map_err(|e| e.to_string()).and_then(|f| {
                let mut to = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
                to.set_color(png::ColorType::Rgba);
                to.write_header().and_then(|mut t| t.write_image_data(&bytes)).map_err(|e| e.to_string())
            });
            if let Err(e) = written {
                eprintln!("{}: {e}", path.display());
            }
            self.tell();
            match self.asked.poses.pop().map(|p| parse(&p, self.set.angle).ok_or(p)) {
                Some(Ok(p)) => (self.pose, self.shots, self.settled) = (p, self.shots + 1, 0),
                Some(Err(p)) => {
                    eprintln!("{p}: want x,y,z,heading[,pitch]");
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                None => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
            return;
        }
        self.settled = if self.there() { self.settled + 1 } else { 0 };
        if self.settled == 6 {
            let tell = self.shot.0.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                let _ = tell.send(image);
            })));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.hear(ui.ctx());
        // a picture asked for is of the view alone
        if self.asked.shot.is_none() {
            egui::Panel::right("panel")
                .default_size(348.0)
                .size_range(320.0..=520.0)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin { left: 12, right: 4, top: 4, bottom: 4 }))
                .show(ui, |ui| ui.add_enabled_ui(self.work.is_none(), |ui| self.panel(ui)));
        }
        egui::CentralPanel::no_frame().show(ui, |ui| if self.work.is_some() { self.page(ui) } else { self.view(ui) });
        let ctx = ui.ctx().clone();
        self.shoot(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.asked.shot.is_none() {
            eframe::set_value(storage, "settings", &self.set);
        }
    }
}

/// View angles the camera turns by in a drag across the view.
const DRAG: f32 = 3.0;
/// Degrees a second the arrow keys turn the camera by.
const TURN: f32 = 90.0;

/// Moves the camera by the mouse and keys. Returns whether the keys are for the view and not for a field of the panel.
fn steer(ui: &Ui, view: &egui::Response, pose: &mut Pose, speed: &mut f32) -> bool {
    if view.is_pointer_button_down_on() {
        view.request_focus();
    }
    // else egui moves the focus to another widget by the arrow keys
    let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
    ui.memory_mut(|m| m.set_focus_lock_filter(view.id, arrows));
    let turn = |pose: &mut Pose, by: egui::Vec2| {
        pose.heading = (pose.heading + by.x).rem_euclid(360.0);
        pose.pitch = (pose.pitch + by.y).clamp(-89.0, 89.0);
    };
    if view.dragged() {
        turn(pose, view.drag_delta() * DRAG * pose.angle / view.rect.width());
    }
    if ui.ctx().egui_wants_keyboard_input() && !view.has_focus() {
        return false;
    }
    let moving = ui.input(|i| {
        if view.hovered() && i.smooth_scroll_delta().y != 0.0 {
            *speed = (*speed * (i.smooth_scroll_delta().y * 0.004).exp()).clamp(50.0, 8000.0);
        }
        let on = |k| f32::from(u8::from(i.key_down(k)));
        let (ahead, side, up) = (on(Key::W) - on(Key::S), on(Key::D) - on(Key::A), on(Key::E) - on(Key::Q));
        let by = vec2(on(Key::ArrowRight) - on(Key::ArrowLeft), on(Key::ArrowDown) - on(Key::ArrowUp));
        if (ahead, side, up) == (0.0, 0.0, 0.0) && by == egui::Vec2::ZERO || i.modifiers.command {
            return false;
        }
        let dt = i.stable_dt.min(0.1);
        turn(pose, by * TURN * dt);
        let v = pose.view((16, 9));
        let step = *speed * dt * if i.modifiers.shift { 4.0 } else { 1.0 };
        for k in 0..3 {
            pose.eye[k] += step * (ahead * v.fwd[k] + side * v.right[k] + if k == 2 { up } else { 0.0 });
        }
        true
    });
    if moving {
        ui.ctx().request_repaint();
    }
    true
}

fn plain(c: Color32) -> [f32; 4] {
    c.to_array().map(|v| f32::from(v) / 255.0)
}

/// The centre of the 3 x 3 cluster a cell is in.
fn centre((x, y): (i32, i32)) -> (i32, i32) {
    let c = |v: i32| (v + 1).div_euclid(3) * 3;
    (c(x), c(y))
}

/// A pose `x,y,z,heading[,pitch]`, as `pvb-harness` takes them.
fn parse(text: &str, angle: f32) -> Option<Pose> {
    let v: Vec<f32> = text.trim().split(',').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
    match v[..] {
        [x, y, z, heading] => Some(Pose { eye: [x, y, z], heading, pitch: 0.0, angle }),
        [x, y, z, heading, pitch] => Some(Pose { eye: [x, y, z], heading, pitch, angle }),
        _ => None,
    }
}

/// The end of a path, which tells more than its start.
fn tail(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(2)..].join("/")
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let first = s.len() % 3;
    s.char_indices().flat_map(|(i, c)| (i > 0 && i % 3 == first).then_some(',').into_iter().chain([c])).collect()
}

fn clock(seconds: u64) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

fn section(ui: &mut Ui, name: &str, open: bool, add: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(name).size(14.5)).default_open(open).show_unindented(ui, |ui| {
        ui.set_max_width(ui.available_width() - 10.0);
        ui.add_space(2.0);
        add(ui);
        ui.add_space(8.0);
    });
    ui.separator();
}

/// Makes the rows of a list low, and returns how high they are.
fn compact(ui: &mut Ui) -> f32 {
    let s = ui.spacing_mut();
    (s.interact_size.y, s.item_spacing.y, s.button_padding.y) = (20.0, 2.0, 2.0);
    s.interact_size.y
}

fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) {
    ui.columns(choices.len(), |c| {
        for (c, (v, name)) in c.iter_mut().zip(choices) {
            if c.add_sized([c.available_width(), 24.0], egui::Button::new(*name).selected(value == v)).clicked() {
                *value = *v;
            }
        }
    });
}

/// A list to choose plugins from whose cells are built.
/// `all` is none until the load order is read.
fn only_plugins(ui: &mut Ui, chosen: &mut Vec<String>, all: Option<&[Plugin]>, patch: &str, find: &mut String) {
    let text = if chosen.is_empty() { "Cells of every active plugin".to_owned() } else { format!("Only cells of {}", chosen.join(", ")) };
    let list = egui::ComboBox::from_id_salt("only plugins").width(ui.available_width()).height(300.0).truncate().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let shown = list.selected_text(text).show_ui(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.add_enabled(!chosen.is_empty(), egui::Button::new("Every active plugin")).clicked() {
                chosen.clear();
            }
            ui.add(egui::TextEdit::singleline(find).hint_text("Find by name").desired_width(f32::INFINITY));
        });
        let wanted = find.trim().to_lowercase();
        let absent: Vec<_> = all.map_or(Vec::new(), |l| chosen.iter().filter(|c| !l.iter().any(|p| p.name == **c)).cloned().collect());
        // pvb leaves the patch out of the load order
        let there = all.unwrap_or_default().iter().filter(|p| !p.name.eq_ignore_ascii_case(patch.trim()));
        let rows = absent.iter().map(|n| (n, Some(("  (not found)", WRONG)))).chain(there.map(|p| (&p.name, (!p.active).then_some(("", DIM)))));
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            for (name, lacks) in rows.filter(|(n, _)| n.to_lowercase().contains(&wanted)) {
                let mut on = chosen.contains(name);
                let text = lacks.map_or_else(|| RichText::new(name), |(what, colour)| RichText::new(format!("{name}{what}")).color(colour));
                if ui.checkbox(&mut on, text).changed() {
                    if on {
                        chosen.push(name.clone());
                    } else {
                        chosen.retain(|c| c != name);
                    }
                }
            }
        });
    });
    shown.response.on_hover_text("Cells these plugins have records of, and the clusters they are in. Those without combined meshes or previs only with the choice for them below. Dimmed ones are not active, and are loaded for the build when chosen");
}

fn pairs<const N: usize>(ui: &mut Ui, id: &str, rows: [(&str, String); N]) {
    egui::Grid::new(id).num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
        for (name, value) in rows {
            ui.colored_label(DIM, name);
            ui.label(value);
            ui.end_row();
        }
    });
}

/// The clusters of a worldspace, north up. Returns one that is clicked.
fn map(ui: &mut Ui, clusters: &[((i32, i32), bool)], here: Option<(i32, i32)>) -> Option<(i32, i32)> {
    let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
    // what has previs says how much of the map matters
    let some = clusters.iter().any(|c| c.1);
    for ((x, y), _) in clusters.iter().filter(|c| c.1 || !some) {
        (lo, hi) = ((lo.0.min(*x), lo.1.min(*y)), (hi.0.max(*x), hi.1.max(*y)));
    }
    if lo.0 > hi.0 {
        return None;
    }
    let (across, down) = ((hi.0 - lo.0) / 3 + 1, (hi.1 - lo.1) / 3 + 1);
    let width = ui.available_width();
    let side = (width / across as f32).min(260.0 / down as f32).min(28.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, side * down as f32 + 8.0), Sense::click());
    ui.painter().rect_filled(rect, 3.0, WELL);
    let left = rect.center().x - side * across as f32 / 2.0;
    let square = |(x, y): (i32, i32)| {
        egui::Rect::from_min_size(egui::pos2(left + (x - lo.0) as f32 / 3.0 * side, rect.top() + 4.0 + (hi.1 - y) as f32 / 3.0 * side), vec2(side, side))
    };
    let under = response.hover_pos();
    let mut at = None;
    for &(c, previs) in clusters.iter().filter(|((x, y), _)| *x >= lo.0 && *x <= hi.0 && *y >= lo.1 && *y <= hi.1) {
        let r = square(c);
        let hovered = under.is_some_and(|p| r.contains(p));
        let colour = if hovered { DIM } else if previs { Color32::from_rgb(0x6b, 0x74, 0x72) } else { Color32::from_rgb(0x33, 0x38, 0x3a) };
        ui.painter().rect_filled(r.shrink((side * 0.08).min(1.0)), 0.0, colour);
        if hovered {
            at = Some(c);
        }
    }
    if let Some(c) = here {
        ui.painter().rect_stroke(square(c).expand(1.0), 0.0, egui::Stroke::new(2.0, PICK), egui::StrokeKind::Outside);
    }
    let clicked = response.clicked();
    if let Some((x, y)) = at {
        response.on_hover_text_at_pointer(format!("{x},{y}"));
    }
    at.filter(|_| clicked)
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = WELL;
        v.selection.bg_fill = Color32::from_rgb(0x5d, 0x66, 0x6b);
        v.selection.stroke.color = TEXT;
        v.slider_trailing_fill = true;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.weak_bg_fill = RAISED;
            w.bg_fill = RAISED;
        }
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x56, 0x5c, 0x60);
        s.spacing.item_spacing = vec2(8.0, 7.0);
        s.spacing.button_padding = vec2(8.0, 4.0);
        s.interaction.selectable_labels = false;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Pose = Pose { eye: [0.0; 3], heading: 0.0, pitch: 0.0, angle: 80.0 };

    /// The pose after frames of these events over a view 1000 wide, with a text field below it.
    fn after(frames: &[Vec<egui::Event>]) -> (Pose, String) {
        let ctx = egui::Context::default();
        let (mut pose, mut speed, mut text) = (START, 700.0, String::new());
        for (n, events) in frames.iter().enumerate() {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(n as f64 * 0.02),
                events: events.clone(),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let (_, view) = ui.allocate_exact_size(vec2(1000.0, 500.0), Sense::click_and_drag());
                steer(ui, &view, &mut pose, &mut speed);
                ui.add_sized([1000.0, 40.0], egui::TextEdit::singleline(&mut text));
            });
            out.textures_delta.clear();
        }
        (pose, text)
    }

    fn button(x: f32, y: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: egui::pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    fn at(x: f32, y: f32) -> egui::Event {
        egui::Event::PointerMoved(egui::pos2(x, y))
    }

    fn key(key: Key, pressed: bool) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }
    }

    #[test]
    fn a_drag_turns_the_camera_after_the_mouse() {
        let (pose, _) = after(&[vec![], vec![at(300.0, 200.0)], vec![button(300.0, 200.0, true)], vec![at(400.0, 250.0)], vec![button(400.0, 250.0, false)], vec![at(600.0, 300.0)]]);
        assert!((pose.heading - 24.0).abs() < 1e-3 && (pose.pitch - 12.0).abs() < 1e-3, "{} {}", pose.heading, pose.pitch);
    }

    #[test]
    fn keys_fly_until_they_are_let_go() {
        let (pose, _) = after(&[vec![], vec![key(Key::W, true)], vec![], vec![key(Key::W, false)], vec![key(Key::E, true)], vec![key(Key::E, false)], vec![]]);
        assert!(pose.eye[0].abs() < 1e-3 && pose.eye[1] > 20.0 && pose.eye[2] > 10.0 && pose.eye[1] > pose.eye[2], "{:?}", pose.eye);
    }

    #[test]
    fn arrow_keys_turn_the_camera_and_leave_the_focus() {
        let click = [vec![], vec![at(500.0, 200.0)], vec![button(500.0, 200.0, true)], vec![button(500.0, 200.0, false)]];
        let turn = [vec![key(Key::ArrowRight, true)], vec![key(Key::ArrowRight, false)], vec![key(Key::ArrowDown, true)], vec![key(Key::ArrowDown, false)]];
        let (pose, _) = after(&[&click[..], &turn].concat());
        assert!(pose.heading > 0.5 && pose.heading < 10.0 && pose.pitch > 0.5 && pose.eye == [0.0; 3], "{} {} {:?}", pose.heading, pose.pitch, pose.eye);
        let (pose, _) = after(&[&click[..], &turn, &[vec![key(Key::W, true)], vec![]]].concat());
        assert!(pose.eye[1] > 0.0, "{:?}", pose.eye);
    }

    #[test]
    fn what_is_typed_in_a_field_does_not_fly() {
        let typed = vec![key(Key::W, true), egui::Event::Text("w".into())];
        let click = [vec![], vec![at(20.0, 520.0)], vec![button(20.0, 520.0, true)], vec![button(20.0, 520.0, false)]];
        let (pose, text) = after(&[&click[..], &[typed.clone(), vec![]]].concat());
        assert_eq!((pose.eye, text.as_str()), ([0.0; 3], "w"));
        let back = [vec![at(500.0, 200.0)], vec![button(500.0, 200.0, true)], vec![button(500.0, 200.0, false)]];
        let (pose, text) = after(&[&click[..], &back, &[typed, vec![]]].concat());
        assert!(pose.eye[1] > 0.0 && text.is_empty(), "{:?} {text}", pose.eye);
    }

    #[test]
    fn clusters_and_poses_are_told_as_the_harness_does() {
        assert_eq!([(-2, 0), (-1, 1), (1, 1), (2, 16), (4, 13)].map(centre), [(-3, 0), (0, 0), (0, 0), (3, 15), (3, 12)]);
        assert!(parse("1,2, 3,90,-5", 70.0) == Some(Pose { eye: [1.0, 2.0, 3.0], heading: 90.0, pitch: -5.0, angle: 70.0 }));
        assert!(parse("1,2,3", 70.0).is_none());
        assert_eq!([0, 999, 1000, 1359923].map(thousands), ["0", "999", "1,000", "1,359,923"]);
        assert_eq!([0, 61, 3725].map(clock), ["0:00", "1:01", "1:02:05"]);
        assert!(parse(&START.to_string(), 80.0) == Some(START));
    }

    #[test]
    fn plugins_are_chosen_from_the_load_order() {
        use egui_kittest::kittest::Queryable;
        let all = [("Fallout4.esm", true), ("Mod.esp", false), ("Other.esm", true), ("Previsibines.esp", true)].map(|(name, active)| Plugin { name: name.into(), active });
        let state = (vec!["Gone.esp".to_owned()], String::new());
        let mut list = egui_kittest::Harness::new_ui_state(|ui, (chosen, find): &mut (Vec<String>, String)| only_plugins(ui, chosen, Some(&all), "previsibines.esp", find), state);
        list.get_by_role(egui::accesskit::Role::ComboBox).click();
        list.run();
        assert!(list.query_by_label("Previsibines.esp").is_none());
        // the list stays open
        for name in ["Other.esm", "Mod.esp", "Gone.esp  (not found)", "Other.esm"] {
            list.get_by_label(name).click();
            list.run();
        }
        assert_eq!(list.state().0, ["Mod.esp"]);
        list.state_mut().1 = "OTHER".into();
        list.run();
        assert!(list.query_by_label("Mod.esp").is_none() && list.query_by_label("Other.esm").is_some());
        list.get_by_label("Every active plugin").click();
        list.run();
        assert!(list.state().0.is_empty());
    }

    type Window = egui_kittest::Harness<'static, App>;

    fn list(name: &str) -> Vec<String> {
        std::env::var(name).unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect()
    }

    /// The program without a window, with the arguments in `PVB_TEST_ARGS`, by commas.
    fn window() -> Window {
        let mut args = crate::args(list("PVB_TEST_ARGS").into_iter()).unwrap();
        // has it forget its settings
        args.shot = Some(PathBuf::new());
        egui_kittest::Harness::builder().with_size(vec2(1300.0, 900.0)).wgpu_setup(crate::setup()).build_eframe(|cc| {
            let mut app = App::new(cc, args).unwrap();
            app.asked.shot = None;
            app
        })
    }

    fn until(window: &mut Window, done: impl Fn(&App) -> bool) {
        let mut quiet = 0;
        while quiet < 4 {
            window.step();
            quiet = if done(window.state()) { quiet + 1 } else { 0 };
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn picture(window: &mut Window, name: &str) {
        window.render().unwrap().save(PathBuf::from(std::env::var("PVB_TEST_OUT").unwrap()).join(format!("{name}.png"))).unwrap();
    }

    /// `PVB_TEST_MO2` is the `ModOrganizer.ini` of an instance, `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn a_chosen_instance_lists_its_profiles() {
        use egui_kittest::kittest::Queryable;
        let ini = std::env::var("PVB_TEST_MO2").unwrap();
        let mut window = window();
        until(&mut window, |app| app.there());
        if window.query_by_label("ModOrganizer.ini").is_none() {
            window.get_by_label("Game files").click();
            window.run_steps(30);
        }
        window.hover_at(egui::pos2(1.0, 1.0));
        window.run_steps(5);
        picture(&mut window, "files");
        let missing = PathBuf::from("/nowhere/ModOrganizer.ini");
        for path in [missing, ini.clone().into()] {
            window.state().chosen.0.send((Field::Mo2, path)).unwrap();
            window.step();
        }
        until(&mut window, |app| app.there() && app.index[0].is_some() && app.installs.iter().any(|i| i.mo2 == ini) && app.unread.len() == 1);
        let app = window.state();
        let first = app.installs.iter().find(|i| i.mo2 == ini).unwrap();
        assert!(app.set.source.is(first), "{}", app.set.source.profile);
        assert!(app.set.source.data.is_empty() && app.failed[0].is_none());
        picture(&mut window, "mo2");
        window.get_by_label("Forget").click();
        window.run_steps(5);
        assert_eq!(window.state().set.instances, [ini]);
    }

    /// Builds the place in `PVB_TEST_ARGS`, which takes a while, into a new folder in `PVB_TEST_OUT`, which also gets pictures.
    #[test]
    #[ignore = "needs the game's files and a GPU to build with"]
    fn a_build_is_cancelled_gone_on_with_and_compared() {
        use egui_kittest::kittest::Queryable;
        let out = PathBuf::from(std::env::var("PVB_TEST_OUT").unwrap()).join("built");
        assert!(!out.exists(), "{} is there", out.display());
        let ended = |app: &App| app.work.as_ref().and_then(|w| w.run.as_ref()?.as_ref().ok()?.ended).map(|e| e.0);
        let mut window = window();
        until(&mut window, |app| app.there() && app.cells[0].is_some());
        window.get_by_label("Build").click();
        window.run_steps(30);
        picture(&mut window, "1-panel");
        assert!(window.state().set.order.args(Task::Build, &window.state().set.source, None).is_err());
        for (settings, end, said) in [("", End::Done, "cells do not work"), ("nonsense=1", End::Failed, "no option nonsense")] {
            window.state_mut().set.order = Order { what: What::Shown, settings: settings.into(), ..Default::default() };
            window.step();
            window.get_by_label("Check").click();
            window.step();
            until(&mut window, |app| ended(app).is_some());
            picture(&mut window, &format!("0-check-{end:?}"));
            assert_eq!(ended(window.state()), Some(end));
            assert!(matches!(&window.state().work, Some(Work { run: Some(Ok(r)), .. }) if r.log.contains(said)));
            window.get_by_label("Back to the view").click();
            window.step();
            until(&mut window, App::there);
            assert!(window.state().cells[0].is_some());
        }
        let app = window.state_mut();
        app.set.order = Order { out: out.to_string_lossy().into_owned(), what: What::Shown, ..Default::default() };
        app.pose.heading = 123.0;
        window.step();
        window.get_all_by_label("Build").last().unwrap().click();
        until(&mut window, |app| app.work.as_ref().is_some_and(|w| matches!(&w.run, Some(Ok(r)) if r.cells.is_some_and(|c| c.0 == c.1))));
        assert!(window.state().cells.iter().all(Option::is_none) && window.state().index.iter().all(Option::is_none));
        picture(&mut window, "2-building");
        window.get_by_label("Cancel").click();
        until(&mut window, |app| ended(app).is_some());
        assert_eq!(ended(window.state()), Some(End::Stopped));
        picture(&mut window, "3-stopped");
        window.get_by_label("Go on").click();
        window.step();
        until(&mut window, |app| ended(app).is_some());
        picture(&mut window, "4-done");
        let Some(Work { run: Some(Ok(run)), .. }) = &window.state().work else { panic!("no run") };
        println!("{}", run.log);
        assert_eq!(ended(window.state()), Some(End::Done));
        assert!(run.log.contains("going on from a build that did not end"));
        window.get_by_label("Compare with the result").click();
        window.step();
        until(&mut window, App::there);
        assert!(window.state().work.is_none() && window.state().seen.iter().all(Option::is_some));
        assert_eq!(window.state().pose.heading, 123.0);
        picture(&mut window, "5-compared");
        window.state().tell();
    }

    /// `PVB_TEST_ARGS` names no place, `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn the_clusters_around_are_offered_with_chosen_plugins() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut window = window();
        until(&mut window, |app| app.index[0].is_some());
        window.get_by_label("Build").click();
        window.run_steps(30);
        window.input_mut().events.push(at(400.0, 450.0));
        window.run_steps(5);
        picture(&mut window, "build");
        let plugin = window.state().index[0].as_ref().unwrap().plugins[1].name.clone();
        for (shown, part) in [("Cells of every active plugin".to_owned(), true), (format!("Only cells of {plugin}"), false)] {
            window.get_by_value(&shown).click();
            window.run_steps(5);
            window.get_by_label(&plugin).click();
            window.run_steps(5);
            assert_eq!(window.state().set.order.only_plugins.len(), usize::from(part));
            assert_eq!(!window.get_by_label("Also previs of the clusters around").accesskit_node().is_disabled(), part);
            if part {
                picture(&mut window, "plugins");
            }
            window.key_press(Key::Escape);
            window.run_steps(5);
        }
    }

    /// At a cluster of the Commonwealth. `PVB_TEST_ARGS` names no place, `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn the_clusters_around_are_offered_with_a_part_alone() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let label = "Also previs of the clusters around";
        let offered = |w: &Window| !w.get_by_label(label).accesskit_node().is_disabled();
        let mut window = window();
        window.state_mut().asked.cluster = Some(("Commonwealth".into(), (0, -15)));
        until(&mut window, |app| app.there() && app.cells[0].is_some());
        window.get_by_label("Build").click();
        window.run_steps(30);
        assert!(!offered(&window) && !window.state().set.order.around);
        picture(&mut window, "all");
        for (what, part) in [("This cell", true), ("Interiors", false), ("Exteriors", false)] {
            window.get_by_label(what).click();
            window.run_steps(5);
            assert_eq!(offered(&window), part, "{what}");
        }
        window.get_by_label("Only cells that do not work").click();
        window.run_steps(5);
        assert!(offered(&window));
        window.get_by_label(label).click();
        window.run_steps(5);
        assert!(window.state().set.order.around);
        picture(&mut window, "around");
    }

    /// At the place in `PVB_TEST_ARGS`, which must have such things. `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn what_no_previs_handles_can_be_left_out() {
        use egui_kittest::kittest::Queryable;
        let mut window = window();
        until(&mut window, |app| app.there() && app.cells[0].is_some());
        let drawn = |w: &Window| w.state().cells.iter().flatten().map(|c| c.triangles).collect::<Vec<_>>();
        let (with, pose) = (drawn(&window), window.state().pose);
        picture(&mut window, "with");
        window.get_by_label("Things previs does not handle").scroll_to_me();
        window.run_steps(30);
        window.get_by_label("Things previs does not handle").click();
        window.step();
        until(&mut window, App::there);
        let without = drawn(&window);
        picture(&mut window, "without");
        println!("{with:?} triangles, {without:?} without");
        assert!(with.len() == without.len() && with.iter().zip(&without).all(|(a, b)| a > b));
        assert!(window.state().pose == pose);
    }

    /// At a cluster of the Commonwealth. `PVB_TEST_ARGS` names no place, `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn the_sun_brings_what_casts_in_the_game() {
        use egui_kittest::kittest::Queryable;
        let mut window = window();
        until(&mut window, |app| app.there() && app.cells[0].is_some());
        assert!(window.state().cells[0].as_ref().unwrap().cast.is_none());
        let pose = window.state().pose;
        window.get_by_label("Sun").scroll_to_me();
        window.run_steps(30);
        window.get_by_label("Sun").click();
        window.run_steps(2);
        until(&mut window, App::there);
        assert!(window.state().cells[0].as_ref().unwrap().cast.is_some());
        window.run_steps(3);
        assert!(window.state().busy.is_none() && window.state().pose == pose);
        picture(&mut window, "sun");
        window.get_by_label("Everything casts").click();
        window.run_steps(3);
        assert!(window.state().set.all_cast && window.state().busy.is_none());
        picture(&mut window, "sun-all");
    }

    /// At the place in `PVB_TEST_ARGS`, with a target in the middle of the view. `PVB_TEST_OUT` gets pictures.
    #[test]
    #[ignore = "needs the game's files"]
    fn a_target_under_the_mouse_is_boxed_and_a_frozen_way_stays() {
        let mut window = window();
        until(&mut window, |app| app.there() && app.cells[0].is_some());
        let middle = |w: &mut Window, x: f32| w.input_mut().events.push(at(x, 450.0));
        middle(&mut window, 400.0);
        window.run_steps(3);
        assert_eq!(window.state().hovered, None);
        window.state_mut().set.boxes = true;
        middle(&mut window, 401.0);
        window.run_steps(3);
        let hovered = window.state().hovered.expect("a target under the mouse");
        picture(&mut window, "hovered");
        let app = window.state_mut();
        let id = app.cells[0].as_ref().unwrap().ids[hovered];
        app.set.cells = true;
        app.pick(Some(Picked { target: Some(id), at: None, found: None }));
        app.frozen = Some(app.pose);
        let v = app.pose.view((16, 9));
        app.pose.eye = std::array::from_fn(|k| app.pose.eye[k] - 500.0 * v.fwd[k] + if k == 2 { 60.0 } else { 0.0 });
        let start = std::time::Instant::now();
        window.run_steps(3);
        println!("{} ms for three frames", start.elapsed().as_millis());
        picture(&mut window, "frozen");
    }

    /// Each reference in `PVB_TEST_REFS`, by commas, is typed in, and what is then shown is written to `PVB_TEST_OUT`.
    #[test]
    #[ignore = "needs the game's files"]
    fn a_typed_reference_is_selected_and_in_view() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut window = window();
        until(&mut window, App::there);
        for id in list("PVB_TEST_REFS") {
            let app = window.state_mut();
            (app.wanted, app.picked) = (String::new(), None);
            window.step();
            let field = window.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap();
            assert_eq!(field.accesskit_node().placeholder(), Some("Reference form ID"));
            field.focus();
            window.step();
            window.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().type_text(&id);
            window.step();
            window.key_press(Key::Enter);
            let start = std::time::Instant::now();
            until(&mut window, App::there);
            println!("\n{id}\t{} ms", start.elapsed().as_millis());
            let app = window.state();
            app.tell();
            if app.unfound.is_none() {
                let picked = app.picked.as_ref().expect("selected");
                assert!(picked.found.is_some());
                if let Some(t) = app.picked_target() {
                    assert!(app.seen[0].as_ref().unwrap().pixels[t] > 0, "{id} is not in view");
                }
            }
            picture(&mut window, &id.replace(':', "-"));
            let app = window.state_mut();
            if let Some((_, size, _)) = app.seen_at {
                app.click(0.5, 0.5, size);
                println!("a click in the middle:");
                app.tell();
            }
        }
    }
}
