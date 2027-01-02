// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Precombined meshes: the drawn shapes of a cell's combined references packed into `_oc.nif` files, one per key, with
//! their geometry inline (`BSPackedCombinedGeomDataExtra`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::{Arc, OnceLock};

use nifly::NifFile;
use nifly::object3d::Transform;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::asset::{PassedOver, Trouble, Unloaded};
use crate::asset::{self, AssetSource};
use crate::compound::{Compound, Pose, Statics, UNITS};
use crate::csg;
use crate::havok;
use crate::keys::{Bound, Place, Rooms};
use crate::layout;
use crate::nifraw::{NONE, Nif, Reader, Writer, from_half, put_f32, put_u32};
use crate::scene::{self, Placement, drawn_shapes, material_key};
use crate::shader::{Look, Materials, PALETTE, TEXTURES, WET};

/// Vertex attributes a combined object may carry: position, uv, normal, tangent, colour.
const ATTRIBUTES: u64 = 0x03B;
const COLOURS: u64 = 0x20;
const FULL_PRECISION: u64 = 0x400;
const UVS: u64 = 0x2;
const NORMALS: u64 = 0x8;
/// Position, uv, normal and tangent.
const BARE: u64 = 0x0001_b000_0043_0205;
// the sun shadows of shapes without uvs, normals or tangents are missing in the game, whatever their values
const CASTER: u64 = 0x0001_b000_0022_0203;
const CASTER_UVS: u64 = 0x0001_b000_0033_0204;
const MAX_VERTICES: usize = 0xFFFF;

/// What a reference's record says about combining it.
#[derive(Debug, Default, Clone)]
pub struct RefFacts {
    /// The base is a STAT or SCOL.
    pub static_base: bool,
    pub ref_flags: u32,
    pub base_flags: u32,
    pub enable_parent: bool,
    pub attach: bool,
    pub emittance: bool,
    pub location_ref_type: bool,
    pub scripted: bool,
    /// A COBJ creates the base and the reference lies in a workbench's buildable area, so it can be scrapped.
    pub workshop: bool,
    /// A door that leads to another place.
    pub load_door: bool,
    /// Keyword of each linked reference, 0 for none.
    pub linked: Vec<u32>,
    /// The room its XMBR names.
    pub room: Option<u32>,
}

impl RefFacts {
    /// Whether the reference is drawn where it is placed for as long as its cell is loaded.
    pub fn permanent(&self) -> bool {
        self.ref_flags & (0x20 | 0x800) == 0
            && self.base_flags & 0x80_0000 == 0
            && !(self.enable_parent || self.attach || self.scripted || self.workshop)
    }

    /// Whether the base is marked as one to see through.
    pub fn non_occluder(&self) -> bool {
        self.base_flags & NON_OCCLUDER != 0
    }

    /// Whether a door hides what is behind it while closed: its base is not marked as one to see through, and it opens.
    pub fn shuts(&self) -> bool {
        self.ref_flags & 0x20 == 0 && !self.non_occluder() && !self.load_door
    }
}

/// The one linked reference keyword a combined reference may carry.
const LINKED_OK: u32 = 0x0019_5411;

const DELETED: &str = "deleted";

/// Whether a reference's record lets it be combined, else the first reason it does not.
pub fn combinable(f: &RefFacts) -> Result<(), &'static str> {
    let checks = [
        (!f.static_base, "base not a STAT or SCOL"),
        (f.ref_flags & 0x20 != 0, DELETED),
        (f.ref_flags & 0x400 != 0, "persistent"),
        (f.ref_flags & 0x800 != 0, "initially disabled"),
        (f.ref_flags & 0x40_0000 != 0, "reference flag 0x400000"),
        (f.base_flags & 0x80_0000 != 0, "marker base"),
        (f.base_flags & 0x40_0000 != 0, "base flag 0x400000"),
        (f.enable_parent, "enable parent"),
        (f.attach, "attach reference"),
        (f.emittance, "emittance"),
        (f.location_ref_type, "location reference type"),
        (f.scripted, "scripted"),
        (f.linked.iter().any(|&k| k != LINKED_OK), "linked reference"),
        (f.workshop, "workshop scrap"),
    ];
    checks.into_iter().find(|(fails, _)| *fails).map_or(Ok(()), |(_, why)| Err(why))
}

/// A reference that may be combined: where it places which model.
#[derive(Debug, Clone)]
pub struct Placed<'a> {
    pub form_id: u32,
    pub facts: RefFacts,
    pub placement: Placement,
    pub model: &'a scene::Model,
    /// The base model's colour remapping index.
    pub remap: Option<f32>,
    /// A static's leaf amplitude and frequency, 1 and 1 when its record has none. None for a static collection.
    pub leaf: Option<[f32; 2]>,
    /// The cell's record, kept as it is, has it as combined: the game shows it in a combined mesh or nowhere.
    pub listed: bool,
}

impl Placed<'_> {
    fn combinable(&self) -> Result<(), &'static str> {
        match combinable(&self.facts) {
            Err(why) if !self.listed || why == DELETED => Err(why),
            _ => Ok(()),
        }
    }
}

/// A reference everything of which can go into a combined mesh. Only [`select`] makes one: the game hides the
/// references a cell lists as combined, so whatever the mesh leaves out of one is gone.
pub struct Selected<'a> {
    placed: &'a Placed<'a>,
    model: &'a Model,
    drawn: Arc<[Piece<'a>]>,
    /// The model's physics systems at the reference's scale.
    systems: Vec<Cow<'a, [u8]>>,
    /// The same as the PS4 has them, when asked for.
    ps4: Vec<Vec<u8>>,
}

impl<'a> Selected<'a> {
    pub fn placed(&self) -> &'a Placed<'a> {
        self.placed
    }

    /// Around all of the model's shapes where they are placed, by the spheres its file gives them.
    pub fn bound(&self) -> Bound {
        let p = &self.placed.placement;
        let r = p.matrix().map(|row| row.map(f64::from));
        let scale = f64::from(p.scale);
        let placed = self.model.bounds.iter().map(|b| Bound {
            centre: std::array::from_fn(|k| f64::from(p.pos[k]) + scale * (0..3).map(|c| r[k][c] * b.centre[c]).sum::<f64>()),
            radius: scale * b.radius,
        });
        placed.fold(Bound { centre: p.pos.map(f64::from), radius: 0.0 }, Bound::merge)
    }
}

/// A shape references of a model draw.
struct Piece<'a> {
    shape: &'a Shape,
    look: Look,
    palette: f32,
    /// Where a collection has it, for one of a part's.
    at: Option<Placement>,
}

/// What references of `model` draw: its file's shapes or, for a collection merged from parts that still are the same or
/// one without a file, theirs.
fn pieces<'a>(model: &scene::Model, file: &'a Model, models: &'a Models, remap: Option<f32>, hidden: bool) -> Vec<Piece<'a>> {
    let piece = |shape: &'a Shape, swapped: Option<scene::Swapped>, own: Option<f32>, at| {
        let remap = remap.or_else(|| swapped.as_ref()?.remap).or(own);
        let colours = shape.desc >> 44 & COLOURS != 0;
        let (look, palette) = shape.look.combined(swapped.map(|s| s.path()).as_deref(), &models.materials, remap, model.cutoff, colours, hidden);
        Piece { shape, look, palette, at }
    };
    let whole: Vec<Piece> = file.shapes.iter().map(|s| piece(s, model.swapped(&s.look.shader_name), None, None)).collect();
    let mut parts = Vec::new();
    for p in &*model.parts {
        let Some(Ok(m)) = models.files.get(&*p.path).map(|m| &**m) else { return whole };
        if m.whole.is_err() && !file.assembled {
            return whole;
        }
        for at in p.placements() {
            parts.extend(m.shapes.iter().map(|s| piece(s, model.swapped_in(p, &s.look.shader_name), p.remap(), Some(at))));
        }
    }
    if file.assembled || !parts.is_empty() && alike(&whole, &parts) { parts } else { whole }
}

/// Whether two ways to draw a model look the same. A merged file has white vertex colours where only some of its parts
/// have any, and the palette scale of some baked into them.
fn alike(a: &[Piece], b: &[Piece]) -> bool {
    let drawing = |pieces: &[Piece]| {
        let mut looks: HashMap<(Look, u32), (scene::Drawing, [f64; 4])> = HashMap::new();
        for p in pieces {
            let spot = p.at.map_or(Spot::ORIGIN, |at| Spot::of(&at));
            let v = spot.placed(p.shape);
            let (drawing, colour) = looks.entry((p.look.coloured(true).drawn(), p.palette.to_bits())).or_default();
            drawing.add("", p.shape.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| v[usize::from(i)])));
            colour.iter_mut().zip(p.shape.colour()).for_each(|(to, c)| *to += c);
        }
        looks
    };
    let (a, b) = (drawing(a), drawing(b));
    a.len() == b.len()
        && a.iter().all(|(look, (a, tint))| {
            b.get(look).is_some_and(|(b, other)| a.like(b) && tint.iter().zip(other).all(|(x, y)| (x - y).abs() <= x.max(*y) / 255.0))
        })
}

/// Each reference ready to combine, else why it has to stay apart. `ps4` as in [`Join`].
pub fn select<'a>(refs: &'a [Placed<'a>], models: &'a Models, ps4: bool) -> Vec<Result<Selected<'a>, String>> {
    let hidden = |r: &Placed| (r.facts.ref_flags | r.facts.base_flags) & HIDDEN_FROM_LOCAL_MAP != 0;
    let drawn_as = |r: &'a Placed<'a>| (r.model, r.remap.map(f32::to_bits), hidden(r));
    let mut drawn: HashMap<_, Arc<[Piece]>> =
        refs.iter().filter(|r| r.combinable().is_ok()).map(|r| (drawn_as(r), Arc::from([]))).collect();
    drawn.par_iter_mut().for_each(|((model, remap, hidden), drawn)| {
        let Some(Ok(m)) = models.files.get(&*model.path).map(|m| &**m) else { return };
        *drawn = pieces(model, m, models, remap.map(f32::from_bits), *hidden).into();
    });
    refs.par_iter()
        .map(|placed| {
            placed.combinable()?;
            let model = (**models.files.get(&*placed.model.path).ok_or("model not loaded")?).as_ref().map_err(|e| format!("model: {}: {e}", placed.model.path))?;
            if let (Err(why), false) = (&model.whole, placed.listed) {
                return Err(format!("model: {why}"));
            }
            let systems = model.scaled_systems(placed.placement.scale)?;
            let ps4 = systems.iter().filter(|_| ps4).map(|s| layout::for_ps4(s)).collect::<Result<_, _>>().map_err(|why| format!("collision for the PS4 ({why})"))?;
            Ok(Selected { placed, model, drawn: drawn[&drawn_as(placed)].clone(), systems, ps4 })
        })
        .collect()
}

/// Base record flag of statics that hide nothing.
const NON_OCCLUDER: u32 = 0x10;

/// The combined meshes a cell's references go into, by key, each with its references by form id.
pub fn group<'a>(refs: Vec<Selected<'a>>, place: &Place) -> Vec<(u32, Vec<Selected<'a>>)> {
    let mut keys: BTreeMap<u32, Vec<Selected>> = BTreeMap::new();
    for r in refs {
        keys.entry(place.key(&r.bound(), r.placed.facts.non_occluder(), r.placed.facts.room)).or_default().push(r);
    }
    keys.values_mut().for_each(|refs| refs.sort_by_key(|r| r.placed.form_id));
    keys.into_iter().collect()
}

/// Record flag of references and bases the local map does not show.
const HIDDEN_FROM_LOCAL_MAP: u32 = 0x200;

/// Leaf amplitude and frequency of tree shapes in a static collection.
const COLLECTION_LEAF: [f32; 2] = [10.0, 4.0];

/// One drawn shape of a model, in the form a combined object stores it.
#[derive(Clone)]
struct Shape {
    to_model: Transform,
    /// Half precision.
    desc: u64,
    vertices: Vec<u8>,
    positions: Vec<[f32; 3]>,
    indices: Vec<u16>,
    lods: [u32; 3],
    look: Look,
    /// Below a `BSLeafAnimNode`.
    leaf: bool,
}

impl Shape {
    /// Merges equal vertices and puts triangles, then vertices, in the order a GPU draws fastest.
    fn optimize(&mut self) {
        self.renumber();
        let mut at = 0;
        for n in self.lods {
            let level = &mut self.indices[at..at + 3 * n as usize];
            let wide: Vec<u32> = level.iter().map(|&i| i.into()).collect();
            let sorted = meshopt::optimize_vertex_cache(&wide, self.positions.len());
            level.iter_mut().zip(sorted).for_each(|(i, s)| *i = s as u16);
            at += level.len();
        }
        self.renumber();
    }

    /// What shadow passes need of it: [`BARE`] vertices with all but position, normal and, with `uv`, that zero.
    fn bare(&self, uv: bool) -> Self {
        let at = (self.desc >> 8 & 0xF) as usize * 4;
        let stride = (self.desc & 0xF) as usize * 4;
        let normal = (self.desc >> 16 & 0xF) as usize * 4;
        let mut vertices = Vec::with_capacity(20 * self.positions.len());
        for v in self.vertices.chunks_exact(stride) {
            vertices.extend_from_slice(&v[..6]);
            vertices.extend_from_slice(&[0; 2]);
            vertices.extend_from_slice(if uv { &v[at..at + 4] } else { &[0; 4] });
            vertices.extend_from_slice(&v[normal..normal + 3]);
            vertices.extend_from_slice(&[0; 5]);
        }
        let mut out = self.with_vertices(BARE, vertices);
        out.optimize();
        out
    }

