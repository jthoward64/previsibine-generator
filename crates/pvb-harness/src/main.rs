// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

mod buried;
mod depth;
mod footing;
mod detail;

use std::collections::HashMap;
use std::process::ExitCode;

use previsibine::asset::AssetSource;
use previsibine::scene::{self, Mesh};
use rayon::prelude::*;

use settings::Kind;

mod anatomy;
mod ba2;
mod heap;
mod labels;
mod losses;
mod merge;
mod pixels;
mod previs;
mod profile;
mod retarget;
mod settings;
mod term;
mod trace;
mod transit;
mod trigrid;
mod unseen;
mod why;

/// Later archives win, as in the game's load order.
/// Archives, then loose folders (data roots holding `meshes\...`), each winning over those before it.
struct Archives(Vec<ba2::Archive>, Vec<std::path::PathBuf>);

impl Archives {
    fn open(paths: &[String]) -> Result<Self, String> {
        let (dirs, files): (Vec<&String>, Vec<&String>) = paths.iter().partition(|p| std::path::Path::new(p).is_dir());
        let archives = files.into_iter().map(|p| ba2::Archive::open(p)).collect::<Result<_, _>>()?;
        Ok(Self(archives, dirs.into_iter().map(std::path::PathBuf::from).collect()))
    }

    fn loose(&self, path: &str) -> Option<Vec<u8>> {
        let rel = path.replace('\\', "/").to_ascii_lowercase();
        self.1.iter().rev().find_map(|d| std::fs::read(d.join(&rel)).ok())
    }
}

impl AssetSource for Archives {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.read_all(&[path.to_owned()]).pop().flatten()
    }

    fn read_all(&self, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        self.read_textures(paths, u32::MAX)
    }

    fn read_textures(&self, paths: &[String], max_width: u32) -> Vec<Option<Vec<u8>>> {
        use rayon::prelude::*;
        let mut wanted = ba2::Wanted::default();
        for (i, p) in paths.iter().enumerate() {
            wanted.entry(ba2::hash(p)).or_insert(i);
        }
        // texture archives hold only DDS files
        let dds = paths.iter().any(|p| p.to_ascii_lowercase().ends_with(".dds"));
        let found: Vec<Vec<(usize, ba2::Loc)>> =
            self.0.par_iter().map(|a| if dds || !a.textures() { a.find(&wanted) } else { Vec::new() }).collect();
        let mut at: Vec<Option<(usize, ba2::Loc)>> = vec![None; paths.len()];
        for (ai, hits) in found.iter().enumerate() {
            for &(i, loc) in hits {
                at[i] = Some((ai, loc));
            }
        }
        paths
            .par_iter()
            .map(|p| {
                if !self.1.is_empty()
                    && let Some(b) = self.loose(p)
                {
                    return Some(b);
                }
                let (ai, loc) = at[wanted[&ba2::hash(p)]]?;
                self.0[ai].extract(loc, max_width)
            })
            .collect()
    }
}

/// Form ids as the plugin owning a dumped cell names them: `XXXXXX:Plugin.esm` gets the plugin's index in that plugin's
/// masters followed by itself, as tomes store them. Plugins outside that list get the indices after it.
struct FormIds(Vec<String>);

impl FormIds {
    /// From a `bt probe cell-refs` TSV's `# plugin` and `# masters` lines.
    fn of(text: &str, path: &str) -> Result<Self, String> {
        let (mut plugin, mut masters) = (None, None);
        for line in text.lines().take_while(|l| l.starts_with('#')) {
            match line.split_once('\t') {
                Some(("# plugin", v)) => plugin = Some(v.to_ascii_lowercase()),
                Some(("# masters", v)) => masters = Some(v.split(' ').filter(|m| !m.is_empty()).map(str::to_ascii_lowercase).collect::<Vec<_>>()),
                _ => {}
            }
        }
        let plugin = plugin.unwrap_or_else(|| "fallout4.esm".into());
        let masters = match masters {
            Some(m) => m,
            None if plugin == "fallout4.esm" => Vec::new(),
            None => return Err(format!("{path}: no # masters line for a cell of {plugin}; dump it again")),
        };
        Ok(Self(masters.into_iter().chain([plugin]).collect()))
    }

    fn id(&mut self, s: &str) -> Result<u32, String> {
        let (hex, plugin) = s.split_once(':').unwrap_or((s, ""));
        let low = u32::from_str_radix(hex, 16).map_err(|e| format!("{s}: {e}"))? & 0xFF_FFFF;
        if plugin.is_empty() {
            return Ok(low);
        }
        let plugin = plugin.to_ascii_lowercase();
        let i = self.0.iter().position(|p| *p == plugin).unwrap_or_else(|| {
            self.0.push(plugin);
            self.0.len() - 1
        });
        Ok((i as u32) << 24 | low)
    }

    /// The `XXXXXX:Plugin.esm` form of an id [`Self::id`] made.
    fn name(&self, id: u32) -> String {
        format!("{:06X}:{}", id & 0xFF_FFFF, self.0[(id >> 24) as usize])
    }
}

#[derive(Clone)]
struct Ref {
    form_id: u32,
    base_type: String,
    model: scene::Model,
    /// The base model's colour remapping index.
    remap: Option<f32>,
    /// The base static's leaf amplitude and frequency.
    leaf: Option<[f32; 2]>,
    pos: [f32; 3],
    rot: [f32; 3],
    scale: f32,
    /// Base object bounds, min xyz then max xyz.
    obnd: Option<[f32; 6]>,
    /// Key of the cell's combined mesh it is merged into.
    precombined: Option<u32>,
    facts: previsibine::precombine::RefFacts,
}

/// What a `bt probe cell-refs` row says about its reference.
fn ref_facts(f: &[&str]) -> previsibine::precombine::RefFacts {
    let hex = |s: &str| u32::from_str_radix(s.split(':').next().unwrap_or_default().trim_start_matches("0x"), 16).ok();
    let mut facts = previsibine::precombine::RefFacts {
        static_base: matches!(f[6], "STAT" | "SCOL"),
        // a dump from before the probe said which doors load
        load_door: true,
        ..Default::default()
    };
    let words: Vec<&str> = f[15].split(' ').collect();
    for w in &words {
        match w.split_once('=') {
            Some(("enable-parent", _)) => facts.enable_parent = true,
            Some(("linked", k)) => facts.linked.push(hex(k).unwrap_or(0)),
            Some(("load-door", v)) => facts.load_door = v == "yes",
            Some(("room", v)) => facts.room = hex(v),
            Some(("base-flags", v)) => facts.base_flags = hex(v).unwrap_or(0),
            _ => match *w {
                "attach" => facts.attach = true,
                "emittance" => facts.emittance = true,
                "loc-ref-type" => facts.location_ref_type = true,
                "scripted" => facts.scripted = true,
                "workshop" => facts.workshop = true,
                _ => {}
            },
        }
    }
    facts.ref_flags = words.last().and_then(|w| hex(w)).unwrap_or(0);
    facts
}

/// Placed references from `bt probe cell-refs` TSV.
fn read_refs(path: &str) -> Result<Vec<Ref>, String> {
    Ok(read_refs_with_ids(path)?.0)
}

/// [`read_refs`] and the plugin indices their form ids have.
fn read_refs_with_ids(path: &str) -> Result<(Vec<Ref>, FormIds), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let num = |s: &str| s.parse::<f32>().map_err(|e| format!("{path}: {s:?}: {e}"));
    let mut ids = FormIds::of(&text, path)?;
    let swaps: HashMap<&str, scene::Swap> = text
        .lines()
        .filter_map(|l| l.strip_prefix("# swap\t")?.split_once('\t'))
        .map(|(id, subs)| {
            let subs = subs.split(';').filter_map(|x| {
                let mut p = x.split('=');
                let (a, b) = (p.next()?, p.next()?);
                let remap = p.next().and_then(|v| v.parse().ok());
                (!a.is_empty() && !b.is_empty()).then(|| scene::Substitution::new(a, b, remap))
            });
            (id, subs.collect())
        })
        .collect();
    let mut refs = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.starts_with("formid")) {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 16 || f[7].is_empty() {
            continue;
        }
        let word = |k: &str| f[15].split(' ').filter_map(|w| w.split_once('=')).find(|w| w.0 == k).map(|w| w.1);
        let swap = ["swap", "base-swap"].iter().find_map(|k| swaps.get(word(k)?).cloned());
        refs.push(Ref {
            form_id: ids.id(f[0]).map_err(|e| format!("{path}: {e}"))?,
            base_type: f[6].to_owned(),
            model: scene::Model { path: f[7].into(), swap },
            remap: word("remap").and_then(|v| v.parse().ok()),
            leaf: (f[6] != "SCOL").then(|| {
                let v = word("leaf").and_then(|v| v.split_once(','));
                // zeros: a record without them
                v.and_then(|(a, b)| Some([a.parse().ok()?, b.parse().ok()?])).filter(|v| *v != [0.0; 2]).unwrap_or([1.0; 2])
            }),
            pos: [num(f[8])?, num(f[9])?, num(f[10])?],
            rot: [num(f[11])?, num(f[12])?, num(f[13])?],
            scale: if f[14].is_empty() { 1.0 } else { num(f[14])? },
            obnd: f.get(17).and_then(|o| {
                let v: Vec<f32> = o.split(' ').filter_map(|x| x.parse().ok()).collect();
                <[f32; 6]>::try_from(v).ok()
            }),
            precombined: word("precombined").and_then(|v| u32::from_str_radix(v, 16).ok()),
            facts: ref_facts(&f),
        });
    }
    Ok((refs, ids))
}

type M3 = [[f32; 3]; 3];

fn axis_rot(axis: usize, a: f32) -> M3 {
    let (s, c) = a.sin_cos();
    let mut m = [[0.0; 3]; 3];
    let (i, j) = ((axis + 1) % 3, (axis + 2) % 3);
    m[axis][axis] = 1.0;
    m[i][i] = c;
    m[j][j] = c;
    m[i][j] = -s;
    m[j][i] = s;
    m
}

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];

/// M = R(order[0]) * R(order[1]) * R(order[2]), each angle times `sign`.
fn euler(rot: [f32; 3], order: [usize; 3], sign: f32) -> M3 {
    let m = |k: usize| axis_rot(order[k], sign * rot[order[k]]);
    mul(&mul(&m(0), &m(1)), &m(2))
}

fn placed_bounds(mesh: &Mesh, r: &Ref, m: &M3) -> Option<([f32; 3], [f32; 3])> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in mesh.tris.iter().flatten() {
        for k in 0..3 {
            let v = r.pos[k] + r.scale * (m[k][0] * p[0] + m[k][1] * p[1] + m[k][2] * p[2]);
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    lo[0].is_finite().then_some((lo, hi))
}

/// Which rotation convention reproduces the tome's boxes for refs that are their own targets.
fn boxes(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?);
    }
    let src = Archives::open(archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let ids = tome.target_ids().map_err(|e| e.to_string())?;
    let tboxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let by_id: HashMap<u32, &uvd::Aabb> = ids.iter().map(|i| i.get()).zip(tboxes.iter()).collect();
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let mut wins = [[0u32; 2]; 6];
    let (mut matched, mut errs) = (0, Vec::new());
    for r in &refs {
        let Some(b) = by_id.get(&r.form_id) else { continue };
        let mesh = match &meshes[&r.model] {
            Ok(m) => m,
            Err(e) => {
                errs.push(e.clone());
                continue;
            }
        };
        matched += 1;
        let mut best = (f32::INFINITY, 0, 0);
        for (o, order) in ORDERS.iter().enumerate() {
            for (s, sign) in [1.0f32, -1.0].into_iter().enumerate() {
                let Some((lo, hi)) = placed_bounds(mesh, r, &euler(r.rot, *order, sign)) else { continue };
                let err = (0..3)
                    .map(|k| (lo[k] - b.min[k]).abs().max((hi[k] - b.max[k]).abs()))
                    .fold(0.0, f32::max);
                if err < best.0 {
                    best = (err, o, s);
                }
            }
        }
        wins[best.1][best.2] += 1;
        println!(
            "{:08X}\t{}\trot {:?}\tbest {:?} sign {}\terr {:.2}",
            r.form_id, r.model, r.rot, ORDERS[best.1], [1, -1][best.2], best.0
        );
    }
    println!("refs that are targets: {matched}; missing meshes: {}", errs.len());
    for e in &errs {
        println!("  {e}");
    }
    for (o, w) in wins.iter().enumerate() {
        println!("order {:?}: sign +1 {} sign -1 {}", ORDERS[o], w[0], w[1]);
    }
    Ok(())
}

/// Rotation convention from CK's own placements: the instances in a cell's precombined meshes, matched to refs by position.
/// Whether a lower case archive path is a combined mesh of `cell` (8 hex digits), in any plugin's folder.
fn is_cell_oc(path: &str, cell: &str) -> bool {
    path.starts_with("meshes\\precombined\\")
        && path.ends_with("_oc.nif")
        && path.rsplit('\\').next().is_some_and(|f| f.starts_with(&format!("{}_", cell.to_ascii_lowercase())))
}

fn pcmb(refs_tsv: &str, cell: &str, archives: &[String]) -> Result<(), String> {
    use nifly::prelude::*;
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?);
    }
    let src = Archives::open(archives)?;
    let names: Vec<String> = src
        .0
        .iter()
        .flat_map(|a| a.names().into_iter().map(|n| n.to_ascii_lowercase()))
        .filter(|n| is_cell_oc(n, cell))
        .collect();
    let mut wins = [[[0u32; 2]; 2]; 6];
    let (mut inst, mut matched, mut worst) = (0, 0, 0.0f32);
    for name in &names {
        let bytes = src.read(name).ok_or_else(|| format!("{name}: unreadable"))?;
        let nif = NifFile::load(&bytes[..], None).map_err(|e| format!("{name}: {e}"))?;
        for extra in nif.blocks_of::<nifly::extra_data::BsPackedCombinedSharedGeomDataExtra>().views() {
            for obj in extra.objects() {
                for i in &obj.instances {
                    inst += 1;
                    let t = i.transform.translation;
                    let Some(r) = refs.iter().find(|r| {
                        (r.pos[0] - t.x).abs() < 0.05 && (r.pos[1] - t.y).abs() < 0.05 && (r.pos[2] - t.z).abs() < 0.05
                    }) else {
                        continue;
                    };
                    matched += 1;
                    let m = i.transform.rotation.rows.map(|v| [v.x, v.y, v.z]);
                    let mut best = (f32::INFINITY, 0, 0, 0);
                    for (o, order) in ORDERS.iter().enumerate() {
                        for (s, sign) in [1.0f32, -1.0].into_iter().enumerate() {
                            let e = euler(r.rot, *order, sign);
                            for tr in 0..2 {
                                let err = (0..9)
                                    .map(|k| {
                                        let (a, b) = (k / 3, k % 3);
                                        let ev = if tr == 0 { e[a][b] } else { e[b][a] };
                                        (m[a][b] - ev).abs()
                                    })
                                    .fold(0.0, f32::max);
                                if err < best.0 {
                                    best = (err, o, s, tr);
                                }
                            }
                        }
                    }
                    let tilted = r.rot[0].abs() > 1e-3 || r.rot[1].abs() > 1e-3;
                    if tilted && best.0 > 1e-3 {
                        println!("  outlier {:08X} {} rot {:?} pos {:?} err {}", r.form_id, r.model, r.rot, r.pos, best.0);
                    }
                    if tilted {
                        wins[best.1][best.2][best.3] += 1;
                        worst = worst.max(best.0);
                    }
                }
            }
        }
    }
    println!("{} precombined meshes, {inst} instances, {matched} matched to refs", names.len());
    for (o, w) in wins.iter().enumerate() {
        println!("tilted best {:?}: +1 {:?} -1 {:?} (as stored, transposed)", ORDERS[o], w[0], w[1]);
    }
    println!("worst tilted error {worst}");
    Ok(())
}

impl Ref {
    fn placement(&self) -> scene::Placement {
        scene::Placement { pos: self.pos, rot: self.rot, scale: self.scale }
    }

    fn placed(&self) -> previsibine::precombine::Placed<'_> {
        previsibine::precombine::Placed {
            form_id: self.form_id,
            facts: self.facts.clone(),
            placement: self.placement(),
            model: &self.model,
            remap: self.remap,
            leaf: self.leaf,
            listed: false,
        }
    }

    fn occludes(&self) -> bool {
        let m = self.model.path.to_ascii_lowercase();
        self.facts.permanent() && matches!(self.base_type.as_str(), "STAT" | "SCOL") && !m.starts_with("effects\\") && !m.starts_with("marker")
    }
}

/// Our solid voxels against the tome's free-space cells.
fn cells(refs_tsv: &str, tome_path: &str, archives: &[String], voxel: f32) -> Result<(), String> {
    let s = Kind::of(env_region()?.is_some()).over(previsibine::previs::Settings { min_occluder: 0.0, speck: 0, ..Default::default() });
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?);
    }
    refs.retain(Ref::occludes);
    let src = Archives::open(archives)?;
    let t0 = std::time::Instant::now();
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, s.max_cut);
    let placed: Vec<_> = refs
        .iter()
        .filter_map(|r| meshes[&r.model].as_ref().ok().map(|m| (r.placement(), m)))
        .filter(|(p, m)| {
            m.bounds().is_some_and(|(lo, hi)| {
                let mut e: Vec<f32> = (0..3).map(|k| (hi[k] - lo[k]) * p.scale).collect();
                e.sort_by(f32::total_cmp);
                e[1] >= s.min_occluder
            })
        })
        .collect();
    let tris = scene::world_tris(&placed, |p| s.solid(p));
    let t1 = std::time::Instant::now();
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let blocks = tome.blocks().map_err(|e| e.to_string())?;
    let boxes: Vec<uvd::Aabb> = blocks.iter().flat_map(|b| (0..b.nodes.len()).map(|i| b.node_box(i))).collect();
    let lo = std::array::from_fn(|k| boxes.iter().map(|b| b.min[k]).fold(f32::INFINITY, f32::min));
    let hi = std::array::from_fn(|k| boxes.iter().map(|b| b.max[k]).fold(f32::NEG_INFINITY, f32::max));
    let grid = previsibine::voxel::Grid::new(lo, hi, voxel);
    grid.rasterise(&tris, s.min_cover, None);
    let t2 = std::time::Instant::now();
    let (mut in_cell, mut solid_in_cell, mut free_outside) = (0u64, 0u64, 0u64);
    for z in 0..grid.dims[2] {
        for y in 0..grid.dims[1] {
            for x in 0..grid.dims[0] {
                let (vlo, vhi) = grid.voxel_box([x, y, z]);
                let c: [f32; 3] = std::array::from_fn(|k| (vlo[k] + vhi[k]) * 0.5);
                let inside = boxes.iter().any(|b| b.contains_point(c, 0.0));
                let solid = grid.get([x, y, z]);
                in_cell += inside as u64;
                solid_in_cell += (inside && solid) as u64;
                free_outside += (!inside && !solid) as u64;
            }
        }
    }
    if std::env::var("PVB_PER_REF").is_ok() {
        let mut rows = Vec::new();
        for (r, (p, m)) in refs.iter().zip(&placed) {
            let g = previsibine::voxel::Grid::new(lo, hi, voxel);
            g.rasterise(&scene::world_tris(&[(*p, *m)], |p| s.solid(p)), s.min_cover, None);
            let (mut extra, mut agree) = (0, 0);
            for z in 0..g.dims[2] {
                for y in 0..g.dims[1] {
                    for x in 0..g.dims[0] {
                        if !g.get([x, y, z]) {
                            continue;
                        }
                        let (vlo, vhi) = g.voxel_box([x, y, z]);
                        let c: [f32; 3] = std::array::from_fn(|k| (vlo[k] + vhi[k]) * 0.5);
                        if boxes.iter().any(|b| b.contains_point(c, 0.0)) { extra += 1 } else { agree += 1 }
                    }
                }
            }
            rows.push((extra, agree, format!("{:08X} {} {:?}", r.form_id, r.model, r.pos)));
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        for (e, a, n) in rows.iter().take(25) {
            println!("extra {e:6} agree {a:6} {n}");
        }
    }
    let t3 = std::time::Instant::now();
    let sum = previsibine::cells::SolidSum::new(&grid);
    let part = previsibine::cells::Partition::build(
        &sum,
        previsibine::cells::VBox { lo: [0; 3], hi: grid.dims },
        s.speck,
        None,
    );
    let portals = part.portals(&grid);
    let t4 = std::time::Instant::now();
    println!("portals {}", portals.len());
    let solid_cells = part.cells.iter().filter(|c| c.solid).count();
    let mut vols: Vec<usize> = part.cells.iter().filter(|c| !c.solid).map(|c| c.bounds.volume()).collect();
    vols.sort_unstable();
    println!(
        "partition {:?}: {} cells ({solid_cells} solid), open cell volume in voxels min {} median {} max {}",
        t4 - t3, part.cells.len(), vols[0], vols[vols.len() / 2], vols[vols.len() - 1]
    );
    let n = grid.dims.iter().product::<usize>();
    println!(
        "{} occluder refs, {} tris; meshes {:?}, voxelise {:?}; grid {:?} = {n} voxels of {voxel}",
        placed.len(), tris.len(), t1 - t0, t2 - t1, grid.dims
    );
    println!("voxels in a tome cell {in_cell}: solid in ours {solid_in_cell}; voxels in no cell {}: free in ours {free_outside}", n as u64 - in_cell);
    Ok(())
}

