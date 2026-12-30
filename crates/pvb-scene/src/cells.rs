// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Game cells from dumps of `bt probe cell-refs`.

use std::collections::HashMap;

use previsibine::scene;

/// The parts of a list with a space between each, without splitting at the spaces in a part: `starts` says whether what comes
/// before a space and what comes after it are different parts.
fn parts(list: &str, starts: impl Fn(&str, &str) -> bool) -> impl Iterator<Item = &str> {
    let mut rest = list.trim();
    std::iter::from_fn(move || {
        let end = rest.match_indices(' ').map(|(i, _)| i).find(|&i| starts(&rest[..i], &rest[i + 1..])).unwrap_or(rest.len());
        let part = &rest[..end];
        rest = rest[end..].trim_start();
        (!part.is_empty()).then_some(part)
    })
}

/// Plugin names, of which some have spaces: each ends in its extension.
fn plugins(list: &str) -> impl Iterator<Item = &str> {
    parts(list, |before, _| before.len() > 4 && matches!(before.to_ascii_lowercase().get(before.len() - 4..), Some(".esm" | ".esp" | ".esl")))
}

/// Form keys, `XXXXXX:Plugin.esm` each: a word without a colon belongs to the plugin before it.
fn keys(list: &str) -> impl Iterator<Item = &str> {
    parts(list, |before, after| !before.contains(':') || after.split(' ').next().is_some_and(|w| w.contains(':')))
}

/// Form ids as the plugin owning a dumped cell names them: `XXXXXX:Plugin.esm` gets the plugin's index in that plugin's
/// masters followed by itself, as tomes store them. Plugins outside that list get the indices after it.
pub struct FormIds(Vec<String>);