    /// `bare` with normals and tangents in the same bytes, those of the uvs too without `uv`, and without triangles that
    /// cover nothing or repeat one before them.
    fn slim(&self, uv: bool) -> Self {
        let at = (self.desc >> 8 & 0xF) as usize * 4;
        let stride = (self.desc & 0xF) as usize * 4;
        let normal = (self.desc >> 16 & 0xF) as usize * 4;
        let mut vertices = Vec::with_capacity(16 * self.positions.len());
        for v in self.vertices.chunks_exact(stride) {
            vertices.extend_from_slice(&v[..6]);
            vertices.extend_from_slice(&[0; 2]);
            if uv {
                vertices.extend_from_slice(&v[at..at + 4]);
            }
            vertices.extend_from_slice(&v[normal..normal + 3]);
            vertices.push(0);
        }
        let mut out = self.with_vertices(if uv { CASTER_UVS } else { CASTER }, vertices);
        out.renumber();
        let mut seen = HashSet::new();
        let (mut indices, mut lods, mut from) = (Vec::with_capacity(out.indices.len()), [0; 3], 0);
        for (n, kept) in out.lods.into_iter().zip(&mut lods) {
            for t in out.indices[from..from + 3 * n as usize].chunks_exact(3) {
                let first = (0..3).min_by_key(|&k| t[k]).unwrap();
                let turned: [u16; 3] = std::array::from_fn(|k| t[(first + k) % 3]);
                if !flat(turned.map(|i| out.positions[i as usize])) && seen.insert(turned) {
                    indices.extend_from_slice(t);
                    *kept += 1;
                }
            }
            from += 3 * n as usize;
        }
        if !indices.is_empty() {
            (out.indices, out.lods) = (indices, lods);
        }
        out.optimize();
        out
    }

    /// With white opaque vertex colours, or its own colours made opaque.
    fn coloured(&self) -> Self {
        let words = (self.desc & 0xF) as usize;
        if self.desc >> 44 & COLOURS != 0 {
            let at = (self.desc >> 24 & 0xF) as usize * 4 + 3;
            let mut vertices = self.vertices.clone();
            vertices.chunks_exact_mut(4 * words).for_each(|v| v[at] = 0xFF);
            return self.with_vertices(self.desc, vertices);
        }
        let vertices = self.vertices.chunks_exact(4 * words).flat_map(|v| v.iter().copied().chain([0xFF; 4])).collect();
        self.with_vertices((self.desc + 1) | (words as u64) << 24 | COLOURS << 44, vertices)
    }

    /// The sum of its corners' colours, white ones without any.
    fn colour(&self) -> [f64; 4] {
        if self.desc >> 44 & COLOURS == 0 {
            return [255.0 * self.indices.len() as f64; 4];
        }
        let (stride, at) = ((self.desc & 0xF) as usize * 4, (self.desc >> 24 & 0xF) as usize * 4);
        self.indices.iter().fold([0.0; 4], |sum, &i| std::array::from_fn(|k| sum[k] + f64::from(self.vertices[stride * usize::from(i) + at + k])))
    }

    /// Whether vertex alpha could show.
    fn vertex_alpha(&self) -> bool {
        let (stride, at) = ((self.desc & 0xF) as usize * 4, (self.desc >> 24 & 0xF) as usize * 4 + 3);
        self.desc >> 44 & COLOURS != 0 && self.vertices.chunks_exact(stride).any(|v| v[at] != 0xFF)
    }

    fn with_vertices(&self, desc: u64, vertices: Vec<u8>) -> Self {
        Self {
            to_model: self.to_model,
            desc,
            vertices,
            positions: self.positions.clone(),
            indices: self.indices.clone(),
            lods: self.lods,
            look: self.look.clone(),
            leaf: self.leaf,
        }
    }

    /// Numbers distinct vertices by first use and drops the others.
    fn renumber(&mut self) {
        let stride = (self.desc & 0xF) as usize * 4;
        let mut known: FxHashMap<&[u8], u16> = FxHashMap::with_capacity_and_hasher(self.positions.len(), Default::default());
        let mut to: Vec<Option<u16>> = vec![None; self.positions.len()];
        let (mut vertices, mut positions) = (Vec::new(), Vec::new());
        for i in &mut self.indices {
            let old = *i as usize;
            *i = *to[old].get_or_insert_with(|| {
                let vertex = &self.vertices[stride * old..stride * (old + 1)];
                *known.entry(vertex).or_insert_with(|| {
                    vertices.extend_from_slice(vertex);
                    positions.push(self.positions[old]);
                    (positions.len() - 1) as u16
                })
            });
        }
        (self.vertices, self.positions) = (vertices, positions);
    }
}

/// A source model's drawn shapes and the collision its references bring along.
#[derive(Clone)]
struct Model {
    /// Why its references stay apart, when they do.
    whole: Result<(), String>,
    /// Has no file: a collection made of its parts. `shapes` is empty, theirs are drawn.
    assembled: bool,
    shapes: Vec<Shape>,
    /// Bounding sphere of each shape in the model's space, editor markers included.
    bounds: Vec<Bound>,
    collision: Vec<Collision>,
    /// `bhkPhysicsSystem` blocks the collision refers to.
    systems: Vec<Vec<u8>>,
    /// Those a cell's collision can take in.
    statics: Vec<Option<Statics>>,
}

/// A model as its file has it, and with every shape optimized once a cell takes it so.
struct Source {
    file: Result<Model, Unloaded>,
    sorted: OnceLock<Arc<Result<Model, String>>>,
}

impl Source {
    fn new(bytes: Option<Vec<u8>>) -> (Self, usize) {
        let file = bytes.ok_or(Unloaded::Missing).and_then(|b| model(&b).map_err(Unloaded::Unreadable));
        // both forms
        let size = 2 * file.as_ref().map_or(0, Model::bytes);
        (Self { file, sorted: OnceLock::new() }, size)
    }

    /// It with all shapes but those in `kept` optimized.
    fn but(&self, kept: &BTreeSet<usize>) -> Arc<Result<Model, String>> {
        let make = || {
            let mut file = self.file.clone().map_err(|why| why.to_string());
            let shapes = file.iter_mut().flat_map(|m| m.shapes.iter_mut().enumerate());
            shapes.filter(|(i, _)| !kept.contains(i)).for_each(|(_, s)| s.optimize());
            Arc::new(file)
        };
        if kept.is_empty() { self.sorted.get_or_init(make).clone() } else { make() }
    }
}

impl Model {
    /// The collection of `parts`, or why one of them cannot be combined.
    fn assembled(parts: &[scene::Piece], files: &HashMap<&str, Arc<Source>>) -> Result<Self, String> {
        let mut out = Self {
            whole: Ok(()),
            assembled: true,
            shapes: Vec::new(),
            bounds: Vec::new(),
            collision: Vec::new(),
            systems: Vec::new(),
            statics: Vec::new(),
        };
        for p in parts {
            let part = files[&*p.path].file.as_ref().map_err(|why| format!("part {}: {why}", p.path))?;
            if let Err(why) = &part.whole {
                out.whole = Err(format!("part {}: {why}", p.path));
            }
            for at in p.placements() {
                let turn = at.matrix();
                out.bounds.extend(part.bounds.iter().map(|b| Bound {
                    centre: at.apply(&turn, b.centre.map(|v| v as f32)).map(f64::from),
                    radius: f64::from(at.scale) * b.radius,
                }));
                let before = out.systems.len();
                out.collision.extend(part.collision.iter().map(|c| {
                    let (rot, t) = placed_node(&at, c);
                    Collision { rot, t, s: at.scale * c.s, system: before + c.system, ..c.clone() }
                }));
                out.systems.extend(part.scaled_systems(at.scale)?.into_iter().map(Cow::into_owned));
            }
        }
        out.statics = out.systems.iter().map(|s| Statics::parse(s)).collect();
        Ok(out)
    }

    /// About how much memory it takes.
    fn bytes(&self) -> usize {
        let shape = |s: &Shape| size_of::<Shape>() + s.vertices.len() + size_of_val(&s.positions[..]) + size_of_val(&s.indices[..]);
        // what is read from a system takes about as much again
        self.shapes.iter().map(shape).sum::<usize>() + 2 * self.systems.iter().map(Vec::len).sum::<usize>()
    }

    /// The physics systems with a reference's scale baked in and nothing that moves. A node's own scale is already in its system.
    fn scaled_systems(&self, scale: f32) -> Result<Vec<Cow<'_, [u8]>>, String> {
        self.systems
            .iter()
            .map(|own| {
                let scaled = if (scale - 1.0).abs() < UNSCALED {
                    Cow::Borrowed(own.as_slice())
                } else {
                    havok::scale(own, scale).map(Cow::Owned).map_err(|why| format!("scaled with collision ({why})"))?
                };
                // one that cannot be read is copied as it is
                Ok(havok::still(&scaled).ok().flatten().map_or(scaled, Cow::Owned))
            })
            .collect()
    }
}

/// A node of a model with a `bhkNPCollisionObject`.
#[derive(Clone)]
struct Collision {
    name: String,
    /// Node to model root.
    rot: M3,
    t: [f32; 3],
    s: f32,
    flags: u16,
    system: usize,
    body: u32,
}

/// Source models by path, or why one cannot be combined, and the materials references draw them with.
pub struct Models {
    files: HashMap<String, Arc<Result<Model, String>>>,
    materials: Arc<Materials>,
    /// What is wrong with the model files that are passed over.
    lost: Arc<HashMap<String, Trouble>>,
}

/// How many models' files are in memory at once.
const FILES: usize = 512;

impl Models {
    /// The models of the references whose records let them be combined.
    pub fn load(refs: &[Placed], src: &dyn AssetSource) -> Self {
        Self::load_each(&[refs], src).remove(0)
    }

    /// [`Self::load`] for the references of each of `cells`, each file read once.
    pub fn load_each(cells: &[&[Placed]], src: &dyn AssetSource) -> Vec<Self> {
        let drawn: Vec<HashSet<&scene::Model>> =
            cells.par_iter().map(|refs| refs.iter().filter(|r| r.combinable().is_ok()).map(|r| r.model).collect()).collect();
        let all: Vec<&scene::Model> = drawn.iter().flatten().copied().collect::<HashSet<_>>().into_iter().collect();
        let mut names: Vec<&str> = all.iter().flat_map(|m| m.parts.iter().map(|p| &*p.path).chain([&*m.path])).collect();
        names.sort_unstable();
        names.dedup();
        let mut files: HashMap<&str, Arc<Source>> = HashMap::new();
        for names in names.chunks(FILES) {
            let paths: Vec<String> = names.iter().map(|m| format!("meshes\\{m}")).collect();
            files.extend(names.iter().copied().zip(asset::made(src, &paths, None, Source::new)));
        }
        let mut materials = HashSet::new();
        for m in &all {
            for (_, file, piece) in files_of(m, &files) {
                for name in file.shapes.iter().map(|s| &s.look.shader_name).filter(|n| !n.is_empty()) {
                    materials.insert(material_key(name));
                    materials.extend(swapped(m, piece, name).map(|to| to.key));
                }
            }
        }
        let materials = Arc::new(Materials::load(materials, src));
        // blended triangles show the order they are drawn in
        let blended: HashMap<&scene::Model, Vec<(&str, usize)>> = all
            .par_iter()
            .map(|&m| {
                let of = files_of(m, &files).flat_map(|(path, file, piece)| {
                    let blends = |s: &Shape| s.look.blends(swapped(m, piece, &s.look.shader_name).map(|to| to.path()).as_deref(), &materials);
                    file.shapes.iter().enumerate().filter(|(_, s)| blends(s)).map(|(i, _)| (path, i)).collect::<Vec<_>>()
                });
                (m, of.collect())
            })
            .collect();
        // per cell and model, the shapes left in order: what another cell blends is not in this one's way
        let kept: Vec<HashMap<&str, BTreeSet<usize>>> = drawn
            .iter()
            .map(|drawn| {
                let mut kept: HashMap<&str, BTreeSet<usize>> = HashMap::new();
                for m in drawn {
                    for path in m.parts.iter().map(|p| &*p.path).chain([&*m.path]) {
                        kept.entry(path).or_default();
                    }
                    for &(path, i) in &blended[m] {
                        kept.entry(path).or_default().insert(i);
                    }
                }
                kept
            })
            .collect();
        let mut forms: HashMap<&str, Vec<&BTreeSet<usize>>> = HashMap::new();
        for (&m, k) in kept.iter().flatten() {
            let of = forms.entry(m).or_default();
            if !of.contains(&k) {
                of.push(k);
            }
        }
        let lost: Arc<HashMap<String, Trouble>> = Arc::new(files.iter().filter_map(|(m, f)| Some(((*m).to_owned(), f.file.as_ref().err()?.trouble()))).collect());
        let missing = |m: &scene::Model| matches!(files[&*m.path].file, Err(Unloaded::Missing));
        let assembled: HashMap<&str, Arc<Result<Model, String>>> = all
            .par_iter()
            .filter(|m| !m.parts.is_empty() && missing(m))
            .map(|m| (&*m.path, Arc::new(Model::assembled(&m.parts, &files))))
            .collect();
        let made: HashMap<(&str, &BTreeSet<usize>), Arc<Result<Model, String>>> = files
            .into_par_iter()
            .flat_map_iter(|(m, file)| forms[m].iter().map(move |&kept| ((m, kept), file.but(kept))))
            .collect();
        kept.iter()
            .map(|kept| {
                let file = |m: &str, k: &BTreeSet<usize>| assembled.get(m).unwrap_or_else(|| &made[&(m, k)]).clone();
                Self { files: kept.iter().map(|(&m, k)| (m.to_owned(), file(m, k))).collect(), materials: materials.clone(), lost: lost.clone() }
            })
            .collect()
    }
}

impl Models {
    /// The models and materials that combining `refs` goes on without.
    pub fn passed_over(&self, refs: &[Placed]) -> Vec<PassedOver> {
        let drawn: HashSet<&scene::Model> = refs.iter().filter(|r| r.combinable().is_ok()).map(|r| r.model).collect();
        let mut out = Vec::new();
        let model = |path: &str| self.lost.get(path).map(|&why| PassedOver { path: format!("meshes\\{path}"), why });
        for m in drawn.into_iter().filter(|m| !m.path.is_empty()) {
            let file = self.files.get(&*m.path).and_then(|f| f.as_ref().as_ref().ok());
            // a collection without a file of its own is made of its parts
            if let Some(file) = file {
                for name in file.shapes.iter().map(|s| &s.look.shader_name).filter(|n| !n.is_empty()) {
                    let key = swapped(m, None, name).map_or_else(|| material_key(name), |to| to.key);
                    out.extend(self.materials.lost(&key).map(|why| PassedOver { path: format!("materials\\{key}"), why }));
                }
            } else {
                out.extend(model(&m.path));
                out.extend(m.parts.iter().filter_map(|p| model(&p.path)));
            }
        }
        out
    }
}