/// A tome for a cell, with targets derived from it, or with the targets, bounds and hints of an existing tome.
fn build(refs_tsv: &str, base_path: &str, out: &str, archives: &[String]) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let region = env_region()?;
    let src = Archives::open(archives)?;
    let base = if base_path == "derive" {
        None
    } else {
        let data = std::fs::read(base_path).map_err(|e| format!("{base_path}: {e}"))?;
        let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
        let mut base = uvd::TomeSpec::shell(&tome).map_err(|e| e.to_string())?;
        // underived hints and block scale, where the base tome is one the decoder reads whole
        if let Ok(full) = uvd::TomeSpec::from_tome(&tome) {
            base.hints = full.hints;
            base.tiles = full.tiles.into_iter().map(|t| uvd::TileSpec { block_scale: t.block_scale, ..Default::default() }).collect();
        }
        Some(base)
    };
    let settings = env_settings();
    let gpu = gpu(&settings)?;
    let maps = env_csg_maps()?;
    let cells = read_job_cells(refs_tsv)?;
    let t1 = std::time::Instant::now();
    let meshes = scene::load_meshes(cells.iter().flat_map(|(_, r)| r).map(|r| &r.model), &src, settings.max_cut);
    let loaded = t1.elapsed();
    let job = Job { out, region, settings, base, src, read: t1 - t0 };
    print!("{}", build_one(&job, &cells, &meshes, &csgs(&maps)?, gpu.as_ref(), Some(loaded))?);
    Ok(())
}

type JobCells = Vec<(CellLists, Vec<previsibine::generate::Reference>)>;

/// The cells of comma separated cell-refs TSVs, less the models `PVB_EXCLUDE` names.
fn read_job_cells(refs_tsv: &str) -> Result<JobCells, String> {
    let mut cells = read_cells(refs_tsv)?;
    if let Ok(x) = std::env::var("PVB_EXCLUDE") {
        let x = x.to_ascii_lowercase();
        for (_, refs) in &mut cells {
            refs.retain(|r| !r.model.path.to_ascii_lowercase().contains(&x));
        }
    }
    Ok(cells)
}

/// Everything a tome needs but its cells and models.
struct Job<'a> {
    out: &'a str,
    region: Option<([f32; 2], [f32; 2])>,
    settings: previsibine::previs::Settings,
    base: Option<uvd::TomeSpec>,
    src: Archives,
    /// Time spent getting here, reported as reading.
    read: std::time::Duration,
}

/// The tome an interior job's cell already has in the first of the `vis` folders of `PVB_INT_RETARGET` (comma separated,
/// the winning one first) to hold one, if that is set: its cells are kept and only its targets and lists made again.
fn shipped(job: &Job, cells: &[previsibine::generate::Cell]) -> Result<Option<(String, Vec<u8>)>, String> {
    let (Ok(roots), None, [cell]) = (std::env::var("PVB_INT_RETARGET"), job.region, cells) else { return Ok(None) };
    for root in roots.split(',').filter(|r| !r.is_empty()) {
        let path = format!("{root}/{}/{:08x}.uvd", cell.plugin.to_ascii_lowercase(), cell.form_id & 0xFF_FFFF);
        match std::fs::read(&path) {
            Ok(data) => return Ok(Some((path, data))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{path}: {e}")),
        }
    }
    Ok(None)
}

/// The tome of `cells` into `job.out`, with its summary. `meshes` holds every model of `cells`; `loaded`, how long they
/// took when loaded for this tome alone.
fn build_one(
    job: &Job,
    cells: &JobCells,
    meshes: &scene::Meshes,
    csgs: &[previsibine::csg::Csg],
    gpu: Option<&previsibine::gpu::Gpu>,
    loaded: Option<std::time::Duration>,
) -> Result<String, String> {
    use std::fmt::Write;
    let out = job.out;
    let t1 = std::time::Instant::now();
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    if let Some((path, shipped)) = shipped(job, &lib)? {
        let num = |k: &str, d: f32| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let rule = previsibine::retarget::Rule { margin: num("PVB_INT_RETARGET_MARGIN", 16.0), loose: num("PVB_INT_RETARGET_LOOSE", 32.0), reach: num("PVB_INT_RETARGET_REACH", 0.0) };
        let drawn = previsibine::generate::drawn(meshes, &lib, &job.src, csgs).map_err(|e| e.to_string())?;
        let tome = previsibine::retarget::retarget(&shipped, drawn, rule).map_err(|e| format!("{path}: {e}"))?;
        std::fs::write(out, &tome).map_err(|e| format!("{out}: {e}"))?;
        let t = uvd::Tome::parse(&tome).map_err(|e| e.to_string())?;
        let blocks = t.blocks().map_err(|e| e.to_string())?;
        let lists = t.cell_lists().map_err(|e| e.to_string())?;
        let mut listed = vec![false; t.targets() as usize];
        lists.iter().flatten().flatten().for_each(|&i| listed[i as usize] = true);
        return Ok(format!(
            "{} tiles, {} cells, {} faces, {} targets ({} unlisted), {} bytes; read {:?}, generate {:?}\nstages: retarget of {path} {:?}\n",
            blocks.iter().filter(|b| b.flag != 0).count(),
            blocks.iter().map(|b| b.nodes.len()).sum::<usize>(),
            blocks.iter().map(|b| b.record_count()).sum::<usize>(),
            listed.len(),
            listed.iter().filter(|l| !**l).count(),
            tome.len(),
            job.read,
            t1.elapsed() + loaded.unwrap_or_default(),
            t1.elapsed(),
        ));
    }
    let merge = Kind::of(job.region.is_some()).merge(&job.settings);
    let mut settings = previsibine::previs::Settings { coarse_side: job.settings.coarse_side.filter(|_| merge.is_none()), ..job.settings.clone() };
    if std::env::var("PVB_VOXELS").is_ok_and(|v| v == "1") {
        settings.told.voxels = Some(std::path::Path::new(out).with_extension("voxels"));
    }
    let mut o = previsibine::generate::tome_with(std::borrow::Cow::Borrowed(meshes), &lib, job.region, &job.src, csgs, &settings, job.base.clone(), gpu)
        .map_err(|e| e.to_string())?;
    let mut merged = String::new();
    if let Some(m) = &merge {
        merged = merge::merge(&mut o.spec, m)?;
        if let Some(side) = m.side {
            previsibine::coarse::add(&mut o.spec, side, m.extra, m.fill, m.gain, m.cell_cap, None);
        }
        o.tome = uvd::encode(&o.spec).map_err(|e| e.to_string())?;
    }
    let t2 = std::time::Instant::now();
    o.stages.splice(0..0, loaded.map(|d| ("meshes", d)));
    std::fs::write(out, &o.tome).map_err(|e| format!("{out}: {e}"))?;
    let spec = &o.spec;
    let cells: Vec<&uvd::CellSpec> = spec.tiles.iter().flat_map(|t| &t.cells).collect();
    let mut listed = vec![false; spec.targets.len()];
    cells.iter().flat_map(|c| &c.targets).for_each(|&t| listed[t as usize] = true);
    let unlisted = listed.iter().filter(|l| !**l).count();
    let mut r = String::new();
    // writing to a String cannot fail
    let _ = writeln!(
        r,
        "{} tiles, {} cells, {} faces, {} targets ({unlisted} unlisted), {} bytes; read {:?}, generate {:?}",
        spec.tiles.len(),
        cells.len(),
        cells.iter().map(|c| c.faces.len()).sum::<usize>(),
        spec.targets.len(),
        o.tome.len(),
        job.read,
        t2 - t1 + loaded.unwrap_or_default(),
    );
    let stages: Vec<String> = o.stages.iter().map(|(n, d)| format!("{n} {d:?}")).collect();
    let _ = writeln!(r, "stages: {}", stages.join(", "));
    r.push_str(&merged);
    r.push_str(&o.melded);
    if job.settings.gates {
        let faces = cells.iter().flat_map(|c| &c.faces).filter(|f| f.gate.is_some()).count();
        let off = o.previs.partition.gates.skipped;
        let _ = writeln!(r, "gates: {} doors, {faces} faces, {off} doors off the grid", spec.doors.len());
    }
    let _ = writeln!(r, "checks: {:?}", o.previs.checks);
    let culled: Vec<_> = o.cells.iter().map(|c| (format!("{:08x}", c.cell), c.refs.len())).collect();
    let _ = writeln!(r, "physics references culled: {culled:?}");
    if let Some(h) = o.hidden {
        let _ = writeln!(r, "hidden: {h:?}");
    }
    if std::env::var("PVB_GLIMPSES").is_ok_and(|v| v == "1") {
        let mut t = String::new();
        for (kind, g) in o.previs.glimpses.iter().map(|g| ("build", g)).chain(o.missed.iter().map(|g| (if g.lost { "verify" } else { "reached" }, g))) {
            let [x, y, z] = g.at;
            let [dx, dy, dz] = g.dir;
            let _ = writeln!(t, "{kind}\t{x}\t{y}\t{z}\t{dx}\t{dy}\t{dz}\t{}", g.target);
        }
        let path = format!("{out}.glimpses.tsv");
        std::fs::write(&path, t).map_err(|e| format!("{path}: {e}"))?;
    }
    if std::env::var("PVB_SAMPLING").is_ok_and(|v| v == "1") {
        let path = format!("{out}.sampling.tsv");
        std::fs::write(&path, sampling(&o.previs)).map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(r)
}

/// How well sample eyes cover a build. Per eye kept: `eye`, where. Per open cell: `cell`, index, box, solid voxels, voxels, whether opened by rays,
/// eyes in it. Per exit: `exit`, portal, cell left, cell entered, axis, plane, the way up, the opening, rays aimed and
/// through, then what of it is kept or -.
fn sampling(pv: &previsibine::previs::Previs) -> String {
    use std::fmt::Write;
    let (g, cells) = (&pv.grid, &pv.partition.cells);
    let sum = previsibine::cells::SolidSum::new(g);
    let mut eyes = vec![0u32; cells.len()];
    for e in &pv.eyes {
        let v: [f32; 3] = std::array::from_fn(|k| (e[k] - g.origin[k]) / g.size);
        if (0..3).all(|k| v[k] >= 0.0 && v[k] < g.dims[k] as f32) {
            eyes[pv.partition.cell_at(v.map(|x| x as usize))] += 1;
        }
    }
    let mut t = String::new();
    for [x, y, z] in &pv.eyes {
        let _ = writeln!(t, "eye\t{x}\t{y}\t{z}");
    }
    for (i, c) in cells.iter().enumerate().filter(|(_, c)| !c.solid) {
        let b = pv.partition.world_box(g, i);
        let _ = writeln!(t, "cell\t{i}\t{:?}\t{:?}\t{}\t{}\t{}\t{}", b.min, b.max, sum.count(&c.bounds), c.bounds.volume(), u8::from(c.sealed), eyes[i]);
    }
    for (i, p) in pv.portals.iter().enumerate() {
        let (lo, hi) = p.world(g, &cells[p.cells[0]].bounds, &cells[p.cells[1]].bounds, [(p.axis + 1) % 3, (p.axis + 2) % 3], pv.portal_grow);
        for up in [0, 1] {
            let [aimed, through] = pv.exit_rays.get(i).map_or([0; 2], |r| r[up]);
            let kept = pv.used.get(i).and_then(|u| u[up]).map_or("-".into(), |k| format!("{k:?}"));
            let _ = writeln!(
                t,
                "exit\t{i}\t{}\t{}\t{}\t{}\t{up}\t{:?}\t{aimed}\t{through}\t{kept}",
                p.cells[1 - up],
                p.cells[up],
                p.axis,
                g.origin[p.axis] + p.at as f32 * g.size,
                (lo, hi),
            );
        }
    }
    t
}

/// [`build`] of every line of `jobs` (refs <tab> out [<tab> cluster x,y or - [<tab> archives after `archives`,
/// comma separated]]) in one process, with one GPU. Models are loaded from `archives` for `PVB_WAVE` jobs at a time
/// (all of them unless set) and dropped after the last job that uses them, so keep jobs that share models near each
/// other. Each wave waits for its slowest job. A job that fails or panics is reported and the rest still run. With `PVB_JOBS`
/// no more than that many jobs are under way at once, in the order of `jobs`: memory goes by the jobs under way.
fn batch(jobs: &str, archives: &[String]) -> Result<(), String> {
    let t0 = std::time::Instant::now();
    let text = std::fs::read_to_string(jobs).map_err(|e| format!("{jobs}: {e}"))?;
    let lines: Vec<Vec<&str>> =
        text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| l.split('\t').collect()).collect();
    if let Some(l) = lines.iter().find(|f| f.len() < 2) {
        return Err(format!("{jobs}: {}: want refs <tab> out", l.join("\t")));
    }
    if lines.is_empty() {
        return Err(format!("{jobs}: no jobs"));
    }
    let wave = std::env::var("PVB_WAVE").ok().and_then(|v| v.parse().ok()).filter(|&n| n > 0).unwrap_or(lines.len().max(1));
    let at_once = std::env::var("PVB_JOBS").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&n| n > 0);
    let [out, inside] = [true, false].map(|exterior| Kind::of(exterior).tome());
    if out.max_cut != inside.max_cut {
        return Err("PVB_MAX_CUT and PVB_INT_MAX_CUT differ, but a batch loads each model once".into());
    }
    let gpu = gpu(if out.eyes > 0 { &out } else { &inside })?;
    let maps = env_csg_maps()?;
    let csgs = csgs(&maps)?;
    let shared = Archives::open(archives)?;
    let cells: Vec<(Result<JobCells, String>, std::time::Duration)> = lines
        .par_iter()
        .map(|f| {
            let t = std::time::Instant::now();
            (read_job_cells(f[0]), t.elapsed())
        })
        .collect();
    fn models(c: &JobCells) -> impl Iterator<Item = &scene::Model> {
        c.iter().flat_map(|(_, r)| r).map(|r| &r.model)
    }
    let mut last: HashMap<&scene::Model, usize> = HashMap::new();
    for (i, (c, _)) in cells.iter().enumerate() {
        for m in c.iter().flat_map(models) {
            last.insert(m, i);
        }
    }
    println!("{} jobs, {} models, read in {:?}", lines.len(), last.len(), t0.elapsed());
    let mut cache = scene::Meshes::new();
    let (mut built, mut failed) = (0, 0);
    for (w, range) in (0..lines.len()).step_by(wave).map(|s| s..(s + wave).min(lines.len())).enumerate() {
        let t = std::time::Instant::now();
        let need: Vec<&scene::Model> = range
            .clone()
            .filter_map(|i| cells[i].0.as_ref().ok())
            .flat_map(models)
            .filter(|m| !cache.contains_key(*m))
            .collect();
        let new = scene::load_meshes(need, &shared, out.max_cut);
        let loaded = new.len();
        cache.extend(new);
        let mib = |b: usize| b >> 20;
        let held = if heap::counting() { format!(", heap {} MiB", mib(heap::now().0)) } else { String::new() };
        println!("wave {w}: {loaded} models loaded in {:?}, {} held{held}", t.elapsed(), cache.len());
        heap::reset_peak();
        let run = |i: usize| {
                let f = &lines[i];
                cells[i].0.as_ref().map_err(String::clone).and_then(|c| {
                    let region = f.get(2).filter(|c| !c.is_empty() && **c != "-").map(|c| cluster_region(c)).transpose()?;
                    let extra = f.get(3).into_iter().flat_map(|a| a.split(',')).filter(|a| !a.is_empty()).map(str::to_owned);
                    let src = Archives::open(&archives.iter().cloned().chain(extra).collect::<Vec<_>>())?;
                    let job = Job { out: f[1], region, settings: Kind::of(region.is_some()).tome(), base: None, src, read: cells[i].1 };
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_one(&job, c, &cache, &csgs, gpu.as_ref(), None)))
                        .unwrap_or_else(|p| {
                            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
                            Err(format!("panicked: {}", why.as_deref().unwrap_or("no message")))
                        })
                })
        };
        let reports: Vec<Result<String, String>> = match at_once {
            None => range.clone().into_par_iter().map(run).collect(),
            // on threads of their own, which wait on the pool's: no more jobs than these are ever begun
            Some(n) => {
                let next = std::sync::atomic::AtomicUsize::new(range.start);
                let done: Vec<std::sync::Mutex<Option<Result<String, String>>>> = range.clone().map(|_| Default::default()).collect();
                std::thread::scope(|s| {
                    for _ in 0..n {
                        s.spawn(|| loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if i >= range.end {
                                break;
                            }
                            *done[i - range.start].lock().expect("a report") = Some(run(i));
                        });
                    }
                });
                done.into_iter().map(|d| d.into_inner().expect("a report").expect("every job run")).collect()
            }
        };
        println!("wave {w}: built in {:?}", t.elapsed());
        if heap::counting() {
            println!("wave {w}: heap peak {} MiB", mib(heap::now().1));
        }
        for (i, r) in range.clone().zip(reports) {
            println!("job {}", lines[i][1]);
            match r {
                Ok(r) => {
                    print!("{r}");
                    built += 1;
                }
                Err(e) => {
                    println!("failed: {e}");
                    failed += 1;
                }
            }
        }
        cache.retain(|m, _| last.get(m).is_some_and(|&l| l >= range.end));
    }
    for (name, n, all, most) in gpu.iter().flat_map(|g| g.times()) {
        println!("GPU {name:<16} {n:>7} times {:>8.3} s, at most {:>7.1} ms", all.as_secs_f64(), 1e3 * most.as_secs_f64());
    }
    println!("{built} built, {failed} failed in {:?}", t0.elapsed());
    if failed > 0 {
        return Err(format!("{failed} jobs failed"));
    }
    Ok(())
}

