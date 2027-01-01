// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A load order as `pvb --view` tells of it, and its files.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread::JoinHandle;

use pvb_scene::archives::Archives;
use pvb_scene::ba2;

use crate::find::Install;

/// What a load order is read from. Empty fields are not given.
#[derive(Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Source {
    pub data: String,
    pub plugins: String,
    /// The `ModOrganizer.ini` of an instance, in place of `data` and `plugins`.
    pub mo2: String,
    /// The one last used if not given.
    pub profile: String,
    /// A folder laid over all others.
    pub over: String,
    pub pvb: String,
}

impl Source {
    pub fn is_empty(&self) -> bool {
        self.data.is_empty() && self.mo2.is_empty()
    }

    /// Whether it says which plugins are enabled.
    pub fn has_order(&self) -> bool {
        !self.plugins.is_empty() || !self.mo2.is_empty()
    }

    pub fn is(&self, i: &Install) -> bool {
        (&self.data, &self.plugins, &self.mo2, &self.profile) == (&i.data, &i.plugins, &i.mo2, &i.profile)
    }

    pub fn choose(&mut self, i: Install) {
        (self.data, self.plugins, self.mo2, self.profile) = (i.data, i.plugins, i.mo2, i.profile);
    }

    /// The arguments of `pvb` for all but `over`.
    pub fn args(&self) -> Vec<String> {
        let all = if self.mo2.is_empty() { [("--data", &self.data), ("--plugins", &self.plugins)] } else { [("--mo2", &self.mo2), ("--profile", &self.profile)] };
        all.into_iter().filter(|(_, value)| !value.is_empty()).flat_map(|(name, value)| [name.to_owned(), value.clone()]).collect()
    }
}

/// What `pvb` says of an instance of Mod Organizer 2: a profile, or why there is none.
pub type Profile = (String, Result<String, String>);

pub fn profiles(pvb: &str, instances: &[String]) -> Result<Vec<Profile>, String> {
    let mut run = command(pvb);
    run.arg("--list-profiles").args(instances.iter().flat_map(|i| ["--mo2", i]));
    let out = run.stdin(Stdio::null()).output().map_err(|e| format!("{} does not start: {e}", program(pvb).display()))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| match l.split('\t').collect::<Vec<_>>()[..] {
            ["profile", ini, name] => Some((ini.to_owned(), Ok(name.to_owned()))),
            ["error", ini, why] => Some((ini.to_owned(), Err(why.to_owned()))),
            _ => None,
        })
        .collect())
}

pub struct Interior {
    pub key: String,
    pub name: String,
    /// The plugins its previs and combined meshes are from.
    pub previs: String,
    pub meshes: String,
}

pub struct World {
    pub key: String,
    pub name: String,
    /// Centre cells and whether there is previs.
    pub clusters: Vec<((i32, i32), bool)>,
}

pub struct Plugin {
    pub name: String,
    /// Whether the load order has it enabled.
    pub active: bool,
}

#[derive(Default)]
pub struct Index {
    pub interiors: Vec<Interior>,
    pub worlds: Vec<World>,
    /// Those of the data folder, in load order.
    pub plugins: Vec<Plugin>,
    /// Archives that cannot be read.
    pub unread: Vec<String>,
}

#[derive(Clone, PartialEq)]
pub enum Place {
    Interior(String),
    Cluster(String, (i32, i32)),
}

/// A placed reference and where it is.
#[derive(Clone)]
pub struct Found {
    pub key: String,
    /// Editor ID of its base, or its form key where that has none.
    pub base: String,
    pub pos: [f32; 3],
    pub place: Place,
}

/// A running `pvb --view`, which ends when this is dropped.
struct Teller {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
    errors: Option<JoinHandle<String>>,
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.to = None;
        let _ = self.child.wait();
    }
}

impl Teller {
    fn start(s: &Source) -> Result<Self, String> {
        let mut run = command(&s.pvb);
        run.arg("--view").args(s.args());
        if !s.over.is_empty() {
            run.args(["--over", &s.over]);
        }
        // the server collector keeps as much memory as it finds
        run.env("DOTNET_gcServer", "0").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = run.spawn().map_err(|e| format!("{} does not start: {e}. Choose where pvb is.", program(&s.pvb).display()))?;
        let mut errors = child.stderr.take().expect("piped");
        Ok(Self {
            to: child.stdin.take(),
            from: BufReader::new(child.stdout.take().expect("piped")),
            errors: Some(std::thread::spawn(move || {
                let mut all = Vec::new();
                let _ = errors.read_to_end(&mut all);
                String::from_utf8_lossy(&all).into_owned()
            })),
            child,
        })
    }

    /// The next line, or why there is none.
    fn line(&mut self) -> Result<String, String> {
        let mut line = String::new();
        if self.from.read_line(&mut line).map_err(|e| format!("pvb: {e}"))? > 0 {
            line.truncate(line.trim_end_matches(['\r', '\n']).len());
            return Ok(line);
        }
        let said = self.errors.take().and_then(|e| e.join().ok()).unwrap_or_default();
        Err(if said.trim().is_empty() { "pvb ended".into() } else { said.trim().to_owned() })
    }
}

/// What starts `pvb`, with no arguments yet.
pub fn command(said: &str) -> Command {
    let program = program(said);
    // a build with an SDK leaves a library for `dotnet`
    #[cfg_attr(not(windows), allow(unused_mut, reason = "only changed on Windows"))]
    let mut run = if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
        let mut run = Command::new("dotnet");
        run.arg(&program);
        run
    } else {
        Command::new(&program)
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        run.creation_flags(CREATE_NO_WINDOW);
    }
    run
}