/// The files read of a model, its own and those of its parts, by path, each part's with it.
fn files_of<'m, 'f>(m: &'m scene::Model, files: &'f HashMap<&'m str, Arc<Source>>) -> impl Iterator<Item = (&'m str, &'f Model, Option<&'m scene::Piece>)> {
    let all = [(&*m.path, None)].into_iter().chain(m.parts.iter().map(|p| (&*p.path, Some(p))));
    all.filter_map(|(path, piece)| Some((path, files.get(path)?.file.as_ref().ok()?, piece)))
}

/// What a reference of `m` has in place of the material `name` of its file, or of `piece`'s.
fn swapped(m: &scene::Model, piece: Option<&scene::Piece>, name: &str) -> Option<scene::Swapped> {
    piece.map_or_else(|| m.swapped(name), |p| m.swapped_in(p, name))
}

fn half(v: f32) -> u16 {
    let h = half_bits(v);
    // largest finite half instead of infinity
    if h & 0x7FFF >= 0x7C00 && !v.is_nan() { (h & 0x8000) | 0x7BFF } else { h }
}

/// IEEE binary16, round to nearest even.
fn half_bits(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xFF) as i32;
    let man = x & 0x7F_FFFF;
    if exp == 0xFF {
        return sign | 0x7C00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 0x1F {
        return sign | 0x7C00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let mut h = m >> shift;
        let rem = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        if rem > mid || (rem == mid && h & 1 == 1) {
            h += 1;
        }
        return sign | h as u16;
    }
    let mut h = ((e as u32) << 10) | (man >> 13);
    let rem = man & 0x1FFF;
    if rem > 0x1000 || (rem == 0x1000 && h & 1 == 1) {
        h += 1;
    }
    sign | h as u16
}

/// `desc` with its position fields widened (`by` = 2) or narrowed (`by` = -2) by two dwords.
fn shift_desc(desc: u64, by: i64) -> u64 {
    let mut d = desc;
    for n in (0..=10).filter(|&n| n != 1) {
        let v = (d >> (4 * n)) & 0xF;
        if n == 0 || v != 0 {
            d = (d & !(0xF << (4 * n))) | (((v as i64 + by) as u64 & 0xF) << (4 * n));
        }
    }
    if by > 0 { d | (FULL_PRECISION << 44) } else { d & !(FULL_PRECISION << 44) }
}

/// The combinable form of a BSTriShape-family block.
fn shape(nif: &Nif, index: usize, to_model: Transform, leaf: bool) -> Result<Shape, String> {
    let ty = nif.type_name(index).to_owned();
    if !matches!(ty.as_str(), "BSTriShape" | "BSMeshLODTriShape" | "BSSubIndexTriShape") {
        return Err(ty);
    }
    let e = |e: io::Error| e.to_string();
    let mut r = Reader::new(&nif.blocks[index].1);
    let _name = r.u32().map_err(e)?;
    let extras = r.u32().map_err(e)? as usize;
    // extras, controller, flags, transform, collision, bound sphere, skin
    r.bytes(4 * extras + 4 + 4 + 52 + 4 + 16 + 4).map_err(e)?;
    let shader = r.u32().map_err(e)?;
    let alpha = r.u32().map_err(e)?;
    let desc = r.u64().map_err(e)?;
    let ntris = r.u32().map_err(e)? as usize;
    let nverts = r.u16().map_err(e)? as usize;
    let size = r.u32().map_err(e)? as usize;
    let flags = desc >> 44;
    if flags & !(ATTRIBUTES | FULL_PRECISION) != 0 || flags & 1 == 0 {
        return Err(format!("vertex attributes {flags:#x}"));
    }
    if size == 0 || nverts == 0 || ntris == 0 {
        return Err("no inline geometry".into());
    }
    if shader == NONE {
        return Err("no shader".into());
    }
    let stride = (desc & 0xF) as usize * 4;
    let full = flags & FULL_PRECISION != 0;
    let data = r.bytes(stride * nverts).map_err(e)?;
    let mut vertices = Vec::with_capacity(nverts * (stride - if full { 8 } else { 0 }));
    let mut positions = Vec::with_capacity(nverts);
    for v in data.chunks_exact(stride) {
        if full {
            let f = |k: usize| f32::from_le_bytes(v[4 * k..4 * k + 4].try_into().unwrap());
            positions.push([f(0), f(1), f(2)]);
            for k in 0..4 {
                vertices.extend_from_slice(&half(f(k)).to_le_bytes());
            }
            vertices.extend_from_slice(&v[16..]);
        } else {
            let h = |k: usize| from_half(u16::from_le_bytes(v[2 * k..2 * k + 2].try_into().unwrap()));
            positions.push([h(0), h(1), h(2)]);
            vertices.extend_from_slice(v);
        }
    }
    let indices: Vec<u16> =
        r.bytes(6 * ntris).map_err(e)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    if indices.iter().any(|&i| i as usize >= nverts) {
        return Err("triangle index out of range".into());
    }
    let lods = if ty == "BSMeshLODTriShape" {
        let l = [r.u32().map_err(e)?, r.u32().map_err(e)?, r.u32().map_err(e)?];
        if l.iter().sum::<u32>() as usize != ntris {
            return Err("lod sizes do not add up".into());
        }
        l
    } else {
        [ntris as u32, 0, 0]
    };
    Ok(Shape {
        to_model,
        desc: if full { shift_desc(desc, -2) } else { desc },
        vertices,
        positions,
        indices,
        lods,
        look: Look::read(nif, shader, alpha)?,
        leaf,
    })
}

/// Whether a transform controller leaves its node as it is: no keys, no position or rotation, and the node's own scale if any.
fn idle(nif: &Nif, controller: &[u8]) -> io::Result<bool> {
    let block = |b: u32, ty: &str| nif.blocks.get(b as usize).filter(|(t, _)| nif.types[*t as usize] == ty).map(|(_, body)| Reader::new(body));
    let mut r = Reader::new(controller);
    // next controller, flags, frequency, phase, start and stop time
    r.bytes(4 + 2 + 16)?;
    let (Some(mut node), Some(mut keys)) = (block(r.u32()?, "NiNode"), block(r.u32()?, "NiTransformInterpolator")) else {
        return Ok(false);
    };
    let unset = |v: f32| v.abs() == f32::MAX;
    for _ in 0..7 {
        if !unset(keys.f32()?) {
            return Ok(false);
        }
    }
    let scale = keys.f32()?;
    let _name = node.u32()?;
    let extras = node.u32()? as usize;
    // extras, controller, flags, position and rotation
    node.bytes(4 * extras + 8 + 48)?;
    Ok((unset(scale) || scale == node.f32()?) && keys.u32()? == NONE)
}

/// Fails for a model whose blocks keep it apart: animation, particles, lights, nodes that pick or turn their children, or a
/// ragdoll.
fn apart(nif: &Nif) -> Result<(), String> {
    let mut blocks = nif.blocks.iter().map(|(t, body)| (nif.types[*t as usize].as_str(), body));
    let cannot_combine = |ty: &str| {
        ty.ends_with("Controller")
            || ty.ends_with("ControllerManager")
            || ty.contains("Particle")
            || ty.ends_with("Light")
            || matches!(ty, "NiSwitchNode" | "NiLODNode" | "BSDamageStage" | "NiBillboardNode")
    };
    let still = |ty: &str, body: &[u8]| ty == "NiTransformController" && idle(nif, body).unwrap_or(false);
    if let Some((ty, _)) = blocks.clone().find(|(ty, body)| cannot_combine(ty) && !still(ty, body)) {
        return Err(ty.to_owned());
    }
    let ragdoll = |body: &[u8]| body.get(4..8).is_some_and(|v| u32::from_le_bytes(v.try_into().unwrap()) & 0x48 == 0x48);
    if blocks.any(|(ty, body)| ty == "BSXFlags" && ragdoll(body)) {
        return Err("ragdoll".to_owned());
    }
    Ok(())
}

fn model(bytes: &[u8]) -> Result<Model, String> {
    let raw = Nif::parse(bytes).map_err(|e| e.to_string())?;
    let whole = apart(&raw);
    let nif = NifFile::load(bytes, None).map_err(|e| e.to_string())?;
    let shapes = drawn_shapes(&nif)
        .map(|d| {
            let leaf = std::iter::successors(d.shape.parent(), |p| p.parent()).any(|p| raw.type_name(p.index()) == "BSLeafAnimNode");
            shape(&raw, d.shape.index(), d.transform, leaf)
        })
        .collect::<Result<_, _>>()?;
    let mut m = Model { whole, assembled: false, shapes, bounds: Vec::new(), collision: Vec::new(), systems: Vec::new(), statics: Vec::new() };
    let mut systems = HashMap::new();
    let id: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    if !raw.blocks.is_empty() {
        walk(&raw, 0, (id, [0.0; 3], 1.0), &mut m, &mut systems, 0).map_err(|e| e.to_string())?;
    }
    let objects = (0..raw.blocks.len()).filter(|&b| raw.type_name(b) == "bhkNPCollisionObject").count();
    if objects != m.collision.len() {
        return Err(format!("{} of {objects} collision objects under its nodes", m.collision.len()));
    }
    m.statics = m.systems.iter().map(|s| Statics::parse(s)).collect();
    Ok(m)
}

/// Collects the collision of node `b` and its descendants and their shapes' bounds; `parent` is the parent's transform to the model root.
fn walk(
    nif: &Nif,
    b: usize,
    parent: (M3, [f32; 3], f32),
    m: &mut Model,
    systems: &mut HashMap<usize, usize>,
    depth: usize,
) -> io::Result<()> {
    let shape = matches!(nif.type_name(b), "BSTriShape" | "BSMeshLODTriShape" | "BSSubIndexTriShape");
    if depth > 64 || !(shape || nif.type_name(b).ends_with("Node")) {
        return Ok(());
    }
    let mut r = Reader::new(&nif.blocks[b].1);
    let name = r.u32()?;
    let n = r.u32()? as usize;
    r.bytes(4 * n + 8)?;
    let t: [f32; 3] = [r.f32()?, r.f32()?, r.f32()?];
    let mut rot = [[0f32; 3]; 3];
    for row in &mut rot {
        for v in row.iter_mut() {
            *v = r.f32()?;
        }
    }
    let s = r.f32()?;
    let coll = r.u32()?;
    let (prot, pt, ps) = parent;
    let tm = apply(&prot, t);
    // a reference's placement takes the place of the root's
    let me = if depth == 0 { (prot, pt, ps * s) } else { (mul(&prot, &rot), std::array::from_fn(|k| pt[k] + ps * tm[k]), ps * s) };
    if shape {
        let centre = apply(&me.0, [r.f32()?, r.f32()?, r.f32()?]);
        let centre = std::array::from_fn(|k| f64::from(me.1[k] + me.2 * centre[k]));
        m.bounds.push(Bound { centre, radius: f64::from(me.2 * r.f32()?) });
    }
    if (coll as usize) < nif.blocks.len() && nif.type_name(coll as usize) == "bhkNPCollisionObject" {
        let mut c = Reader::new(&nif.blocks[coll as usize].1);
        let _target = c.u32()?;
        let flags = c.u16()?;
        let phys = c.u32()? as usize;
        let body = c.u32()?;
        if phys < nif.blocks.len() && nif.type_name(phys) == "bhkPhysicsSystem" {
            let system = *systems.entry(phys).or_insert_with(|| {
                m.systems.push(nif.blocks[phys].1.clone());
                m.systems.len() - 1
            });
            let name = nif.string(name).unwrap_or_default().to_owned();
            m.collision.push(Collision { name, rot: me.0, t: me.1, s: me.2, flags, system, body });
        }
    }
    if shape {
        return Ok(());
    }
    let k = r.u32()? as usize;
    for _ in 0..k {
        let c = r.u32()? as usize;
        if c < nif.blocks.len() {
            walk(nif, c, me, m, systems, depth + 1)?;
        }
    }
    Ok(())
}

type M3 = [[f32; 3]; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

fn apply(m: &M3, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| (0..3).map(|k| m[r][k] * v[k]).sum())
}

/// Whether a triangle has no area.
fn flat([a, b, c]: [[f32; 3]; 3]) -> bool {
    let [u, v]: [[f64; 3]; 2] = [b, c].map(|p| std::array::from_fn(|k| f64::from(p[k]) - f64::from(a[k])));
    (0..3).all(|k| u[(k + 1) % 3] * v[(k + 2) % 3] == u[(k + 2) % 3] * v[(k + 1) % 3])
}

/// A shape placed in the cell: `t + s * rot * v`.
#[derive(Clone)]
struct Instance {
    palette: f32,
    rot: M3,
    t: [f32; 3],
    s: f32,
    centre: [f32; 3],
    radius: f32,
    /// Around its vertices.
    space: Space,
}

/// Where something is put: `t + s * rot * v`.
struct Spot {
    rot: M3,
    t: [f32; 3],
    s: f32,
}

impl Spot {
    const ORIGIN: Self = Self { rot: IDENTITY, t: [0.0; 3], s: 1.0 };

    fn of(p: &Placement) -> Self {
        Self { rot: p.matrix(), t: p.pos, s: p.scale }
    }

    /// Of what is at `o` in the space of what is put here.
    fn with(&self, o: &Self) -> Self {
        let t = apply(&self.rot, o.t);
        Self { rot: mul(&self.rot, &o.rot), t: std::array::from_fn(|k| self.t[k] + self.s * t[k]), s: self.s * o.s }
    }

    /// Of a shape whose model is put here.
    fn shape(&self, sh: &Shape) -> Self {
        let x = &sh.to_model;
        let t = [x.translation.x, x.translation.y, x.translation.z];
        self.with(&Self { rot: x.rotation.rows.map(|row| [row.x, row.y, row.z]), t, s: x.scale })
    }

    fn all(&self, v: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let at = |&v| {
            let w = apply(&self.rot, v);
            std::array::from_fn(|k| self.t[k] + self.s * w[k])
        };
        v.iter().map(at).collect()
    }

    /// The vertices of a shape whose model is put here.
    fn placed(&self, sh: &Shape) -> Vec<[f32; 3]> {
        self.shape(sh).all(&sh.positions)
    }
}