/// How many of the combined triangles of each cell nobody can see: because of their own model, in this placement, and in
/// every placement of all the cells.
fn buried_triangles(refs_tsvs: &str, archives: &[String]) -> Result<(), String> {
    use buried::{Beyond, Blocker, Bvh, hidden};
    let src = Archives::open(archives)?;
    let rays = std::env::var("PVB_RAYS").ok().and_then(|v| v.parse().ok()).unwrap_or(64);
    let blocks = |p: &scene::Part| scene::opaque(p);
    // per model: hidden by itself, seen in some placement
    let mut models: HashMap<scene::Model, (Vec<bool>, Vec<bool>)> = HashMap::new();
    let mut placements: Vec<(scene::Model, usize)> = Vec::new();
    let mut sum = [0usize; 6];
    println!("cell\ttriangles\tby own model\tin place\twith the ground or void\tin shapes hidden whole\tthose shapes\tseconds");
    for f in refs_tsvs.split(',') {
        let refs = read_refs(f)?;
        // loose things lie where someone can be
        let eyes: Vec<[f32; 3]> = refs
            .iter()
            .filter(|r| matches!(r.base_type.as_str(), "MISC" | "ALCH" | "AMMO" | "BOOK" | "FURN" | "CONT" | "DOOR"))
            .flat_map(|r| [30.0, 90.0].map(|z| [r.pos[0], r.pos[1], r.pos[2] + z]))
            .collect();
        let refs: Vec<&Ref> = refs.iter().filter(|r| previsibine::precombine::combinable(&r.facts).is_ok()).collect();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
        let t = std::time::Instant::now();
        let sides = |m: &scene::Mesh| -> Vec<bool> { m.parts.iter().flat_map(|p| p.tris.clone().map(|_| p.two_sided)).collect() };
        for (model, mesh) in &meshes {
            let Ok(m) = mesh else { continue };
            models.entry(model.clone()).or_insert_with(|| {
                let own = m.parts.iter().filter(|p| blocks(p)).flat_map(|p| {
                    p.tris.clone().map(|id| Blocker { tri: m.tris[id], two_sided: p.two_sided, id })
                });
                let tris: Vec<_> = m.tris.iter().copied().zip(sides(m)).collect();
                let h = hidden(&Bvh::new(own.collect(), Beyond::Open), &tris, &[], rays);
                let seen = vec![false; h.len()];
                (h, seen)
            });
        }
        let (mut blockers, mut tris, mut from) = (Vec::new(), Vec::new(), Vec::new());
        for r in &refs {
            let Ok(m) = &meshes[&r.model] else { continue };
            let (p, sides) = (r.placement(), sides(m));
            let rot = p.matrix();
            let world: Vec<scene::Tri> = m.tris.iter().map(|t| t.map(|v| p.apply(&rot, v))).collect();
            for part in m.parts.iter().filter(|p| blocks(p)) {
                blockers.extend(part.tris.clone().map(|i| Blocker { tri: world[i], two_sided: part.two_sided, id: tris.len() + i }));
            }
            from.push((&r.model, tris.len()));
            placements.push((r.model.clone(), m.tris.len()));
            tris.extend(world.into_iter().zip(sides));
        }
        let drawn = tris.len();
        let open = |blockers: &[Blocker]| blockers.iter().map(|b| Blocker { ..*b }).collect::<Vec<_>>();
        let plain = hidden(&Bvh::new(open(&blockers), Beyond::Open), &tris, &[], rays);
        let lists = read_cell_lists(f)?;
        if let (Some((gx, gy)), Some(land)) = (lists.grid, lists.land()) {
            // the cell's terrain, its edges carried on for another cell
            let at = |x: i32, y: i32| {
                let h = land.heights[(y.clamp(0, 32) * 33 + x.clamp(0, 32)) as usize];
                [(gx * 32 + x) as f32 * 128.0, (gy * 32 + y) as f32 * 128.0, h]
            };
            for (x, y) in (-32..64).flat_map(|y| (-32..64).map(move |x| (x, y))) {
                let q = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                    blockers.push(Blocker { tri, two_sided: false, id: tris.len() });
                    tris.push((tri, false));
                }
            }
        }
        let beyond = if lists.grid.is_some() { Beyond::Ground } else { Beyond::Void };
        let h = hidden(&Bvh::new(blockers, beyond), &tris, &eyes, rays);
        let (mut own, mut whole, mut shapes) = (0, 0, 0);
        for (model, at) in from {
            let Ok(m) = &meshes[model] else { continue };
            for p in m.parts.iter().filter(|p| !p.tris.is_empty() && h[at + p.tris.start..at + p.tris.end].iter().all(|&x| x)) {
                (whole, shapes) = (whole + p.tris.len(), shapes + 1);
            }
            let (alone, seen) = models.get_mut(model).unwrap();
            for (i, s) in seen.iter_mut().enumerate() {
                own += usize::from(alone[i]);
                *s |= !h[at + i] && !alone[i];
            }
        }
        let count = |h: &[bool]| h.iter().filter(|&&x| x).count();
        let counts = [drawn, own, count(&plain), count(&h[..drawn]), whole, shapes];
        sum.iter_mut().zip(counts).for_each(|(s, c)| *s += c);
        let share = |n: usize| format!("{n} {:.1}%", 100.0 * n as f32 / drawn.max(1) as f32);
        let [a, b, c, d] = [counts[1], counts[2], counts[3], counts[4]].map(share);
        println!("{f}\t{drawn}\t{a}\t{b}\t{c}\t{d}\t{shapes}\t{:.1}", t.elapsed().as_secs_f32());
    }
    let mut placed: HashMap<&scene::Model, usize> = HashMap::new();
    placements.iter().for_each(|(m, _)| *placed.entry(m).or_default() += 1);
    let never: Vec<(usize, usize, usize)> =
        placed.iter().map(|(m, &n)| (models[*m].1.iter().filter(|s| !**s).count(), models[*m].1.len(), n)).collect();
    let total = |least: usize| never.iter().filter(|v| v.2 >= least).fold([0; 4], |a, v| [a[0] + v.0, a[1] + v.1, a[2] + v.0 * v.2, a[3] + v.1 * v.2]);
    println!("all\t{sum:?}");
    for least in [1, 5, 20] {
        let [h, t, ph, pt] = total(least);
        println!("models placed {least} times or more: {h} of {t} stored triangles never seen, {ph} of {pt} as placed");
    }
    Ok(())
}

/// How many of the combined triangles of each exterior cell lie below its terrain, and how many in shapes wholly below.
/// What reaches out of the cell counts as above.
fn below_ground(refs_tsvs: &str, archives: &[String]) -> Result<(), String> {
    let src = Archives::open(archives)?;
    let mut sum = [0usize; 5];
    println!("cell\ttriangles\tbelow\tin shapes wholly below\tshapes\tshapes wholly below");
    for f in refs_tsvs.split(',') {
        let lists = read_cell_lists(f)?;
        let (Some((gx, gy)), Some(land)) = (lists.grid, lists.land()) else { continue };
        let under = |v: &[f32; 3]| {
            let c = [v[0] / 128.0 - (gx * 32) as f32, v[1] / 128.0 - (gy * 32) as f32];
            if c.iter().any(|c| !(0.0..32.0).contains(c)) {
                return false;
            }
            let [i, j] = c.map(|c| c as usize);
            let h = |a: usize, b: usize| land.heights[(j + b) * 33 + i + a];
            v[2] < h(0, 0).min(h(1, 0)).min(h(0, 1)).min(h(1, 1))
        };
        let refs = read_refs(f)?;
        let refs: Vec<&Ref> = refs.iter().filter(|r| previsibine::precombine::combinable(&r.facts).is_ok()).collect();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
        let mut n = [0usize; 5];
        for r in &refs {
            let Ok(m) = &meshes[&r.model] else { continue };
            let p = r.placement();
            let rot = p.matrix();
            for part in m.parts.iter().filter(|p| !p.tris.is_empty()) {
                let below = m.tris[part.tris.clone()].iter().filter(|t| t.iter().all(|&v| under(&p.apply(&rot, v)))).count();
                let whole = below == part.tris.len();
                let add = [part.tris.len(), below, if whole { below } else { 0 }, 1, usize::from(whole)];
                n.iter_mut().zip(add).for_each(|(n, a)| *n += a);
            }
        }
        sum.iter_mut().zip(n).for_each(|(s, n)| *s += n);
        let share = |k: usize| 100.0 * n[k] as f32 / n[0].max(1) as f32;
        println!("{f}\t{}\t{} {:.1}%\t{} {:.1}%\t{}\t{}", n[0], n[1], share(1), n[2], share(2), n[3], n[4]);
    }
    println!("all\t{sum:?}");
    Ok(())
}

/// How many of the combined triangles of each cell are seen from nowhere someone can get to: eyes start at loose things,
/// furniture and doors, or over the terrain, and wander through open space.
fn never_seen(refs_tsvs: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::sight::{Geometry, NONE, Ray, normal};
    use rayon::prelude::*;
    type V = [f32; 3];
    let num = |name: &str, d: usize| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (rounds, most) = (num("PVB_ROUNDS", 512), num("PVB_EYES", 50_000));
    let noise = |i: u64| {
        let mut x = i.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    };
    let part = move |i: u64| (noise(i) >> 40) as f32 / (1u64 << 24) as f32;
    let between = |a: V, b: V| -> (V, f32) {
        let d: V = std::array::from_fn(|k| b[k] - a[k]);
        let l = d.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        (d.map(|v| v / l), l)
    };
    let src = Archives::open(archives)?;
    let gpu = previsibine::gpu::Gpu::new()?;
    // per model: seen in some placement; and how often it is placed
    let mut models: HashMap<scene::Model, (Vec<bool>, usize)> = HashMap::new();
    let mut sum = [0usize; 5];
    println!("cell\teyes\ttriangles\tnever seen after 1/8, 1/4, 1/2 and all rounds\tin shapes never seen\tshapes\tshapes never seen\tseconds");
    for f in refs_tsvs.split(',') {
        let refs = read_refs(f)?;
        let lists = read_cell_lists(f)?;
        let mut eyes: Vec<V> = Vec::new();
        let mut g = Geometry::default();
        if let (Some((gx, gy)), Some(land)) = (lists.grid, lists.land()) {
            let at = |x: i32, y: i32| {
                let h = land.heights[(y.clamp(0, 32) * 33 + x.clamp(0, 32)) as usize];
                [(gx * 32 + x) as f32 * 128.0, (gy * 32 + y) as f32 * 128.0, h]
            };
            for (x, y) in (-32..64).flat_map(|y| (-32..64).map(move |x| (x, y))) {
                let q = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                g.opaque.tris.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
                eyes.push([q[0][0], q[0][1], q[0][2] + 120.0]);
            }
        } else {
            let loose = ["MISC", "ALCH", "AMMO", "BOOK", "FURN", "CONT", "DOOR", "NPC_"];
            eyes.extend(refs.iter().filter(|r| loose.contains(&r.base_type.as_str())).map(|r| [r.pos[0], r.pos[1], r.pos[2] + 60.0]));
        }
        let refs: Vec<&Ref> = refs.iter().filter(|r| previsibine::precombine::combinable(&r.facts).is_ok()).collect();
        let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
        let t = std::time::Instant::now();
        let (mut tris, mut shapes, mut from) = (Vec::new(), Vec::new(), Vec::new());
        for r in &refs {
            let Ok(m) = &meshes[&r.model] else { continue };
            let p = r.placement();
            let rot = p.matrix();
            from.push((&r.model, tris.len(), m.tris.len()));
            let world: Vec<scene::Tri> = m.tris.iter().map(|t| t.map(|v| p.apply(&rot, v))).collect();
            for part in m.parts.iter().filter(|p| !p.tris.is_empty()) {
                shapes.push(tris.len() + part.tris.start..tris.len() + part.tris.end);
                let it = &world[part.tris.clone()];
                if scene::opaque(part) {
                    let to = if part.two_sided { &mut g.sheets.tris } else { &mut g.opaque.tris };
                    to.extend(it);
                    if part.two_sided {
                        to.extend(it.iter().map(|t| [t[0], t[2], t[1]]));
                    }
                }
            }
            let mut two = vec![false; m.tris.len()];
            m.parts.iter().filter(|p| p.two_sided).for_each(|p| two[p.tris.clone()].fill(true));
            tris.extend(world.into_iter().zip(two));
        }
        for s in [&mut g.opaque, &mut g.sheets] {
            s.target = vec![NONE; s.tris.len()];
        }
        let scene = gpu.scene(&g);
        let mut step = 0;
        while !eyes.is_empty() && eyes.len() < most && step < 64 {
            step += 1;
            let ahead: Vec<Ray> = eyes
                .iter()
                .enumerate()
                .map(|(i, &e)| {
                    let n = (step << 40) + 4 * i as u64;
                    let (z, a) = (2.0 * part(n) - 1.0, part(n + 1) * std::f32::consts::TAU);
                    let r = (1.0 - z * z).sqrt();
                    Ray::new(e, [r * a.cos(), r * a.sin(), z], 4000.0)
                })
                .collect();
            let to: Vec<V> = ahead
                .iter()
                .zip(scene.cast(&ahead))
                .enumerate()
                .map(|(i, (r, h))| {
                    let far = (h.t - 10.0).max(0.0) * part((step << 40) + 4 * i as u64 + 2);
                    std::array::from_fn(|k| r.origin[k] + far * r.dir[k])
                })
                .collect();
            // a way back that is blocked means the way there went through the back of something
            let back: Vec<Ray> = to.iter().zip(&eyes).map(|(&a, &b)| { let (d, l) = between(a, b); Ray::new(a, d, l) }).collect();
            let ok = scene.cast(&back);
            eyes.extend(to.iter().zip(&ok).filter(|(_, h)| h.tri == NONE).map(|(e, _)| *e));
        }
        eyes.truncate(most);
        let mut seen = vec![eyes.is_empty(); tris.len()];
        let mut left: Vec<u32> = (0..tris.len() as u32).filter(|_| !eyes.is_empty()).collect();
        let mut course = Vec::new();
        for round in 0..rounds as u64 {
            let rays: Vec<(u32, Ray)> = left
                .par_iter()
                .filter_map(|&id| {
                    let (t, two) = &tris[id as usize];
                    let seed = (round << 40) + (u64::from(id) << 8);
                    let (mut u, mut v) = (part(seed), part(seed + 1));
                    if u + v > 1.0 {
                        (u, v) = (1.0 - u, 1.0 - v);
                    }
                    let p: V = std::array::from_fn(|k| t[0][k] + u * (t[1][k] - t[0][k]) + v * (t[2][k] - t[0][k]));
                    let n = normal(t);
                    // the nearest of a few eyes in front, of more in some rounds than in others
                    let tries = 1u64 << (2 * (round % 4));
                    let near = (0..tries).filter_map(|i| {
                        let e = eyes[(noise(seed + 2 + i) % eyes.len() as u64) as usize];
                        let (d, l) = between(e, p);
                        let facing = -(d[0] * n[0] + d[1] * n[1] + d[2] * n[2]);
                        (facing > 0.0 || *two && facing < 0.0).then_some((l, e, d))
                    });
                    let (l, e, d) = near.min_by(|a, b| a.0.total_cmp(&b.0))?;
                    Some((id, Ray::new(e, d, l - (l * 1e-4).max(0.05))))
                })
                .collect();
            let hits = scene.cast(&rays.iter().map(|r| r.1).collect::<Vec<_>>());
            rays.iter().zip(hits).filter(|(_, h)| h.tri == NONE).for_each(|((id, _), _)| seen[*id as usize] = true);
            left.retain(|&id| !seen[id as usize]);
            if [rounds / 8, rounds / 4, rounds / 2, rounds].contains(&(round as usize + 1)) {
                course.push(format!("{:.1}%", 100.0 * left.len() as f32 / tris.len().max(1) as f32));
            }
        }
        let whole: Vec<usize> = shapes.iter().filter(|r| !seen[(*r).clone()].contains(&true)).map(|r| r.len()).collect();
        for (model, at, n) in from {
            let m = models.entry(model.clone()).or_insert_with(|| (vec![false; n], 0));
            m.1 += 1;
            m.0.iter_mut().zip(&seen[at..at + n]).for_each(|(a, b)| *a |= b);
        }
        let n = [tris.len(), left.len(), whole.iter().sum(), shapes.len(), whole.len()];
        sum.iter_mut().zip(n).for_each(|(s, n)| *s += n);
        println!(
            "{f}\t{}\t{}\t{}\t{} {:.1}%\t{}\t{}\t{:.1}",
            eyes.len(), n[0], course.join(" "), n[2], 100.0 * n[2] as f32 / n[0].max(1) as f32, n[3], n[4], t.elapsed().as_secs_f32()
        );
    }
    println!("all\t{sum:?}");
    for least in [1, 2, 5, 20] {
        let n = models.values().filter(|m| m.1 >= least).fold([0; 4], |a, (s, n)| {
            let hid = s.iter().filter(|s| !**s).count();
            [a[0] + hid, a[1] + s.len(), a[2] + hid * n, a[3] + s.len() * n]
        });
        println!("models placed {least} times or more: {} of {} stored triangles never seen, {} of {} as placed", n[0], n[1], n[2], n[3]);
    }
    Ok(())
}

