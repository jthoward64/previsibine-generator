// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The objects a tome lists: the shapes of a cell's combined meshes and its physics references (XPRI).

use std::collections::HashMap;

use std::io;

use rayon::prelude::*;

use crate::asset::AssetSource;
use crate::csg::Csg;
use crate::material;
use crate::nifraw::{Geometry, Nif, PackedGeometry, PackedObject, Shader};

use crate::scene::{Mesh, Model, Placement, Tri};

/// Id of the `n`th shape of a cell's combined meshes.
pub fn combined_id(n: u32) -> u32 {
    0xFD00_0000 | n
}

/// A reference whose model went into a combined mesh.
pub struct Source<'a> {
    pub placement: Placement,
    pub mesh: &'a Mesh,
}

/// A reference the tome lists by its FormID.
pub struct PhysicsRef<'a> {
    pub form_id: u32,
    pub placement: Placement,
    /// Base object bounds, min xyz then max xyz.
    pub obnd: [f32; 6],
    /// Furniture is bounded by its model's triangles alone, everything else by its object bounds too.
    pub furniture: bool,
    pub mesh: Option<&'a Mesh>,
}

#[derive(Clone, Copy)]
struct Bounds([f32; 3], [f32; 3]);

impl Bounds {
    const EMPTY: Self = Self([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);

    fn add(&mut self, p: [f32; 3]) {
        for k in 0..3 {
            self.0[k] = self.0[k].min(p[k]);
            self.1[k] = self.1[k].max(p[k]);
        }
    }

    fn is_empty(&self) -> bool {
        self.0[0] > self.1[0]
    }

    fn target(self, id: u32) -> uvd::Target {
        uvd::Target { aabb: self.aabb(), id, cull_distance: None }
    }

    /// The furthest a side of the one is from that of the other.
    fn apart(&self, other: &Self) -> f32 {
        (0..3).map(|k| (self.0[k] - other.0[k]).abs().max((self.1[k] - other.1[k]).abs())).fold(0.0, f32::max)
    }

    fn aabb(self) -> uvd::Aabb {
        uvd::Aabb { min: self.0, max: self.1 }
    }
}

/// A placement of a combined mesh object.
pub struct Instance {
    /// World position of `v` is `rows * v * scale + pos`.
    pub rows: [[f32; 3]; 3],
    pub scale: f32,
    pub pos: [f32; 3],
    /// The source and its part whose geometry is placed, when found.
    pub part: Option<(usize, usize)>,
    /// The box of the object's own geometry (inline, or in one of the given `.csg`s) as placed, else of the matched
    /// part's, else of the instance's bounding sphere; empty when none of it is inside the clip.
    pub bounds: ([f32; 3], [f32; 3]),
    /// The same, whatever the clip.
    pub whole: ([f32; 3], [f32; 3]),
}

/// Of each shape of `nifs`, numbered as [`combined`] numbers targets, whether only shadow passes draw it.
pub fn shadow_only(nifs: &[&[u8]]) -> io::Result<Vec<bool>> {
    let per_file: Vec<Vec<bool>> = nifs.par_iter().map(|bytes| Nif::parse(bytes)?.shadow_only()).collect::<io::Result<_>>()?;
    Ok(per_file.into_iter().flatten().collect())
}

/// Of each shape of `nifs`, numbered as [`combined`] numbers targets, whether both sides of its triangles are drawn.
pub fn two_sided(nifs: &[&[u8]], src: &dyn AssetSource) -> io::Result<Vec<bool>> {
    let shaders: Vec<Vec<Vec<Shader>>> = nifs.par_iter().map(|bytes| Nif::parse(bytes)?.packed_shaders()).collect::<io::Result<_>>()?;
    let shaders: Vec<Option<Shader>> = shaders.into_iter().flatten().map(|s| s.into_iter().next()).collect();
    let model = Model::default();
    let mut files: Vec<String> = shaders.iter().flatten().flat_map(|s| model.materials(&s.name)).collect();
    files.sort_unstable();
    files.dedup();
    let known: HashMap<&String, bool> = files.iter().zip(src.read_all(&files)).filter_map(|(f, b)| Some((f, material::header(&b?)?.two_sided))).collect();
    // as the shader has it where there is no material to say
    let of = |s: &Shader| model.materials(&s.name).iter().find_map(|m| known.get(m).copied()).unwrap_or(s.flags[1] & 0x10 != 0);
    Ok(shaders.iter().map(|s| s.as_ref().is_none_or(of)).collect())
}

/// The source and part of each piece of geometry a target is made of, where found.
pub type Parts = Vec<Option<(usize, usize)>>;

/// A shape's target, its box whatever the clip, the parts it places and what [`unmatched`] has of it.
pub type Combined = (uvd::Target, uvd::Aabb, Parts, Vec<Tri>);

/// Targets for the shapes of a cell's combined meshes, each with the parts it places and what [`unmatched`] has of it, numbered across `nifs` in the order given (the cell's
/// XCRI order, which the game numbers by) and block order within each. A shape's box is that of its instances'
/// [`Instance::bounds`], and [`Instance::whole`] whatever the clip.
pub fn combined(nifs: &[&[u8]], sources: &[Source], csgs: &[Csg], clip: Option<Clip>, shadow: &[bool]) -> io::Result<Vec<Combined>> {
    let shapes = instances(nifs, sources, csgs, clip)?;
    let mut own = unmatched(nifs, &shapes, csgs, shadow)?;
    Ok(shapes
        .into_iter()
        .enumerate()
        .map(|(n, shape)| {
            let around = |of: fn(&Instance) -> ([f32; 3], [f32; 3])| {
                let mut b = Bounds::EMPTY;
                for (lo, hi) in shape.iter().map(of).filter(|b| !Bounds(b.0, b.1).is_empty()) {
                    b.add(lo);
                    b.add(hi);
                }
                b
            };
            (n, around(|i| i.bounds), around(|i| i.whole), shape.iter().map(|i| i.part).collect(), own.remove(&n).unwrap_or_default())
        })
        .filter(|(_, b, ..)| !b.is_empty())
        .map(|(n, b, whole, parts, own)| (b.target(combined_id(n as u32)), whole.aabb(), parts, own))
        .collect())
}

/// By shape, but for those of `shadow`, the triangles as placed of its instances without a part, or with one that is an instance's of another
/// shape too: a wall and the decal copied from it both find the wall.
fn unmatched(nifs: &[&[u8]], shapes: &[Vec<Instance>], csgs: &[Csg], shadow: &[bool]) -> io::Result<HashMap<usize, Vec<Tri>>> {
    // the one shape with a part, none for more
    let mut with: HashMap<(usize, usize), Option<usize>> = HashMap::new();
    for (n, part) in shapes.iter().enumerate().filter(|(n, _)| !shadow[*n]).flat_map(|(n, s)| s.iter().filter_map(move |i| Some((n, i.part?)))) {
        with.entry(part).and_modify(|w| *w = w.filter(|&w| w == n)).or_insert(Some(n));
    }
    let wanted: Vec<Vec<bool>> = shapes.iter().zip(shadow).map(|(s, &shadow)| s.iter().map(|i| !shadow && i.part.is_none_or(|p| with[&p].is_none())).collect()).collect();
    if !wanted.iter().flatten().any(|&w| w) {
        return Ok(HashMap::new());
    }
    let nifs: Vec<Nif> = nifs.par_iter().map(|bytes| Nif::parse(bytes)).collect::<io::Result<_>>()?;
    let first = nifs.iter().scan(0, |n, nif| Some(std::mem::replace(n, *n + nif.packed_count())));
    let of: Vec<(usize, &Nif)> = first.zip(&nifs).filter(|(n, nif)| wanted[*n..n + nif.packed_count()].iter().flatten().any(|&w| w)).collect();
    let placed = of.par_iter().map(|(first, nif)| {
        let mut out = Vec::new();
        for (n, objects) in (*first..).zip(nif.packed()?) {
            let (mut wanted, mut tris) = (wanted[n].iter(), Vec::new());
            for obj in &objects {
                let at: Vec<_> = obj.instances.iter().zip(wanted.by_ref()).filter(|(_, w)| **w).map(|(i, _)| i).collect();
                let shared;
                let g = match &obj.geometry {
                    PackedGeometry::Inline(g) => g,
                    PackedGeometry::Shared { file, offset } => match csgs.iter().find(|c| !at.is_empty() && c.file == *file) {
                        Some(c) => {
                            shared = c.geometry(*offset)?;
                            &shared
                        }
                        None => continue,
                    },
                };
                for i in at {
                    let place = |v: [f32; 3]| std::array::from_fn(|k| (0..3).map(|c| i.rows[k][c] * v[c]).sum::<f32>() * i.scale + i.t[k]);
                    tris.extend(g.triangles().map(|t| t.map(place)));
                }
            }
            if !tris.is_empty() {
                out.push((n, tris));
            }
        }
        Ok(out)
    });
    Ok(placed.collect::<io::Result<Vec<_>>>()?.into_iter().flatten().collect())
}

/// Whether `nif` has geometry in a file that is none of `csgs`.
pub(crate) fn lacks_geometry(nif: &[u8], csgs: &[Csg]) -> io::Result<bool> {
    Ok(Nif::parse(nif)?.shared_files()?.iter().any(|&file| !csgs.iter().any(|c| c.file == file)))
}

/// The instances of every shape of `nifs`, numbered as [`combined`] numbers targets, each matched to the part of
/// `sources` it places: the part with the object's triangle count and at least its vertices whose placed box centre is
/// nearest the instance's bounding sphere centre, within its radius; of equally near ones, that with the fewest vertices.
/// None where the object's geometry is known and its box more than [`APART`] from that part's.
/// `csgs` hold the geometry of shared objects; only geometry inside `clip` counts toward an instance's box.
pub fn instances(nifs: &[&[u8]], sources: &[Source], csgs: &[Csg], clip: Option<Clip>) -> io::Result<Vec<Vec<Instance>>> {
    instances_of(nifs, sources, csgs, clip, false, 0.0)
}

/// As [`instances`]; with `surface`, an object whose geometry is known is matched to the part with its area nearest where the
/// object's is and facing as it does, which tells parts of one box and triangle count apart. Parts are twins whose corners lie within `twins` units.
pub fn instances_of(nifs: &[&[u8]], sources: &[Source], csgs: &[Csg], clip: Option<Clip>, surface: bool, twins: f32) -> io::Result<Vec<Vec<Instance>>> {
    let finder = Finder::new(sources);
    let per_file: Vec<Vec<Vec<Instance>>> = nifs
        .par_iter()
        .map(|bytes| {
            Nif::parse(bytes)?.packed()?.iter().map(|objects| shape_instances(objects, sources, csgs, clip, &finder, surface)).collect()
        })
        .collect::<io::Result<_>>()?;
    let mut shapes: Vec<Vec<Instance>> = per_file.into_iter().flatten().collect();
    if surface {
        share_twins(&mut shapes, sources, twins);
    }
    Ok(shapes)
}

/// Spreads the instances matched to one part over that part's twins, those of its model with its very triangles: a decal's
/// mesh is often a copy of the wall's it lies on.
fn share_twins(shapes: &mut [Vec<Instance>], sources: &[Source], within: f32) {
    let mut users: HashMap<(usize, usize), Vec<(usize, usize)>> = HashMap::new();
    for (n, shape) in shapes.iter().enumerate() {
        for (k, part) in shape.iter().enumerate().filter_map(|(k, i)| Some((k, i.part?))) {
            users.entry(part).or_default().push((n, k));
        }
    }
    let corners = |s: usize, j: usize| {
        let mesh = sources[s].mesh;
        let mut all: Vec<[u32; 3]> = mesh.tris[mesh.parts[j].tris.clone()].iter().flatten().map(|v| v.map(f32::to_bits)).collect();
        all.sort_unstable();
        all
    };
    // each corner of the one has one of the other in reach
    let near = |s: usize, a: usize, b: usize| {
        let of = |j: usize| sources[s].mesh.tris[sources[s].mesh.parts[j].tris.clone()].as_flattened();
        let all = |a: &[[f32; 3]], b: &[[f32; 3]]| a.iter().all(|v| b.iter().any(|w| (0..3).all(|k| (v[k] - w[k]).abs() <= within)));
        within > 0.0 && all(of(a), of(b)) && all(of(b), of(a))
    };
    let crowded: Vec<_> = users.iter().filter(|(_, u)| u.len() > 1).map(|(p, u)| (*p, u.clone())).collect();
    for ((s, j), mut at) in crowded {
        let own = corners(s, j);
        let count = sources[s].mesh.parts[j].triangles;
        let twins = (0..sources[s].mesh.parts.len())
            .filter(|&t| t != j && sources[s].mesh.parts[t].triangles == count && !users.contains_key(&(s, t)) && (corners(s, t) == own || near(s, j, t)));
        at.sort_unstable();
        for (&(n, k), t) in at[1..].iter().zip(twins) {
            shapes[n][k].part = Some((s, t));
        }
    }
}

/// Finds the part of the sources a combined object was made from.
struct Finder<'a> {
    sources: &'a [Source<'a>],
    /// Each part's box as placed.
    boxes: Vec<Vec<Bounds>>,
    by_triangles: HashMap<usize, Vec<(usize, usize)>>,
}