fn instance(p: &Spot, sh: &Shape, palette: f32) -> Instance {
    let spot = p.shape(sh);
    let world = spot.all(&sh.positions);
    let Spot { rot, t, s } = spot;
    let (centre, radius) = sphere(&world);
    let space = world.iter().fold(Space::EMPTY, |b, &v| b.with(&Space(v, v)));
    Instance { palette, rot, t, s, centre, radius, space }
}

/// A box, lowest and highest corner.
#[derive(Clone, Copy)]
struct Space([f32; 3], [f32; 3]);

impl Space {
    const EMPTY: Self = Self([f32::MAX; 3], [f32::MIN; 3]);

    fn with(&self, o: &Self) -> Self {
        Self(std::array::from_fn(|k| self.0[k].min(o.0[k])), std::array::from_fn(|k| self.1[k].max(o.1[k])))
    }

    fn sides(&self) -> [f32; 3] {
        std::array::from_fn(|k| self.1[k] - self.0[k])
    }
}

/// How chunks of one look in different keys of a cell join, each a draw a pass less.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Join {
    /// Longest side of a joined chunk's box; 0 joins nothing.
    pub side: f32,
    /// Whether chunks of keys for small references join those of others.
    pub small: bool,
    /// Whether blended shapes and decals join.
    pub layered: bool,
    /// Most triangles times longest side a joined chunk has once that side is over `free`; 0 is no limit.
    pub load: f32,
    pub free: f32,
    /// Whether chunks apart only by what no pass shows (leaf values of what does not sway, vertex alpha of opaque
    /// vertices) are alike.
    pub loose: bool,
    /// Whether chunks without vertex colours get white ones where that makes them like another of the cell.
    pub colour: bool,
    /// `load` of shapes only shadow passes draw, which then stand in for all solid ones there; 0 makes none.
    pub shadows: f32,
    /// Whether these stand in for alpha tested shapes as well, joined by texture; the game leaves their holes uncut
    pub tested: bool,
    /// Whether vertices of shapes only shadow passes draw hold only what those read.
    pub slim: bool,
    /// Triangles a draw is worth where instances of shapes only shadow passes draw are grouped by place, whatever chunk
    /// they were in; 0 joins them as `shadows` says.
    pub compact: f32,
    /// The same for shapes the main view draws; 0 joins them as `load` says.
    pub compact_main: f32,
    /// Longest side a chunk's box has before its instances are taken apart to join anew; 0 leaves chunks whole.
    pub split: f32,
    /// Whether geometry goes in the plugin's `.csg`, which the game opens only while that plugin is loaded; else in each mesh.
    pub shared: bool,
    /// Whether each mesh is also made for the PS4, with collision as it has it and geometry of its own. References whose
    /// collision cannot be laid out for it are then in neither.
    pub ps4: bool,
}

impl Join {
    pub fn exterior() -> Self {
        Self { side: 9999.0, small: true, load: 8e6, free: 1024.0, loose: true, colour: true, shadows: 1e8, tested: false, slim: true, compact: 6000.0, shared: true, ..Self::default() }
    }

    /// Each room is joined on its own.
    pub fn interior() -> Self {
        Self { shared: true, ..Self::default() }
    }
}

/// Centre of the bounding box and the largest distance from it.
fn sphere(points: &[[f32; 3]]) -> ([f32; 3], f32) {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in points {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let c: [f32; 3] = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
    let r = points.iter().map(|p| (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f32>().sqrt()).fold(0.0, f32::max);
    (c, r)
}

/// One object of a chunk: a source shape and its placements.
struct Object<'a> {
    shape: &'a Shape,
    instances: Vec<Instance>,
}

struct Chunk<'a> {
    look: Look,
    /// Palette scale of its first shape.
    palette: f32,
    leaf: [f32; 2],
    desc: u64,
    objects: Vec<Object<'a>>,
}

impl<'a> Chunk<'a> {
    /// What a chunk has to share with another for one draw to take both.
    fn drawn(&self) -> Drawn {
        (self.look.drawn(), self.leaf.map(f32::to_bits), self.desc)
    }

    fn take(&mut self, other: Self) {
        for ob in other.objects {
            match self.objects.iter_mut().find(|o| std::ptr::eq(o.shape, ob.shape)) {
                Some(o) => o.instances.extend(ob.instances),
                None => self.objects.push(ob),
            }
        }
    }

    /// One chunk per instance.
    fn apart(self) -> impl Iterator<Item = Self> {
        let (look, palette, leaf, desc) = (self.look, self.palette, self.leaf, self.desc);
        self.objects.into_iter().flat_map(move |o| {
            let look = look.clone();
            let shape: &'a Shape = o.shape;
            o.instances.into_iter().map(move |i| Self { look: look.clone(), palette, leaf, desc, objects: vec![Object { shape, instances: vec![i] }] })
        })
    }

    fn vertices(&self) -> usize {
        self.objects.iter().map(|o| o.shape.positions.len() * o.instances.len()).sum()
    }

    fn space(&self) -> Space {
        self.objects.iter().flat_map(|o| &o.instances).fold(Space::EMPTY, |b, i| b.with(&i.space))
    }

    fn lods(&self) -> [u32; 3] {
        std::array::from_fn(|k| self.objects.iter().map(|o| o.shape.lods[k] * o.instances.len() as u32).sum())
    }

    fn lod(&self) -> bool {
        self.objects.iter().any(|o| o.shape.lods[1] + o.shape.lods[2] > 0)
    }
}

type Drawn = (Look, [u32; 2], u64);

/// Shapes made from others, by the address of those.
type Remade = HashMap<usize, Shape>;

fn address(s: &Shape) -> usize {
    std::ptr::from_ref(s).addr()
}

/// `make` of every shape in the chunks `of` picks.
fn each<T: Send>(packed: &[Vec<Chunk>], of: impl Fn(&Chunk) -> bool, make: impl Fn(&Shape) -> T + Sync) -> HashMap<usize, T> {
    let mut shapes: Vec<&Shape> = packed.iter().flatten().filter(|c| of(c)).flat_map(|c| &c.objects).map(|o| o.shape).collect();
    shapes.sort_unstable_by_key(|s| address(s));
    shapes.dedup_by_key(|s| address(s));
    shapes.into_par_iter().map(|s| (address(s), make(s))).collect()
}

/// Drops what of a chunk's look no pass shows.
fn plain(c: &mut Chunk) {
    // only a swaying shape's node takes them
    if !c.look.tree() {
        c.leaf = [0.0; 2];
    }
    if !c.look.is_effect() && !c.look.tree() && !c.objects.iter().any(|o| o.shape.vertex_alpha()) {
        c.look.no_vertex_alpha();
    }
}

/// The look with vertex colours, one of `known`, that a chunk could take.
fn recoloured(c: &Chunk, known: &HashSet<Drawn>) -> Option<Look> {
    let coloured = c.desc >> 44 & COLOURS != 0;
    // the game shows vertex alpha of some materials without the look saying so
    let alpha = c.look.vertex_alpha() || c.objects.iter().any(|o| o.shape.vertex_alpha());
    if c.look.is_effect() || c.look.layered() || c.look.tree() || coloured && alpha {
        return None;
    }
    let desc = if coloured { c.desc } else { (c.desc + 1) | (c.desc & 0xF) << 24 | COLOURS << 44 };
    [true, false].into_iter().map(|alpha| c.look.coloured(alpha)).find(|l| *l != c.look && known.contains(&(l.drawn(), c.leaf.map(f32::to_bits), desc)))
}

/// Chunks that cast the shadows of the solid ones and, with `tested`, of alpha tested ones; geometry in `bare`, of
/// those with uvs second.
fn stand_ins<'a>(chunks: &[Chunk<'a>], bare: &'a [Remade; 2], tested: bool, slim: bool) -> Vec<Chunk<'a>> {
    let mut out: Vec<Chunk> = Vec::new();
    for c in chunks {
        let Some(mut look) = caster(c, tested) else { continue };
        let desc = if !slim { BARE } else if look.tested() { CASTER_UVS } else { CASTER };
        if slim && look.tested() {
            look.without_normals();
        }
        let drawn = look.drawn();
        for o in &c.objects {
            let shape = &bare[usize::from(look.tested())][&address(o.shape)];
            for i in &o.instances {
                let n = shape.positions.len();
                let at = out.iter().position(|c| c.look.drawn() == drawn && c.vertices() + n <= MAX_VERTICES).unwrap_or_else(|| {
                    out.push(Chunk { look: look.clone(), palette: 0.0, leaf: [0.0; 2], desc, objects: Vec::new() });
                    out.len() - 1
                });
                let i = Instance { palette: 0.0, ..i.clone() };
                match out[at].objects.iter_mut().find(|o| std::ptr::eq(o.shape, shape)) {
                    Some(o) => o.instances.push(i),
                    None => out[at].objects.push(Object { shape, instances: vec![i] }),
                }
            }
        }
    }
    out
}

/// The look that casts a chunk's shadow, if another can.
fn caster(c: &Chunk, tested: bool) -> Option<Look> {
    let whole = |c: &Chunk| !c.look.vertex_alpha() || !c.objects.iter().any(|o| o.shape.vertex_alpha());
    c.look.caster(tested).filter(|l| c.desc >> 44 & NORMALS != 0 && (!l.tested() || c.desc >> 44 & UVS != 0 && whole(c)))
}

/// About how wide the sun's three cascades are at the game's settings.
const CASCADES: &[f32] = &[1500.0, 4500.0, 12000.0];
/// About how wide what an eye sees between buildings is.
const SEEN: &[f32] = &[4000.0];

/// What drawing a group costs a frame, in triangles: the chance that a view of each width meets it, by its diagonal,
/// times its triangles and what a draw is worth.
fn cost(space: &Space, triangles: f32, draw: f32, widths: &[f32]) -> f32 {
    const LOADED: f32 = 5.0 * 4096.0;
    let d = space.sides().iter().map(|s| s * s).sum::<f32>().sqrt();
    widths.iter().map(|w| ((w + d) / LOADED).powi(2).min(1.0)).sum::<f32>() * (triangles + draw)
}

/// Instances of one look with the key each was in, in groups cut where [`cost`] falls most, while it falls.
fn compact<'a>(all: Vec<(usize, &'a Shape, Instance)>, draw: f32, widths: &[f32]) -> Vec<Vec<(usize, &'a Shape, Instance)>> {
    type Item<'a> = (usize, &'a Shape, Instance);
    let triangles = |i: &Item| i.1.lods.iter().sum::<u32>() as f32;
    let (mut open, mut done) = (vec![all], Vec::new());
    while let Some(mut items) = open.pop() {
        let whole = items.iter().fold(Space::EMPTY, |b, i| b.with(&i.2.space));
        let (n, vertices) = (items.iter().map(triangles).sum::<f32>(), items.iter().map(|i| i.1.positions.len()).sum::<usize>());
        let mut best = if vertices > MAX_VERTICES { f32::MAX } else { cost(&whole, n, draw, widths) };
        let mut cut = None;
        for axis in 0..3 {
            let mid = |i: &Item| i.2.space.0[axis] + i.2.space.1[axis];
            items.sort_by(|a, b| mid(a).total_cmp(&mid(b)));
            let mut after = vec![(Space::EMPTY, 0.0); items.len()];
            for k in (1..items.len()).rev() {
                let (b, t) = after.get(k + 1).copied().unwrap_or((Space::EMPTY, 0.0));
                after[k] = (b.with(&items[k].2.space), t + triangles(&items[k]));
            }
            let (mut b, mut t) = (Space::EMPTY, 0.0);
            for k in 1..items.len() {
                b = b.with(&items[k - 1].2.space);
                t += triangles(&items[k - 1]);
                let c = cost(&b, t, draw, widths) + cost(&after[k].0, after[k].1, draw, widths);
                if c < best {
                    (best, cut) = (c, Some((axis, k)));
                }
            }
        }
        let Some((axis, k)) = cut else {
            done.push(items);
            continue;
        };
        items.sort_by(|a, b| (a.2.space.0[axis] + a.2.space.1[axis]).total_cmp(&(b.2.space.0[axis] + b.2.space.1[axis])));
        let rest = items.split_off(k);
        open.extend([items, rest]);
    }
    done
}