fn refboxes(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let refs = read_refs(refs_tsv)?;
    let src = Archives::open(archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let boxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let ids = tome.target_ids().map_err(|e| e.to_string())?;
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
    for (b, id) in boxes.iter().zip(ids.iter()) {
        let id = id.get();
        if id >> 24 == 0xFD {
            continue;
        }
        let Some(r) = refs.iter().find(|r| r.form_id & 0xFF_FFFF == id & 0xFF_FFFF) else {
            println!("{id:08x}: no ref");
            continue;
        };
        let Some(Ok(m)) = meshes.get(&r.model) else {
            println!("{id:08x}: {}: no mesh", r.model);
            continue;
        };
        let pl = r.placement();
        let mx = pl.matrix();
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for v in m.tris.iter().flatten() {
            let p = pl.apply(&mx, *v);
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let err = (0..3).map(|k| (lo[k] - b.min[k]).abs().max((hi[k] - b.max[k]).abs())).fold(0.0f32, f32::max);
        let oerr = r.obnd.map_or(f32::NAN, |o| {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for c in 0..8 {
                let v = std::array::from_fn(|k| if c >> k & 1 == 0 { o[k] } else { o[k + 3] });
                let p = pl.apply(&mx, v);
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            (0..3).map(|k| (lo[k] - b.min[k]).abs().max((hi[k] - b.max[k]).abs())).fold(0.0f32, f32::max)
        });
        println!("{id:08x}\t{}\t{err:.3}\t{oerr:.3}\t{}", r.base_type, r.model);
    }
    Ok(())
}

/// The cell header of a `bt probe cell-refs` TSV: the cell FormID, its XPRI FormIDs and XCRI mesh hashes.
struct CellLists {
    cell: u32,
    /// Plugin file name of the cell's form id.
    plugin: String,
    xpri: Vec<u32>,
    xcri: Vec<u32>,
    grid: Option<(i32, i32)>,
    /// LAND form id, height offset and deltas.
    land: Option<(u32, f32, Vec<i8>)>,
    /// The worldspace's default land height.
    default_land: Option<f32>,
    rooms: Vec<previsibine::keys::Marker>,
}

impl CellLists {
    fn land(&self) -> Option<previsibine::generate::Land> {
        self.land.as_ref().and_then(|(id, off, d)| previsibine::generate::Land::from_vhgt(*id, *off, d))
    }

    fn place<'a>(&self, rooms: &'a previsibine::keys::Rooms) -> previsibine::keys::Place<'a> {
        let lowest = |l: previsibine::generate::Land| l.heights.into_iter().fold(f32::INFINITY, f32::min);
        match self.grid {
            Some(grid) => previsibine::keys::Place::Exterior { grid, floor: self.land().map_or(self.default_land.unwrap_or(0.0), lowest) },
            None => previsibine::keys::Place::Interior(rooms),
        }
    }
}

fn read_cell_lists(path: &str) -> Result<CellLists, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut ids = FormIds::of(&text, path)?;
    let mut id = |s: &str| ids.id(s).map_err(|e| format!("{path}: {e}"));
    let hex = |s: &str| u32::from_str_radix(s.split(':').next().unwrap_or_default(), 16).map_err(|e| format!("{path}: {s}: {e}"));
    let mut lists = CellLists { cell: 0, plugin: String::new(), xpri: Vec::new(), xcri: Vec::new(), grid: None, land: None, default_land: None, rooms: Vec::new() };
    let mut no_landscape = false;
    for line in text.lines().filter(|l| l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "# cell" => {
                lists.cell = hex(f[1])?;
                lists.plugin = f[1].split_once(':').map_or("", |p| p.1).to_owned();
            }
            "# XPRI physics references" => lists.xpri = f[2].split(' ').filter(|s| !s.is_empty()).map(&mut id).collect::<Result<_, _>>()?,
            "# XCRI combined meshes" => lists.xcri = f[2].split(' ').filter(|s| !s.is_empty()).map(hex).collect::<Result<_, _>>()?,
            "# worldspace default land height" => lists.default_land = f.get(1).and_then(|v| v.parse().ok()),
            "# room" if f.len() > 8 => {
                let v3 = |s: &str| -> Result<[f32; 3], String> {
                    let v: Vec<f32> = s.split(' ').map(str::parse).collect::<Result<_, _>>().map_err(|e| format!("{path}: room: {e}"))?;
                    v.try_into().map_err(|_| format!("{path}: room: {s}"))
                };
                let scale = f[5].parse().map_err(|e| format!("{path}: room: {e}"))?;
                lists.rooms.push(previsibine::keys::Marker {
                    form_id: id(f[1])?,
                    portal: f[2] == "portal",
                    placement: scene::Placement { pos: v3(f[3])?, rot: v3(f[4])?, scale },
                    half_extents: v3(f[6])?,
                    master: f[7] == "master",
                    linked: f[8].split(' ').filter(|s| !s.is_empty()).map(&mut id).collect::<Result<_, _>>()?,
                });
            }
            "# worldspace flags" => no_landscape = f.get(1).is_some_and(|v| v.split(", ").any(|v| v.trim() == "NoLandscape")),
            "# grid" => lists.grid = f.get(1).and_then(|g| g.split_once(',')).and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))),
            "# land" if f.len() > 4 => {
                let offset = f[2].parse().map_err(|e| format!("{path}: land offset: {e}"))?;
                let deltas = f[4].split(' ').map(str::parse).collect::<Result<_, _>>().map_err(|e| format!("{path}: land: {e}"))?;
                lists.land = Some((id(f[1])?, offset, deltas));
            }
            _ => {}
        }
    }
    // dumps from before that line was printed also miss the terrain of cells whose last plugin has none
    if lists.grid.is_some() && !text.lines().any(|l| l.starts_with("# worldspace flags\t")) {
        return Err(format!("{path}: an old cell-refs dump, dump it again"));
    }
    if no_landscape {
        lists.land = None;
    }
    Ok(lists)
}

/// The cell of a `bt probe cell-refs` TSV, for the library.
fn read_cell(refs_tsv: &str) -> Result<(CellLists, Vec<previsibine::generate::Reference>), String> {
    use previsibine::generate::Reference;
    let lists = read_cell_lists(refs_tsv)?;
    let refs = read_refs(refs_tsv)?
        .into_iter()
        .map(|r| Reference {
            form_id: r.form_id,
            kind: base_kind(&r.base_type),
            placement: r.placement(),
            model: r.model,
            obnd: r.obnd,
            permanent: r.facts.permanent(),
            non_occluder: r.facts.non_occluder(),
            shuts: r.facts.shuts(),
        })
        .collect();
    Ok((lists, refs))
}

fn base_kind(base_type: &str) -> previsibine::generate::BaseKind {
    use previsibine::generate::BaseKind;
    match base_type {
        "STAT" => BaseKind::Static,
        "SCOL" => BaseKind::StaticCollection,
        "FURN" => BaseKind::Furniture,
        "DOOR" => BaseKind::Door,
        _ => BaseKind::Other,
    }
}

/// Every cell of the comma separated `bt probe cell-refs` TSVs built again as files of `plugin` in one library run,
/// written below `out`, but those whose path ends in `:read`, only read for a cluster's tome; prints what each cell's
/// record gets.
fn job(refs_tsvs: &str, plugin: &str, out: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::cdx::FormKey;
    use previsibine::job::{CellInput, Exterior, RefInput, run};
    use previsibine::options::{Options, Place};
    let mut cells = Vec::new();
    for entry in refs_tsvs.split(',') {
        let (tsv, build) = entry.strip_suffix(":read").map_or((entry, true), |tsv| (tsv, false));
        let lists = read_cell_lists(tsv)?;
        let text = std::fs::read_to_string(tsv).map_err(|e| format!("{tsv}: {e}"))?;
        let worldspace = text.lines().find_map(|l| l.strip_prefix("# worldspace\t")?.split('\t').next()?.split_once(':'));
        let exterior = match (lists.grid, worldspace) {
            (Some(grid), Some((id, plugin))) => Some(Exterior {
                worldspace: FormKey { id: u32::from_str_radix(id, 16).map_err(|e| format!("{tsv}: {id}: {e}"))?, plugin: plugin.to_owned() },
                worldspace_form_id: u32::from_str_radix(id, 16).map_err(|e| format!("{tsv}: {id}: {e}"))?,
                grid,
                land: lists.land(),
                default_land: lists.default_land.unwrap_or(0.0),
            }),
            (Some(_), None) => return Err(format!("{tsv}: an exterior cell without a # worldspace line")),
            _ => None,
        };
        let refs = read_refs(tsv)?
            .into_iter()
            .map(|r| RefInput {
                form_id: r.form_id,
                kind: base_kind(&r.base_type),
                placement: r.placement(),
                model: r.model,
                remap: r.remap,
                leaf: r.leaf,
                obnd: r.obnd,
                facts: r.facts,
            })
            .collect();
        cells.push(CellInput {
            form_id: lists.cell,
            plugin: lists.plugin.clone(),
            exterior,
            rooms: lists.rooms.clone(),
            refs,
            physics: lists.xpri.clone(),
            combined: lists.xcri.clone(),
            precombine: build,
            previs: build,
        });
    }
    let src = Archives::open(archives)?;
    let t = std::time::Instant::now();
    let place = |exterior| Place { tome: Kind::of(exterior).tome(), join: Kind::of(exterior).join() };
    let at_once = std::env::var("PVB_JOBS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let to = Folder { path: out.into(), files: Default::default(), bytes: Default::default() };
    let o = run(plugin, &cells, &src, &to, &Options { exterior: place(true), interior: place(false), at_once }, None).map_err(|e| e.to_string())?;
    let took = t.elapsed();
    for c in &o.cells {
        let meshes = c.combined.as_ref().map_or(0, Vec::len);
        let combined = c.combined.iter().flatten().map(|(_, r)| r.len()).sum::<usize>();
        let physics = c.physics.as_ref().map_or(0, Vec::len);
        println!("{:08x}\t{meshes} meshes of {combined} references, {} apart, {physics} culled one by one, in tome of {:?}", c.form_id, c.apart.len(), c.in_tome_of);
    }
    println!("{} files, {} bytes, {took:?}", to.files.into_inner(), to.bytes.into_inner());
    Ok(())
}

/// Writes a run's files below a folder and counts them.
struct Folder {
    path: std::path::PathBuf,
    files: std::sync::atomic::AtomicUsize,
    bytes: std::sync::atomic::AtomicUsize,
}

impl previsibine::asset::FileSink for Folder {
    fn write(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let p = self.path.join(path.replace('\\', "/"));
        std::fs::create_dir_all(p.parent().unwrap_or(&self.path))?;
        std::fs::write(&p, bytes)?;
        self.files.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.bytes.fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.path.join(path.replace('\\', "/")))
    }
}

/// The archive files named in `list` (one path per line) written below `out`; prints the paths not found.
fn extract(list: &str, out: &str, archives: &[String]) -> Result<(), String> {
    let src = Archives::open(archives)?;
    let paths: Vec<String> =
        std::fs::read_to_string(list).map_err(|e| format!("{list}: {e}"))?.lines().map(str::to_owned).collect();
    for (p, b) in paths.iter().zip(src.read_all(&paths)) {
        let Some(b) = b else {
            println!("{p}");
            continue;
        };
        let to = std::path::Path::new(out).join(p.replace('\\', "/"));
        std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&to, b).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

/// The precombine selection rules against what each cell's own XCRI combined, over comma separated refs TSVs.
fn select(refs_tsvs: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::precombine::{Models, Placed};
    let src = Archives::open(archives)?;
    let refs: Vec<Ref> = refs_tsvs.split(',').map(read_refs).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect();
    let placed: Vec<Placed> = refs.iter().map(Ref::placed).collect();
    let models = Models::load(&placed, &src);
    let mut table = [[0usize; 2]; 2];
    let mut scaled: HashMap<String, usize> = HashMap::new();
    let mut why: HashMap<(bool, String), usize> = HashMap::new();
    let mut by_model: HashMap<(bool, String), usize> = HashMap::new();
    for (r, verdict) in refs.iter().zip(previsibine::precombine::select(&placed, &models)) {
        let (model, vanilla) = (&r.model.path, r.precombined.is_some());
        let ours = verdict.is_ok();
        if vanilla && verdict.as_ref().is_err_and(|e| e.starts_with("scaled with collision")) {
            *scaled.entry(format!("meshes\\{model}")).or_default() += 1;
        }
        table[vanilla as usize][ours as usize] += 1;
        if ours != vanilla {
            *why.entry((vanilla, verdict.err().unwrap_or_else(|| "passes".into()))).or_default() += 1;
            *by_model.entry((vanilla, model.to_string())).or_default() += 1;
        }
    }
    println!("vanilla combined: ours yes {} no {}; vanilla apart: ours yes {} no {}", table[1][1], table[1][0], table[0][1], table[0][0]);
    for (title, side) in [("combined by vanilla, kept apart by us", true), ("kept apart by vanilla, combined by us", false)] {
        println!("{title}:");
        let mut w: Vec<_> = why.iter().filter(|((v, _), _)| *v == side).collect();
        w.sort_by(|a, b| b.1.cmp(a.1));
        for ((_, r), n) in w.iter().take(12) {
            println!("  {n}\t{r}");
        }
        let mut m: Vec<_> = by_model.iter().filter(|((v, _), _)| *v == side).collect();
        m.sort_by(|a, b| b.1.cmp(a.1));
        for ((_, r), n) in m.iter().take(15) {
            println!("    {n}\t{r}");
        }
    }
    // Havok classes named in the packfiles of the models vanilla combines scaled and we keep apart
    let names: Vec<String> = scaled.keys().cloned().collect();
    let mut classes: HashMap<Vec<String>, (usize, usize)> = HashMap::new();
    for (name, bytes) in names.iter().zip(src.read_all(&names)) {
        let Some(bytes) = bytes else { continue };
        let mut found: Vec<String> = Vec::new();
        for (i, w) in bytes.windows(4).enumerate() {
            if w == b"hknp" {
                let end = bytes[i..].iter().position(|c| !c.is_ascii_alphanumeric()).map_or(bytes.len(), |n| i + n);
                found.push(String::from_utf8_lossy(&bytes[i..end]).into_owned());
            }
        }
        found.sort();
        found.dedup();
        found.retain(|c| c.ends_with("Shape"));
        let e = classes.entry(found).or_default();
        e.0 += 1;
        e.1 += scaled[name];
    }
    let mut c: Vec<_> = classes.into_iter().collect();
    c.sort_by(|a, b| b.1.1.cmp(&a.1.1));
    println!("shape classes of scaled models with collision (models, refs):");
    for (k, (m, r)) in c {
        println!("  {m}\t{r}\t{}", k.join(" "));
    }
    Ok(())
}

/// Our keys for the references each cell's own XCRI combined against the keys it gives them, over comma separated refs
/// TSVs. `PVB_KEYS=1` prints the references that differ, 2 all of them.
fn keys(refs_tsvs: &str, archives: &[String]) -> Result<(), String> {
    use previsibine::precombine::{Models, Placed, select};
    let src = Archives::open(archives)?;
    let list = env("PVB_KEYS").is_some();
    // why a key may differ, by what kind of reference: same, only bits 30 and 31 differ, differ
    let mut table: std::collections::BTreeMap<String, [usize; 3]> = Default::default();
    for path in refs_tsvs.split(',') {
        let lists = read_cell_lists(path)?;
        let rooms = previsibine::keys::Rooms::new(lists.rooms.clone());
        let place = lists.place(&rooms);
        let refs: Vec<Ref> = read_refs(path)?.into_iter().filter(|r| r.precombined.is_some()).collect();
        let placed: Vec<Placed> = refs.iter().map(Ref::placed).collect();
        let models = Models::load(&placed, &src);
        for (r, s) in refs.iter().zip(select(&placed, &models)) {
            let (Ok(s), Some(theirs)) = (s, r.precombined) else { continue };
            let bound = s.bound();
            let ours = place.key(&bound, r.facts.base_flags & 0x10 != 0, r.facts.room);
            let how = if ours == theirs { 0 } else if (ours ^ theirs) & 0x3FFF_FFFF == 0 { 1 } else { 2 };
            let at = match (lists.grid, &lists.land) {
                (None, _) if theirs & 0x7FFF_FFFF == ours & 0x7FFF_FFFF && rooms.has(ours) => "in a room",
                (None, _) if rooms.has(theirs) || rooms.has(ours) => "in a room for one of us",
                (None, _) => "outside rooms",
                (_, Some(_)) => "with terrain",
                _ => "without terrain",
            };
            let kind = format!("{} {at}", r.base_type);
            table.entry(kind).or_default()[how] += 1;
            if list && (how != 0 || env("PVB_KEYS") == Some(2.0)) {
                println!("{path}\t{:08x}\t{theirs:08X}\t{ours:08X}\t{:?}\t{}\t{}", r.form_id, bound.centre, bound.radius, r.model);
            }
        }
    }
    for (kind, [same, bits, differ]) in table {
        println!("{kind}: same {same}, only the flag bits differ {bits}, differ {differ}");
    }
    Ok(())
}

/// `_oc.nif` files for the cell written below `out`, grouped as `xcri_tsv` says (a `# keys` line of hex keys in order,
/// then reference formid, tab, key), or for `own` by our own rules, with the list that makes in `<out>/<cell>.xcri.tsv`.
/// Prints the references a listed key loses: formid, key and why.
fn precombine(refs_tsvs: &str, xcri_tsvs: &str, cells: &str, out: &str, archives: &[String]) -> Result<(), String> {
    let (plugin, archives) = match archives {
        [flag, plugin, archives @ ..] if flag == "--shared" => (Some(plugin), archives),
        _ => (None, archives),
    };
    let src = Archives::open(archives)?;
    let mut shared = plugin.map(|p| previsibine::csg::Builder::new(p));
    let cells: Vec<&str> = cells.split(',').collect();
    let xcris: Vec<&str> = if xcri_tsvs == "own" { vec!["own"; cells.len()] } else { xcri_tsvs.split(',').collect() };
    let rows: Vec<[&str; 4]> = refs_tsvs.split(',').zip(xcris).zip(cells).map(|((refs, xcri), cell)| [refs, xcri, cell, out]).collect();
    precombine_cells(&rows, &src, shared.as_mut())?;
    let t = std::time::Instant::now();
    if let Some(f) = shared.map(|s| s.finish()).transpose().map_err(|e| e.to_string())?.flatten() {
        std::fs::write(std::path::Path::new(out).join(&f.path), &f.bytes).map_err(|e| format!("{}: {e}", f.path))?;
        eprintln!("{}: {} bytes, {:?}", f.path, f.bytes.len(), t.elapsed());
    }
    Ok(())
}

/// [`precombine`] of every line of `jobs` (refs <tab> xcri <tab> cell <tab> out folder) in one process, each model read
/// once.
fn precombine_batch(jobs: &str, archives: &[String]) -> Result<(), String> {
    let t = std::time::Instant::now();
    let text = std::fs::read_to_string(jobs).map_err(|e| format!("{jobs}: {e}"))?;
    let rows = text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| {
        <[&str; 4]>::try_from(l.split('\t').collect::<Vec<_>>()).map_err(|_| format!("{jobs}: {l}: want refs <tab> xcri <tab> cell <tab> out"))
    });
    let rows = rows.collect::<Result<Vec<_>, _>>()?;
    let src = Archives::open(archives)?;
    precombine_cells(&rows, &src, None)?;
    eprintln!("{} cells in {:?}", rows.len(), t.elapsed());
    Ok(())
}

/// A cell to combine.
struct Combine {
    /// All its references, or those its XCRI lists.
    refs: Vec<Ref>,
    ids: FormIds,
    lists: CellLists,
    cell: u32,
    /// The XCRI's keys in order, and each listed reference's; None to group the references ourselves.
    keys: Option<(Vec<u32>, Vec<u32>)>,
    missing: usize,
}