impl<'a> Finder<'a> {
    fn new(sources: &'a [Source<'a>]) -> Self {
        let boxes = sources
            .par_iter()
            .map(|s| {
                let m = s.placement.matrix();
                s.mesh
                    .parts
                    .iter()
                    .map(|p| {
                        let mut b = Bounds::EMPTY;
                        p.vertices.iter().for_each(|v| b.add(s.placement.apply(&m, *v)));
                        b
                    })
                    .collect()
            })
            .collect();
        let mut by_triangles: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for (i, s) in sources.iter().enumerate() {
            for (j, p) in s.mesh.parts.iter().enumerate() {
                by_triangles.entry(p.triangles).or_default().push((i, j));
            }
        }
        Self { sources, boxes, by_triangles }
    }

    /// The part of `triangles` triangles about `centre` whose [`Area`] is the least apart from `at`.
    fn nearest(&self, triangles: usize, centre: [f32; 3], radius: f32, at: &Area) -> Option<(usize, usize)> {
        let score = |&(i, j): &(usize, usize)| {
            let b = self.boxes[i][j];
            let d: f32 = (0..3).map(|k| ((b.0[k] + b.1[k]) / 2.0 - centre[k]).powi(2)).sum();
            (d <= radius * radius).then(|| {
                let (s, m) = (&self.sources[i], self.sources[i].placement.matrix());
                Area::of(s.mesh.tris[s.mesh.parts[j].tris.clone()].iter().map(|t| t.map(|v| s.placement.apply(&m, v)))).apart(at)
            })
        };
        self.by_triangles.get(&triangles)?.iter().filter_map(|p| Some((score(p)?, *p))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, p)| p)
    }

    fn find(&self, vertices: usize, triangles: usize, centre: [f32; 3], radius: f32) -> Option<(usize, usize)> {
        // our objects have equal vertices merged
        let spare = |&(i, j): &(usize, usize)| self.sources[i].mesh.parts[j].vertices.len().checked_sub(vertices);
        self.by_triangles
            .get(&triangles)?
            .iter()
            .filter_map(|at| Some((spare(at)?, *at)))
            .map(|(spare, (i, j))| {
                let b = self.boxes[i][j];
                let d: f32 = (0..3).map(|k| ((b.0[k] + b.1[k]) / 2.0 - centre[k]).powi(2)).sum();
                (d, spare, (i, j))
            })
            .filter(|(d, ..)| *d <= radius * radius)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(.., part)| part)
    }
}