/// The chunks of a cell's keys joined as `join` says. A joined chunk goes to the emptiest key a part of it was in, and
/// keys left empty take one from the fullest. What was in a key without [`SMALL_BIT`](crate::keys::SMALL_BIT) stays
/// in such keys: a key with it left empty takes back its own from a joined chunk.
fn joined<'a>(keys: &[u32], packed: Vec<Vec<Chunk<'a>>>, join: &Join, rooms: Option<&Rooms>) -> Vec<Vec<Chunk<'a>>> {
    struct Part<'a> {
        keys: Vec<usize>,
        space: Space,
        vertices: usize,
        triangles: f32,
        /// What it is made of, each with the key it was in.
        chunks: Vec<(usize, Chunk<'a>)>,
    }
    impl<'a> Part<'a> {
        fn whole(self) -> Option<Chunk<'a>> {
            self.chunks.into_iter().map(|c| c.1).reduce(|mut a, b| {
                a.take(b);
                a
            })
        }
    }
    let mut out: Vec<Vec<Chunk>> = keys.iter().map(|_| Vec::new()).collect();
    let mut order: HashMap<(Drawn, bool, u32), usize> = HashMap::new();
    let mut alike: Vec<Vec<Part>> = Vec::new();
    for (key, chunks) in packed.into_iter().enumerate() {
        // the game hangs a mesh under the room its key names
        let room = rooms.filter(|r| r.has(keys[key])).map_or(0, |_| keys[key]);
        for c in chunks {
            if !join.layered && c.look.layered() {
                out[key].push(c);
                continue;
            }
            let shadow = c.look.shadow_only();
            let apart = !join.small && !shadow && keys[key] & crate::keys::SMALL_BIT != 0;
            let at = *order.entry((c.drawn(), apart, room)).or_insert_with(|| {
                alike.push(Vec::new());
                alike.len() - 1
            });
            let long = c.space().sides().into_iter().fold(0.0, f32::max);
            let mut add = |chunk: Chunk<'a>| alike[at].push(Part { keys: vec![key], space: chunk.space(), vertices: chunk.vertices(), triangles: chunk.lods().iter().sum::<u32>() as f32, chunks: vec![(key, chunk)] });
            if join.split > 0.0 && long > join.split { c.apart().for_each(add) } else { add(c) }
        }
    }
    let done: Vec<Vec<Part>> = alike
        .into_par_iter()
        .map(|parts| {
            let casts = parts.first().is_some_and(|p| p.chunks[0].1.look.shadow_only());
            let draw = if casts { join.compact } else { join.compact_main };
            if draw > 0.0 && !parts.is_empty() {
                let Chunk { look, palette, leaf, desc, .. } = &parts[0].chunks[0].1;
                let empty = Chunk { look: look.clone(), palette: *palette, leaf: *leaf, desc: *desc, objects: Vec::new() };
                let mut all: Vec<_> = parts.into_iter().flat_map(|p| p.chunks).flat_map(|(key, c)| {
                    c.objects.into_iter().flat_map(move |o| o.instances.into_iter().map(move |i| (key, o.shape, i)))
                }).collect();
                if casts {
                    // a second instance in the same place casts nothing new
                    let mut seen = HashSet::new();
                    all.retain(|(_, sh, i): &(usize, &Shape, Instance)| seen.insert((address(sh), i.t.map(f32::to_bits), i.rot.map(|r| r.map(f32::to_bits)), i.s.to_bits())));
                }
                let group = |items: Vec<(usize, &'a Shape, Instance)>| {
                    let keys = items.iter().map(|i| i.0).collect();
                    let mut chunks: Vec<(usize, Chunk)> = Vec::new();
                    let mut at: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
                    for (key, shape, i) in items {
                        let (c, o) = *at.entry((key, address(shape))).or_insert_with(|| {
                            let c = chunks.iter().position(|c| c.0 == key).unwrap_or_else(|| {
                                chunks.push((key, Chunk { look: empty.look.clone(), objects: Vec::new(), ..empty }));
                                chunks.len() - 1
                            });
                            chunks[c].1.objects.push(Object { shape, instances: Vec::new() });
                            (c, chunks[c].1.objects.len() - 1)
                        });
                        chunks[c].1.objects[o].instances.push(i);
                    }
                    let space = chunks.iter().fold(Space::EMPTY, |b, c| b.with(&c.1.space()));
                    Part { keys, space, vertices: chunks.iter().map(|c| c.1.vertices()).sum(), triangles: 0.0, chunks }
                };
                return compact(all, draw, if casts { CASCADES } else { SEEN }).into_iter().map(group).collect();
            }
            let limit = if casts { join.shadows } else { join.load };
            let mut parts: Vec<Option<Part>> = parts.into_iter().map(Some).collect();
            let long = |a: &Part, b: &Part| {
                let side = a.space.with(&b.space).sides().into_iter().fold(0.0, f32::max);
                let load = (a.triangles + b.triangles) * side;
                let fits = side <= join.side && (limit <= 0.0 || side <= join.free || load <= limit);
                (fits && a.vertices + b.vertices <= MAX_VERTICES).then_some(if limit > 0.0 { load } else { side })
            };
            let mut near: std::collections::BinaryHeap<std::cmp::Reverse<(u32, usize, usize)>> = Default::default();
            for i in 0..parts.len() {
                for j in 0..i {
                    let (Some(a), Some(b)) = (&parts[i], &parts[j]) else { continue };
                    near.extend(long(a, b).map(|s| std::cmp::Reverse((s.to_bits(), j, i))));
                }
            }
            while let Some(std::cmp::Reverse((_, i, j))) = near.pop() {
                if parts[i].is_none() || parts[j].is_none() {
                    continue;
                }
                let (Some(mut a), Some(b)) = (parts[i].take(), parts[j].take()) else { continue };
                a.space = a.space.with(&b.space);
                a.vertices += b.vertices;
                a.triangles += b.triangles;
                a.keys.extend(b.keys);
                a.chunks.extend(b.chunks);
                let n = parts.len();
                for (k, p) in parts.iter().enumerate() {
                    near.extend(p.as_ref().and_then(|p| long(p, &a)).map(|s| std::cmp::Reverse((s.to_bits(), k, n))));
                }
                parts.push(Some(a));
            }
            parts.into_iter().flatten().collect()
        })
        .collect();
    let mut done: Vec<Part> = done.into_iter().flatten().collect();
    // the game stops drawing a small key's mesh far out when previs is off
    let small = |k: usize| keys[k] & crate::keys::SMALL_BIT != 0;
    // those with the least choice first
    done.iter_mut().for_each(|p| {
        p.keys.sort_unstable();
        p.keys.dedup();
        if !p.keys.iter().all(|&k| small(k)) {
            p.keys.retain(|&k| !small(k));
        }
    });
    done.sort_by_key(|p| p.keys.len());
    let mut placed: Vec<Vec<Part>> = keys.iter().map(|_| Vec::new()).collect();
    for p in done {
        if let Some(&key) = p.keys.iter().min_by_key(|&&k| out[k].len() + placed[k].len()) {
            placed[key].push(p);
        }
    }
    // the shipped meshes all have a shape
    for key in 0..out.len() {
        if !out[key].is_empty() || !placed[key].is_empty() {
            continue;
        }
        let len = |k: usize| out[k].len() + placed[k].len();
        if let Some(fullest) = (0..out.len()).filter(|&k| len(k) > 1 && (!small(key) || small(k))).max_by_key(|&k| len(k)) {
            match placed[fullest].pop() {
                Some(p) => placed[key].push(p),
                None => {
                    let taken = out[fullest].pop();
                    out[key].extend(taken);
                }
            }
        } else if small(key)
            && let Some(own) = placed.iter_mut().flatten().find_map(|p| p.chunks.iter().position(|c| c.0 == key).map(|at| p.chunks.remove(at)))
        {
            placed[key].push(Part { keys: vec![key], space: own.1.space(), vertices: own.1.vertices(), triangles: 0.0, chunks: vec![own] });
        }
    }
    for (key, parts) in placed.into_iter().enumerate() {
        out[key].extend(parts.into_iter().filter_map(Part::whole));
    }
    out
}

/// Chunks of a key's references, in order of first appearance of their group key.
fn chunks<'a>(refs: &'a [Selected<'a>]) -> Vec<Chunk<'a>> {
    let mut out: Vec<Chunk<'a>> = Vec::new();
    let mut open: HashMap<Drawn, usize> = HashMap::new();
    for r in refs {
        let p = r.placed;
        let at = Spot::of(&p.placement);
        for Piece { shape: sh, look, palette, at: within } in &*r.drawn {
            let sh: &'a Shape = sh;
            let n = sh.positions.len();
            let leaf = match p.leaf {
                Some(leaf) if sh.leaf => leaf,
                None if look.tree() => COLLECTION_LEAF,
                _ => [0.0; 2],
            };
            let k = (look.drawn(), leaf.map(f32::to_bits), sh.desc);
            let ci = match open.get(&k) {
                Some(&ci) if out[ci].vertices() + n <= MAX_VERTICES => ci,
                _ => {
                    out.push(Chunk { look: look.clone(), palette: *palette, leaf, desc: sh.desc, objects: Vec::new() });
                    open.insert(k, out.len() - 1);
                    out.len() - 1
                }
            };
            let inst = match within {
                Some(w) => instance(&at.with(&Spot::of(w)), sh, *palette),
                None => instance(&at, sh, *palette),
            };
            let c = &mut out[ci];
            match c.objects.iter_mut().find(|o| std::ptr::eq(o.shape, sh)) {
                Some(o) => o.instances.push(inst),
                None => c.objects.push(Object { shape: sh, instances: vec![inst] }),
            }
        }
    }
    out
}

const IDENTITY: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn put_node(o: &mut Vec<u8>, name: u32, extras: &[u32], flags: u32, t: [f32; 3], children: &[u32]) {
    put_placed_node(o, name, extras, flags, (&IDENTITY, t, 1.0), NONE, children);
}

fn put_placed_node(
    o: &mut Vec<u8>,
    name: u32,
    extras: &[u32],
    flags: u32,
    (rot, t, s): (&M3, [f32; 3], f32),
    collision: u32,
    children: &[u32],
) {
    put_u32(o, name);
    put_u32(o, extras.len() as u32);
    extras.iter().for_each(|&e| put_u32(o, e));
    put_u32(o, NONE);
    put_u32(o, flags);
    t.iter().for_each(|&v| put_f32(o, v));
    rot.iter().flatten().for_each(|&v| put_f32(o, v));
    put_f32(o, s);
    put_u32(o, collision);
    put_u32(o, children.len() as u32);
    children.iter().for_each(|&c| put_u32(o, c));
}

/// Scale differences below this count as unscaled.
const UNSCALED: f32 = 1e-4;

/// Where a node of a reference's model is in the world.
fn placed_node(p: &Placement, c: &Collision) -> (M3, [f32; 3]) {
    let pr = p.matrix();
    let tm = apply(&pr, c.t);
    (mul(&pr, &c.rot), std::array::from_fn(|k| p.pos[k] + p.scale * tm[k]))
}

/// A system of a reference: its form id and the index in its model.
type SystemId = (u32, usize);

/// The static collision of a cell's references and the systems it takes in.
fn cell_collision(keys: &[(u32, Vec<Selected>)]) -> (Compound, HashSet<SystemId>) {
    let (mut cell, mut taken) = (Compound::default(), HashSet::new());
    for r in keys.iter().flat_map(|(_, refs)| refs) {
        for (i, system) in r.model.statics.iter().enumerate() {
            let Some(system) = system else { continue };
            let p = &r.placed.placement;
            let bodies: Vec<(u32, Pose)> = r
                .model
                .collision
                .iter()
                .filter(|c| c.system == i)
                .map(|c| {
                    let (rot, t) = placed_node(p, c);
                    (c.body, Pose { rot, t: t.map(|v| v / UNITS), scale: p.scale })
                })
                .collect();
            if cell.add(system, &bodies) {
                taken.insert((r.placed.form_id, i));
            }
        }
    }
    (cell, taken)
}

/// Appends a `HavokRoot` with a copy of each reference's collision but the systems `taken`; returns it, or `NONE` when
/// nothing is left. `ps4` as in [`oc_file`].
fn havok_root(w: &mut Writer, refs: &[Selected], taken: &HashSet<SystemId>, ps4: bool) -> (u32, usize) {
    let entries: Vec<(usize, &Selected, &Collision)> = refs
        .iter()
        .enumerate()
        .flat_map(|(ri, r)| r.model.collision.iter().map(move |c| (ri, r, c)))
        .filter(|(_, r, c)| !taken.contains(&(r.placed.form_id, c.system)))
        .collect();
    if entries.is_empty() {
        return (NONE, 0);
    }
    let root = w.push("NiNode", Vec::new());
    let name = w.string("HavokRoot");
    // a physics system instance places its bodies once, so each reference gets its own copy
    let mut systems: HashMap<(usize, usize), u32> = HashMap::new();
    let mut kids = Vec::with_capacity(entries.len());
    for (ri, r, c) in entries {
        let p = &r.placed.placement;
        let (rot, t) = placed_node(p, c);
        let node = w.push("NiNode", Vec::new());
        let obj = w.push("bhkNPCollisionObject", Vec::new());
        let sys = *systems.entry((ri, c.system)).or_insert_with(|| {
            let system = if ps4 { r.ps4[c.system].clone() } else { r.systems[c.system].to_vec() };
            w.push("bhkPhysicsSystem", system)
        });
        let mut ob = Vec::new();
        put_u32(&mut ob, node);
        ob.extend_from_slice(&c.flags.to_le_bytes());
        put_u32(&mut ob, sys);
        put_u32(&mut ob, c.body);
        w.set(obj, ob);
        let nn = w.string(&format!("CLONE {}", c.name));
        let mut nb = Vec::new();
        put_placed_node(&mut nb, nn, &[], 0x000E, (&rot, t, p.scale * c.s), obj, &[]);
        w.set(node, nb);
        kids.push(node);
    }
    let mut hb = Vec::new();
    put_node(&mut hb, name, &[], 0x000E, [0.0; 3], &kids);
    w.set(root, hb);
    (root, kids.len())
}

fn put_net(o: &mut Vec<u8>, name: u32, body: &[u8]) {
    put_u32(o, name);
    put_u32(o, 0);
    put_u32(o, NONE);
    o.extend_from_slice(body);
}

/// Shared with `ids` of its objects' geometry, else holding it.
fn pcd(w: &mut Writer, c: &Chunk, ids: Option<&[[u32; 2]]>) -> Vec<u8> {
    let mut o = Vec::new();
    put_u32(&mut o, w.string("PCD"));
    o.extend_from_slice(&shift_desc(c.desc, 2).to_le_bytes());
    put_u32(&mut o, c.vertices() as u32);
    put_u32(&mut o, c.lods().iter().sum());
    c.leaf.iter().for_each(|&v| put_f32(&mut o, v));
    put_u32(&mut o, c.objects.len() as u32);
    ids.into_iter().flatten().flatten().for_each(|&v| put_u32(&mut o, v));
    for ob in &c.objects {
        let sh = ob.shape;
        put_u32(&mut o, sh.positions.len() as u32);
        put_u32(&mut o, 3);
        let [t0, t1, t2] = sh.lods;
        let offsets = if t1 + t2 > 0 { [0, t0 * 3, (t0 + t1) * 3] } else { [0; 3] };
        for (n, off) in [t0, t1, t2].into_iter().zip(offsets) {
            put_u32(&mut o, n);
            put_u32(&mut o, off);
        }
        put_u32(&mut o, ob.instances.len() as u32);
        for i in &ob.instances {
            put_f32(&mut o, i.palette);
            i.rot.iter().flatten().for_each(|&v| put_f32(&mut o, v));
            i.t.iter().for_each(|&v| put_f32(&mut o, v));
            put_f32(&mut o, i.s);
            i.centre.iter().for_each(|&v| put_f32(&mut o, v));
            put_f32(&mut o, i.radius);
        }
        o.extend_from_slice(&sh.desc.to_le_bytes());
        if ids.is_none() {
            o.extend_from_slice(&sh.vertices);
            sh.indices.iter().for_each(|&i| o.extend_from_slice(&i.to_le_bytes()));
        }
    }
    o
}

/// The `_oc.nif` of one key, and its shape count. `ps4` for collision as the PS4 has it.
fn oc_file(stem: &str, chunks: &[Chunk], ids: &[Option<Vec<[u32; 2]>>], refs: &[Selected], taken: &HashSet<SystemId>, ps4: bool) -> (Vec<u8>, usize, usize) {
    let mut w = Writer::default();
    let lod = chunks.iter().any(Chunk::lod);
    let root = w.push("NiNode", Vec::new());
    let node = w.push("NiNode", Vec::new());
    let empty = w.string("");
    let mut shapes = Vec::new();
    for (c, ids) in chunks.iter().zip(ids) {
        let lodded = c.lod();
        let world: Vec<[f32; 3]> = c
            .objects
            .iter()
            .flat_map(|o| {
                o.instances.iter().flat_map(move |i| {
                    o.shape.positions.iter().map(move |&v| {
                        let r = apply(&i.rot, v);
                        std::array::from_fn(|k| i.t[k] + i.s * r[k])
                    })
                })
            })
            .collect();
        let (centre, radius) = sphere(&world);
        let shape = w.push(if lodded { "BSMeshLODTriShape" } else { "BSTriShape" }, Vec::new());
        let extra = w.next();
        let body = pcd(&mut w, c, ids.as_deref());
        w.push(if ids.is_some() { "BSPackedCombinedSharedGeomDataExtra" } else { "BSPackedCombinedGeomDataExtra" }, body);
        let lk = &c.look;
        let shader_name = w.string(&lk.shader_name);
        let shader = w.push(&lk.shader_type, Vec::new());
        let mut sbody = lk.shader.clone();
        if lk.shader_type == "BSLightingShaderProperty" {
            sbody[PALETTE..PALETTE + 4].copy_from_slice(&c.palette.to_le_bytes());
            let wet = lk.wet.as_deref().map_or(NONE, |m| w.string(m));
            sbody[WET..WET + 4].copy_from_slice(&wet.to_le_bytes());
        }
        if let Some(set) = &lk.texture_set {
            let s = w.push("BSShaderTextureSet", set.clone());
            sbody[TEXTURES..TEXTURES + 4].copy_from_slice(&s.to_le_bytes());
        } else if lk.shader_type == "BSLightingShaderProperty" {
            sbody[TEXTURES..TEXTURES + 4].copy_from_slice(&NONE.to_le_bytes());
        }
        let mut sb = lk.lead.clone();
        put_net(&mut sb, shader_name, &sbody);
        w.set(shader, sb);
        let alpha = match &lk.alpha {
            Some((name, body)) => {
                let n = w.string(name);
                let mut ab = Vec::new();
                put_net(&mut ab, n, body);
                w.push("NiAlphaProperty", ab)
            }
            None => NONE,
        };
        let mut o = Vec::new();
        put_u32(&mut o, empty);
        put_u32(&mut o, 1);
        put_u32(&mut o, extra);
        put_u32(&mut o, NONE);
        put_u32(&mut o, if lodded { 0x120E } else { 0x020E });
        centre.iter().for_each(|&v| put_f32(&mut o, v));
        for r in 0..3 {
            for k in 0..3 {
                put_f32(&mut o, if r == k { 1.0 } else { 0.0 });
            }
        }
        put_f32(&mut o, 1.0);
        put_u32(&mut o, NONE);
        [0.0, 0.0, 0.0, radius].iter().for_each(|&v| put_f32(&mut o, v));
        put_u32(&mut o, NONE);
        put_u32(&mut o, shader);
        put_u32(&mut o, alpha);
        o.extend_from_slice(&shift_desc(c.desc, 2).to_le_bytes());
        let lods = c.lods();
        put_u32(&mut o, lods.iter().sum());
        o.extend_from_slice(&(c.vertices() as u16).to_le_bytes());
        put_u32(&mut o, 0);
        if lodded {
            lods.iter().for_each(|&n| put_u32(&mut o, n));
        }
        w.set(shape, o);
        shapes.push(shape);
    }
    let mut nb = Vec::new();
    put_node(&mut nb, empty, &[], if lod { 0x100E } else { 0x000E }, [0.0; 3], &shapes);
    w.set(node, nb);
    let (havok, clones) = havok_root(&mut w, refs, taken, ps4);
    let name = w.string(stem);
    let mut rb = Vec::new();
    let flags = if lod { 0x500E } else { 0x400E };
    if havok == NONE {
        put_node(&mut rb, name, &[], flags, [0.0; 3], &[node]);
    } else {
        let bsx = w.string("BSX");
        let mut xb = Vec::new();
        put_u32(&mut xb, bsx);
        put_u32(&mut xb, 2);
        let x = w.push("BSXFlags", xb);
        put_node(&mut rb, name, &[x], flags, [0.0; 3], &[node, havok]);
    }
    w.set(root, rb);
    (w.finish(), shapes.len(), clones)
}

/// Folder of a cell's combined meshes: a subfolder named for the cell's plugin unless that is Fallout4.esm.
pub fn mesh_dir(plugin: &str) -> String {
    if plugin.is_empty() || plugin.eq_ignore_ascii_case("Fallout4.esm") {
        "meshes\\precombined\\".into()
    } else {
        format!("meshes\\precombined\\{}\\", plugin.to_ascii_lowercase())
    }
}

/// Archive path of a cell's combined mesh `key`.
pub fn oc_path(plugin: &str, cell: u32, key: u32) -> String {
    format!("{}{:08x}_{key:08x}_oc.nif", mesh_dir(plugin), cell & 0xFF_FFFF)
}

/// Archive path of a cell's `_physics.nif`.
pub fn physics_path(plugin: &str, cell: u32) -> String {
    format!("{}{:08x}_physics.nif", mesh_dir(plugin), cell & 0xFF_FFFF)
}

/// Folder of what is for the PS4 and not for the PC, whose paths follow.
pub const PS4: &str = "ps4\\";

/// A file to install.
#[derive(Debug)]
pub struct File {
    /// Data-relative.
    pub path: String,
    pub bytes: Vec<u8>,
}

/// One combined mesh and the references in it, which the game no longer draws or collides with themselves.
#[derive(Debug)]
pub struct CombinedMesh {
    pub key: u32,
    pub refs: Vec<u32>,
    pub file: File,
    /// Drawn shapes, each a target of the cell's tome.
    pub shapes: usize,
    /// Distinct pieces of geometry in those.
    pub objects: usize,
    /// Collision nodes.
    pub collisions: usize,
}

/// A cell's combined meshes. Its record has to list the meshes in this order (tomes number shapes by it) with their
/// references, and date them no earlier than the last change to any of those.
#[derive(Debug)]
pub struct Precombines {
    pub cell: u32,
    pub meshes: Vec<CombinedMesh>,
    /// `_physics.nif`: the merged plain static collision, a root node alone when there is none.
    pub physics: File,
    /// The files of `meshes`, then `physics`, for the PS4, below [`PS4`]; none unless asked for.
    pub ps4: Vec<File>,
    /// The models and materials of references it went on without.
    pub passed_over: Vec<PassedOver>,
}

impl Precombines {
    /// Those of `refs` no mesh holds: a tome must not list one that is combined.
    pub fn uncombined(&self, refs: &[u32]) -> Vec<u32> {
        uncombined(self.meshes.iter().flat_map(|m| &m.refs), refs)
    }
}

/// Those of `refs` not among `combined`.
pub fn uncombined<'a>(combined: impl Iterator<Item = &'a u32>, refs: &[u32]) -> Vec<u32> {
    let combined: HashSet<u32> = combined.copied().collect();
    refs.iter().copied().filter(|r| !combined.contains(r)).collect()
}

