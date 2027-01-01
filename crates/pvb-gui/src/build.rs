// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What to build, and `pvb` at work on it as a process of its own.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::game::{Place, Source};

#[derive(Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
pub enum What {
    All,
    Interiors,
    Exteriors,
    /// The interior or cluster in view.
    Shown,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Task {
    /// Tells which cells do not work, and builds nothing.
    Check,
    Build,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Order {
    pub out: String,
    pub plugin: String,
    pub what: What,
    /// Those whose cells are built, or none for all.
    pub only_plugins: Vec<String>,
    pub only_broken: bool,
    pub new: bool,
    pub around: bool,
    pub rebuild: bool,
    pub loose_copies: bool,
    pub load_order_ids: bool,
    pub ps4: bool,
    /// A `name=value` on each line.
    pub settings: String,
}

impl Default for Order {
    fn default() -> Self {
        Self {
            out: String::new(),
            plugin: "Previsibines.esp".into(),
            what: What::All,
            only_plugins: Vec::new(),
            only_broken: false,
            new: false,
            around: false,
            rebuild: false,
            loose_copies: false,
            load_order_ids: false,
            ps4: false,
            settings: String::new(),
        }
    }
}

impl Order {
    /// Whether exterior clusters next to those built can be left out.
    pub fn in_part(&self, shown: Option<&Place>) -> bool {
        match self.what {
            What::All | What::Exteriors => self.only_broken || !self.only_plugins.is_empty(),
            What::Interiors => false,
            What::Shown => matches!(shown, Some(Place::Cluster(..))),
        }
    }

    /// The arguments of `pvb`, or what is still to be chosen.
    pub fn args(&self, task: Task, source: &Source, shown: Option<&Place>) -> Result<Vec<String>, &'static str> {
        if source.is_empty() {
            return Err("Choose the game's Data folder or a profile first");
        }
        let mut args = source.args();
        let mut add = |more: &[&str]| args.extend(more.iter().map(|&a| a.to_owned()));
        if !self.plugin.trim().is_empty() {
            add(&["--plugin", self.plugin.trim()]);
        }
        match (self.what, shown) {
            (What::All, _) => {}
            (What::Interiors, _) => add(&["--interiors"]),
            (What::Exteriors, _) => add(&["--exteriors"]),
            (What::Shown, Some(Place::Interior(key))) => add(&["--cell", key]),
            (What::Shown, Some(Place::Cluster(world, (x, y)))) => add(&["--worldspace", world, "--cluster", &format!("{x},{y}")]),
            (What::Shown, None) => return Err("Choose a cell first"),
        }
        for plugin in &self.only_plugins {
            add(&["--only-plugin", plugin]);
        }
        for line in self.settings.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let set = line.split_once('=').map_or(line.to_owned(), |(name, value)| format!("{}={}", name.trim(), value.trim()));
            add(&["--set", &set]);
        }
        if task == Task::Check {
            add(&["--check"]);
            return Ok(args);
        }
        if self.out.is_empty() {
            return Err("Choose an output folder first");
        }
        if self.load_order_ids && !source.has_order() {
            return Err("Load order IDs need a plugins.txt under Game files");
        }
        add(&["--out", &self.out, "--progress"]);
        for (on, name) in [(self.only_broken, "--only-broken"), (self.new, "--new"), (self.around && self.in_part(shown), "--around"), (self.rebuild, "--rebuild"), (self.loose_copies, "--loose-copies"), (self.load_order_ids, "--load-order-ids"), (self.ps4, "--ps4")] {
            if on {
                add(&[name]);
            }
        }
        Ok(args)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum End {
    Done,
    Failed,
    Stopped,
}

enum Said {
    Line(String),
    Cells(usize, usize),
    Tomes(usize, usize),
    /// Whether it succeeded. The last.
    Ended(bool),
}

/// Done and all there are to be.
pub type Count = (usize, usize);

/// A running `pvb`, which is stopped when this is dropped. What it finished is kept, and the same build goes on from it.
pub struct Run {
    child: Arc<Mutex<Child>>,
    said: Receiver<Said>,
    since: Instant,
    stopped: bool,
    pub cells: Option<Count>,
    pub tomes: Option<Count>,
    /// What it printed for people to read.
    pub log: String,
    pub ended: Option<(End, Duration)>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Run {
    /// `heard` is called whenever there is more to [`Self::hear`], from another thread.
    pub fn start(mut command: Command, heard: impl Fn() + Clone + Send + 'static) -> Result<Self, String> {
        let program = command.get_program().to_string_lossy().into_owned();
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("{program} does not start: {e}. Choose where pvb is under Game files."))?;
        let (out, err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
        let child = Arc::new(Mutex::new(child));
        let (tell, said) = channel();
        let errors = {
            let (tell, heard) = (tell.clone(), heard.clone());
            std::thread::spawn(move || lines(err, &tell, &heard, Said::Line))
        };
        let of = child.clone();
        std::thread::spawn(move || {
            lines(out, &tell, &heard, parse);
            let _ = errors.join();
            // both are closed, so it ends
            let good = of.lock().unwrap().wait().is_ok_and(|s| s.success());
            let _ = tell.send(Said::Ended(good));
            heard();
        });
        Ok(Self { child, said, since: Instant::now(), stopped: false, cells: None, tomes: None, log: String::new(), ended: None })
    }

    pub fn hear(&mut self) {
        while let Ok(s) = self.said.try_recv() {
            match s {
                Said::Line(l) => {
                    self.log.push_str(&l);
                    self.log.push('\n');
                }
                Said::Cells(n, of) => self.cells = Some((n, of)),
                Said::Tomes(n, of) => self.tomes = Some((n, of)),
                Said::Ended(good) => {
                    let end = if good { End::Done } else if self.stopped { End::Stopped } else { End::Failed };
                    self.ended = Some((end, self.since.elapsed()));
                }
            }
        }
    }

    pub fn stop(&mut self) {
        if self.ended.is_none() {
            self.stopped = true;
            let _ = self.child.lock().unwrap().kill();
        }
    }

    pub fn took(&self) -> Duration {
        self.ended.map_or_else(|| self.since.elapsed(), |e| e.1)
    }

    pub fn stage(&self, task: Task) -> &'static str {
        let more = |c: Option<Count>| c.is_some_and(|(n, of)| n < of);
        match (task, self.cells) {
            _ if self.stopped => "Stopping",
            (Task::Check, _) => "Checking the load order",
            (_, None) => "Reading the load order",
            _ if more(self.cells) => "Combining meshes",
            _ if more(self.tomes) => "Building previs",
            _ => "Writing the archive and the patch",
        }
    }
}

fn lines(from: impl Read, tell: &Sender<Said>, heard: &impl Fn(), what: impl Fn(String) -> Said) {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    while from.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let _ = tell.send(what(String::from_utf8_lossy(&line).trim_end().to_owned()));
        heard();
        line.clear();
    }
}

fn parse(line: String) -> Said {
    let f: Vec<&str> = line.split('\t').collect();
    if let [kind, n, of] = f[..]
        && let (Ok(n), Ok(of)) = (n.parse(), of.parse())
    {
        match kind {
            "cells" => return Said::Cells(n, of),
            "tomes" => return Said::Tomes(n, of),
            _ => {}
        }
    }
    Said::Line(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source { data: "/game/Data".into(), ..Default::default() }
    }

    #[test]
    fn an_order_is_told_as_arguments() {
        let mut o = Order { out: "/my out".into(), ..Default::default() };
        let args = |o: &Order, task, place: Option<&Place>| o.args(task, &source(), place).map(|a| a[2..].join(" "));
        assert_eq!(args(&o, Task::Build, None).unwrap(), "--plugin Previsibines.esp --out /my out --progress");
        o.settings = "\n exterior.tome.fine.voxel = 32 \ninterior.tome.fine={\"a\": \"b=c\"}\nnonsense\n".into();
        o.plugin = " ".into();
        o.rebuild = true;
        o.new = true;
        o.ps4 = true;
        o.what = What::Interiors;
        assert_eq!(
            args(&o, Task::Build, None).unwrap(),
            "--interiors --set exterior.tome.fine.voxel=32 --set interior.tome.fine={\"a\": \"b=c\"} --set nonsense --out /my out --progress --new --rebuild --ps4"
        );
        o.settings.clear();
        o.what = What::Shown;
        let place = Place::Cluster("00003C:Fallout4.esm".into(), (-21, 21));
        assert_eq!(args(&o, Task::Check, Some(&place)).unwrap(), "--worldspace 00003C:Fallout4.esm --cluster -21,21 --check");
        assert_eq!(args(&o, Task::Check, Some(&Place::Interior("017DF7:Fallout4.esm".into()))).unwrap(), "--cell 017DF7:Fallout4.esm --check");
        o.what = What::All;
        o.only_plugins = vec!["My Mod.esp".into(), "Other.esm".into()];
        for task in [Task::Check, Task::Build] {
            let args = o.args(task, &source(), None).unwrap();
            assert!(args.windows(4).any(|a| a == ["--only-plugin", "My Mod.esp", "--only-plugin", "Other.esm"]), "{args:?}");
        }
    }

    #[test]
    fn clusters_around_are_built_with_a_part_alone() {
        let (cluster, interior) = (Place::Cluster("00003C:Fallout4.esm".into(), (0, -15)), Place::Interior("017DF7:Fallout4.esm".into()));
        for (what, only_broken, shown, part) in [
            (What::All, false, Some(&cluster), false),
            (What::All, true, None, true),
            (What::Exteriors, false, None, false),
            (What::Exteriors, true, None, true),
            (What::Interiors, true, None, false),
            (What::Shown, false, Some(&cluster), true),
            (What::Shown, false, Some(&interior), false),
        ] {
            for around in [false, true] {
                let o = Order { out: "/out".into(), what, only_broken, around, ..Default::default() };
                let args = o.args(Task::Build, &source(), shown).unwrap();
                assert_eq!(args.iter().any(|a| a == "--around"), around && part, "{args:?}");
            }
        }
        for (what, part) in [(What::All, true), (What::Exteriors, true), (What::Interiors, false)] {
            assert_eq!(Order { what, only_plugins: vec!["Mod.esp".into()], ..Default::default() }.in_part(None), part);
        }
    }

    #[test]
    fn what_is_missing_is_told() {
        let mut o = Order::default();
        assert!(o.args(Task::Build, &Source::default(), None).unwrap_err().contains("Data"));
        assert!(o.args(Task::Check, &source(), None).is_ok());
        assert!(o.args(Task::Build, &source(), None).unwrap_err().contains("output"));
        o.out = "out".into();
        o.load_order_ids = true;
        assert!(o.args(Task::Build, &source(), None).unwrap_err().contains("plugins.txt"));
        let mut profile = Source { mo2: "/MO2/ModOrganizer.ini".into(), profile: "My mods".into(), ..Default::default() };
        assert_eq!(o.args(Task::Build, &profile, None).unwrap()[..4], ["--mo2", "/MO2/ModOrganizer.ini", "--profile", "My mods"]);
        profile.profile.clear();
        assert_eq!(profile.args(), ["--mo2", "/MO2/ModOrganizer.ini"]);
        o.what = What::Shown;
        assert!(o.args(Task::Build, &source(), None).unwrap_err().contains("cell"));
    }

    #[cfg(unix)]
    fn run(script: &str) -> Run {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        Run::start(c, || {}).unwrap()
    }

    #[cfg(unix)]
    fn until(r: &mut Run, done: impl Fn(&Run) -> bool) {
        let start = Instant::now();
        while !done(r) {
            assert!(start.elapsed() < Duration::from_secs(20), "{}", r.log);
            r.hear();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_followed_to_its_end() {
        let mut r = run("printf 'reading\\n' >&2; printf 'cells\\t0\\t2\\ntomes\\t0\\t1\\ncells\\t2\\t2\\n'; read _; printf 'tomes\\t1\\t1\\n'; printf 'done' >&2");
        until(&mut r, |r| r.ended.is_some());
        assert_eq!((r.cells, r.tomes, r.log.as_str()), (Some((2, 2)), Some((1, 1)), "reading\ndone\n"));
        assert_eq!((r.ended.unwrap().0, r.stage(Task::Build)), (End::Done, "Writing the archive and the patch"));
        let mut r = run("echo 'pvb: no' >&2; exit 1");
        until(&mut r, |r| r.ended.is_some());
        assert_eq!((r.ended.unwrap().0, r.log.as_str()), (End::Failed, "pvb: no\n"));
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_stopped() {
        let mut r = run("printf 'cells\\t1\\t2\\n'; exec sleep 60");
        until(&mut r, |r| r.cells.is_some());
        assert_eq!(r.stage(Task::Build), "Combining meshes");
        r.stop();
        until(&mut r, |r| r.ended.is_some());
        assert_eq!(r.ended.unwrap().0, End::Stopped);
    }

    #[test]
    fn a_program_that_is_not_there_is_named() {
        let e = Run::start(Command::new("/no/such/pvb"), || {}).err().unwrap();
        assert!(e.contains("/no/such/pvb"), "{e}");
    }
}