/// Where the area of triangles is and which way it faces.
struct Area {
    centre: [f32; 3],
    size: f32,
    /// The sum over the triangles of how large each is along its normal: nothing for a closed shape.
    facing: [f32; 3],
}

impl Area {
    fn of(tris: impl Iterator<Item = [[f32; 3]; 3]>) -> Self {
        let mut s = Self { centre: [0.0; 3], size: 0.0, facing: [0.0; 3] };
        for [a, b, c] in tris {
            let (u, v): ([f32; 3], [f32; 3]) = (std::array::from_fn(|k| b[k] - a[k]), std::array::from_fn(|k| c[k] - a[k]));
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let size = n.iter().map(|n| n * n).sum::<f32>().sqrt() / 2.0;
            (0..3).for_each(|k| {
                s.centre[k] += size * (a[k] + b[k] + c[k]) / 3.0;
                s.facing[k] += n[k] / 2.0;
            });
            s.size += size;
        }
        s.centre = s.centre.map(|c| c / s.size.max(1e-6));
        s
    }

    /// How far `o` is from being the same, as a length: by place, by size and by facing, which alone tells two panes back to back apart.
    fn apart(&self, o: &Self) -> f32 {
        let place = (0..3).map(|k| (self.centre[k] - o.centre[k]).abs()).sum::<f32>();
        let (a, b) = (self.size.sqrt(), o.size.sqrt());
        let facing = (0..3).map(|k| (self.facing[k] - o.facing[k]).powi(2)).sum::<f32>().sqrt() / a.max(b).max(1e-3);
        place + (a - b).abs() + facing
    }
}

