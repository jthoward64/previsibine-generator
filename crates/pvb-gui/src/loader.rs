// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The thread that reads game files, and starts builds once it has closed them.

use std::collections::VecDeque;
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use eframe::egui;
use pvb_scene::wgpu;

use crate::build::Run;
use crate::cell::{Cell, load};
use crate::game::{Found, Game, Index, Place, Source};

/// The load order itself, and the one it is compared with.
pub const SIDES: usize = 2;

pub enum Ask {
    Open(usize, Source),
    Close(usize),
    /// A place, and whether with what no previs handles.
    Load(Place, bool),
    /// A reference of the first load order, by form ID.
    Find(String),
    /// A `pvb` to run beside this thread.
    Start(Command),
}

pub enum Told {
    Busy(String),
    Opened(usize, Result<Index, String>),
    Found(Result<Found, String>),
    Loaded(usize, Place, Result<Box<Cell>, String>),
    Started(Result<Run, String>),
    /// Everything asked is done.
    Idle,
}

pub struct Loader {
    /// None once the window closes.
    ask: Option<Sender<Ask>>,
    pub told: Receiver<Told>,
    thread: Option<JoinHandle<()>>,
}

/// The driver must not be left while the thread still holds the device.
impl Drop for Loader {
    fn drop(&mut self) {
        self.ask = None;
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

impl Loader {
    pub fn start(ctx: egui::Context, device: wgpu::Device, gpu: wgpu::Queue) -> Self {
        let (ask, asked) = channel();
        let (tell, told) = channel();
        let thread = std::thread::spawn(move || {
            let repaint = {
                let ctx = ctx.clone();
                move || ctx.request_repaint()
            };
            let tell = |t| {
                let _ = tell.send(t);
                ctx.request_repaint();
            };
            let mut games: [Option<Game>; SIDES] = Default::default();
            let mut queue = VecDeque::new();
            while let Some(a) = queue.pop_front().or_else(|| asked.recv().ok()) {
                queue.extend(asked.try_iter());
                // only the last cell asked for matters
                if matches!(a, Ask::Load(..)) && queue.iter().any(|q| matches!(q, Ask::Load(..))) {
                    continue;
                }
                match a {
                    Ask::Open(side, source) => {
                        games[side] = None;
                        tell(Told::Busy("Reading the load order".into()));
                        tell(Told::Opened(
                            side,
                            Game::open(&source).map(|(game, index)| {
                                games[side] = Some(game);
                                index
                            }),
                        ));
                    }
                    Ask::Close(side) => games[side] = None,
                    Ask::Start(command) => tell(Told::Started(Run::start(command, repaint.clone()))),
                    Ask::Find(id) => {
                        let found = games[0].as_mut().map_or_else(|| Err("No load order is open".into()), |g| g.find(&id));
                        tell(Told::Found(found));
                    }
                    Ask::Load(place, others) => {
                        for (side, game) in games.iter_mut().enumerate().filter_map(|(i, g)| Some((i, g.as_mut()?))) {
                            let cell = load(game, &place, others, &device, &gpu, &|s| tell(Told::Busy(s.to_owned())));
                            tell(Told::Loaded(side, place.clone(), cell.map(Box::new)));
                        }
                    }
                }
                queue.extend(asked.try_iter());
                if queue.is_empty() {
                    tell(Told::Idle);
                }
            }
        });
        Self { ask: Some(ask), told, thread: Some(thread) }
    }

    pub fn ask(&self, a: Ask) {
        // the thread ends only with this
        let _ = self.ask.as_ref().map(|to| to.send(a));
    }
}