/// `pvb` where it is said to be, else beside this program, else as built in the repository this is built in, else on the path.
fn program(said: &str) -> PathBuf {
    if !said.is_empty() {
        return said.into();
    }
    let name = format!("pvb{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().unwrap_or_default();
    let beside = exe.parent().map(|d| d.join(&name));
    let built = exe.ancestors().skip(1).map(|r| r.join("cli/bin/Release/net10.0/pvb.dll"));
    beside.into_iter().chain(built).find(|p| p.is_file()).unwrap_or_else(|| name.into())
}

pub struct Game {
    teller: Teller,
    pub files: Archives,
    /// The shared geometry files, by stem.
    pub shared: Vec<(String, memmap2::Mmap)>,
}

impl Game {
    pub fn open(s: &Source) -> Result<(Self, Index), String> {
        if s.mo2.is_empty() && !Path::new(&s.data).is_dir() {
            return Err(format!("{}: no such folder", s.data));
        }
        let mut teller = Teller::start(s)?;
        let mut index = Index::default();
        let (mut folders, mut archives) = (Vec::new(), Vec::new());
        loop {
            let line = teller.line()?;
            let f: Vec<&str> = line.split('\t').collect();
            match f[..] {
                ["folder", p] => folders.push(p.to_owned()),
                ["archive", p] => match ba2::Archive::open(p) {
                    Ok(_) => archives.push(p.to_owned()),
                    Err(e) => index.unread.push(e),
                },
                [kind @ ("plugin" | "inactive"), name] => index.plugins.push(Plugin { name: name.into(), active: kind == "plugin" }),
                ["interior", key, name, previs, meshes] => {
                    index.interiors.push(Interior { key: key.into(), name: name.into(), previs: previs.into(), meshes: meshes.into() });
                }
                ["world", key, name] => index.worlds.push(World { key: key.into(), name: name.into(), clusters: Vec::new() }),
                ["cluster", at, previs] => {
                    let at = at.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
                    if let (Some(at), Some(w)) = (at, index.worlds.last_mut()) {
                        w.clusters.push((at, previs == "1"));
                    }
                }
                ["ready"] => break,
                _ => return Err(format!("pvb: not understood: {line}")),
            }
        }
        index.interiors.sort_by_cached_key(|i| (i.name.is_empty(), i.name.to_lowercase()));
        let shared = shared(&folders)?;
        archives.extend(folders);
        Ok((Self { teller, files: Archives::open(&archives)?, shared }, index))
    }

    fn ask(&mut self, line: &str) {
        let to = self.teller.to.as_mut().expect("open until dropped");
        // when pvb has ended, reading says why
        let _ = to.write_all(line.as_bytes()).and_then(|()| to.flush());
    }

    /// `id` is a form key, or a form ID by the load order.
    pub fn find(&mut self, id: &str) -> Result<Found, String> {
        self.ask(&format!("reference\t{}\n", id.replace(['\t', '\r', '\n'], " ")));
        let (mut about, mut place) = (None, None);
        loop {
            let line = self.teller.line()?;
            let f: Vec<&str> = line.split('\t').collect();
            let not = || format!("pvb: not understood: {line}");
            let n = |s: &str| s.parse::<i32>().map_err(|_| not());
            match f[..] {
                ["reference", key, base, x, y, z] => {
                    let v: Vec<f32> = [x, y, z].iter().map(|v| v.parse().map_err(|_| not())).collect::<Result<_, _>>()?;
                    about = Some((key.to_owned(), base.to_owned(), [v[0], v[1], v[2]]));
                }
                ["interior", key] => place = Some(Place::Interior(key.to_owned())),
                ["cluster", world, x, y] => place = Some(Place::Cluster(world.to_owned(), (n(x)?, n(y)?))),
                ["error", what] => return Err(what.to_owned()),
                ["done"] => {
                    let ((key, base, pos), place) = about.zip(place).ok_or_else(not)?;
                    return Ok(Found { key, base, pos, place });
                }
                _ => return Err(not()),
            }
        }
    }

    /// The dumps of a place's cells, each with its editor ID, the one its tome is named by first.
    pub fn cells(&mut self, place: &Place) -> Result<Vec<(String, String)>, String> {
        let ask = match place {
            Place::Interior(key) => format!("interior\t{key}\n"),
            Place::Cluster(world, (x, y)) => format!("cluster\t{world}\t{x}\t{y}\n"),
        };
        self.ask(&ask);
        let mut cells: Vec<(String, String)> = Vec::new();
        loop {
            let line = self.teller.line()?;
            match line.split_once('\t') {
                Some(("cell", name)) => cells.push((name.to_owned(), String::new())),
                Some(("error", what)) => return Err(what.to_owned()),
                None if line == "done" => return Ok(cells),
                _ => {
                    let (_, dump) = cells.last_mut().ok_or_else(|| format!("pvb: not understood: {line}"))?;
                    dump.push_str(&line);
                    dump.push('\n');
                }
            }
        }
    }
}

/// The `.csg` files of `folders`, one over those of its name before it.
fn shared(folders: &[String]) -> Result<Vec<(String, memmap2::Mmap)>, String> {
    let mut found: Vec<(String, memmap2::Mmap)> = Vec::new();
    for folder in folders {
        for e in std::fs::read_dir(folder).map_err(|e| format!("{folder}: {e}"))?.flatten() {
            let path = e.path();
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csg")) {
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let file = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            // SAFETY: read only and not expected to change while mapped
            let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{}: {e}", path.display()))?;
            found.retain(|(s, _)| *s != stem);
            found.push((stem, map));
        }
    }
    Ok(found)
}