impl Combine {
    fn read([refs_tsv, xcri_tsv, cell, _]: &[&str; 4]) -> Result<Self, String> {
        let (mut refs, mut ids) = read_refs_with_ids(refs_tsv)?;
        let text = std::fs::read_to_string(refs_tsv).map_err(|e| format!("{refs_tsv}: {e}"))?;
        let cell = u32::from_str_radix(cell, 16).map_err(|e| format!("{cell}: {e}"))?;
        let lists = read_cell_lists(refs_tsv)?;
        let rooms = text.lines().any(|l| l.starts_with("# rooms\t"));
        let own = xcri_tsv == &"own";
        if lists.grid.is_none() && !rooms && (own || Kind::of(false).join().side > 0.0) {
            return Err(format!("{refs_tsv}: a cell-refs dump without room markers, dump it again"));
        }
        let (mut keys, mut missing) = (None, 0);
        if !own {
            let hex = |s: &str| u32::from_str_radix(s.split(':').next().unwrap_or_default(), 16).map_err(|e| format!("{s}: {e}"));
            let (mut order, mut of, mut listed) = (Vec::new(), Vec::new(), Vec::new());
            let by_id: HashMap<u32, &Ref> = refs.iter().map(|r| (r.form_id, r)).collect();
            for line in std::fs::read_to_string(xcri_tsv).map_err(|e| format!("{xcri_tsv}: {e}"))?.lines() {
                if let Some(k) = line.strip_prefix("# keys\t") {
                    order = k.split_whitespace().map(hex).collect::<Result<_, _>>()?;
                    continue;
                }
                let Some((r, k)) = line.split_once('\t') else { continue };
                let (r, k) = (ids.id(r)?, hex(k)?);
                match by_id.get(&r) {
                    Some(&r) => {
                        of.push(k);
                        listed.push(r.clone());
                    }
                    None => missing += 1,
                }
            }
            refs = listed;
            keys = Some((order, of));
        }
        Ok(Self { refs, ids, lists, cell, keys, missing })
    }

    /// Its meshes, and what there is to say.
    fn build(&self, placed: &[previsibine::precombine::Placed], models: &previsibine::precombine::Models, shared: Option<&mut dyn previsibine::csg::Shared>) -> (previsibine::precombine::Precombines, String) {
        use previsibine::precombine::{Selected, build, combine_with, select};
        let (cell, lists, join) = (self.cell, &self.lists, Kind::of(self.lists.grid.is_some()).join());
        let markers = previsibine::keys::Rooms::new(lists.rooms.clone());
        let Some((order, of)) = &self.keys else {
            let (built, apart) = combine_with(cell, &lists.plugin, &lists.place(&markers), placed, models, shared, &join);
            return (built, format!("{} references kept apart\n", apart.len()));
        };
        let mut keys: Vec<(u32, Vec<Selected>)> = order.iter().map(|&k| (k, Vec::new())).collect();
        let (mut unlisted, mut apart) = (0, 0);
        for ((k, p), selected) in of.iter().zip(placed).zip(select(placed, models)) {
            // a cell's XCRI can map a reference to a key its mesh list leaves out: no mesh of the cell takes it
            let Some(slot) = keys.iter_mut().find(|(kk, _)| kk == k) else {
                unlisted += 1;
                continue;
            };
            match selected {
                Ok(r) => slot.1.push(r),
                Err(why) => {
                    apart += 1;
                    println!("{:08x}\t{k:08X}\t{why}\t{}", p.form_id, p.model);
                }
            }
        }
        keys.retain(|(_, refs)| !refs.is_empty());
        let rooms = lists.grid.is_none().then_some(&markers);
        let said = format!("{apart} references kept apart, {} not in the refs, {unlisted} under keys the cell does not list\n", self.missing);
        (build(cell, &lists.plugin, &keys, shared, &join, rooms), said)
    }

    /// Writes `built` into folder `out`.
    fn write(&self, built: &previsibine::precombine::Precombines, out: &str) -> Result<String, String> {
        for f in built.meshes.iter().map(|m| &m.file).chain([&built.physics]) {
            let p = std::path::Path::new(out).join(f.path.replace('\\', "/"));
            std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&p, &f.bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        let keys: Vec<String> = built.meshes.iter().map(|m| format!("{:08X}", m.key)).collect();
        let mut text = format!("# keys\t{}\n", keys.join(" "));
        for m in &built.meshes {
            m.refs.iter().for_each(|&r| text += &format!("{}\t{:08X}\n", self.ids.name(r), m.key));
        }
        let p = std::path::Path::new(out).join(format!("{:08x}.xcri.tsv", self.cell));
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        let sum = |f: fn(&previsibine::precombine::CombinedMesh) -> usize| built.meshes.iter().map(f).sum::<usize>();
        let xpri = &self.lists.xpri;
        Ok(format!(
            "{} files, {} shapes, {} objects, {} collision nodes; {} of the cell's {} physics references are combined",
            built.meshes.len(),
            sum(|m| m.shapes),
            sum(|m| m.objects),
            sum(|m| m.collisions),
            xpri.len() - built.uncombined(xpri).len(),
            xpri.len(),
        ))
    }
}

/// Combines cells (refs, xcri, cell, out), one after another when their geometry goes into `shared`.
fn precombine_cells(rows: &[[&str; 4]], src: &Archives, mut shared: Option<&mut previsibine::csg::Builder>) -> Result<(), String> {
    use previsibine::precombine::{Models, Placed};
    let cells: Vec<Combine> = rows.par_iter().map(Combine::read).collect::<Result<_, _>>()?;
    let placed: Vec<Vec<Placed>> =
        cells.iter().map(|c| c.refs.iter().map(|r| Placed { listed: c.keys.is_some(), ..r.placed() }).collect()).collect();
    let models = Models::load_each(&placed.iter().map(Vec::as_slice).collect::<Vec<_>>(), src);
    let one = |i: usize, shared: Option<&mut dyn previsibine::csg::Shared>| -> Result<(), String> {
        let t = std::time::Instant::now();
        let (built, said) = cells[i].build(&placed[i], &models[i], shared);
        let took = t.elapsed();
        eprintln!("{said}{}; {took:?}", cells[i].write(&built, rows[i][3])?);
        Ok(())
    };
    match &mut shared {
        Some(s) => (0..rows.len()).try_for_each(|i| one(i, Some(&mut **s))),
        None => (0..rows.len()).into_par_iter().with_max_len(1).try_for_each(|i| one(i, None)),
    }
}

/// Our index rows for the combined meshes and tomes of cells as their own records list them, against those a `.cdx`
/// of `plugin` has for the cells; tomes only of cells whose record dates one. `plugin` is taken to have the one master.
fn cdx(refs_tsvs: &str, plugin: &str, path: &str) -> Result<(), String> {
    use previsibine::cdx::{Entry, FormKey, Location, parse, rows};
    let form = |s: &str| -> Result<FormKey, String> {
        let (id, plugin) = s.split_once(':').ok_or_else(|| format!("{s}: not a form key"))?;
        Ok(FormKey { id: u32::from_str_radix(id, 16).map_err(|e| format!("{s}: {e}"))?, plugin: plugin.to_owned() })
    };
    let local = |f: &FormKey| match () {
        () if f.plugin.eq_ignore_ascii_case("Fallout4.esm") => Some(f.id & 0xFF_FFFF),
        () if f.plugin.eq_ignore_ascii_case(plugin) => Some(1 << 24 | f.id & 0xFF_FFFF),
        () => None,
    };
    let mut entries = Vec::new();
    let mut at: HashMap<(i32, i32), FormKey> = HashMap::new();
    for tsv in refs_tsvs.split(',') {
        let text = std::fs::read_to_string(tsv).map_err(|e| format!("{tsv}: {e}"))?;
        let field = |k: &str| text.lines().take_while(|l| l.starts_with('#')).find_map(|l| l.strip_prefix(k)?.strip_prefix('\t'));
        let cell = form(field("# cell").ok_or_else(|| format!("{tsv}: no cell"))?)?;
        let lists = read_cell_lists(tsv)?;
        let location = match (lists.grid, field("# worldspace").and_then(|w| w.split('\t').next())) {
            (Some(grid), Some(w)) => {
                at.insert(grid, cell.clone());
                local(&form(w)?).map(|worldspace| Location::Exterior { worldspace, grid })
            }
            _ => Some(Location::Interior),
        };
        let previs = field("# VISI previs timestamp").is_some_and(|v| !v.is_empty());
        entries.push((previs, cell, location, lists.xcri));
    }
    let mut theirs: HashMap<u64, Vec<(u64, u64)>> = HashMap::new();
    for (k, v) in parse(&std::fs::read(path).map_err(|e| format!("{path}: {e}"))?).map_err(|e| format!("{path}: {e}"))? {
        theirs.entry(k & !0x7F).or_default().push((k, v));
    }
    let (mut same, mut differ, mut absent, mut unnamed, mut tomes) = (0, 0, 0, 0, 0);
    for (previs, key, location, combined) in entries {
        let (Some(cell), Some(location)) = (local(&key), location) else {
            unnamed += 1;
            continue;
        };
        let tome = match location {
            _ if !previs => None,
            Location::Interior => Some(key.clone()),
            Location::Exterior { grid, .. } => at.get(&previsibine::generate::cluster_centre(grid)).cloned(),
        };
        let e = Entry { cell, location, combined, tome };
        let mut ours = rows(&e);
        ours.sort_unstable();
        ours.dedup();
        let Some((at, _)) = ours.first() else { continue };
        let Some(them) = theirs.get(&(at & !0x7F)) else {
            absent += 1;
            continue;
        };
        let mut them = them.clone();
        // the file can have the row of a tome that the record has no date for
        if !previs && them.iter().any(|(k, _)| k & 0x7F == 7) {
            them.retain(|(k, _)| k & 0x7F != 7);
            ours.retain(|(k, _)| k & 0x7F != 8);
        }
        tomes += usize::from(e.tome.is_some());
        if ours == them {
            same += 1;
        } else {
            differ += 1;
            if env("PVB_KEYS").is_some() {
                let only = |a: &[(u64, u64)], b: &[(u64, u64)]| -> Vec<String> {
                    a.iter().filter(|r| !b.contains(r)).map(|(k, v)| format!("{k:016x}={v:016x}")).collect()
                };
                println!("{:06X}:{}\tours {:?}\ttheirs {:?}", key.id, key.plugin, only(&ours, &them), only(&them, &ours));
            }
        }
    }
    println!("cells with the same rows {same}, other rows {differ} ({tomes} of both have tomes), not in the file {absent}, not nameable {unnamed}");
    Ok(())
}

fn lib_cell<'a>(lists: &'a CellLists, refs: &'a [previsibine::generate::Reference]) -> previsibine::generate::Cell<'a> {
    previsibine::generate::Cell { form_id: lists.cell, plugin: &lists.plugin, grid: lists.grid, land: lists.land(), refs, physics: &lists.xpri, combined: &lists.xcri }
}

/// Every cell of the comma separated `bt probe cell-refs` TSVs.
fn read_cells(refs_tsv: &str) -> Result<Vec<(CellLists, Vec<previsibine::generate::Reference>)>, String> {
    refs_tsv.split(',').map(read_cell).collect()
}

/// The exterior cluster region from `PVB_CLUSTER=x,y` (its centre cell), if set.
fn env_region() -> Result<Option<([f32; 2], [f32; 2])>, String> {
    let Ok(v) = std::env::var("PVB_CLUSTER") else { return Ok(None) };
    cluster_region(&v).map(Some).map_err(|e| format!("PVB_CLUSTER={e}"))
}

/// The region of the exterior cluster centred on cell `x,y`.
fn cluster_region(v: &str) -> Result<([f32; 2], [f32; 2]), String> {
    let (x, y) = v.split_once(',').ok_or_else(|| format!("{v}: want x,y"))?;
    let p = |s: &str| s.trim().parse::<i32>().map_err(|e| format!("{v}: {e}"));
    Ok(previsibine::generate::cluster_region((p(x)?, p(y)?)))
}

/// Derived targets against a tome's: ids on one side only, and box errors.
fn targets_cmd(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    let src = Archives::open(archives)?;
    let cells = read_cells(refs_tsv)?;
    let t0 = std::time::Instant::now();
    let meshes = scene::load_meshes(cells.iter().flat_map(|(_, r)| r).map(|r| &r.model), &src, env_settings().max_cut);
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let maps = env_csg_maps()?;
    let ours = previsibine::generate::scene_targets(&lib, env_region()?, &src, &csgs(&maps)?, &meshes)
        .map_err(|e| e.to_string())?;
    let t1 = std::time::Instant::now();
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let theirs = uvd::TomeSpec::shell(&tome).map_err(|e| e.to_string())?.targets;
    let by_id: HashMap<u32, &uvd::Target> = ours.iter().map(|t| (t.id, t)).collect();
    let mut buckets = [0usize; 5];
    let mut sides = [0usize; 3];
    let mut missing = 0;
    for t in &theirs {
        let Some(o) = by_id.get(&t.id) else {
            missing += 1;
            continue;
        };
        let err = (0..3)
            .map(|k| (o.aabb.min[k] - t.aabb.min[k]).abs().max((o.aabb.max[k] - t.aabb.max[k]).abs()))
            .fold(0.0f32, f32::max);
        buckets[[0.01, 1.0, 4.0, 32.0, f32::INFINITY].iter().position(|&b| err < b).unwrap_or(4)] += 1;
        if err >= 0.01 {
            println!("inexact\t{:08x}\t{:?}\t{:?}\t{:?}\t{:?}", t.id, o.aabb.min, o.aabb.max, t.aabb.min, t.aabb.max);
        }
        if err >= 0.01 {
            let covers = (0..3).all(|k| o.aabb.min[k] <= t.aabb.min[k] + 0.01 && o.aabb.max[k] >= t.aabb.max[k] - 0.01);
            let within = (0..3).all(|k| o.aabb.min[k] >= t.aabb.min[k] - 0.01 && o.aabb.max[k] <= t.aabb.max[k] + 0.01);
            sides[if covers { 0 } else if within { 1 } else { 2 }] += 1;
        }
    }
    println!("inexact boxes: larger than the tome's {}, smaller {}, neither {}", sides[0], sides[1], sides[2]);
    let extra = ours.len() - (theirs.len() - missing);
    let theirs_ids: std::collections::HashSet<u32> = theirs.iter().map(|t| t.id).collect();
    for o in ours.iter().filter(|o| !theirs_ids.contains(&o.id)) {
        println!("extra\t{:08x}\t{:?}\t{:?}", o.id, o.aabb.min, o.aabb.max);
    }
    let n = by_id.len();
    let derived = uvd::TomeSpec::for_targets(ours.clone(), tome.tile_size()).aabb;
    let aabb = tome.aabb();
    println!(
        "{} targets derived in {:?}, tome has {}: {missing} missing, {extra} extra; box error <0.01 {}, <1 {}, <4 {}, <32 {}, more {}; tome box {}",
        n,
        t1 - t0,
        theirs.len(),
        buckets[0],
        buckets[1],
        buckets[2],
        buckets[3],
        buckets[4],
        if derived.min == aabb.min && derived.max == aabb.max { "equal".to_owned() } else { format!("{derived:?} vs {aabb:?}") }
    );
    Ok(())
}

/// Per tome target, the transforms its geometry may be drawn with: a combined shape's world transform in its
/// precombined mesh (`shape`), that moved to its bounding sphere's centre (`sphere`) and each of its objects' instances
/// (`instance`), or a physics reference's placement (`ref`); as index, id, kind, translation, rotation by rows, scale
/// and, for an instance, its object's vertex count, LOD levels and LOD triangle counts, tab separated.
fn xforms(refs_tsv: &str, tome_path: &str, archives: &[String]) -> Result<(), String> {
    use nifly::extra_data::BsPackedCombinedSharedGeomDataExtra;
    use nifly::prelude::*;
    let all = read_refs(refs_tsv)?;
    let (lists, _) = read_cell(refs_tsv)?;
    let src = Archives::open(archives)?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let by_id: HashMap<u32, usize> = ids.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let print = |ti: usize, id: u32, kind: &str, t: [f32; 3], rows: [[f32; 3]; 3], scale: f32, obj: &str| {
        let r: Vec<String> = rows.iter().flatten().map(|v| v.to_string()).collect();
        println!("{ti}\t{id:08x}\t{kind}\t{} {} {}\t{}\t{scale}\t{obj}", t[0], t[1], t[2], r.join(" "));
    };
    // as generate::targets reads them
    let names: Vec<String> =
        lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
    let mut n = 0u32;
    for bytes in src.read_all(&names).iter().filter_map(Option::as_deref) {
        let nif = NifFile::load(bytes, None).map_err(|e| e.to_string())?;
        let mut owner: HashMap<usize, (Transform, Option<[f32; 3]>)> = HashMap::new();
        for shape in nif.blocks_of::<NiShape>().views() {
            let mut xf = shape.transform();
            let mut parent = shape.parent();
            while let Some(p) = parent {
                xf = p.transform() * xf;
                parent = p.parent();
            }
            let centre = shape.cast::<nifly::geometry::BsTriShape>().map(|t| t.get().bounds().center);
            let centre = centre.map(|c| {
                let p = xf * c;
                [p.x, p.y, p.z]
            });
            for e in shape.extra_data().views() {
                if e.cast::<BsPackedCombinedSharedGeomDataExtra>().is_some() {
                    owner.insert(e.index(), (xf, centre));
                }
            }
        }
        for extra in nif.blocks_of::<BsPackedCombinedSharedGeomDataExtra>().views() {
            let id = previsibine::targets::combined_id(n);
            n += 1;
            let Some(&ti) = by_id.get(&id) else { continue };
            if let Some((xf, centre)) = owner.get(&extra.index()) {
                let (tr, rows) = (xf.translation, xf.rotation.rows.map(|v| [v.x, v.y, v.z]));
                print(ti, id, "shape", [tr.x, tr.y, tr.z], rows, xf.scale, "-");
                if let Some(c) = centre {
                    print(ti, id, "sphere", *c, rows, xf.scale, "-");
                }
            }
            for obj in extra.objects() {
                let [l0, l1, l2] = obj.lods.map(|l| l.count);
                let desc = format!("{} {} {l0} {l1} {l2}", obj.vertex_count, obj.lod_levels);
                for inst in &obj.instances {
                    let (tr, rot) = (inst.transform.translation, inst.transform.rotation.rows);
                    let rows = rot.map(|v| [v.x, v.y, v.z]);
                    print(ti, id, "instance", [tr.x, tr.y, tr.z], rows, inst.transform.scale, &desc);
                }
            }
        }
    }
    for &id in &lists.xpri {
        let (Some(&ti), Some(r)) = (by_id.get(&id), all.iter().find(|r| r.form_id == id)) else { continue };
        let pl = r.placement();
        print(ti, id, "ref", pl.pos, pl.matrix(), pl.scale, "-");
    }
    Ok(())
}

fn nifshapes(models: &[String], archives: &[String]) -> Result<(), String> {
    use nifly::prelude::*;
    let src = Archives::open(archives)?;
    for m in models {
        let b = src.read(&format!("meshes\\{m}")).ok_or_else(|| format!("{m}: not found"))?;
        let nif = NifFile::load(&b[..], None).map_err(|e| e.to_string())?;
        println!("{m}");
        for shape in nif.blocks_of::<NiShape>().views() {
            let verts = shape.vertices().unwrap_or_default();
            let (v, t) = (verts.len(), shape.triangles().map_or(0, |t| t.len()));
            let lo = verts.iter().fold([f32::INFINITY; 3], |a, p| [a[0].min(p.x), a[1].min(p.y), a[2].min(p.z)]);
            let hi = verts.iter().fold([f32::NEG_INFINITY; 3], |a, p| [a[0].max(p.x), a[1].max(p.y), a[2].max(p.z)]);
            let sh = shape.shader();
            let bs = sh.as_ref().and_then(|s| s.cast::<nifly::shaders::BsShaderProperty>());
            println!(
                "  {:?} v{v} t{t} bounds {lo:?}..{hi:?} (shape space) flags {:08x} {:08x} material {:?} alpha {}",
                shape.name().to_str_lossy(),
                bs.as_ref().map_or(0, |s| s.get().raw_flags_1()),
                bs.as_ref().map_or(0, |s| s.get().raw_flags_2()),
                sh.as_ref().map(|s| s.name().to_str_lossy().into_owned()),
                shape.alpha_property().is_some(),
            );
        }
        for d in scene::drawn_shapes(&nif) {
            let lo = d.vertices.iter().fold([f32::INFINITY; 3], |a, p| std::array::from_fn(|k| a[k].min(p[k])));
            let hi = d.vertices.iter().fold([f32::NEG_INFINITY; 3], |a, p| std::array::from_fn(|k| a[k].max(p[k])));
            println!("  drawn {:?} bounds {lo:?}..{hi:?} (model space)", d.shape.name().to_str_lossy());
        }
    }
    Ok(())
}

fn pobjects(models: &[String], archives: &[String]) -> Result<(), String> {
    use nifly::prelude::*;
    let src = Archives::open(archives)?;
    for m in models {
        let b = src.read(&format!("meshes\\{m}")).ok_or_else(|| format!("{m}: not found"))?;
        let nif = NifFile::load(&b[..], None).map_err(|e| e.to_string())?;
        println!("{m}");
        for shape in nif.blocks_of::<NiShape>().views() {
            let sh = shape.shader();
            println!(
                "  shape v{} material {:?}",
                shape.vertices().map_or(0, |v| v.len()),
                sh.as_ref().map(|s| s.name().to_str_lossy().into_owned())
            );
            let Some(extra) = shape.extra_data().find_map(|e| e.downcast::<nifly::extra_data::BsPackedCombinedSharedGeomDataExtra>()) else {
                continue;
            };
            for o in extra.objects() {
                let scales: Vec<String> = o.instances.iter().map(|i| format!("{:.3}", i.grayscale_to_palette_scale)).collect();
                let at: Vec<String> = o.instances.iter().map(|i| format!("{:.0},{:.0},{:.0},r{:.2}", i.bounds.center.x, i.bounds.center.y, i.bounds.center.z, i.bounds.radius)).collect();
                println!(
                    "    object v{} lods {} [{} {} {}] desc {:x} x{} palette {} at {}",
                    o.vertex_count, o.lod_levels, o.lods[0].count, o.lods[1].count, o.lods[2].count, o.vertex_desc,
                    o.instances.len(), scales.join(","), at.join(" ")
                );
            }
        }
    }
    Ok(())
}

fn pcounts(cell: &str, archives: &[String]) -> Result<(), String> {
    use nifly::prelude::*;
    let src = Archives::open(archives)?;
    let mut names: Vec<String> = src.0.iter().flat_map(|a| a.names().into_iter().map(|n| n.to_ascii_lowercase()))
        .filter(|n| is_cell_oc(n, cell)).collect();
    names.sort();
    let (mut ts, mut to, mut ti) = (0, 0, 0);
    for name in &names {
        let bytes = src.read(name).ok_or_else(|| format!("{name}: unreadable"))?;
        let nif = NifFile::load(&bytes[..], None).map_err(|e| format!("{name}: {e}"))?;
        let shapes = nif.blocks_of::<NiShape>().views().count();
        let (mut o, mut i) = (0, 0);
        for extra in nif.blocks_of::<nifly::extra_data::BsPackedCombinedSharedGeomDataExtra>().views() {
            let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
            for obj in extra.objects() {
                o += 1;
                i += obj.instances.len();
                for inst in &obj.instances {
                    let (c, r) = (inst.bounds.center, inst.bounds.radius);
                    for (k, v) in [c.x, c.y, c.z].into_iter().enumerate() {
                        lo[k] = lo[k].min(v - r);
                        hi[k] = hi[k].max(v + r);
                    }
                }
            }
            println!("EXTRA\t{name}\t{lo:?}\t{hi:?}");
        }
        println!("{name}\tshapes {shapes}\tobjects {o}\tinstances {i}");
        (ts, to, ti) = (ts + shapes, to + o, ti + i);
    }
    println!("total\tshapes {ts}\tobjects {to}\tinstances {ti}\tfiles {}", names.len());
    Ok(())
}

fn ray_hits(o: [f32; 3], d: [f32; 3], t: &scene::Tri, tmax: f32) -> bool {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2) = (sub(t[1], t[0]), sub(t[2], t[0]));
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-9 {
        return false;
    }
    let inv = 1.0 / det;
    let s = sub(o, t[0]);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let tt = dot(e2, q) * inv;
    tt > 1e-3 && tt < tmax
}

