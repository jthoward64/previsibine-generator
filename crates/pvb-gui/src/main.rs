// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod build;
mod cell;
mod find;
mod game;
mod loader;
mod marks;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::{egui, egui_wgpu};
use pvb_scene::{render, wgpu};

const USAGE: &str = "\
pvb-gui [options]
  Shows the combined meshes and previs of Fallout 4 game cells, and what the previs hides wrongly,
  and builds them with pvb.

  --games               list the installs of the game that Steam knows and the instances of Mod Organizer 2, and end
  --data <folder>       the game's Data folder
  --plugins <file>      the plugins.txt of the load order
  --mo2 <file>          in place of both, the ModOrganizer.ini of an instance of Mod Organizer 2
  --profile <name>      its profile; the one last used by default
  --compare <folder>    a second load order: the first with this folder laid over it
  --pvb <file>          the pvb program, if it is not beside this one
  --cell <id>           an interior by editor ID or form key
  --cluster <w,x,y>     the exterior cluster of cell x,y of a worldspace
  --ref <id>            the cell a reference is in, by form ID or form key, with the reference in view and selected
  --pose <x,y,z,h[,p]>  where the camera is, its heading and pitch in degrees
  --poses <file>        a pose a line, for --shot: a picture of each, numbered before the extension
  --show <what>         comma list of: all, boxes, cells, edges, effects, closed, second, freeze, sun, sun-all
  --pick <x,y>          select what is there in the view, from 0,0 at the top left to 1,1
  --size <w>x<h>        size of the window
  --shot <file.png>     write a picture of the view alone once the cell is loaded, and end
";

#[derive(Default)]
pub struct Args {
    pub data: Option<String>,
    pub plugins: Option<String>,
    pub mo2: Option<String>,
    pub profile: Option<String>,
    pub compare: Option<String>,
    pub pvb: Option<String>,
    pub cell: Option<String>,
    pub cluster: Option<(String, (i32, i32))>,
    pub reference: Option<String>,
    pub pose: Option<String>,
    pub poses: Vec<String>,
    pub show: Vec<String>,
    pub pick: Option<(f32, f32)>,
    pub size: Option<(f32, f32)>,
    pub shot: Option<PathBuf>,
}

fn pair(s: &str, by: char) -> Option<(f32, f32)> {
    let (a, b) = s.split_once(by)?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn args(mut from: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    while let Some(name) = from.next() {
        if matches!(name.as_str(), "--help" | "-h") {
            print!("{USAGE}");
            std::process::exit(0);
        }
        if name == "--games" {
            find::installs().iter().for_each(|i| println!("{}\t{}\t{}", i.name, i.data, i.plugins));
            find::instances().iter().for_each(|i| println!("Mod Organizer 2\t{i}"));
            std::process::exit(0);
        }
        let value = from.next().ok_or_else(|| format!("{name} is not known or needs a value; see --help"))?;
        match name.as_str() {
            "--data" => a.data = Some(value),
            "--plugins" => a.plugins = Some(value),
            "--mo2" => a.mo2 = Some(value),
            "--profile" => a.profile = Some(value),
            "--compare" => a.compare = Some(value),
            "--pvb" => a.pvb = Some(value),
            "--cell" => a.cell = Some(value),
            "--cluster" => {
                let f: Vec<&str> = value.split(',').collect();
                let at = |s: &str| s.trim().parse::<i32>().ok();
                a.cluster = Some(match f[..] {
                    [w, x, y] => (w.to_owned(), at(x).zip(at(y)).ok_or_else(|| format!("--cluster {value}: want world,x,y"))?),
                    _ => return Err(format!("--cluster {value}: want world,x,y")),
                });
            }
            "--ref" => a.reference = Some(value),
            "--pose" => a.pose = Some(value),
            "--poses" => {
                let text = std::fs::read_to_string(&value).map_err(|e| format!("--poses {value}: {e}"))?;
                a.poses = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
                a.poses.reverse();
                a.pose = a.poses.pop();
            }
            "--show" => a.show = value.split(',').map(str::to_owned).collect(),
            "--pick" => a.pick = Some(pair(&value, ',').ok_or_else(|| format!("--pick {value}: want x,y"))?),
            "--size" => a.size = Some(pair(&value, 'x').ok_or_else(|| format!("--size {value}: want <w>x<h>"))?),
            "--shot" => a.shot = Some(value.into()),
            _ => return Err(format!("{name} is not known; see --help")),
        }
    }
    Ok(a)
}

fn setup() -> egui_wgpu::WgpuSetup {
    let instance_descriptor = wgpu::InstanceDescriptor { backends: wgpu::Backends::VULKAN, ..wgpu::InstanceDescriptor::new_without_display_handle_from_env() };
    egui_wgpu::WgpuSetupCreateNew {
        instance_descriptor,
        device_descriptor: Arc::new(render::device_descriptor),
        ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
    }
    .into()
}

fn main() {
    let done = args(std::env::args().skip(1)).and_then(|a| {
        let (w, h) = a.size.unwrap_or((1440.0, 900.0));
        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_title("Previsibine").with_app_id("pvb-gui").with_inner_size([w, h]),
            wgpu_options: egui_wgpu::WgpuConfiguration { wgpu_setup: setup(), ..Default::default() },
            persist_window: a.size.is_none() && a.shot.is_none(),
            ..Default::default()
        };
        eframe::run_native("pvb-gui", options, Box::new(|cc| Ok(Box::new(app::App::new(cc, a)?)))).map_err(|e| e.to_string())
    });
    if let Err(e) = done {
        eprintln!("pvb-gui: {e}");
        std::process::exit(1);
    }
}