impl FormIds {
    /// From a `bt probe cell-refs` TSV's `# plugin` and `# masters` lines.
    pub fn of(text: &str, path: &str) -> Result<Self, String> {
        let (mut plugin, mut masters) = (None, None);
        for line in text.lines().take_while(|l| l.starts_with('#')) {
            match line.split_once('\t') {
                Some(("# plugin", v)) => plugin = Some(v.to_ascii_lowercase()),
                Some(("# masters", v)) => masters = Some(plugins(v).map(str::to_ascii_lowercase).collect::<Vec<_>>()),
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

    pub fn id(&mut self, s: &str) -> Result<u32, String> {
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
    pub fn name(&self, id: u32) -> String {
        format!("{:06X}:{}", id & 0xFF_FFFF, self.0[(id >> 24) as usize])
    }
}

#[derive(Clone)]
pub struct Ref {
    pub form_id: u32,
    /// Editor ID of its base, or its form key where that has none.
    pub base: String,
    pub base_type: String,
    pub model: scene::Model,
    /// The base model's colour remapping index.
    pub remap: Option<f32>,
    /// The base static's leaf amplitude and frequency.
    pub leaf: Option<[f32; 2]>,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: Option<[f32; 6]>,
    /// Key of the cell's combined mesh it is merged into.
    pub precombined: Option<u32>,
    pub facts: previsibine::precombine::RefFacts,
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
pub fn read_refs(path: &str) -> Result<Vec<Ref>, String> {
    Ok(read_refs_with_ids(path)?.0)
}

/// [`read_refs`] and the plugin indices their form ids have.
pub fn read_refs_with_ids(path: &str) -> Result<(Vec<Ref>, FormIds), String> {
    parse_refs(&read(path)?, path)
}

fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

/// `from=to=remap` each, semicolons between.
fn swap_of(list: &str) -> scene::Swap {
    let subs = list.split(';').filter_map(|x| {
        let mut p = x.split('=');
        let (a, b) = (p.next()?, p.next()?);
        let remap = p.next().and_then(|v| v.parse().ok());
        (!a.is_empty() && !b.is_empty()).then(|| scene::Substitution::new(a, b, remap))
    });
    subs.collect()
}

/// [`read_refs_with_ids`] of the text of a dump, `path` naming it in errors.
pub fn parse_refs(text: &str, path: &str) -> Result<(Vec<Ref>, FormIds), String> {
    let num = |s: &str| s.parse::<f32>().map_err(|e| format!("{path}: {s:?}: {e}"));
    let mut ids = FormIds::of(text, path)?;
    let swaps: HashMap<&str, scene::Swap> =
        text.lines().filter_map(|l| l.strip_prefix("# swap\t")?.split_once('\t')).map(|(id, subs)| (id, swap_of(subs))).collect();
    let mut collections: HashMap<&str, Vec<scene::Piece>> = HashMap::new();
    for line in text.lines().filter_map(|l| l.strip_prefix("# part\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        let &[id, model, swap, remap, at] = &f[..] else { return Err(format!("{path}: {line:?}")) };
        let at = at.split(';').filter(|p| !p.is_empty()).map(|p| {
            let v = p.split(' ').map(num).collect::<Result<Vec<f32>, _>>()?;
            let &[x, y, z, rx, ry, rz, scale] = &v[..] else { return Err(format!("{path}: placement {p:?}")) };
            Ok(scene::Placement { pos: [x, y, z], rot: [rx, ry, rz], scale })
        });
        let at = at.collect::<Result<Vec<_>, String>>()?;
        let swap = Some(swap_of(swap)).filter(|s| !s.is_empty());
        collections.entry(id).or_default().push(scene::Piece::new(model.into(), swap, remap.parse().ok(), &at));
    }
    let collections: HashMap<&str, std::sync::Arc<[scene::Piece]>> = collections.into_iter().map(|(id, p)| (id, p.into())).collect();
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
            base: if f[5].is_empty() { f[4] } else { f[5] }.to_owned(),
            base_type: f[6].to_owned(),
            model: scene::Model { path: f[7].into(), swap, parts: word("parts").and_then(|v| collections.get(v)).cloned().unwrap_or_default(), cutoff: word("alpha-cutoff").and_then(|v| v.parse().ok()) },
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

impl Ref {
    /// Whether it is a door that opens in place.
    pub fn opens(&self) -> bool {
        self.base_type == "DOOR" && !self.facts.load_door
    }

    pub fn for_library(&self) -> previsibine::generate::Reference {
        previsibine::generate::Reference {
            form_id: self.form_id,
            kind: base_kind(&self.base_type),
            placement: self.placement(),
            model: self.model.clone(),
            obnd: self.obnd,
            permanent: self.facts.permanent(),
            non_occluder: self.facts.non_occluder(),
            shuts: self.facts.shuts(),
        }
    }

    pub fn placement(&self) -> scene::Placement {
        scene::Placement { pos: self.pos, rot: self.rot, scale: self.scale }
    }

    pub fn placed(&self) -> previsibine::precombine::Placed<'_> {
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

    pub fn occludes(&self) -> bool {
        let m = self.model.path.to_ascii_lowercase();
        self.facts.permanent() && matches!(self.base_type.as_str(), "STAT" | "SCOL") && !m.starts_with("effects\\") && !m.starts_with("marker")
    }
}

/// The cell header of a `bt probe cell-refs` TSV: the cell FormID, its XPRI FormIDs and XCRI mesh hashes.
pub struct CellLists {
    pub cell: u32,
    /// Plugin file name of the cell's form id.
    pub plugin: String,
    pub xpri: Vec<u32>,
    pub xcri: Vec<u32>,
    pub grid: Option<(i32, i32)>,
    /// LAND form id, height offset and deltas.
    pub land: Option<(u32, f32, Vec<i8>)>,
    /// The worldspace's default land height.
    pub default_land: Option<f32>,
    pub rooms: Vec<previsibine::keys::Marker>,
    /// Of an exterior cluster's centre: the centres with previs of the clusters around it, by plugin file name and form id.
    pub around: Vec<(String, u32)>,
    /// `fAccurateOcclusionThreshold` with the player in the cell, where its regions raise it.
    pub threshold: Option<f32>,
}

impl CellLists {
    pub fn land(&self) -> Option<previsibine::generate::Land> {
        self.land.as_ref().and_then(|(id, off, d)| previsibine::generate::Land::from_vhgt(*id, *off, d))
    }

    pub fn place<'a>(&self, rooms: &'a previsibine::keys::Rooms) -> previsibine::keys::Place<'a> {
        let lowest = |l: previsibine::generate::Land| l.heights.into_iter().fold(f32::INFINITY, f32::min);
        match self.grid {
            Some(grid) => previsibine::keys::Place::Exterior { grid, floor: self.land().map_or(self.default_land.unwrap_or(0.0), lowest) },
            None => previsibine::keys::Place::Interior(rooms),
        }
    }
}

pub fn read_cell_lists(path: &str) -> Result<CellLists, String> {
    parse_lists(&read(path)?, path)
}

/// [`read_cell_lists`] of the text of a dump, `path` naming it in errors.
pub fn parse_lists(text: &str, path: &str) -> Result<CellLists, String> {
    let mut ids = FormIds::of(text, path)?;
    let mut id = |s: &str| ids.id(s).map_err(|e| format!("{path}: {e}"));
    let hex = |s: &str| u32::from_str_radix(s.split(':').next().unwrap_or_default(), 16).map_err(|e| format!("{path}: {s}: {e}"));
    let mut lists = CellLists { cell: 0, plugin: String::new(), xpri: Vec::new(), xcri: Vec::new(), grid: None, land: None, default_land: None, rooms: Vec::new(), around: Vec::new(), threshold: None };
    let mut no_landscape = false;
    for line in text.lines().filter(|l| l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "# cell" => {
                lists.cell = hex(f[1])?;
                lists.plugin = f[1].split_once(':').map_or("", |p| p.1).to_owned();
            }
            "# XPRI physics references" => lists.xpri = keys(f[2]).map(&mut id).collect::<Result<_, _>>()?,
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
                    linked: keys(f[8]).map(&mut id).collect::<Result<_, _>>()?,
                });
            }
            "# centres around" => {
                lists.around = keys(f[1]).map(|k| Ok((k.split_once(':').map_or("", |p| p.1).to_owned(), hex(k)?))).collect::<Result<_, String>>()?;
            }
            "# occlusion threshold" => lists.threshold = Some(f[1].parse().map_err(|e| format!("{path}: occlusion threshold: {e}"))?),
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
pub fn read_cell(refs_tsv: &str) -> Result<(CellLists, Vec<previsibine::generate::Reference>), String> {
    Ok((read_cell_lists(refs_tsv)?, read_refs(refs_tsv)?.iter().map(Ref::for_library).collect()))
}

pub fn base_kind(base_type: &str) -> previsibine::generate::BaseKind {
    use previsibine::generate::BaseKind;
    match base_type {
        "STAT" => BaseKind::Static,
        "SCOL" => BaseKind::StaticCollection,
        "FURN" => BaseKind::Furniture,
        "DOOR" => BaseKind::Door,
        _ => BaseKind::Other,
    }
}

pub fn lib_cell<'a>(lists: &'a CellLists, refs: &'a [previsibine::generate::Reference]) -> previsibine::generate::Cell<'a> {
    previsibine::generate::Cell { form_id: lists.cell, plugin: &lists.plugin, grid: lists.grid, land: lists.land(), refs, physics: &lists.xpri, combined: &lists.xcri }
}

/// Every cell of the comma separated `bt probe cell-refs` TSVs.
pub fn read_cells(refs_tsv: &str) -> Result<Vec<(CellLists, Vec<previsibine::generate::Reference>)>, String> {
    refs_tsv.split(',').map(read_cell).collect()
}

/// The region of the exterior cluster centred on cell `x,y`.
pub fn cluster_region(v: &str) -> Result<([f32; 2], [f32; 2]), String> {
    let (x, y) = v.split_once(',').ok_or_else(|| format!("{v}: want x,y"))?;
    let p = |s: &str| s.trim().parse::<i32>().map_err(|e| format!("{v}: {e}"));
    Ok(previsibine::generate::cluster_region((p(x)?, p(y)?)))
}

pub fn csgs(maps: &[(String, memmap2::Mmap)]) -> Result<Vec<previsibine::csg::Csg<'_>>, String> {
    maps.iter().map(|(stem, m)| previsibine::csg::Csg::parse(stem, m).map_err(|e| format!("{stem}: {e}"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collections_come_with_their_parts() {
        let dump = "# cell\t000D74:Fallout4.esm\n# plugin\tFallout4.esm\n# part\t0\ta b.nif\tx.bgsm=y.bgsm=0.5\t\t1 2 3 0 0 0.5 1;4 5 6 0 0 0 2\n\
            # part\t0\tc.nif\t\t0.25\t\n\
            000001:Fallout4.esm\t\t\t\t000002:Fallout4.esm\tAll\tSCOL\tall.nif\t0\t0\t0\t0\t0\t0\t1\tparts=0 0x00000000\n\
            000003:Fallout4.esm\t\t\t\t000004:Fallout4.esm\tOne\tSTAT\tone.nif\t0\t0\t0\t0\t0\t0\t1\t0x00000000\n";
        let (refs, _) = parse_refs(dump, "dump").unwrap();
        let parts = &refs[0].model.parts;
        assert_eq!((&*parts[0].path, parts[0].swap.as_ref().map(|s| s.len()), parts[0].remap()), ("a b.nif", Some(1), None));
        assert_eq!(parts[0].placements().map(|p| (p.pos, p.rot[2], p.scale)).collect::<Vec<_>>(), [([1.0, 2.0, 3.0], 0.5, 1.0), ([4.0, 5.0, 6.0], 0.0, 2.0)]);
        assert_eq!((&*parts[1].path, &parts[1].swap, parts[1].remap(), parts[1].placements().count()), ("c.nif", &None, Some(0.25), 0));
        assert!(refs[1].model.parts.is_empty());
    }

    #[test]
    fn plugin_names_with_spaces_stay_whole() {
        let dump = "# cell\t000D74:Fallout4.esm\n# plugin\tPatch.esp\n# masters\tFallout4.esm Unofficial Fallout 4 Patch.esp PPF.esm\n\
            # XPRI physics references\t3\t000001:Unofficial Fallout 4 Patch.esp 000002:PPF.esm 000003:Fallout4.esm\n\
            # room\t000004:Patch.esp\troom\t0 0 0\t0 0 0\t1\t1 1 1\t\t000005:Unofficial Fallout 4 Patch.esp 000006:Other Mod.esl\n\
            # centres around\t000D75:Fallout4.esm 00000A:Other Mod.esl\n# occlusion threshold\t2048\n";
        let lists = parse_lists(dump, "dump").unwrap();
        assert_eq!(lists.xpri, [0x0100_0001, 0x0200_0002, 3]);
        assert_eq!((lists.rooms[0].form_id, &lists.rooms[0].linked[..]), (0x0300_0004, &[0x0100_0005, 0x0400_0006][..]));
        assert_eq!(lists.around, [("Fallout4.esm".to_owned(), 0xD75), ("Other Mod.esl".to_owned(), 0xA)]);
        assert_eq!(lists.threshold, Some(2048.0));
        let ids = FormIds::of(dump, "dump").unwrap();
        assert_eq!(ids.name(0x0100_0001), "000001:unofficial fallout 4 patch.esp");
        assert_eq!(keys("").count() + plugins("").count(), 0);
        assert_eq!(keys("00001A 00001B 00001C:A.esm").count(), 3);
    }
}