/// Distance from `p` to the triangle `t`.
fn point_tri_distance(p: [f32; 3], t: &scene::Tri) -> f32 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let at = |u: f32, v: f32| [a[0] + ab[0] * u + ac[0] * v, a[1] + ab[1] * u + ac[1] * v, a[2] + ab[2] * u + ac[2] * v];
    let closest = if d1 <= 0.0 && d2 <= 0.0 {
        a
    } else {
        let bp = sub(p, b);
        let (d3, d4) = (dot(ab, bp), dot(ac, bp));
        let cp = sub(p, c);
        let (d5, d6) = (dot(ab, cp), dot(ac, cp));
        let (vc, vb, va) = (d1 * d4 - d3 * d2, d5 * d2 - d1 * d6, d3 * d6 - d5 * d4);
        if d3 >= 0.0 && d4 <= d3 {
            b
        } else if d6 >= 0.0 && d5 <= d6 {
            c
        } else if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            at(d1 / (d1 - d3), 0.0)
        } else if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            at(0.0, d2 / (d2 - d6))
        } else if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
            let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
            [b[0] + (c[0] - b[0]) * w, b[1] + (c[1] - b[1]) * w, b[2] + (c[2] - b[2]) * w]
        } else {
            let den = 1.0 / (va + vb + vc);
            at(vb * den, vc * den)
        }
    };
    let e = sub(p, closest);
    dot(e, e).sqrt()
}

/// Points on the surface of the box `lo..hi`, on an `n` step lattice.
fn box_samples(lo: [f32; 3], hi: [f32; 3], n: usize) -> Vec<[f32; 3]> {
    let mut pts = Vec::new();
    for i in 0..=n {
        for j in 0..=n {
            for k in 0..=n {
                if [i, j, k].iter().any(|&c| c == 0 || c == n) {
                    let f = |a: usize, kk: usize| lo[kk] + (hi[kk] - lo[kk]) * a as f32 / n as f32;
                    pts.push([f(i, 0), f(j, 1), f(k, 2)]);
                }
            }
        }
    }
    pts
}

/// Why target `ti` is culled from `eye`: along a clear sight line to it, the first voxel our solid space fills and the
/// refs that fill it, or else the cells crossed and whether each lists the target.
fn why(refs_tsv: &str, base_path: &str, eye: &str, ti: usize, archives: &[String]) -> Result<(), String> {
    let eye: Vec<f32> = eye.split(',').map(|x| x.parse().map_err(|e| format!("{x}: {e}"))).collect::<Result<_, _>>()?;
    let eye = [eye[0], eye[1], eye[2]];
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?);
    }
    let src = Archives::open(archives)?;
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let mesh = |r: &Ref| meshes[&r.model].as_ref().ok().map(|m| (r.placement(), m));
    let blockers: Vec<&Ref> = refs
        .iter()
        .filter(|r| r.occludes())
        .collect();
    let all_tris = scene::world_tris(&blockers.iter().filter_map(|r| mesh(r)).collect::<Vec<_>>(), scene::opaque);
    let occl: Vec<&Ref> = refs.iter().filter(|r| r.occludes()).collect();
    let placed: Vec<_> = occl.iter().filter_map(|r| mesh(r)).collect();
    let data = std::fs::read(base_path).map_err(|e| format!("{base_path}: {e}"))?;
    let base = uvd::TomeSpec::shell(&uvd::Tome::parse(&data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let targets: Vec<previsibine::cells::WBox> =
        base.targets.iter().map(|t| previsibine::cells::WBox { min: t.aabb.min, max: t.aabb.max }).collect();
    let s = env_settings();
    let region = previsibine::cells::WBox { min: base.aabb.min, max: base.aabb.max };
    let pv = previsibine::previs::Previs::build(&placed, &targets, region, &[], &[], None, &[], || None, None, &s);
    let g = &pv.grid;
    let t = targets.get(ti).ok_or_else(|| format!("no target {ti}"))?;
    let clear: Vec<[f32; 3]> = box_samples(t.min, t.max, 6)
        .into_iter()
        .filter(|p| {
            let d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
            !all_tris.iter().any(|t| ray_hits(eye, d, t, 0.995))
        })
        .collect();
    if clear.is_empty() {
        println!("target {ti}: no clear sight line from the eye; refs blocking the most sample lines:");
        let samples = box_samples(t.min, t.max, 6);
        let mut by: Vec<(usize, &Ref)> = blockers
            .iter()
            .filter_map(|r| {
                let tris = scene::world_tris(&[mesh(r)?], scene::opaque);
                let n = samples
                    .iter()
                    .filter(|p| {
                        let d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
                        tris.iter().any(|t| ray_hits(eye, d, t, 0.995))
                    })
                    .count();
                (n > 0).then_some((n, *r))
            })
            .collect();
        by.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (n, r) in by.iter().take(8) {
            println!("  {n:3}/{} {:08X} {} {:?}", samples.len(), r.form_id, r.model, r.pos);
        }
        return Ok(());
    }
    println!("target {ti} box {:?}..{:?}, {} clear sight lines", t.min, t.max, clear.len());
    let labels = pv.partition.labels(g.dims);
    for p in clear.into_iter().take(WHY_LINES) {
        println!("clear sight line to {p:?}");
        why_line(&pv, &labels, &occl, &mesh, eye, p, ti);
    }
    Ok(())
}

/// Clear sight lines `why` walks.
const WHY_LINES: usize = 12;

/// The cells a sight line from `eye` to `p` crosses, up to the first solid voxel and the refs that fill it.
fn why_line<'a>(
    pv: &previsibine::previs::Previs,
    labels: &[u32],
    occl: &[&'a Ref],
    mesh: &dyn Fn(&'a Ref) -> Option<(previsibine::scene::Placement, &'a previsibine::scene::Mesh)>,
    eye: [f32; 3],
    p: [f32; 3],
    ti: usize,
) {
    let g = &pv.grid;
    let d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let steps = (len / (g.size / 4.0)).ceil() as usize;
    let mut last = None;
    let mut prev_v = None;
    for i in 0..=steps {
        let f = i as f32 / steps as f32;
        let q = [eye[0] + d[0] * f, eye[1] + d[1] * f, eye[2] + d[2] * f];
        let v: [usize; 3] = std::array::from_fn(|k| ((q[k] - g.origin[k]) / g.size).floor().max(0.0) as usize);
        if (0..3).any(|k| v[k] >= g.dims[k]) {
            continue;
        }
        if g.get(v) {
            let (lo, hi) = g.voxel_box(v);
            let c: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
            println!("solid voxel {v:?} at {q:?} ({:.0}% along); filled by:", f * 100.0);
            for r in occl {
                let Some((pl, m)) = mesh(r) else { continue };
                let tris = scene::world_tris(&[(pl, m)], |p| env_settings().solid(p));
                if tris.iter().any(|t| previsibine::voxel::tri_box_overlap(c, [g.size / 2.0; 3], t)) {
                    let mut clear = f32::MAX;
                    let n = 400;
                    for j in 0..=n {
                        let ff = f + (j as f32 / n as f32 - 0.5) * 4.0 * g.size / len;
                        let q = [eye[0] + d[0] * ff, eye[1] + d[1] * ff, eye[2] + d[2] * ff];
                        for t in &tris {
                            clear = clear.min(point_tri_distance(q, t));
                        }
                    }
                    println!("  {:08X} {}, sight line clearance {clear:.2}", r.form_id, r.model);
                }
            }
            return;
        }
        let cell = labels[v[0] + g.dims[0] * (v[1] + g.dims[1] * v[2])] as usize;
        if last != Some(cell) {
            println!(
                "  cell {cell} at {:.0}%: lists target {}, voxel {v:?} from {prev_v:?}",
                f * 100.0,
                pv.lists[cell].contains(&(ti as u32))
            );
            last = Some(cell);
        }
        prev_v = Some(v);
    }
    println!("sight line clear of solid voxels");
}

fn env(k: &str) -> Option<f64> {
    std::env::var(k).ok().and_then(|v| v.parse().ok())
}

/// The `.csg` files named by `PVB_CSG` (comma separated), mapped.
fn env_csg_maps() -> Result<Vec<(String, memmap2::Mmap)>, String> {
    let Ok(v) = std::env::var("PVB_CSG") else { return Ok(Vec::new()) };
    v.split(',')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let f = std::fs::File::open(p).map_err(|e| format!("{p}: {e}"))?;
            // read only; the game files are not written while this runs
            let map = unsafe { memmap2::Mmap::map(&f) }.map_err(|e| format!("{p}: {e}"))?;
            let stem = std::path::Path::new(p).file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
            Ok((stem, map))
        })
        .collect()
}

fn csgs(maps: &[(String, memmap2::Mmap)]) -> Result<Vec<previsibine::csg::Csg<'_>>, String> {
    maps.iter().map(|(stem, m)| previsibine::csg::Csg::parse(stem, m).map_err(|e| format!("{stem}: {e}"))).collect()
}

fn env_settings() -> previsibine::previs::Settings {
    Kind::of(env_region().ok().flatten().is_some()).tome()
}

/// The GPU, when the settings have tomes checked; with `PVB_GPU_TIMES` one that times its shaders, for [`batch`].
fn gpu(s: &previsibine::previs::Settings) -> Result<Option<previsibine::gpu::Gpu>, String> {
    let timed = std::env::var_os("PVB_GPU_TIMES").is_some();
    (s.eyes > 0).then(if timed { previsibine::gpu::Gpu::with_clock } else { previsibine::gpu::Gpu::new }).transpose()
}

/// Why each (pose, target) case of `cases` (TSV: x,y,z,heading then target index) is drawn by our tome, from rays at
/// in-frustum points of its box: `visible` if a ray reaches it past every static, `occluder` if a ray is blocked only by
/// statics our occluder set leaves out, `voxel` if a ray blocked by our occluders crosses no solid voxel, else
/// `structure` (the walk reached a listing cell through solid space). Prints the deciding references.
fn attribute(refs_tsv: &str, tome_path: &str, cases: &str, archives: &[String]) -> Result<(), String> {
    use rayon::prelude::*;
    use std::collections::BTreeSet;
    let refs: Vec<Ref> = read_refs(refs_tsv)?
        .into_iter()
        .filter(|r| r.occludes())
        .collect();
    let src = Archives::open(archives)?;
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let s = env_settings();
    let mut tris = Vec::new();
    let mut owner = Vec::new();
    let mut ours = vec![false; refs.len()];
    let mut placed = Vec::new();
    for (i, r) in refs.iter().enumerate() {
        let Some(Ok(m)) = meshes.get(&r.model) else { continue };
        let t = scene::world_tris(&[(r.placement(), m)], scene::opaque);
        owner.extend(std::iter::repeat_n(i, t.len()));
        tris.extend(t);
        if r.occludes() {
            ours[i] = s.occludes(&r.placement(), m);
            placed.push((r.placement(), m));
        }
    }
    let grid = trigrid::TriGrid::new(&tris, 64.0);
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let boxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let aabb = tome.aabb();
    let region = previsibine::cells::WBox { min: aabb.min, max: aabb.max };
    let targets: Vec<previsibine::cells::WBox> =
        boxes.iter().map(|b| previsibine::cells::WBox { min: b.min, max: b.max }).collect();
    let pv = previsibine::previs::Previs::build(&placed, &targets, region, &[], &[], None, &[], || None, None, &s);
    let g = &pv.grid;
    let solid_on = |eye: [f32; 3], dv: [f32; 3]| {
        let len = (dv[0] * dv[0] + dv[1] * dv[1] + dv[2] * dv[2]).sqrt();
        let steps = (len / (g.size / 4.0)).ceil() as usize;
        (0..=steps).any(|i| {
            let f = 0.995 * i as f32 / steps as f32;
            let v: [f32; 3] = std::array::from_fn(|k| (eye[k] + dv[k] * f - g.origin[k]) / g.size);
            v.iter().all(|&x| x >= 0.0) && {
                let v = v.map(|x| x as usize);
                (0..3).all(|k| v[k] < g.dims[k]) && g.get(v)
            }
        })
    };
    let text = std::fs::read_to_string(cases).map_err(|e| format!("{cases}: {e}"))?;
    let rows: Vec<(&str, usize)> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(p, t)| t.trim().parse().map(|t| (p, t)).map_err(|e| format!("{t}: {e}")))
        .collect::<Result<_, _>>()?;
    let out: Vec<String> = rows
        .par_iter()
        .map(|&(pose, ti)| {
            let v: Vec<f32> = pose.split(',').filter_map(|x| x.parse().ok()).collect();
            let (eye, h) = ([v[0], v[1], v[2]], v[3].to_radians());
            let (fw, rt) = ([h.sin(), h.cos()], [h.cos(), -h.sin()]);
            let tx = 40f32.to_radians().tan();
            let ty = tx * 9.0 / 16.0;
            let b = boxes[ti];
            let (mut occl, mut vox, mut visible) = (BTreeSet::new(), BTreeSet::new(), false);
            for p in box_samples(b.min, b.max, 6) {
                let dv = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
                let zf = dv[0] * fw[0] + dv[1] * fw[1];
                if zf <= 1.0 || ((dv[0] * rt[0] + dv[1] * rt[1]) / zf).abs() > tx || (dv[2] / zf).abs() > ty {
                    continue;
                }
                let mut blockers = BTreeSet::new();
                grid.any_on_segment(eye, dv, 0.995, |t| {
                    if ray_hits(eye, dv, &tris[t as usize], 0.995) {
                        blockers.insert(owner[t as usize]);
                    }
                    false
                });
                if blockers.is_empty() {
                    visible = true;
                    break;
                }
                if !blockers.iter().any(|&r| ours[r]) {
                    occl.extend(blockers);
                } else if !solid_on(eye, dv) {
                    vox.extend(blockers.into_iter().filter(|&r| ours[r]));
                }
            }
            let (class, set) = if visible {
                ("visible", BTreeSet::new())
            } else if !occl.is_empty() {
                ("occluder", occl)
            } else if !vox.is_empty() {
                ("voxel", vox)
            } else {
                ("structure", BTreeSet::new())
            };
            let ids: Vec<String> = set.iter().map(|&r| format!("{:08X}", refs[r].form_id)).collect();
            format!("{pose}\t{ti}\t{class}\t{}", ids.join(","))
        })
        .collect();
    for l in out {
        println!("{l}");
    }
    Ok(())
}