/// A reference in no combined mesh.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Apart {
    pub form_id: u32,
    pub why: String,
}

/// The combined meshes of a cell of `plugin` from all its references, and the references they leave out. `shared` as for
/// [`build`].
pub fn combine(
    cell: u32,
    plugin: &str,
    place: &Place,
    refs: &[Placed],
    src: &dyn AssetSource,
    shared: Option<&mut dyn csg::Shared>,
    join: &Join,
) -> (Precombines, Vec<Apart>) {
    combine_with(cell, plugin, place, refs, &Models::load(refs, src), shared, join)
}

/// [`combine`] with the models of `refs` loaded.
pub fn combine_with(
    cell: u32,
    plugin: &str,
    place: &Place,
    refs: &[Placed],
    models: &Models,
    shared: Option<&mut dyn csg::Shared>,
    join: &Join,
) -> (Precombines, Vec<Apart>) {
    let (mut whole, mut apart) = (Vec::new(), Vec::new());
    for (r, selected) in refs.iter().zip(select(refs, models, join.ps4)) {
        match selected {
            Ok(s) => whole.push(s),
            Err(why) => apart.push(Apart { form_id: r.form_id, why }),
        }
    }
    let rooms = match place {
        Place::Interior(rooms) => Some(*rooms),
        Place::Exterior { .. } | Place::Whole => None,
    };
    let mut built = build(cell, plugin, &group(whole, place), shared, join, rooms);
    built.passed_over = models.passed_over(refs);
    (built, apart)
}

/// `BSXFlags` of a file with collision.
const HAVOK: u32 = 2;

/// Flags of a collision object in use.
const ACTIVE: u16 = 0x80;

/// The combined meshes of a cell of `plugin`: `keys` in order, each with its references. Their geometry goes into
/// `shared`, or into the meshes themselves without it.
pub fn build(cell: u32, plugin: &str, keys: &[(u32, Vec<Selected>)], shared: Option<&mut dyn csg::Shared>, join: &Join, rooms: Option<&Rooms>) -> Precombines {
    let dir = mesh_dir(plugin);
    let file = |stem: &str, bytes| File { path: format!("{dir}{}.nif", stem.to_lowercase()), bytes };
    let (white, bare);
    let mut packed: Vec<Vec<Chunk>> = keys.par_iter().map(|(_, refs)| chunks(refs)).collect();
    if join.loose {
        packed.iter_mut().flatten().for_each(plain);
    }
    if join.colour {
        let known: HashSet<Drawn> = packed.iter().flatten().filter(|c| c.desc >> 44 & COLOURS != 0).map(Chunk::drawn).collect();
        white = each(&packed, |c| recoloured(c, &known).is_some(), Shape::coloured);
        for c in packed.iter_mut().flatten() {
            let Some(look) = recoloured(c, &known) else { continue };
            c.look = look;
            c.objects.iter_mut().for_each(|o| o.shape = &white[&address(o.shape)]);
            c.desc = c.objects[0].shape.desc;
        }
    }
    if join.shadows > 0.0 {
        let of = |tested: bool| move |c: &Chunk| caster(c, join.tested).is_some_and(|l| l.tested() == tested);
        let make = |uv: bool| move |s: &Shape| if join.slim { s.slim(uv) } else { s.bare(uv) };
        bare = [each(&packed, of(false), make(false)), each(&packed, of(true), make(true))];
        for chunks in &mut packed {
            let casting = stand_ins(chunks, &bare, join.tested, join.slim);
            chunks.iter_mut().filter(|c| caster(c, join.tested).is_some()).for_each(|c| c.look.uncast());
            chunks.extend(casting);
        }
    }
    if join.side > 0.0 {
        packed = joined(&keys.iter().map(|k| k.0).collect::<Vec<_>>(), packed, join, rooms);
    }
    let mut ids: Vec<Vec<Option<Vec<[u32; 2]>>>> = packed.iter().map(|cs| vec![None; cs.len()]).collect();
    if let Some(shared) = shared {
        // others wait while it is added to
        let pieces: HashMap<usize, csg::Piece> = each(&packed, |_| true, |s| csg::Piece::new(s.desc, &s.vertices, &s.indices));
        shared.with(&mut |b| {
            for (id, c) in ids.iter_mut().flatten().zip(packed.iter().flatten()) {
                *id = c.objects.iter().map(|o| b.add_piece(&pieces[&address(o.shape)])).collect();
            }
        });
    }
    let (collision, taken) = cell_collision(keys);
    let oc_stem = |key: u32| format!("{:08X}_{key:08X}_OC", cell & 0xFF_FFFF);
    let meshes = keys
        .par_iter()
        .zip(packed.par_iter().zip(&ids))
        .map(|((key, refs), (cs, ids))| {
            let stem = oc_stem(*key);
            let (bytes, shapes, collisions) = oc_file(&stem, cs, ids, refs, &taken, false);
            CombinedMesh {
                key: *key,
                refs: refs.iter().map(|r| r.placed.form_id).collect(),
                file: file(&stem, bytes),
                shapes,
                objects: cs.iter().map(|c| c.objects.len()).sum(),
                collisions,
            }
        })
        .collect();
    let stem = format!("{:08X}_Physics", cell & 0xFF_FFFF);
    let collision = collision.finish();
    let mut ps4: Vec<File> = Vec::new();
    if join.ps4 {
        ps4.par_extend(keys.par_iter().zip(&packed).map(|((key, refs), cs)| {
            let stem = oc_stem(*key);
            file(&stem, oc_file(&stem, cs, &vec![None; cs.len()], refs, &taken, true).0)
        }));
        let laid_out = collision.as_ref().map(|(system, origin)| (layout::for_ps4(system).expect("shapes of systems that could be laid out"), *origin));
        ps4.push(file(&stem, physics_file(&stem, laid_out)));
        ps4.iter_mut().for_each(|f| f.path.insert_str(0, PS4));
    }
    Precombines { cell, meshes, physics: file(&stem, physics_file(&stem, collision)), ps4, passed_over: Vec::new() }
}