/// Units the box of a part may be off from that of an object made from it.
const APART: f32 = 8.0;

fn shape_instances(
    objects: &[PackedObject],
    sources: &[Source],
    csgs: &[Csg],
    clip: Option<Clip>,
    finder: &Finder,
    surface: bool,
) -> io::Result<Vec<Instance>> {
    let mut out = Vec::new();
    let mut placed = Vec::new();
    for obj in objects {
        let shared;
        let own: Option<&Geometry> = match &obj.geometry {
            PackedGeometry::Inline(g) => Some(g),
            PackedGeometry::Shared { file, offset } => match csgs.iter().find(|c| c.file == *file) {
                Some(c) => {
                    shared = c.geometry(*offset)?;
                    Some(&shared)
                }
                None => None,
            },
        };
        for inst in &obj.instances {
            let (centre, r) = (inst.centre, inst.radius);
            let mut found = finder.find(obj.vertex_count as usize, obj.triangles as usize, centre, r);
            let (mut b, mut whole) = (Bounds::EMPTY, Bounds::EMPTY);
            match (own, found) {
                (Some(g), _) => {
                    let place = |v: [f32; 3]| -> [f32; 3] {
                        std::array::from_fn(|k| (0..3).map(|c| inst.rows[k][c] * v[c]).sum::<f32>() * inst.scale + inst.t[k])
                    };
                    placed.clear();
                    placed.extend(g.positions.iter().map(|&v| place(v)));
                    if surface && found.is_some() {
                        let at = Area::of(g.indices.chunks_exact(3).filter_map(|t| {
                            Some([*placed.get(t[0] as usize)?, *placed.get(t[1] as usize)?, *placed.get(t[2] as usize)?])
                        }));
                        found = finder.nearest(obj.triangles as usize, centre, r, &at);
                    }
                    add_placed(&mut b, &mut whole, &placed, &g.indices, clip);
                    found = found.filter(|&(i, j)| finder.boxes[i][j].apart(&whole) <= APART);
                }
                (None, Some((i, j))) => {
                    let (s, m) = (&sources[i], sources[i].placement.matrix());
                    for t in &s.mesh.tris[s.mesh.parts[j].tris.clone()] {
                        let t = t.map(|v| s.placement.apply(&m, v));
                        t.iter().for_each(|v| whole.add(*v));
                        add_clipped(&mut b, t, clip);
                    }
                }
                (None, None) => {
                    let (lo, hi) = (centre.map(|v| v - r), centre.map(|v| v + r));
                    whole = Bounds(lo, hi);
                    if clip.is_none_or(|(cl, ch)| (0..2).all(|k| hi[k] >= cl[k] && lo[k] <= ch[k])) {
                        b.add(lo);
                        b.add(hi);
                        if let Some((cl, ch)) = clip {
                            for k in 0..2 {
                                b.0[k] = b.0[k].max(cl[k]);
                                b.1[k] = b.1[k].min(ch[k]);
                            }
                        }
                    }
                }
            }
            out.push(Instance { rows: inst.rows, scale: inst.scale, pos: inst.t, part: found, bounds: (b.0, b.1), whole: (whole.0, whole.1) });
        }
    }
    Ok(out)
}