/// Per shape of the cell's combined meshes, in the order the game numbers them: the references whose geometry it
/// places, where found, and how many instances it has.
fn members(refs_tsv: &str, archives: &[String]) -> Result<(), String> {
    let all = read_refs(refs_tsv)?;
    let (lists, lib_refs) = read_cell(refs_tsv)?;
    let src = Archives::open(archives)?;
    let meshes = scene::load_meshes(all.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let names: Vec<String> =
        lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
    let nif_bytes = src.read_all(&names);
    let nifs: Vec<&[u8]> = nif_bytes.iter().filter_map(Option::as_deref).collect();
    let src_refs: Vec<usize> =
        (0..lib_refs.len()).filter(|&i| meshes.get(&lib_refs[i].model).is_some_and(|m| m.is_ok())).collect();
    let sources: Vec<previsibine::targets::Source> = src_refs
        .iter()
        .map(|&i| previsibine::targets::Source {
            placement: lib_refs[i].placement,
            mesh: meshes[&lib_refs[i].model].as_ref().expect("ok"),
        })
        .collect();
    let shapes = previsibine::targets::instances(&nifs, &sources, &csgs(&env_csg_maps()?)?, None).map_err(|e| e.to_string())?;
    println!("shape\tinstances\treferences");
    for (n, shape) in shapes.iter().enumerate() {
        let refs: std::collections::BTreeSet<u32> =
            shape.iter().filter_map(|i| i.part.map(|(s, _)| lib_refs[src_refs[s]].form_id)).collect();
        let refs: Vec<String> = refs.iter().map(|r| format!("{r:08x}")).collect();
        println!("{n}\t{}\t{}", shape.len(), refs.join(" "));
    }
    Ok(())
}

/// For each (pose, target) case of `cases` (TSV: x,y,z,heading then target index), the sample points of the target's
/// box that [`visible`] casts rays to: how many are in the frustum, how many are clear, and the references whose
/// triangles block the others with the number each blocks, `self` marking those merged into the target.
fn blockers(refs_tsv: &str, tome_path: &str, cases: &str, archives: &[String]) -> Result<(), String> {
    use rayon::prelude::*;
    use std::collections::BTreeMap;
    let all = read_refs(refs_tsv)?;
    let (lists, lib_refs) = read_cell(refs_tsv)?;
    let src = Archives::open(archives)?;
    let meshes = scene::load_meshes(all.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let names: Vec<String> =
        lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
    let nif_bytes = src.read_all(&names);
    let nifs: Vec<&[u8]> = nif_bytes.iter().filter_map(Option::as_deref).collect();
    let src_refs: Vec<usize> =
        (0..lib_refs.len()).filter(|&i| meshes.get(&lib_refs[i].model).is_some_and(|m| m.is_ok())).collect();
    let sources: Vec<previsibine::targets::Source> = src_refs
        .iter()
        .map(|&i| previsibine::targets::Source {
            placement: lib_refs[i].placement,
            mesh: meshes[&lib_refs[i].model].as_ref().expect("ok"),
        })
        .collect();
    let maps = env_csg_maps()?;
    let shapes = previsibine::targets::instances(&nifs, &sources, &csgs(&maps)?, None).map_err(|e| e.to_string())?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let boxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    // tome index -> refs drawn as part of it
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (ti, &id) in ids.iter().enumerate() {
        if id >> 24 == 0xFD {
            let n = (id & 0xFF_FFFF) as usize;
            let refs = shapes.get(n).into_iter().flatten().filter_map(|i| i.part.map(|(s, _)| src_refs[s]));
            members.insert(ti, refs.collect());
        } else if let Some(i) = all.iter().position(|r| r.form_id == id) {
            members.insert(ti, vec![i]);
        }
    }
    let occl: Vec<usize> = (0..all.len()).filter(|&i| all[i].occludes()).collect();
    let (mut tris, mut owner) = (Vec::new(), Vec::new());
    for &i in &occl {
        let Some(Ok(m)) = meshes.get(&all[i].model) else { continue };
        let t = scene::world_tris(&[(all[i].placement(), m)], scene::opaque);
        owner.extend(std::iter::repeat_n(i, t.len()));
        tris.extend(t);
    }
    let grid = trigrid::TriGrid::new(&tris, 64.0);
    let text = std::fs::read_to_string(cases).map_err(|e| format!("{cases}: {e}"))?;
    let rows: Vec<(&str, usize)> = text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(p, t)| t.trim().parse().map(|t| (p, t)).map_err(|e| format!("{t}: {e}")))
        .collect::<Result<_, _>>()?;
    let out: Vec<String> = rows
        .par_iter()
        .map(|&(pose, ti)| {
            let v: Vec<f32> = pose.split(',').filter_map(|x| x.parse().ok()).collect();
            let (eye, h) = ([v[0], v[1], v[2]], v[3].to_radians());
            let (fw, rt) = ([h.sin(), h.cos()], [h.cos(), -h.sin()]);
            let tx = 40f32.to_radians().tan();
            let ty = tx * 9.0 / 16.0;
            let b = boxes[ti];
            let (mut inside, mut clear) = (0, 0);
            let mut by: BTreeMap<usize, usize> = BTreeMap::new();
            for p in box_samples(b.min, b.max, 6) {
                let dv = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
                let zf = dv[0] * fw[0] + dv[1] * fw[1];
                if zf <= 1.0 || ((dv[0] * rt[0] + dv[1] * rt[1]) / zf).abs() > tx || (dv[2] / zf).abs() > ty {
                    continue;
                }
                inside += 1;
                let mut hit = std::collections::BTreeSet::new();
                grid.any_on_segment(eye, dv, 0.995, |t| {
                    if ray_hits(eye, dv, &tris[t as usize], 0.995) {
                        hit.insert(owner[t as usize]);
                    }
                    false
                });
                clear += hit.is_empty() as usize;
                for r in hit {
                    *by.entry(r).or_default() += 1;
                }
            }
            let own = members.get(&ti).cloned().unwrap_or_default();
            let mut list: Vec<(usize, usize)> = by.into_iter().collect();
            list.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
            let s: Vec<String> = list
                .iter()
                .map(|&(r, n)| {
                    let own = if own.contains(&r) { " self" } else { "" };
                    format!("{:08X}{own} {} x{n}", all[r].form_id, all[r].model)
                })
                .collect();
            format!("{pose}\t{ti}\tin frustum {inside}\tclear {clear}\t{}", s.join("; "))
        })
        .collect();
    for l in out {
        println!("{l}");
    }
    Ok(())
}

/// Targets with a sample point on their box seen from the eye: in the 80 degree 16:9 frustum and with no static
/// triangle in between ([`scene::world_tris`]). A superset of what can be visible, since the mesh lies inside its box.
fn visible(refs_tsv: &str, tome_path: &str, poses: &[String], archives: &[String]) -> Result<(), String> {
    use std::collections::BTreeMap;
    let mut refs = Vec::new();
    for f in refs_tsv.split(',') {
        refs.extend(read_refs(f)?);
    }
    refs.retain(Ref::occludes);
    let src = Archives::open(archives)?;
    let meshes = scene::load_meshes(refs.iter().map(|r| &r.model), &src, env_settings().max_cut);
    let placed: Vec<_> =
        refs.iter().filter_map(|r| meshes[&r.model].as_ref().ok().map(|m| (r.placement(), m))).collect();
    let tris = scene::world_tris(&placed, scene::opaque);
    let grid = trigrid::TriGrid::new(&tris, 64.0);
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let boxes = tome.target_boxes().map_err(|e| e.to_string())?;
    let n = 6;
    let mut out: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for pose in poses {
        let v: Vec<f32> = pose.split(',').map(|x| x.parse().map_err(|e| format!("{pose}: {e}"))).collect::<Result<_, _>>()?;
        let ([x, y, z], h) = ([v[0], v[1], v[2]], v[3].to_radians());
        let eye = [x, y, z];
        let (fw, rt) = ([h.sin(), h.cos(), 0.0], [h.cos(), -h.sin(), 0.0]);
        let tx = 40f32.to_radians().tan();
        let ty = tx * 9.0 / 16.0;
        use rayon::prelude::*;
        let seen: Vec<usize> = boxes.par_iter().enumerate().filter_map(|(ti, b)| {
            let pts = box_samples(b.min, b.max, n);
            let hit = pts.iter().any(|p| {
                let d = [p[0] - eye[0], p[1] - eye[1], p[2] - eye[2]];
                let zf = d[0] * fw[0] + d[1] * fw[1];
                if zf <= 1.0 {
                    return false;
                }
                let xr = d[0] * rt[0] + d[1] * rt[1];
                if (xr / zf).abs() > tx || (d[2] / zf).abs() > ty {
                    return false;
                }
                // stop just short of the box so the target's own surface does not block
                !grid.any_on_segment(eye, d, 0.995, |t| ray_hits(eye, d, &tris[t as usize], 0.995))
            });
            hit.then_some(ti)
        }).collect();
        out.insert(pose.clone(), seen);
    }
    for (pose, seen) in &out {
        println!("{pose}\t{}\t{seen:?}", seen.len());
    }
    Ok(())
}

/// A tome of `n` slabs across the longest axis of `base`'s box, each open to its neighbours and listing every
/// target, so that only the cell count differs from a single open cell.
/// Each portal is split into `pieces` strips, to vary the record count apart from the cell count.
fn slabs(base_path: &str, n: usize, pieces: usize, out: &str) -> Result<(), String> {
    let data = std::fs::read(base_path).map_err(|e| format!("{base_path}: {e}"))?;
    let mut spec =
        uvd::TomeSpec::from_tome(&uvd::Tome::parse(&data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let (lo, hi) = (spec.aabb.min, spec.aabb.max);
    let k = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap_or(0);
    // PVB_JITTER moves inner boundaries off even spacing by up to that many units
    let jitter: f32 = std::env::var("PVB_JITTER").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let at = |i: usize| {
        let even = lo[k] + (hi[k] - lo[k]) * i as f32 / n as f32;
        if i == 0 || i == n { even } else { even + jitter * (((i * 7) % 5) as f32 - 2.0) / 2.0 }
    };
    let all: Vec<u32> = (0..spec.targets.len() as u32).collect();
    spec.tiles[0].cells = (0..n)
        .map(|i| {
            let (mut min, mut max) = (lo, hi);
            min[k] = at(i);
            max[k] = at(i + 1);
            let mut faces = Vec::new();
            for a in 0..3 {
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                let rect = [(min[u], max[u]), (min[v], max[v])];
                for (side, plane) in [(0u8, min[a]), (1u8, max[a])] {
                    let neighbour = match (a == k, side) {
                        (true, 0) if i > 0 => Some(uvd::CellRef { tile: 0, cell: i as u16 - 1 }),
                        (true, 1) if i + 1 < n => Some(uvd::CellRef { tile: 0, cell: i as u16 + 1 }),
                        _ => None,
                    };
                    if neighbour.is_none() {
                        faces.push(uvd::FaceSpec { axis: a as u8, side, neighbour, plane, rect, gate: None });
                        continue;
                    }
                    let w = (rect[0].1 - rect[0].0) / pieces as f32;
                    for j in 0..pieces {
                        let mut r = rect;
                        r[0] = (rect[0].0 + w * j as f32, if j + 1 == pieces { rect[0].1 } else { rect[0].0 + w * (j + 1) as f32 });
                        faces.push(uvd::FaceSpec { axis: a as u8, side, neighbour, plane, rect: r, gate: None });
                    }
                }
            }
            uvd::CellSpec { min, max, faces, targets: all.clone() }
        })
        .collect();
    fn tree(a: usize, b: usize, k: u8, at: &dyn Fn(usize) -> f32) -> uvd::LocatorTree {
        if b - a == 1 {
            return uvd::KdTree::Leaf(Some(a as u32));
        }
        let m = (a + b) / 2;
        uvd::KdTree::Split { axis: k, pos: at(m), lo: Box::new(tree(a, m, k, at)), hi: Box::new(tree(m, b, k, at)) }
    }
    spec.tiles[0].locator = tree(0, n, k as u8, &at);
    let bytes = uvd::encode(&spec).map_err(|e| e.to_string())?;
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))?;
    println!("{n} slabs on axis {k}, {pieces} pieces per portal, {} bytes", bytes.len());
    Ok(())
}

fn reencode(input: &str, out: &str) -> Result<(), String> {
    let data = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let mut spec =
        uvd::TomeSpec::from_tome(&uvd::Tome::parse(&data).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if std::env::var_os("PVB_ALL_TARGETS").is_some() {
        let all: Vec<u32> = (0..spec.targets.len() as u32).collect();
        for c in spec.tiles.iter_mut().flat_map(|t| &mut t.cells) {
            c.targets.clone_from(&all);
        }
    }
    let bytes = uvd::encode(&spec).map_err(|e| e.to_string())?;
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))
}

/// `input` with other lists in its cells, all else kept: `same` (packed again), `full` (every target), `empty`, or
/// `x,y,z;..`, every target in the cells whose box is within 64 units of one of those points and none elsewhere. `one` is
/// a tome of its targets alone: one cell, no way out, listing them all.
fn relist(input: &str, how: &str, out: &str) -> Result<(), String> {
    let data = std::fs::read(input).map_err(|e| format!("{input}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let all: Vec<u32> = (0..tome.targets()).collect();
    let bytes = if how == "one" {
        let mut spec = uvd::TomeSpec::shell(&tome).map_err(|e| e.to_string())?;
        let (min, max) = (spec.aabb.min, spec.aabb.max);
        let faces = (0..6)
            .map(|i| {
                let (a, side) = (i / 2, (i % 2) as u8);
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                let plane = if side == 1 { max[a] } else { min[a] };
                uvd::FaceSpec { axis: a as u8, side, neighbour: None, plane, rect: [(min[u], max[u]), (min[v], max[v])], gate: None }
            })
            .collect();
        spec.tiles = vec![uvd::TileSpec { cells: vec![uvd::CellSpec { min, max, faces, targets: all }], locator: uvd::KdTree::Leaf(Some(0)), block_scale: 0.0 }];
        uvd::encode(&spec)
    } else {
        let mut lists = tome.cell_lists().map_err(|e| e.to_string())?;
        let point = |p: &str| -> Option<[f32; 3]> { p.split(',').map(|v| v.parse().ok()).collect::<Option<Vec<f32>>>()?.try_into().ok() };
        let near: Vec<[f32; 3]> = match how {
            "same" | "full" | "empty" => Vec::new(),
            _ => how.split(';').map(point).collect::<Option<_>>().ok_or_else(|| format!("{how}: want same, full, empty, one or x,y,z;.."))?,
        };
        let blocks = tome.blocks().map_err(|e| e.to_string())?;
        let mut n = 0;
        for (b, lists) in blocks.iter().zip(&mut lists) {
            for (i, l) in lists.iter_mut().enumerate().filter(|_| how != "same") {
                if how == "full" || near.iter().any(|&p| b.node_box(i).contains_point(p, 64.0)) {
                    l.clone_from(&all);
                    n += 1;
                } else {
                    l.clear();
                }
            }
        }
        println!("{n} cells with every target");
        tome.relist(&lists)
    }
    .map_err(|e| e.to_string())?;
    uvd::Tome::parse(&bytes).map_err(|e| format!("does not parse: {e}"))?;
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))
}

/// `tome_path` with the lists our rule gives its cells: every target with a triangle within the list margin of the cell.
/// A target of the tome we do not derive keeps the cells it had.
fn our_lists(refs_tsv: &str, tome_path: &str, out: &str, archives: &[String]) -> Result<(), String> {
    let s = env_settings();
    let src = Archives::open(archives)?;
    let cells = read_cells(refs_tsv)?;
    let meshes = scene::load_meshes(cells.iter().flat_map(|(_, r)| r).map(|r| &r.model), &src, s.max_cut);
    let lib: Vec<_> = cells.iter().map(|(l, r)| lib_cell(l, r)).collect();
    let maps = env_csg_maps()?;
    let data = std::fs::read(tome_path).map_err(|e| format!("{tome_path}: {e}"))?;
    let tome = uvd::Tome::parse(&data).map_err(|e| e.to_string())?;
    let blocks = tome.blocks().map_err(|e| e.to_string())?;
    let boxes: Vec<_> = blocks
        .iter()
        .flat_map(|b| (0..b.nodes.len()).map(|i| b.node_box(i)))
        .map(|b| previsibine::cells::WBox { min: b.min, max: b.max })
        .collect();
    let (ours, known) = previsibine::generate::listed(&meshes, &lib, &src, &csgs(&maps)?, &boxes, s.list_margin.max(s.voxel)).map_err(|e| e.to_string())?;
    let known: std::collections::HashSet<u32> = known.into_iter().collect();
    let ids: Vec<u32> = tome.target_ids().map_err(|e| e.to_string())?.iter().map(|i| i.get()).collect();
    let mut at: HashMap<u32, Vec<u32>> = HashMap::new();
    for (i, id) in ids.iter().enumerate() {
        at.entry(*id).or_default().push(i as u32);
    }
    let mut lists = tome.cell_lists().map_err(|e| e.to_string())?;
    let (mut was, mut both) = (0, 0);
    for (l, ours) in lists.iter_mut().flatten().zip(ours) {
        let mut new: Vec<u32> = ours.iter().filter_map(|id| at.get(id)).flatten().copied().collect();
        new.extend(l.iter().filter(|&&t| !known.contains(&ids[t as usize])));
        new.sort_unstable();
        new.dedup();
        was += l.len();
        both += l.iter().filter(|t| new.binary_search(t).is_ok()).count();
        *l = new;
    }
    let bytes = tome.relist(&lists).map_err(|e| e.to_string())?;
    println!(
        "{} cells, {was} entries before, {} after, {both} in both; {} of {} targets not derived",
        boxes.len(),
        lists.iter().flatten().map(Vec::len).sum::<usize>(),
        ids.iter().filter(|i| !known.contains(i)).count(),
        ids.len()
    );
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))
}

/// `base`'s sections with the slots in `from_b` taken from `b`, under `header_from`'s header words.
fn splice(header_from: &str, base: &str, b: &str, from_b: &str, out: &str) -> Result<(), String> {
    let read = |p: &str| std::fs::read(p).map_err(|e| format!("{p}: {e}"));
    let (h, a, bb) = (read(header_from)?, read(base)?, read(b)?);
    let ta = uvd::Tome::parse(&a).map_err(|e| e.to_string())?;
    let tb = uvd::Tome::parse(&bb).map_err(|e| e.to_string())?;
    let slots: Vec<u32> = from_b
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|e| format!("{s}: {e}")))
        .collect::<Result<_, _>>()?;
    let mut parts: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut at = uvd::HEADER_LEN;
    for slot in uvd::SECTION_ORDER {
        let (t, raw) = if slots.contains(&slot) { (&tb, &bb) } else { (&ta, &a) };
        let Some(sec) = t.sections().iter().find(|s| s.slot == slot) else { continue };
        let mut p = raw[sec.range.clone()].to_vec();
        if slot == 0xA8 {
            // face tree records hold absolute file offsets
            let k = u32::from_le_bytes(raw[0xAC..0xB0].try_into().unwrap()) as usize;
            let delta = at as i64 - sec.range.start as i64;
            for i in 0..k {
                for off in [4, 8, 16] {
                    let w = &mut p[20 * i + off..20 * i + off + 4];
                    let v = u32::from_le_bytes((&*w).try_into().unwrap());
                    if v != 0 {
                        w.copy_from_slice(&((i64::from(v) + delta) as u32).to_le_bytes());
                    }
                }
            }
        }
        if slot == 0xA0 {
            // the block table holds absolute file offsets, one word per item
            let delta = at as i64 - sec.range.start as i64;
            for i in 0..t.items() as usize {
                let w = &mut p[4 * i..4 * i + 4];
                let v = u32::from_le_bytes((&*w).try_into().unwrap());
                if v != 0 {
                    w.copy_from_slice(&((i64::from(v) + delta) as u32).to_le_bytes());
                }
            }
        }
        at += p.len();
        parts.push((slot, p));
    }
    let refs: Vec<(u32, &[u8])> = parts.iter().map(|(s, p)| (*s, p.as_slice())).collect();
    let bytes = uvd::assemble(&h, &refs);
    uvd::Tome::parse(&bytes).map_err(|e| format!("spliced tome does not parse: {e}"))?;
    std::fs::write(out, &bytes).map_err(|e| format!("{out}: {e}"))
}