/// The `_physics.nif` of a cell, with what [`Compound::finish`] gives.
fn physics_file(stem: &str, collision: Option<(Vec<u8>, [f32; 3])>) -> Vec<u8> {
    let mut w = Writer::default();
    let root = w.push("NiNode", Vec::new());
    let name = w.string(stem);
    let mut nb = Vec::new();
    if let Some((system, origin)) = collision {
        let flags = w.push("BSXFlags", Vec::new());
        let mut fb = Vec::new();
        put_u32(&mut fb, w.string("BSX"));
        put_u32(&mut fb, HAVOK);
        w.set(flags, fb);
        let object = w.push("bhkNPCollisionObject", Vec::new());
        let system = w.push("bhkPhysicsSystem", system);
        let mut ob = Vec::new();
        put_u32(&mut ob, root);
        ob.extend_from_slice(&ACTIVE.to_le_bytes());
        put_u32(&mut ob, system);
        put_u32(&mut ob, 0);
        w.set(object, ob);
        put_placed_node(&mut nb, name, &[flags], 0x000E, (&IDENTITY, origin.map(|v| v * UNITS), 1.0), object, &[]);
    } else {
        put_node(&mut nb, name, &[], 0x000E, [0.0; 3], &[]);
    }
    w.set(root, nb);
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_keys() {
        assert_eq!(material_key("Materials\\Interiors\\A.BGSM"), "interiors\\a.bgsm");
        assert_eq!(material_key("C:/Projects/Fallout4/Build/PC/Data/materials/x/y.bgsm"), "x\\y.bgsm");
        assert_eq!(material_key("interiors\\b.bgsm"), "interiors\\b.bgsm");
    }

    #[test]
    fn oc_paths() {
        assert_eq!(oc_path("Fallout4.esm", 0xDE24, 0x0971F8CA), "meshes\\precombined\\0000de24_0971f8ca_oc.nif");
        assert_eq!(oc_path("DLCNukaWorld.esm", 0x0600_3151, 0x1F475F65), "meshes\\precombined\\dlcnukaworld.esm\\00003151_1f475f65_oc.nif");
    }

    #[test]
    fn optimized_shapes_keep_their_triangles() {
        // a strip of quads with vertices of their own, then its first quad as a second level
        let quad = |x: u16| [[x, 0], [x + 1, 0], [x, 1], [x + 1, 1]];
        let corners: Vec<[u16; 2]> = (0..50).flat_map(quad).collect();
        let indices: Vec<u16> = (0..50).chain([0]).flat_map(|q| [0, 1, 2, 2, 1, 3].map(|i| 4 * q + i)).collect();
        let mut shape = Shape {
            to_model: Transform::IDENTITY,
            desc: 1 << 44 | 1,
            vertices: corners.iter().flatten().flat_map(|v| v.to_le_bytes()).collect(),
            positions: corners.iter().map(|&[x, y]| [x.into(), y.into(), 0.0]).collect(),
            indices,
            lods: [100, 2, 0],
            look: Look {
                shader_type: String::new(),
                shader_name: String::new(),
                lead: Vec::new(),
                shader: Vec::new(),
                wet: None,
                texture_set: None,
                alpha: None,
            },
            leaf: false,
        };
        let triangles = |s: &Shape, of: std::ops::Range<usize>| {
            let mut t: Vec<[[u8; 4]; 3]> = s.indices[of]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let mut t = t.map(|i| s.vertices[4 * i as usize..][..4].try_into().unwrap());
                    let first = (0..3).min_by_key(|&k| t[k]).unwrap();
                    t.rotate_left(first);
                    t
                })
                .collect();
            t.sort_unstable();
            t
        };
        let before = [triangles(&shape, 0..300), triangles(&shape, 300..306)];
        shape.optimize();
        assert_eq!([triangles(&shape, 0..300), triangles(&shape, 300..306)], before);
        assert_eq!((shape.positions.len(), shape.vertices.len()), (102, 408));
    }

    struct Files(HashMap<String, Vec<u8>>);

    impl AssetSource for Files {
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).cloned()
        }
    }

    /// A model of one node at `scale` with a physics system no code can scale, and a block of type `extra`.
    fn collision_model(scale: f32, extra: Option<&str>) -> Vec<u8> {
        let mut w = Writer::default();
        let root = w.push("NiNode", Vec::new());
        let object = w.push("bhkNPCollisionObject", Vec::new());
        let system = w.push("bhkPhysicsSystem", vec![0; 8]);
        let mut o = Vec::new();
        put_u32(&mut o, root);
        o.extend_from_slice(&0x81u16.to_le_bytes());
        put_u32(&mut o, system);
        put_u32(&mut o, 0);
        w.set(object, o);
        let name = w.string("root");
        let mut n = Vec::new();
        put_placed_node(&mut n, name, &[], 0xE, (&IDENTITY, [0.0; 3], scale), object, &[]);
        w.set(root, n);
        if let Some(ty) = extra {
            w.push(ty, Vec::new());
        }
        w.finish()
    }

    #[test]
    fn a_controller_without_effect_keeps_nothing_apart() {
        const UNSET: f32 = -f32::MAX;
        let model = |pose: [f32; 8], data: u32| {
            let mut w = Writer::default();
            let node = w.push("NiNode", Vec::new());
            let name = w.string("node");
            let mut n = Vec::new();
            put_placed_node(&mut n, name, &[], 0xE, (&IDENTITY, [3.0, 0.0, 0.0], 2.0), NONE, &[]);
            w.set(node, n);
            let mut keys = Vec::new();
            pose.iter().for_each(|&v| put_f32(&mut keys, v));
            put_u32(&mut keys, data);
            let keys = w.push("NiTransformInterpolator", keys);
            let mut c = Vec::new();
            put_u32(&mut c, NONE);
            c.extend_from_slice(&0x4Cu16.to_le_bytes());
            [1.0, 0.0, 0.0, 0.0].iter().for_each(|&v| put_f32(&mut c, v));
            [node, keys].iter().for_each(|&v| put_u32(&mut c, v));
            w.push("NiTransformController", c);
            apart(&Nif::parse(&w.finish()).unwrap())
        };
        let pose = |k: usize, v: f32| std::array::from_fn(|i| if i == k { v } else { UNSET });
        assert_eq!(model([UNSET; 8], NONE), Ok(()));
        assert_eq!(model(pose(7, 2.0), NONE), Ok(()));
        for (pose, data) in [(pose(7, 1.0), NONE), (pose(0, 3.0), NONE), (pose(3, 1.0), NONE), ([UNSET; 8], 0)] {
            assert_eq!(model(pose, data), Err("NiTransformController".to_owned()));
        }
    }

    #[test]
    fn a_models_root_is_not_placed() {
        let turn = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let mut w = Writer::default();
        let [root, node, tri] = ["NiNode", "NiNode", "BSTriShape"].map(|ty| w.push(ty, Vec::new()));
        let [object, of_shape] = [(); 2].map(|()| w.push("bhkNPCollisionObject", Vec::new()));
        let system = w.push("bhkPhysicsSystem", vec![0; 8]);
        let mut o = Vec::new();
        put_u32(&mut o, node);
        o.extend_from_slice(&0x81u16.to_le_bytes());
        [system, 0].iter().for_each(|&v| put_u32(&mut o, v));
        w.set(object, o.clone());
        o[..4].copy_from_slice(&tri.to_le_bytes());
        w.set(of_shape, o);
        let name = w.string("node");
        let mut n = Vec::new();
        put_placed_node(&mut n, name, &[], 0xE, (&turn, [5.0, 0.0, 0.0], 1.0), NONE, &[node]);
        w.set(root, n);
        let mut n = Vec::new();
        put_placed_node(&mut n, name, &[], 0xE, (&turn, [0.0, 7.0, 0.0], 1.0), object, &[tri]);
        w.set(node, n);
        let mut t = Vec::new();
        put_placed_node(&mut t, name, &[], 0xE, (&IDENTITY, [2.0, 0.0, 0.0], 1.0), of_shape, &[]);
        t.truncate(t.len() - 4);
        [0.0, 0.0, 0.0, 1.0].iter().for_each(|&v| put_f32(&mut t, v));
        [NONE; 3].iter().for_each(|&v| put_u32(&mut t, v));
        t.extend_from_slice(&(1u64 << 44 | 2).to_le_bytes());
        put_u32(&mut t, 1);
        t.extend_from_slice(&3u16.to_le_bytes());
        put_u32(&mut t, 30);
        for v in [[0.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0f32]] {
            v.iter().for_each(|&c| t.extend_from_slice(&half(c).to_le_bytes()));
        }
        [0u16, 1, 2].iter().for_each(|i| t.extend_from_slice(&i.to_le_bytes()));
        w.set(tri, t);

        let bytes = w.finish();
        let nif = NifFile::load(&bytes[..], None).unwrap();
        let shapes: Vec<Transform> = drawn_shapes(&nif).map(|d| d.transform).collect();
        let [x] = &shapes[..] else { panic!("{} shapes", shapes.len()) };
        assert_eq!(x.rotation.rows.map(|r| [r.x, r.y, r.z]), turn);
        assert_eq!([x.translation.x, x.translation.y, x.translation.z], [0.0, 9.0, 0.0]);
        let mut m = Model { shapes: Vec::new(), bounds: Vec::new(), collision: Vec::new(), systems: Vec::new(), statics: Vec::new(), whole: Ok(()), assembled: false };
        walk(&Nif::parse(&bytes).unwrap(), 0, (IDENTITY, [0.0; 3], 1.0), &mut m, &mut HashMap::new(), 0).unwrap();
        let [c, of_shape] = &m.collision[..] else { panic!("{} collision objects", m.collision.len()) };
        assert_eq!((c.rot, c.t, c.system), (turn, [0.0, 7.0, 0.0], 0));
        assert_eq!((of_shape.rot, of_shape.t, of_shape.system), (turn, [0.0, 9.0, 0.0], 0));
    }

    #[test]
    fn only_whole_references_are_selected() {
        let src = Files(HashMap::from([
            ("meshes\\plain.nif".to_owned(), collision_model(1.0, None)),
            ("meshes\\inner.nif".to_owned(), collision_model(2.0, None)),
            ("meshes\\moving.nif".to_owned(), collision_model(1.0, Some("NiTransformController"))),
            ("meshes\\facing.nif".to_owned(), collision_model(1.0, Some("NiBillboardNode"))),
            ("meshes\\broken.nif".to_owned(), b"not a nif".to_vec()),
        ]));
        let model = |path: &str| scene::Model { path: path.into(), ..Default::default() };
        let models = ["plain.nif", "inner.nif", "moving.nif", "broken.nif", "missing.nif", "facing.nif"].map(model);
        let [plain, inner, moving, broken, missing, facing] = &models;
        let placed = |form_id, model, scale, ref_flags| Placed {
            listed: false,
            form_id,
            facts: RefFacts { static_base: true, ref_flags, ..Default::default() },
            placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale },
            model,
            remap: None,
            leaf: None,
        };
        let refs = [
            placed(1, plain, 1.0, 0),
            placed(2, plain, 2.0, 0),
            placed(3, inner, 1.0, 0),
            placed(4, inner, 0.5, 0),
            placed(5, moving, 1.0, 0),
            placed(6, broken, 1.0, 0),
            placed(7, missing, 1.0, 0),
            placed(8, plain, 1.0, 0x400),
            placed(9, facing, 1.0, 0),
        ];
        let loaded = Models::load(&refs, &src);
        let selected = select(&refs, &loaded, false);
        let taken: Vec<u32> = selected.iter().flatten().map(|r| r.placed().form_id).collect();
        assert_eq!(taken, [1, 3]);
        let why: Vec<&str> = selected.iter().filter_map(|r| r.as_ref().err()).map(String::as_str).collect();
        assert!(why[0].starts_with("scaled with collision") && why[1].starts_with("scaled with collision"), "{why:?}");
        assert_eq!(why[2], "model: NiTransformController");
        // systems that cannot be read cannot be laid out anew
        let for_ps4 = select(&refs, &loaded, true);
        assert!(for_ps4[0].as_ref().is_err_and(|why| why.starts_with("collision for the PS4")) && for_ps4.iter().all(Result::is_err));
        assert!(why[3].starts_with("model: broken.nif: nif:"), "{why:?}");
        assert_eq!(why[4..], ["model: missing.nif: not found", "persistent", "model: NiBillboardNode"]);

        let mut listed = refs.clone();
        listed.iter_mut().for_each(|r| r.listed = true);
        listed[0].facts.ref_flags = 0x20;
        let loaded_listed = Models::load(&listed, &src);
        let taken: Vec<u32> = select(&listed, &loaded_listed, false).iter().flatten().map(|r| r.placed().form_id).collect();
        assert_eq!(taken, [3, 5, 8, 9]);

        let taken: Vec<Selected> = selected.into_iter().flatten().collect();
        let built = build(0x1234, "Fallout4.esm", &[(7, taken)], None, &Join::default(), None);
        let [mesh] = &built.meshes[..] else { panic!("{} meshes", built.meshes.len()) };
        assert_eq!((mesh.key, &mesh.refs[..], mesh.collisions), (7, &[1, 3][..], 2));
        assert_eq!(mesh.file.path, oc_path("Fallout4.esm", 0x1234, 7));
        assert_eq!(built.physics.path, "meshes\\precombined\\00001234_physics.nif");
        assert_eq!(built.uncombined(&[4, 3, 9]), [4, 9]);

        let place = Place::Exterior { grid: (0, 0), floor: 0.0 };
        let (built, apart) = combine(0x1234, "Fallout4.esm", &place, &refs, &src, None, &Join::default());
        let mut all: Vec<u32> = built.meshes.iter().flat_map(|m| m.refs.clone()).collect();
        all.sort_unstable();
        assert_eq!(all, [1, 3]);
        assert_eq!(apart.iter().map(|a| a.form_id).collect::<Vec<_>>(), [2, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn a_collection_without_a_file_is_made_of_its_parts() {
        let src = Files(HashMap::from([
            ("meshes\\plain.nif".to_owned(), collision_model(1.0, None)),
            ("meshes\\moving.nif".to_owned(), collision_model(1.0, Some("NiTransformController"))),
            ("meshes\\broken.nif".to_owned(), b"not a nif".to_vec()),
        ]));
        let at = |x: f32, scale: f32| Placement { pos: [x, 0.0, 0.0], rot: [0.0, 0.0, 0.5], scale };
        let model = |path: &str, parts: &[(&str, &[Placement])]| scene::Model {
            path: path.into(),
            parts: parts.iter().map(|&(p, at)| scene::Piece::new(p.into(), None, None, at)).collect(),
            ..Default::default()
        };
        let models = [
            model("a", &[("plain.nif", &[at(100.0, 1.0), at(300.0, 1.0)])]),
            model("b", &[("plain.nif", &[at(0.0, 1.0)]), ("moving.nif", &[at(0.0, 1.0)])]),
            model("c", &[("plain.nif", &[at(0.0, 1.0)]), ("gone.nif", &[at(0.0, 1.0)])]),
            model("broken.nif", &[("plain.nif", &[at(0.0, 1.0)])]),
            model("plain.nif", &[("plain.nif", &[at(50.0, 1.0)])]),
        ];
        let refs: Vec<Placed> = (1..)
            .zip(&models)
            .map(|(form_id, model)| Placed {
                listed: false,
                form_id,
                facts: RefFacts { static_base: true, ..Default::default() },
                placement: at(1000.0, 1.0),
                model,
                remap: None,
                leaf: None,
            })
            .collect();
        let loaded = Models::load(&refs, &src);
        let selected = select(&refs, &loaded, false);
        let why: Vec<Option<&str>> = selected.iter().map(|r| r.as_ref().err().map(String::as_str)).collect();
        assert_eq!(why[..3], [None, Some("model: part moving.nif: NiTransformController"), Some("model: c: part gone.nif: not found")]);
        assert!(why[3].is_some_and(|why| why.starts_with("model: broken.nif: nif:")) && why[4].is_none(), "{why:?}");

        let made = selected[0].as_ref().unwrap();
        assert_eq!(made.model.collision.iter().map(|c| (c.t, c.s, c.system)).collect::<Vec<_>>(), [([100.0, 0.0, 0.0], 1.0, 0), ([300.0, 0.0, 0.0], 1.0, 1)]);
        assert_eq!((made.model.collision[0].rot, made.systems.len()), (at(0.0, 1.0).matrix(), 2));
        // with a file, that is what counts
        assert_eq!(selected[4].as_ref().unwrap().model.collision.iter().map(|c| c.t).collect::<Vec<_>>(), [[0.0; 3]]);
    }

    #[test]
    fn collections_are_drawn_by_their_parts_while_those_match() {
        let shaped = |positions: Vec<[f32; 3]>| {
            let n = positions.len() as u16;
            let shape = Shape { positions, indices: (0..n).collect(), lods: [u32::from(n) / 3, 0, 0], ..shape("a") };
            Arc::new(Ok(Model { whole: Ok(()), assembled: false, shapes: vec![shape], bounds: Vec::new(), collision: Vec::new(), systems: Vec::new(), statics: Vec::new() }))
        };
        let corner = vec![[0.0; 3], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        let at = |x: f32, scale: f32| Placement { pos: [x, 0.0, 0.0], rot: [0.0, 0.0, 0.5], scale };
        let placements = [at(100.0, 1.0), at(300.0, 2.0)];
        let merged: Vec<[f32; 3]> = placements.iter().flat_map(|p| corner.iter().map(|&v| p.apply(&p.matrix(), v))).collect();
        let models = Models { files: HashMap::from([("part".to_owned(), shaped(corner)), ("scol".to_owned(), shaped(merged.clone()))]), materials: Arc::default(), lost: Arc::default() };
        let drawn = |placements: &[Placement]| {
            let model = scene::Model { path: "scol".into(), parts: [scene::Piece::new("part".into(), None, None, placements)].into(), ..Default::default() };
            let file = (*models.files["scol"]).as_ref().unwrap();
            pieces(&model, file, &models, None, false).iter().map(|p| (p.shape.positions.len(), p.at.map(|a| a.pos[0]))).collect::<Vec<_>>()
        };
        assert_eq!(drawn(&placements), [(3, Some(100.0)), (3, Some(300.0))]);
        assert_eq!(drawn(&placements[..1]), [(6, None)]);
        assert_eq!(drawn(&[at(100.0, 1.0), at(320.0, 2.0)]), [(6, None)]);
        assert_eq!(drawn(&[]), [(6, None)]);
        let made = Model { assembled: true, shapes: Vec::new(), ..(*models.files["scol"]).clone().unwrap() };
        let model = scene::Model { path: "scol".into(), parts: [scene::Piece::new("part".into(), None, None, &placements)].into(), ..Default::default() };
        assert_eq!(pieces(&model, &made, &models, None, false).iter().map(|p| p.at.unwrap().pos[0]).collect::<Vec<_>>(), [100.0, 300.0]);

        // white colours of the merged shape change nothing, others do
        let part = &(*models.files["part"]).as_ref().unwrap().shapes[0];
        let whole = &(*models.files["scol"]).as_ref().unwrap().shapes[0];
        fn with(shape: &Shape, at: Option<Placement>) -> Piece<'_> {
            Piece { shape, look: Look::shadow(false), palette: 0.0, at }
        }
        let parts = placements.map(|p| with(part, Some(p)));
        for (tint, same) in [(0xFF, true), (0x59, false)] {
            let vertices = [[tint, tint, tint, 0xFF]; 6].concat();
            let coloured = whole.with_vertices(1 | COLOURS << 44, vertices);
            assert_eq!(alike(&[with(&coloured, None)], &parts), same);
        }

        // in a turned collection, where the merged shape puts them
        let r = Placement { pos: [5.0, 6.0, 7.0], rot: [0.3, -1.1, 2.0], scale: 1.5 };
        for (p, whole) in placements.iter().zip(merged.chunks(3)) {
            for (a, &b) in Spot::of(&r).with(&Spot::of(p)).placed(part).iter().zip(whole) {
                let b = r.apply(&r.matrix(), b);
                assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-2), "{a:?} {b:?}");
            }
        }
    }

    fn along(x: f32) -> Spot {
        Spot { t: [x, 0.0, 0.0], ..Spot::ORIGIN }
    }

    fn shape(name: &str) -> Shape {
        let mut look = Look { shader_type: String::new(), shader_name: String::new(), lead: Vec::new(), shader: vec![0; 200], wet: None, texture_set: None, alpha: None };
        look.shader[150] = name.as_bytes()[0];
        let positions = vec![[0.0; 3], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        Shape { to_model: Transform::IDENTITY, desc: 0, vertices: Vec::new(), positions, indices: vec![0, 1, 2], lods: [1, 0, 0], look, leaf: false }
    }

    #[test]
    fn chunks_of_one_look_join_across_keys() {
        let (a, b) = (shape("a"), shape("b"));
        let chunk = |sh: &'static Shape, x: f32| Chunk {
            look: sh.look.clone(),
            palette: 0.0,
            leaf: [0.0; 2],
            desc: 0,
            objects: vec![Object { shape: sh, instances: vec![instance(&along(x), sh, 0.0)] }],
        };
        let (a, b): (&'static Shape, &'static Shape) = (Box::leak(Box::new(a)), Box::leak(Box::new(b)));
        let keys = [1, 2, crate::keys::SMALL_BIT | 3, 4];
        let packed = || vec![vec![chunk(a, 0.0)], vec![chunk(a, 500.0)], vec![chunk(a, 600.0)], vec![chunk(b, 0.0), chunk(a, 3000.0)]];
        let sizes = |join: Join| {
            let out = joined(&keys, packed(), &join, None);
            assert!(out.iter().all(|k| !k.is_empty()) || out.iter().map(Vec::len).sum::<usize>() < keys.len());
            let mut n: Vec<usize> = out.iter().flatten().map(|c| c.objects.iter().map(|o| o.instances.len()).sum()).collect();
            n.sort_unstable();
            n
        };
        assert_eq!(sizes(Join { side: 1000.0, small: true, ..Join::default() }), [1, 1, 1, 2]);
        assert_eq!(sizes(Join { side: 1000.0, ..Join::default() }), [1, 1, 1, 2]);
        assert_eq!(sizes(Join { side: 9999.0, small: true, ..Join::default() }), [1, 1, 3]);
        assert_eq!(sizes(Join { side: 9999.0, small: true, free: 1000.0, load: 5000.0, ..Join::default() }), [1, 1, 1, 2]);

        // what was in another key is in no small key: one left empty takes back its own
        let small = crate::keys::SMALL_BIT;
        let join = Join { side: 9999.0, small: true, ..Join::default() };
        let count = |keys: &[u32], packed: Vec<Vec<Chunk<'static>>>| joined(keys, packed, &join, None).iter().map(Vec::len).collect::<Vec<_>>();
        assert_eq!(count(&[small | 1, 2, small | 3], vec![vec![chunk(a, 0.0)], vec![chunk(a, 500.0), chunk(b, 0.0)], vec![chunk(a, 600.0)]]), [1, 2, 1]);
        assert_eq!(count(&[small | 1, 2, small | 3], vec![vec![chunk(a, 0.0), chunk(b, 0.0)], vec![chunk(a, 500.0)], vec![chunk(a, 600.0)]]), [1, 1, 1]);
        let out = joined(&[small | 1, 2], vec![vec![chunk(a, 0.0), chunk(b, 0.0)], vec![chunk(a, 500.0)]], &join, None);
        assert_eq!(out.iter().map(|k| k.iter().map(|c| c.objects[0].instances.len()).collect()).collect::<Vec<Vec<_>>>(), [vec![1], vec![2]]);
        assert_eq!(count(&[small | 1, 2, small | 3], vec![vec![chunk(a, 0.0), chunk(b, 0.0)], vec![], vec![chunk(a, 600.0)]]), [1, 0, 1]);
        assert_eq!(count(&[small | 1, 2, small | 3], vec![vec![chunk(a, 0.0), chunk(a, 20000.0)], vec![chunk(b, 0.0), chunk(b, 20000.0)], vec![]]), [1, 2, 1]);
    }

    #[test]
    fn solid_chunks_cast_through_stand_ins() {
        let mut look = Look::shadow(false);
        look.unhide();
        let mut a = shape("a");
        a.look = look.clone();
        a.desc = 0x0003_b000_0543_0206;
        a.vertices = (0..3u8).flat_map(|v| [[v; 20], [0x80; 20]].concat().into_iter().take(24)).collect();
        let place = instance(&along(5.0), &a, 0.0);
        let mut c = Chunk { look, palette: 0.0, leaf: [1.0; 2], desc: a.desc, objects: vec![Object { shape: &a, instances: vec![place] }] };
        plain(&mut c);
        assert_eq!((c.leaf, caster(&c, false)), ([0.0; 2], Some(Look::shadow(false))));
        let packed = vec![vec![c]];
        let bare = [each(&packed, |_| true, |s| s.bare(false)), Remade::new()];
        let made = stand_ins(&packed[0], &bare, true, false);
        let [s] = &made[..] else { panic!("{} stand-ins", made.len()) };
        assert!(s.look.shadow_only() && caster(s, true).is_none());
        assert_eq!((s.desc, s.vertices(), s.lods()), (BARE, 3, packed[0][0].lods()));
        assert_eq!(s.objects[0].shape.vertices.len(), 60);
        let mut quiet = packed[0][0].look.clone();
        quiet.uncast();
        assert_eq!(quiet.caster(true), None);
    }

    #[test]
    fn slim_shapes_hold_places_and_no_spare_triangles() {
        let mut a = shape("a");
        a.desc = BARE;
        a.positions = vec![[0.0; 3], [8.0, 0.0, 0.0], [0.0, 8.0, 0.0], [0.0; 3], [16.0, 0.0, 0.0]];
        let vertex = |(n, p): (usize, &[f32; 3])| [p.map(half).map(u16::to_le_bytes).concat(), vec![0; 6], vec![n as u8 % 3; 8]].concat();
        a.vertices = a.positions.iter().enumerate().flat_map(vertex).collect();
        // one triangle, itself by other vertices, its back, and one without area
        a.indices = vec![0, 1, 2, 1, 2, 3, 0, 2, 1, 0, 1, 4];
        a.lods = [1, 3, 0];
        let s = a.slim(false);
        assert_eq!((s.desc, s.lods, s.positions.len(), s.vertices.len()), (CASTER, [1, 1, 0], 3, 36));
        let u = a.slim(true);
        assert_eq!((u.desc, u.lods, u.positions.len(), u.vertices.len()), (CASTER_UVS, [1, 1, 0], 3, 48));
        assert_eq!(shift_desc(CASTER, 2), 0x0041_b000_0044_0405);
        assert_eq!(shift_desc(CASTER_UVS, 2), 0x0041_b000_0055_0406);
    }

    #[test]
    fn instances_far_apart_are_grouped_apart() {
        let a = shape("a");
        let at = |x: f32| (0, &a, instance(&along(x), &a, 0.0));
        let sizes = |draw: f32| {
            let mut n: Vec<usize> = compact(vec![at(0.0), at(2000.0), at(20.0)], draw, CASCADES).iter().map(Vec::len).collect();
            n.sort_unstable();
            n
        };
        assert_eq!((sizes(0.01), sizes(100.0)), (vec![1, 2], vec![3]));
    }

    #[test]
    fn shapes_with_vertex_alpha_keep_their_look() {
        let mut a = shape("a");
        a.desc = 0x0003_b000_0543_0206;
        a.vertices = vec![0xFF; 72];
        let chunk = |a: &'static Shape| Chunk { look: a.look.clone(), palette: 0.0, leaf: [0.0; 2], desc: a.desc, objects: vec![Object { shape: a, instances: Vec::new() }] };
        let known: HashSet<Drawn> = [(a.look.coloured(true).drawn(), [0; 2], a.desc)].into();
        let mut faint = a.clone();
        faint.vertices[23] = 0x42;
        let (a, faint): (&'static Shape, &'static Shape) = (Box::leak(Box::new(a)), Box::leak(Box::new(faint)));
        assert_eq!(recoloured(&chunk(a), &known), Some(a.look.coloured(true)));
        assert_eq!(recoloured(&chunk(faint), &known), None);
    }

    #[test]
    fn colours_added_are_white() {
        let mut a = shape("a");
        a.desc = 0x0001_b000_0043_0205;
        a.vertices = vec![7; 60];
        assert!(!a.vertex_alpha());
        let c = a.coloured();
        assert_eq!(c.desc, 0x0003_b000_0543_0206);
        assert_eq!((c.vertices.len(), &c.vertices[20..24], c.vertex_alpha()), (72, &[0xFF; 4][..], false));
    }

    #[test]
    fn halves_round_trip() {
        for v in [0.0f32, 1.0, -2.5, 0.333, 1000.0, 65504.0, 1e-5] {
            let back = from_half(half(v));
            assert!((back - v).abs() <= v.abs() / 1000.0 + 1e-7, "{v} -> {back}");
        }
        assert_eq!(half(1e9), 0x7BFF);
    }

    #[test]
    fn descriptors_widen_and_narrow() {
        assert_eq!(shift_desc(0x0003_b000_0543_0206, 2), 0x0043_b000_0765_0408);
        assert_eq!(shift_desc(0x0043_b000_0765_0408, -2), 0x0003_b000_0543_0206);
        assert_eq!(shift_desc(0x0001_b000_0043_0205, 2), 0x0041_b000_0065_0407);
    }
}