/// An x and y range geometry is cut to.
pub type Clip = ([f32; 2], [f32; 2]);

/// Adds to `b` the triangles of `indices` into `positions` that reach inside `clip`, and all of them to the empty `whole`.
fn add_placed(b: &mut Bounds, whole: &mut Bounds, positions: &[[f32; 3]], indices: &[u16], clip: Option<Clip>) {
    let tris = || {
        indices.chunks_exact(3).filter_map(|t| Some([*positions.get(t[0] as usize)?, *positions.get(t[1] as usize)?, *positions.get(t[2] as usize)?]))
    };
    tris().flatten().for_each(|v| whole.add(v));
    if whole.is_empty() {
        return;
    }
    match clip {
        // every vertex inside: each triangle touches
        Some((lo, hi)) if !(0..2).all(|k| whole.0[k] >= lo[k] && whole.1[k] <= hi[k]) => {
            // well clear on one side: none does
            if (0..2).any(|k| whole.1[k] < lo[k] - 1.0 || whole.0[k] > hi[k] + 1.0) {
                return;
            }
            tris().for_each(|t| add_clipped(b, t, clip));
        }
        _ => {
            b.add(whole.0);
            b.add(whole.1);
        }
    }
}

/// Adds `tri` to `b` when any of it is inside `clip`.
fn add_clipped(b: &mut Bounds, tri: [[f32; 3]; 3], clip: Option<Clip>) {
    if clip.is_none_or(|c| touches(tri, c)) {
        tri.iter().for_each(|v| b.add(*v));
    }
}