const USAGE: &str = "usage: pvb-harness <command> ..., archives last (BA2 paths)
  build <refs.tsv[,...]> <base.uvd | derive> <out.uvd> <archive>...   a tome; PVB_* env overrides
  precombine-batch <jobs.tsv> <archive>...   precombine for many cells in one process, a line each: refs <tab> xcri or
         own <tab> cell <tab> out
  batch <jobs.tsv> <archive>...   derived tomes in one process, a line each: refs <tab> out [<tab> cluster x,y or -
      [<tab> more archives, comma separated]]
  job <refs.tsv[:read][,...]> <plugin> <out dir> <archive>...  precombines, tomes and index in one library run; :read
                                                    cells are only read, as those around an exterior cluster
  any command: exteriors (jobs with a cluster, else PVB_CLUSTER=x,y) take PVB_X for a setting, interiors PVB_INT_X
  build, batch: PVB_VOXELS=1 writes the voxels, what made each solid and its cell beside <out>, as .voxels, for why and trace
  build, batch: PVB_GLIMPSES=1 writes <out>.glimpses.tsv, what the first round of checks (build) and PVB_VERIFY eyes,
      or those at PVB_VERIFY_AT=<file of x,y,z lines> (and what they see drawn, as reached)
      (verify) saw hidden: kind, eye x y z, ray x y z, target; PVB_SAMPLING=1 writes <out>.sampling.tsv, the sample eyes
      in each open cell and the rays at each exit
  any command: PVB_PROFILE=<file.svg> samples CPU (flamegraph, busiest functions on stderr), PVB_HEAP=1 counts heap
  relist <in.uvd> same|full|empty|x,y,z;..|one <out.uvd>  a tome with other lists in its cells (every target near the
      points, none elsewhere), or of one cell with every target
  our-lists <refs.tsv> <in.uvd> <out.uvd> <archive>... a tome with the lists our rule gives its cells
  list-rule <refs.tsv> <tome.uvd> <archive>...       list rules against the tome's own lists, a line a margin (PVB_RULE_MARGINS) and rule
  targets <refs.tsv> <tome.uvd> <archive>...        derived targets against a tome's
  visible <refs.tsv> <tome.uvd> <poses> <archive>... ray oracle; poses x,y,z,heading[:heading...] joined by ;
  pixels <refs.tsv> <tome.uvd> <poses> <archive>...  ID buffer oracle, as visible; PVB_PIXEL_RES (1920x1080),
      PVB_PIXEL_COUNTS=1 (pixels per target), PVB_PIXEL_TEX (1024, widest alpha mip), PVB_PIXEL_FRONT (ccw, cw, none),
      PVB_PIXEL_ALPHA=opaque (alpha tested shapes drawn solid), PVB_PIXEL_THROUGH=0 (see-through target shapes never
      count), PVB_PIXEL_WHOLE=1 (targets keep their geometry past the cluster), PVB_PIXEL_DUMP (directory for PGM
      and raw ID images), PVB_PIXEL_UNMATCHED=1 (parts drawn as no target where a combined instance matched none; 2: also a
      collection none of whose parts matched, where such an instance is), PVB_PIXEL_MISSING=1 (such instances on stderr)
  keys <refs.tsv>[,...] <archive>...                 our precombine keys against each cell's own
  precombine <refs.tsv>[,...] <xcri.tsv>[,...]|own <cell formid hex>[,...] <out dir> [--shared <plugin>] <archive>...
      combined meshes of cells, by a list of keys or our own; --shared puts their geometry in the plugin's .csg
  below-ground <refs.tsv>[,...] <archive>...         combined triangles below the terrain of exterior cells
  never-seen <refs.tsv>[,...] <archive>...           combined triangles seen from nowhere someone can get to (ray tracing)
  buried <refs.tsv>[,...] <archive>...               combined triangles nobody can see, by model, placement and all cells
  cdx <refs.tsv>[,...] <plugin> <file.cdx>          our index rows for the cells' own lists against a file's
  select <refs.tsv>[,...] <archive>...               precombine selection rules against each cell's own combined refs
  xforms <refs.tsv> <tome.uvd> <archive>...         per target: the transform its geometry is drawn with
  clusters <refs.tsv> <tome.uvd> <x,y,z,heading> <archive>...  fragments of each 16 triangle cluster, unoccluded
  whose <refs.tsv> <tome.uvd> <points.tsv> <archive>...
      per line (key <tab> x y z;x y z...): the tome targets whose geometry every point lies on, as index:distance
  why <refs.tsv> <base.uvd> <eye> <target> <archive>...
  attribute <refs.tsv> <tome.uvd> <cases.tsv> <archive>...
      why each (x,y,z,heading <tab> target) case is drawn: visible, occluder (only statics we leave out block it),
      voxel (our occluders block it but no solid voxel does) or structure; with the deciding references
  blockers <refs.tsv> <tome.uvd> <cases.tsv> <archive>...
      per (x,y,z,heading <tab> target) case: visible's box samples in the frustum, clear, and the refs blocking the rest
  cells | boxes | refboxes <refs.tsv> <tome.uvd> <archive>...
  losses <refs.tsv> <tome.uvd[,...]> <poses> <archive>...
      rebuilds the first tome (settings as it was built with) and follows the pixel rays of its visible targets the
      emulated query leaves out, one line per ray and cell boundary it cannot cross; PVB_LOSSES_RAYS=<file> keeps the rays
  follow <refs.tsv> <tome.uvd> <rays> <archive>...
      takes those through another tome, rebuilt too, up to their ends or out of it: what stops each there
  trace <refs.tsv> <tome.uvd[,...]> <poses> <archive>...
      any tome, read as it is: pixel rays of the targets on screen that the emulated query leaves out (PVB_TRACE_IDS=<hex,...>
      for others), taken through its leaf cells and summed by where the lists, the records or the walk fail them, with the
      occluders each passes; PVB_TRACE_FIRST=1 sets the nearest occluder against the picture's nearest triangle
  why <refs.tsv> <tome.uvd> <voxels> <pose> <archive>...
      the targets trace takes (PVB_TRACE_IDS too), with the voxels a build of the tome wrote: per target, what first stops
      its rays (because), and of one ray the portals it misses, the solid voxels on it with the step of the build that made
      them so and the occluders about them, and how the cells there touch
  depth <refs.tsv> <tome.uvd[,...]> <poses> <archive>...
      per pose: view rays that end on a permanent occluder beyond the depth the emulated query wrote there, where the
      game hides what no tome lists (actors, loose objects, distant LOD)
  reach <refs.tsv> <tome.uvd[,...]> <poses> <archive>...
      per pose: walked cells no view ray gets as far as before a permanent occluder, and the targets only they draw;
      PVB_REACH_CELLS=1 lists them; PVB_REACH_LEAKS=1 the steps from a live cell into a dead one by the draws behind them,
      PVB_REACH_WALK=1 every walked cell;
      PVB_REACH_EYE=1 says how the eye stands: nearest occluder, floor and ceiling, and of
      256 rays those passing a back face first and those meeting nothing; with PVB_REACH_GRID=1 (rebuilds the first
      tome) also the voxels and cells around it and the sample eyes kept nearby
  footing <refs.tsv> <navmesh|-> <points> <archive>...
      per point (a line x,y,z): the walkable floor under it, what is between, and the room overhead and about a body; outdoors also
      what it stands on (land, solid), the footing about it and its height over the terrain
  linked <refs.tsv> <eyes.tsv> <x,y,z;...> <archive>...  which points someone could get to: the group of standing eyes
      (lines `eye x y z`) each has a clear straight way to, by its size; PVB_LINKED_NEAR (16), _REACH (192), _WIDTH (8)
  previs <tome.uvd> <pose>...                      emulated runtime previs query per pose
  walk <tome.uvd[,...]> <pose>...                  the cells that query walks: hops, distance, what each draws and what only
      it draws, and the cells leading to it; PVB_WALK_SVG=<dir> draws each pose as a map
  joined <base.uvd> <joined.uvd> <pose>...         why the second, joined from the cells of the first, draws more
  portals <tome.uvd[,...]>                         how the cells are linked: portal records per cell and by kind, and how far
      faces are split; PVB_PORTALS_AT=x,y,z lists the records of the cell there, PVB_PORTALS_TARGET=<id hex> the cells
      listing a target
  borders <tome.uvd,...>                           the portals between leaf cells of different tomes, as the game joins them
  anatomy <refs.tsv> <tome.uvd[,...]> <x,y,z;...> <step> <picture prefix or -> <archive>...  what the leaf cells are where
      those eyes see: size, shape, planes, openings; PVB_ANATOMY_CUTS (z200 y-512), PVB_ANATOMY_CLIP and PVB_ANATOMY_EYES (poses) for pictures
  labels <tome.uvd> <lo> <hi> <step> <out>         the cell at each point of a lattice (x,y,z corners), raw u32s
  detail <refs.tsv> <tome.uvd>                     per occluding reference, the area the tome's cells are cut along and not
  transit <refs.tsv> <tomes> <x,y,z> <radius> <archive>...  of the leaf cells there, the ways in and out the walk joins
      and no line passes between
  in-front <refs.tsv> <tomes> <other tomes> <pose>[;<pose>...] <archive>...  what covers each target of the first tome
      that the query draws and no pixel shows: whether it may occlude, else why not, and whether each set of tomes ends sight there
  pcmb <refs.tsv[,...]> <cell formid hex> <archive>...
  pcounts <cell formid hex> <archive>...            precombined shapes, objects, instances
  pobjects <model[;model...]> <archive>...          precombined shapes' objects and instances
  members <refs.tsv> <archive>...                   per shape of the cell's combined meshes: instances, references
  outlook <refs.tsv> <points> <archive>...          per line (name x y z): rays of 1024 that run PVB_FAR (4096) free
  nifshapes <model[;model...]> <archive>...         shapes, counts, bounds, shader flags, materials
  slabs <base.uvd> <cells> <out> [pieces] | reencode <in> <out> | splice <header> <base> <b> <slots> <out>";

#[global_allocator]
static HEAP: heap::Counting = heap::Counting;

fn main() -> ExitCode {
    term::watch();
    if std::env::var("PVB_HEAP").is_ok_and(|v| v == "1") {
        heap::count();
    }
    let profile = profile::start();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.as_slice() {
        [cmd, refs, tome, archives @ ..] if cmd == "boxes" && !archives.is_empty() => boxes(refs, tome, archives),
        [cmd, refs, tome, archives @ ..] if cmd == "cells" && !archives.is_empty() => cells(refs, tome, archives, 16.0),
        [cmd, refs, archives @ ..] if cmd == "below-ground" && !archives.is_empty() => below_ground(refs, archives),
        [cmd, refs, archives @ ..] if cmd == "never-seen" && !archives.is_empty() => never_seen(refs, archives),
        [cmd, refs, archives @ ..] if cmd == "buried" && !archives.is_empty() => buried_triangles(refs, archives),
        [cmd, refs, base, out, archives @ ..] if cmd == "build" && !archives.is_empty() => build(refs, base, out, archives),
        [cmd, jobs, archives @ ..] if cmd == "batch" && !archives.is_empty() => batch(jobs, archives),
        [cmd, cell, archives @ ..] if cmd == "pcounts" && !archives.is_empty() => pcounts(cell, archives),
        [cmd, models, archives @ ..] if cmd == "pobjects" && !archives.is_empty() => {
            pobjects(&models.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, models, archives @ ..] if cmd == "nifshapes" && !archives.is_empty() => {
            nifshapes(&models.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, archives @ ..] if cmd == "targets" && !archives.is_empty() => targets_cmd(refs, tome, archives),
        [cmd, refs, tome, archives @ ..] if cmd == "refboxes" && !archives.is_empty() => refboxes(refs, tome, archives),
        [cmd, refs, tome, poses, archives @ ..] if cmd == "visible" && !archives.is_empty() => {
            visible(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, poses, archives @ ..] if cmd == "pixels" && !archives.is_empty() => {
            pixels::pixels(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, poses, archives @ ..] if cmd == "losses" && !archives.is_empty() => {
            losses::losses(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, rays, archives @ ..] if cmd == "follow" && !archives.is_empty() => losses::follow(refs, tome, rays, archives),
        [cmd, refs, tome, poses, archives @ ..] if cmd == "trace" && !archives.is_empty() => {
            trace::run(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, poses, archives @ ..] if cmd == "depth" && !archives.is_empty() => {
            depth::depth(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, tome, poses, archives @ ..] if cmd == "reach" && !archives.is_empty() => {
            depth::reach(refs, tome, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, refs, eyes, points, archives @ ..] if cmd == "linked" && !archives.is_empty() => depth::linked(refs, eyes, points, archives),
        [cmd, refs, navmesh, points, archives @ ..] if cmd == "footing" && !archives.is_empty() => footing::run(refs, navmesh, points, archives),
        [cmd, tome, poses @ ..] if cmd == "previs" && !poses.is_empty() => previs::run(tome, poses),
        [cmd, refs, tome, eyes, rays, archives @ ..] if cmd == "farthest" && !archives.is_empty() => unseen::farthest(refs, tome, eyes, rays, archives),
        [cmd, refs, tome, vanilla, poses, clips, archives @ ..] if cmd == "unseen" && !archives.is_empty() => {
            unseen::run(refs, tome, vanilla, poses, clips, archives)
        }
        [cmd, refs, tomes, other, poses, archives @ ..] if cmd == "in-front" && !archives.is_empty() => {
            pixels::in_front::run(refs, tomes, other, &poses.split(';').map(str::to_owned).collect::<Vec<_>>(), archives)
        }
        [cmd, tome, poses @ ..] if cmd == "walk" && !poses.is_empty() => previs::graph::run(tome, poses),
        [cmd, refs, tomes, at, radius, archives @ ..] if cmd == "transit" && !archives.is_empty() => {
            transit::run(refs, tomes, at, radius, archives)
        }
        [cmd, tome, lo, hi, step, out] if cmd == "labels" => labels::run(tome, lo, hi, step, out),
        [cmd, refs, tome, archives @ ..] if cmd == "detail" && !archives.is_empty() => detail::run(refs, tome, archives),
        [cmd, refs, tomes, eyes, step, out, archives @ ..] if cmd == "anatomy" && !archives.is_empty() => {
            anatomy::run(refs, tomes, eyes, step, out, archives)
        }
        [cmd, base, joined, poses @ ..] if cmd == "joined" && !poses.is_empty() => previs::joined::run(base, joined, poses),
        [cmd, tome] if cmd == "portals" => previs::portals(tome),
        [cmd, tome] if cmd == "lists" => previs::lists(tome),
        [cmd, tomes] if cmd == "borders" => previs::borders(tomes),
        [cmd, refs, archives @ ..] if cmd == "members" && !archives.is_empty() => members(refs, archives),
        [cmd, refs, points, archives @ ..] if cmd == "inside" && !archives.is_empty() => depth::inside(refs, points, archives),
        [cmd, refs, points, archives @ ..] if cmd == "outlook" && !archives.is_empty() => depth::outlook(refs, points, archives),
        [cmd, refs, tome, archives @ ..] if cmd == "xforms" && !archives.is_empty() => xforms(refs, tome, archives),
        [cmd, refs, tome, pose, archives @ ..] if cmd == "clusters" && !archives.is_empty() => {
            pixels::clusters(refs, tome, pose, archives)
        }
        [cmd, refs, tome, points, archives @ ..] if cmd == "whose" && !archives.is_empty() => {
            pixels::whose(refs, tome, points, archives)
        }
        [cmd, base, n, out, rest @ ..] if cmd == "slabs" && rest.len() <= 1 => {
            match (n.parse(), rest.first().map_or(Ok(1), |p| p.parse())) {
                (Ok(n), Ok(p)) if n > 0 && p > 0 => slabs(base, n, p, out),
                _ => Err(format!("{n} {rest:?}: not a cell count and piece count")),
            }
        }
        [cmd, input, how, out] if cmd == "relist" => relist(input, how, out),
        [cmd, refs, tome, out, archives @ ..] if cmd == "our-lists" && !archives.is_empty() => our_lists(refs, tome, out, archives),
        [cmd, refs, tome, archives @ ..] if cmd == "list-rule" && !archives.is_empty() => retarget::rule(refs, tome, archives),
        [cmd, refs, tome, archives @ ..] if cmd == "list-pairs" && !archives.is_empty() => retarget::pairs(refs, tome, archives),
        [cmd, tome] if cmd == "list-coarse" => retarget::coarse(tome),
        [cmd, tome] if cmd == "list-above" => retarget::above(tome),
        [cmd, refs, tome, archives @ ..] if cmd == "list-vox" && !archives.is_empty() => retarget::vox(refs, tome, archives),
        [cmd, input, out] if cmd == "reencode" => reencode(input, out),
        [cmd, header, base, b, slots, out] if cmd == "splice" => splice(header, base, b, slots, out),
        [cmd, refs, tome, voxels, pose, archives @ ..] if cmd == "why" && !archives.is_empty() && pose.contains(',') => {
            why::run(refs, tome, voxels, pose, archives)
        }
        [cmd, refs, base, eye, target, archives @ ..] if cmd == "why" && !archives.is_empty() => match target.parse() {
            Ok(t) => why(refs, base, eye, t, archives),
            Err(e) => Err(format!("{target}: {e}")),
        },
        [cmd, refs, cell, archives @ ..] if cmd == "pcmb" && !archives.is_empty() => pcmb(refs, cell, archives),
        [cmd, list, out, archives @ ..] if cmd == "extract" && !archives.is_empty() => extract(list, out, archives),
        [cmd, refs, archives @ ..] if cmd == "select" && !archives.is_empty() => select(refs, archives),
        [cmd, refs, archives @ ..] if cmd == "keys" && !archives.is_empty() => keys(refs, archives),
        [cmd, refs, plugin, file] if cmd == "cdx" => cdx(refs, plugin, file),
        [cmd, refs, plugin, out, archives @ ..] if cmd == "job" && !archives.is_empty() => job(refs, plugin, out, archives),
        [cmd, refs, xcri, cell, out, archives @ ..] if cmd == "precombine" && !archives.is_empty() => {
            precombine(refs, xcri, cell, out, archives)
        }
        [cmd, jobs, archives @ ..] if cmd == "precombine-batch" && !archives.is_empty() => precombine_batch(jobs, archives),
        [cmd, refs, tome, cases, archives @ ..] if cmd == "blockers" && !archives.is_empty() => {
            blockers(refs, tome, cases, archives)
        }
        [cmd, refs, tome, cases, archives @ ..] if cmd == "attribute" && !archives.is_empty() => {
            attribute(refs, tome, cases, archives)
        }
        _ => Err(USAGE.into()),
    };
    profile.finish();
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