/// Whether any of `tri` is inside `clip` in x and y.
pub fn touches(tri: [[f32; 3]; 3], (lo, hi): Clip) -> bool {
    if tri.iter().all(|v| (0..2).all(|k| v[k] >= lo[k] && v[k] <= hi[k])) {
        return true;
    }
    let mut poly = tri.to_vec();
    for (k, side, at) in [(0, 1.0, lo[0]), (0, -1.0, hi[0]), (1, 1.0, lo[1]), (1, -1.0, hi[1])] {
        let mut next = Vec::with_capacity(poly.len() + 1);
        for (i, &a) in poly.iter().enumerate() {
            let c = poly[(i + 1) % poly.len()];
            let (da, dc) = (side * (a[k] - at), side * (c[k] - at));
            if da >= 0.0 {
                next.push(a);
            }
            if (da >= 0.0) != (dc >= 0.0) {
                let t = da / (da - dc);
                next.push(std::array::from_fn(|j| a[j] + t * (c[j] - a[j])));
            }
        }
        poly = next;
        if poly.is_empty() {
            return false;
        }
    }
    true
}

/// Target for a physics reference.
pub fn physics(r: &PhysicsRef) -> uvd::Target {
    let m = r.placement.matrix();
    let mut b = Bounds::EMPTY;
    for v in r.mesh.iter().flat_map(|m| m.tris.iter().flatten()) {
        b.add(r.placement.apply(&m, *v));
    }
    if r.mesh.is_none() || !r.furniture {
        for c in 0..8 {
            let v = std::array::from_fn(|k| r.obnd[k + if c >> k & 1 == 0 { 0 } else { 3 }]);
            b.add(r.placement.apply(&m, v));
        }
    }
    b.target(r.form_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nifraw::PackedInstance;
    use crate::scene::Part;

    #[test]
    fn a_model_past_its_object_bounds_widens_the_target() {
        let mesh = Mesh { tris: vec![[[0.0; 3], [90.0, 0.0, 0.0], [0.0, 1.0, 0.0]]], ..Mesh::default() };
        let placement = Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 };
        let target = |furniture| {
            physics(&PhysicsRef { form_id: 1, placement, obnd: [-5.0, 0.0, 0.0, 2.0, 1.0, 1.0], furniture, mesh: Some(&mesh) }).aabb
        };
        assert_eq!((target(false).min[0], target(false).max[0]), (-5.0, 90.0));
        assert_eq!((target(true).min[0], target(true).max[0]), (0.0, 90.0));
    }

    #[test]
    fn parts_are_found_by_objects_with_merged_vertices() {
        let part = |x: f32, vertices: usize| Part {
            vertices: (0..vertices).map(|i| [x + (i % 2) as f32, 0.0, 0.0]).collect(),
            triangles: 2,
            ..Part::default()
        };
        let mesh = Mesh { tris: Vec::new(), parts: vec![part(0.0, 6), part(10.0, 6), part(10.0, 3), part(10.0, 5)] };
        let sources = [Source { placement: Placement { pos: [100.0, 0.0, 0.0], rot: [0.0; 3], scale: 1.0 }, mesh: &mesh }];
        let finder = Finder::new(&sources);
        let find = |vertices, triangles, x| finder.find(vertices, triangles, [x, 0.0, 0.0], 2.0);
        assert_eq!(find(4, 2, 100.5), Some((0, 0)));
        assert_eq!(find(4, 2, 110.5), Some((0, 3)));
        assert_eq!(find(6, 2, 110.5), Some((0, 1)));
        assert_eq!(find(7, 2, 100.5), None);
        assert_eq!(find(4, 3, 100.5), None);
        assert_eq!(find(4, 2, 105.5), None);
    }

    #[test]
    fn an_object_with_no_part_of_its_own_is_not_taken_for_another_piece() {
        let square = |x: f32, side: f32| [[x, 0.0, 0.0], [x + side, 0.0, 0.0], [x, side, 0.0]];
        let part = |at: usize, t: &Tri| Part { vertices: t.to_vec(), triangles: 1, tris: at..at + 1, ..Part::default() };
        let tris = vec![square(0.0, 10.0), square(300.0, 10.0)];
        let mesh = Mesh { parts: tris.iter().enumerate().map(|(i, t)| part(i, t)).collect(), tris };
        let sources = [Source { placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 }, mesh: &mesh }];
        let found = |own: Tri, radius: f32| {
            let centre = [(own[0][0] + own[1][0]) / 2.0, own[2][1] / 2.0, 0.0];
            let instance = PackedInstance { rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3], scale: 1.0, centre, radius };
            let geometry = PackedGeometry::Inline(Geometry { positions: own.to_vec(), indices: vec![0, 1, 2] });
            let object = PackedObject { vertex_count: 3, triangles: 1, instances: vec![instance], geometry, desc: 0, at: (0, 0..0) };
            shape_instances(&[object], &sources, &[], None, &Finder::new(&sources), false).unwrap()[0].part
        };
        assert_eq!(found(square(300.0, 10.5), 10.0), Some((0, 1)));
        assert_eq!(found(square(0.0, 400.0), 400.0), None);
    }

    #[test]
    fn panes_back_to_back_are_told_apart_by_the_way_they_face() {
        use std::f32::consts::{FRAC_PI_4, PI};
        let mesh = Mesh {
            tris: vec![[[0.0, -128.0, 0.0], [0.0, 128.0, 0.0], [0.0, 128.0, 256.0]], [[0.0, -128.0, 0.0], [0.0, 128.0, 256.0], [0.0, -128.0, 256.0]]],
            parts: vec![Part { vertices: vec![[0.0, -128.0, 0.0], [0.0, 128.0, 256.0]], triangles: 2, tris: 0..2, ..Part::default() }],
        };
        let at = |yaw: f32| Placement { pos: [1379.606, 2377.097, 64.0], rot: [0.0, 0.0, yaw], scale: 1.0 };
        let sources = [PI + FRAC_PI_4, FRAC_PI_4].map(|yaw| Source { placement: at(yaw), mesh: &mesh });
        let finder = Finder::new(&sources);
        for (i, s) in sources.iter().enumerate() {
            // as an object holds it, a rounding off
            let m = s.placement.matrix();
            let area = Area::of(mesh.tris.iter().map(|t| t.map(|v| s.placement.apply(&m, v).map(|c| c + 1e-3))));
            assert_eq!(finder.nearest(2, [1379.606, 2377.097, 192.0], 200.0, &area), Some((i, 0)));
        }
    }

    #[test]
    fn a_wall_and_its_decal_each_get_an_object() {
        let tri = |x: f32| [[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0]];
        let part = |at: usize| Part { triangles: 1, tris: at..at + 1, ..Part::default() };
        let mesh = Mesh { tris: vec![tri(0.0), tri(5.0), tri(0.0)], parts: vec![part(0), part(1), part(2)] };
        let sources = [Source { placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 }, mesh: &mesh }];
        let object = |j| Instance { rows: [[0.0; 3]; 3], scale: 1.0, pos: [0.0; 3], part: Some((0, j)), bounds: ([0.0; 3], [0.0; 3]), whole: ([0.0; 3], [0.0; 3]) };
        let mut shapes = vec![vec![object(0)], vec![object(1)], vec![object(0), object(0)]];
        share_twins(&mut shapes, &sources, 0.0);
        let parts: Vec<_> = shapes.iter().flatten().map(|i| i.part.unwrap().1).collect();
        assert_eq!(parts, [0, 1, 2, 0]);
    }

    #[test]
    fn a_decal_a_rounding_off_its_wall_is_its_twin_within_reach() {
        let tri = |z: f32| [[0.0, 0.0, z], [1.0, 0.0, z], [0.0, 1.0, z]];
        let part = |at: usize| Part { triangles: 1, tris: at..at + 1, ..Part::default() };
        let mesh = Mesh { tris: vec![tri(0.0), tri(1e-5)], parts: vec![part(0), part(1)] };
        let sources = [Source { placement: Placement { pos: [0.0; 3], rot: [0.0; 3], scale: 1.0 }, mesh: &mesh }];
        let object = || Instance { rows: [[0.0; 3]; 3], scale: 1.0, pos: [0.0; 3], part: Some((0, 1)), bounds: ([0.0; 3], [0.0; 3]), whole: ([0.0; 3], [0.0; 3]) };
        for (within, want) in [(0.0, [1, 1]), (0.01, [1, 0])] {
            let mut shapes = vec![vec![object()], vec![object()]];
            share_twins(&mut shapes, &sources, within);
            assert_eq!(shapes.iter().flatten().map(|i| i.part.unwrap().1).collect::<Vec<_>>(), want);
        }
    }
}
