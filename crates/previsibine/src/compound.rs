// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A cell's static collision as one physics system: every shape once, placed by the instances of a dynamic compound.

use std::collections::HashMap;
use std::sync::Arc;

use havok_formats::packfile::image::{Block, ImageObject, PackfileImage, RUN_ALIGNMENT, Slot, Target};
use havok_formats::packfile::{Packfile, Rules};
use havok_formats::{Shape as Node, sah_shape};

type M3 = [[f32; 3]; 3];

const UPRIGHT: M3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Game units per Havok unit.
pub const UNITS: f32 = 69.99125;

/// Collision filter of plain static bodies.
const STATIC: u32 = 1;

/// Instance ids are 15 bits.
const MAX_INSTANCES: usize = 0x7FFF;

/// Bits of a shape key.
const KEY_BITS: u32 = 32;

const HAS_TRANSLATION: u32 = 2;
const HAS_ROTATION: u32 = 4;
const HAS_SCALE: u32 = 8;
const SCALE_SURFACE: u32 = 32;
const ENABLED: u32 = 64;

/// Integers in the w lanes of vectors carry the exponent of 0.5.
const LANE: u32 = 0x3F00_0000;

const SHAPE: (&str, u32) = ("hknpDynamicCompoundShape", 0x4620_D11C);
const SHAPE_DATA: (&str, u32) = ("hknpDynamicCompoundShapeData", 0xF33D_C3CC);

/// Where something is, in Havok units: scaled, turned, then moved.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub rot: M3,
    pub t: [f32; 3],
    pub scale: f32,
}

impl Pose {
    fn point(&self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| (0..3).map(|k| self.rot[r][k] * v[k] * self.scale).sum::<f32>() + self.t[r])
    }

    /// `inner` in the space this places.
    fn then(&self, inner: &Self) -> Self {
        Self {
            rot: std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| self.rot[r][k] * inner.rot[k][c]).sum())),
            t: self.point(inner.t),
            scale: self.scale * inner.scale,
        }
    }
}

/// A shape with all it points to.
struct Shape {
    /// The shape first; pointers are indices into this list.
    objects: Vec<ImageObject>,
    hash: blake3::Hash,
    /// Its bounds are those of these points, grown by the radius.
    points: Vec<[f32; 3]>,
    radius: f32,
    mesh: bool,
}

impl Shape {
    fn key_bits(&self) -> u32 {
        self.objects[0].block.bytes[0x12].into()
    }

    fn material(&self) -> u32 {
        word(&self.objects[0].block, 0x18).unwrap_or(0)
    }
}

/// The bodies of a system that only holds plain statics: the shapes of each and where they are in it.
#[derive(Clone)]
pub struct Statics {
    bodies: Vec<Vec<(Arc<Shape>, Pose)>>,
    signatures: Vec<(String, u32)>,
}

fn word(b: &Block, at: usize) -> Option<u32> {
    b.bytes.get(at..at + 4).map(|v| u32::from_le_bytes(v.try_into().unwrap()))
}

fn half_word(b: &Block, at: usize) -> Option<usize> {
    b.bytes.get(at..at + 2).map(|v| u16::from_le_bytes([v[0], v[1]]).into())
}

fn floats<const N: usize>(b: &Block, at: usize) -> Option<[f32; N]> {
    let bytes = b.bytes.get(at..at + 4 * N)?;
    Some(std::array::from_fn(|i| f32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())))
}

fn target(b: &Block, at: usize) -> Option<&Target> {
    b.slots.iter().find(|s| s.offset == at).map(|s| &s.target)
}

fn run(b: &Block, at: usize) -> Option<&Block> {
    match target(b, at)? {
        Target::Run(r) => Some(r),
        Target::Object(_) => None,
    }
}

fn object(b: &Block, at: usize) -> Option<usize> {
    match target(b, at)? {
        Target::Object(o) => Some(*o),
        Target::Run(_) => None,
    }
}

impl Statics {
    /// `system` is the body of a `bhkPhysicsSystem`. None when it has to stay a system of its own.
    pub fn parse(system: &[u8]) -> Option<Self> {
        let image = Packfile::read(system.get(4..)?).ok()?.image().ok()?;
        let root = &image.objects[image.root].block;
        let (motions, bodies, constraints) = (word(root, 0x28)?, word(root, 0x48)? as usize, word(root, 0x58)?);
        if motions != 0 || constraints != 0 {
            return None;
        }
        let infos = run(root, 0x40)?;
        let mut shapes = HashMap::new();
        let bodies = (0..bodies)
            .map(|i| {
                let shape = object(infos, 0x60 * i)?;
                (word(infos, 0x60 * i + 0x14)? == STATIC).then(|| parts(&image, shape, &mut shapes)).flatten()
            })
            .collect::<Option<_>>()?;
        Some(Self { bodies, signatures: image.signatures })
    }
}

/// The shapes of `shape` with those of a compound taken out of it.
fn parts(image: &PackfileImage, shape: usize, shapes: &mut HashMap<usize, Arc<Shape>>) -> Option<Vec<(Arc<Shape>, Pose)>> {
    let ImageObject { class, block } = &image.objects[shape];
    if !matches!(class.as_str(), "hknpDynamicCompoundShape" | "hknpStaticCompoundShape") {
        let unmoved = Pose { rot: UPRIGHT, t: [0.0; 3], scale: 1.0 };
        return Some(vec![(leaf(image, shape, shapes)?, unmoved)]);
    }
    let instances = run(block, 0x60)?;
    (0..word(block, 0x68)? as usize)
        .map(|i| {
            let at = 0x80 * i;
            let m: [f32; 16] = floats(instances, at)?;
            let [x, y, z] = floats(instances, at + 0x40)?;
            let enabled = m[3].to_bits() & ENABLED != 0;
            let uniform = (x - y).abs().max((x - z).abs()) < 1e-4 * x.abs();
            let pose = Pose {
                rot: std::array::from_fn(|r| std::array::from_fn(|c| m[4 * c + r])),
                t: [m[12], m[13], m[14]],
                scale: x,
            };
            (enabled && uniform).then_some(())?;
            Some((leaf(image, object(instances, at + 0x50)?, shapes)?, pose))
        })
        .collect()
}

fn leaf(image: &PackfileImage, shape: usize, shapes: &mut HashMap<usize, Arc<Shape>>) -> Option<Arc<Shape>> {
    if let Some(known) = shapes.get(&shape) {
        return Some(known.clone());
    }
    let ImageObject { class, block } = &image.objects[shape];
    let mesh = class == "hknpCompressedMeshShape";
    let (points, radius) = match class.as_str() {
        "hknpCompressedMeshShape" => {
            let data = &image.objects[object(block, 0x60)?].block;
            let ends: [[f32; 3]; 2] = [floats(data, 0x20)?, floats(data, 0x30)?];
            ((0..8).map(|c| std::array::from_fn(|k| ends[c >> k & 1][k])).collect(), 0.0)
        }
        "hknpConvexPolytopeShape" | "hknpConvexShape" | "hknpCapsuleShape" | "hknpSphereShape" => {
            let (n, from) = (half_word(block, 0x30)?, 0x30 + half_word(block, 0x32)?);
            let points = (0..n).map(|i| floats(block, from + 16 * i)).collect::<Option<Vec<_>>>()?;
            (points, floats::<1>(block, 0x14)?[0])
        }
        _ => return None,
    };
    let mut objects = Vec::new();
    copy(image, shape, &mut objects, &mut HashMap::new());
    let mut hash = blake3::Hasher::new();
    for o in &objects {
        hash.update(o.class.as_bytes());
        hash_block(&o.block, &mut hash);
    }
    let made = Arc::new(Shape { objects, hash: hash.finalize(), points, radius, mesh });
    shapes.insert(shape, made.clone());
    Some(made)
}

/// Appends object `from` of `image` and all it points to; returns its index in `to`.
fn copy(image: &PackfileImage, from: usize, to: &mut Vec<ImageObject>, done: &mut HashMap<usize, usize>) -> usize {
    if let Some(&at) = done.get(&from) {
        return at;
    }
    let at = to.len();
    done.insert(from, at);
    to.push(image.objects[from].clone());
    let mut block = image.objects[from].block.clone();
    renumber(&mut block, &mut |o| copy(image, o, to, done));
    to[at].block = block;
    at
}

fn renumber(block: &mut Block, to: &mut dyn FnMut(usize) -> usize) {
    for s in &mut block.slots {
        match &mut s.target {
            Target::Run(r) => renumber(r, to),
            Target::Object(o) => *o = to(*o),
        }
    }
}

fn hash_block(b: &Block, hash: &mut blake3::Hasher) {
    hash.update(&(b.bytes.len() as u64).to_le_bytes()).update(&b.bytes).update(&(b.slots.len() as u64).to_le_bytes());
    for s in &b.slots {
        hash.update(&(s.offset as u64).to_le_bytes());
        match &s.target {
            Target::Run(r) => {
                hash.update(b"r");
                hash_block(r, hash);
            }
            Target::Object(o) => {
                hash.update(b"o").update(&(*o as u64).to_le_bytes());
            }
        }
    }
}

type Aabb = [[f32; 3]; 2];

fn union(a: Aabb, b: Aabb) -> Aabb {
    [std::array::from_fn(|k| a[0][k].min(b[0][k])), std::array::from_fn(|k| a[1][k].max(b[1][k]))]
}

struct Instance {
    /// Index of its shape in [`Compound::shapes`].
    shape: usize,
    pose: Pose,
}

impl Instance {
    fn bounds(&self, shape: &Shape, origin: [f32; 3]) -> Aabb {
        let points = shape.points.iter().map(|&p| {
            let p = self.pose.point(p);
            std::array::from_fn(|k| p[k] - origin[k])
        });
        let [lo, hi] = points.map(|p| [p, p]).reduce(union).unwrap_or_default();
        let radius = shape.radius * self.pose.scale;
        [lo.map(|v| v - radius), hi.map(|v| v + radius)]
    }
}

/// The static collision of a cell being gathered.
#[derive(Default)]
pub struct Compound {
    shapes: Vec<Arc<Shape>>,
    /// Shapes by content.
    known: HashMap<blake3::Hash, usize>,
    instances: Vec<Instance>,
    signatures: Vec<(String, u32)>,
    /// The most key bits of a shape.
    key_bits: u32,
}

impl Compound {
    /// Takes in bodies of a system, each at its pose in the world; false when there is no room, with none taken.
    pub fn add(&mut self, system: &Statics, bodies: &[(u32, Pose)]) -> bool {
        let Some(new) = bodies.iter().map(|&(b, at)| Some((system.bodies.get(b as usize)?, at))).collect::<Option<Vec<_>>>() else {
            return false;
        };
        let count = self.instances.len() + new.iter().map(|(parts, _)| parts.len()).sum::<usize>();
        let shapes = new.iter().flat_map(|(parts, _)| parts.iter());
        let key_bits = shapes.map(|(s, _)| s.key_bits()).max().unwrap_or(0).max(self.key_bits);
        if count > MAX_INSTANCES || key_bits + bit_length(count) >= KEY_BITS {
            return false;
        }
        self.key_bits = key_bits;
        for signature in &system.signatures {
            if !self.signatures.contains(signature) {
                self.signatures.push(signature.clone());
            }
        }
        for (parts, at) in new {
            for (shape, pose) in parts {
                let index = *self.known.entry(shape.hash).or_insert_with(|| {
                    self.shapes.push(shape.clone());
                    self.shapes.len() - 1
                });
                self.instances.push(Instance { shape: index, pose: at.then(pose) });
            }
        }
        true
    }

    /// The body of a `bhkPhysicsSystem` and where its origin is in the world, None when nothing was added.
    pub fn finish(mut self) -> Option<(Vec<u8>, [f32; 3])> {
        let bounds = |i: &Instance, origin| i.bounds(&self.shapes[i.shape], origin);
        let [lo, hi] = self.instances.iter().map(|i| bounds(i, [0.0; 3])).reduce(union)?;
        let origin = std::array::from_fn(|k| (lo[k] + hi[k]) / 2.0);
        let boxes: Vec<Aabb> = self.instances.iter().map(|i| bounds(i, origin)).collect();
        let tree = Tree::build(&boxes);

        let mut objects = vec![
            ImageObject { class: "hknpPhysicsSystemData".into(), block: system_data() },
            ImageObject { class: SHAPE.0.into(), block: self.compound(origin, &tree) },
            ImageObject { class: SHAPE_DATA.0.into(), block: tree.block() },
        ];
        let firsts: Vec<usize> = self
            .shapes
            .iter()
            .map(|s| {
                let first = objects.len();
                objects.extend(s.objects.iter().cloned());
                objects[first..].iter_mut().for_each(|o| renumber(&mut o.block, &mut |i| first + i));
                first
            })
            .collect();
        let Some(Target::Run(instances)) = objects[1].block.slots.first_mut().map(|s| &mut s.target) else { unreachable!() };
        renumber(instances, &mut |shape| firsts[shape]);

        self.signatures.extend([SHAPE, SHAPE_DATA].map(|(name, s)| (name.to_owned(), s)));
        let image = PackfileImage {
            version: 11,
            rules: Rules::WINDOWS_64,
            user_tag: 0,
            contents_version: "hk_2014.1.0-r1".into(),
            filler: [0, 21],
            predicate_region: Vec::new(),
            signatures: self.signatures,
            objects,
            types: Vec::new(),
            root: 0,
        };
        let file = image.write().expect("a cell's collision fits a packfile");
        let mut body = (file.len() as u32).to_le_bytes().to_vec();
        body.extend(file);
        Some((body, origin))
    }

    /// The compound shape, pointing at shapes by their index.
    fn compound(&self, origin: [f32; 3], tree: &Tree) -> Block {
        let n = self.instances.len();
        let mut run = Bytes(vec![0; 0x80 * n]);
        let mut slots = Vec::with_capacity(n);
        for (i, instance) in self.instances.iter().enumerate() {
            let (at, shape) = (0x80 * i, &self.shapes[instance.shape]);
            let Pose { rot, t, scale } = instance.pose;
            let scaled = (scale - 1.0).abs() > 1e-4;
            let turned = rot.iter().flatten().zip(UPRIGHT.iter().flatten()).any(|(a, b)| (a - b).abs() > 1e-6);
            let rot = if turned { rot } else { UPRIGHT };
            let mut flags = ENABLED | HAS_TRANSLATION;
            if turned {
                flags |= HAS_ROTATION;
            }
            if scaled {
                flags |= HAS_SCALE | SCALE_SURFACE;
            }
            let size = match (shape.mesh, scaled) {
                (true, false) => 0x90,
                (true, true) => 0xA0,
                _ => shape.objects[0].block.bytes.len() as u32,
            };
            (0..3).for_each(|c| run.floats(at + 16 * c, &rot.map(|row| row[c])));
            run.floats(at + 0x30, &std::array::from_fn::<_, 3, _>(|k| t[k] - origin[k]));
            run.word(at + 0x0C, LANE | flags);
            run.word(at + 0x2C, LANE | size);
            run.word(at + 0x3C, LANE | tree.leaves[i]);
            let scale = if scaled { scale } else { 1.0 };
            run.floats(at + 0x40, &[scale, scale, scale, 1.0]);
            run.word(at + 0x58, u32::MAX);
            slots.push(Slot { offset: at + 0x50, target: Target::Object(instance.shape) });
        }
        let mut b = Bytes(vec![0; 0xD0]);
        // composite shape, its key bits, dynamic compound
        b.word(0x10, 4 | bit_length(n) << 16 | 2 << 24);
        b.word(0x18, self.shapes[self.instances[0].shape].material());
        b.word(0x30, u32::MAX);
        b.word(0x44, 1 << 31);
        b.word(0x54, 1 << 31);
        b.word(0x58, u32::MAX);
        b.array(0x60, n);
        b.word(0x70, u32::MAX);
        let [lo, hi] = tree.nodes[1].bounds;
        b.floats(0x80, &lo);
        b.word(0x8C, LANE | tree.leaves.iter().map(|&l| tree.nodes[l as usize].parent).min().unwrap_or(0));
        b.floats(0x90, &hi);
        b.word(0xA0, 1);
        let instances = Block { slots, ..Block::run(run.0) };
        // the tree is the object after the compound
        let slots =
            vec![Slot { offset: 0x60, target: Target::Run(instances) }, Slot { offset: 0xC0, target: Target::Object(2) }];
        Block { slots, ..Block::run(b.0) }
    }
}

fn bit_length(n: usize) -> u32 {
    usize::BITS - n.leading_zeros()
}

struct Bytes(Vec<u8>);

impl Bytes {
    fn word(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn floats(&mut self, at: usize, v: &[f32]) {
        v.iter().enumerate().for_each(|(i, f)| self.word(at + 4 * i, f.to_bits()));
    }

    /// The length and capacity of the array at `at`, which does not own its memory.
    fn array(&mut self, at: usize, n: usize) {
        self.word(at + 8, n as u32);
        self.word(at + 12, n as u32 | 1 << 31);
    }
}

#[derive(Clone, Copy, Default)]
struct TreeNode {
    bounds: Aabb,
    parent: u32,
    /// Two nodes, or 0 and an instance.
    children: [u16; 2],
}

/// The bounding volume tree of a compound; node 0 is unused, node 1 the root.
struct Tree {
    nodes: Vec<TreeNode>,
    /// The node of each instance.
    leaves: Vec<u32>,
}

impl Tree {
    fn build(boxes: &[Aabb]) -> Self {
        let wide: Vec<[[f64; 3]; 2]> = boxes.iter().map(|b| b.map(|v| v.map(f64::from))).collect();
        let (shape, order) = sah_shape(&wide).expect("bounds are finite");
        let mut nodes = vec![TreeNode::default(); shape.len() + 1];
        let mut leaves = vec![0; boxes.len()];
        for (i, node) in (1..).zip(&shape) {
            match *node {
                Node::Internal { second_child } => {
                    let children = [i + 1, second_child + 1];
                    children.iter().for_each(|&c| nodes[c].parent = i as u32);
                    nodes[i].children = children.map(|c| c as u16);
                }
                Node::Leaf { payload } => {
                    let instance = order[payload as usize];
                    leaves[instance] = i as u32;
                    nodes[i].bounds = boxes[instance];
                    nodes[i].children = [0, instance as u16];
                }
            }
        }
        // children come after their parents
        for i in (1..nodes.len()).rev() {
            let [a, b] = nodes[i].children;
            if a != 0 {
                nodes[i].bounds = union(nodes[a as usize].bounds, nodes[b as usize].bounds);
            }
        }
        Self { nodes, leaves }
    }

    fn block(&self) -> Block {
        // the last node is the start of the free list
        let free = self.nodes.len();
        let mut run = Bytes(vec![0; 0x20 * (free + 1)]);
        for (i, n) in self.nodes.iter().enumerate().skip(1) {
            let at = 0x20 * i;
            run.floats(at, &n.bounds[0]);
            run.word(at + 0x0C, LANE | n.parent);
            run.floats(at + 0x10, &n.bounds[1]);
            run.word(at + 0x1C, u32::from(n.children[0]) | u32::from(n.children[1]) << 16);
        }
        let mut b = Bytes(vec![0; 0x40]);
        b.array(0x10, free + 1);
        b.word(0x20, free as u32);
        b.word(0x28, self.leaves.len() as u32);
        b.word(0x30, 1);
        Block { slots: vec![Slot { offset: 0x10, target: Target::Run(Block::run(run.0)) }], ..Block::run(b.0) }
    }
}

/// The system of a cell's merged collision as the game's files have it: one material, one static body of object 1.
fn system_data() -> Block {
    let mut material = Bytes(vec![0; 0x50]);
    for (i, w) in [0x3F00_FF00, 0x3ECD_3F00, 0x3D4C_0201, 0x7F7F_FFEE, 0x3F80_0000, 0x3F80_0000].into_iter().enumerate() {
        material.word(0x10 + 4 * i, w);
    }
    material.word(0x38, 0x40A0);
    let mut body = Bytes(vec![0; 0x60]);
    body.word(0x08, 0x7FFF_FFFF);
    body.word(0x0C, 0x7FFF_FFFF);
    body.word(0x10, 0xFF);
    body.word(0x14, STATIC);
    body.floats(0x4C, &[1.0]);
    let mut b = Bytes(vec![0; 0x80]);
    for (at, n) in [(0x10, 1), (0x20, 0), (0x30, 0), (0x40, 1), (0x50, 0), (0x60, 1)] {
        b.array(at, n);
    }
    let shape = |bytes: Vec<u8>| Block { slots: vec![Slot { offset: 0, target: Target::Object(1) }], ..Block::run(bytes) };
    let runs = [(0x10, Block::run(material.0)), (0x40, shape(body.0)), (0x60, shape(vec![0; RUN_ALIGNMENT]))];
    Block { slots: runs.map(|(offset, r)| Slot { offset, target: Target::Run(r) }).into(), ..Block::run(b.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURNED: M3 = [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];

    /// A system of one static sphere of `radius` around (1, 0, 0), its body on collision layer `layer`.
    fn sphere(radius: f32, layer: u32) -> Vec<u8> {
        let mut shape = Bytes(vec![0; 0x50]);
        shape.floats(0x14, &[radius]);
        shape.word(0x18, 0xABCD);
        // one vertex, 0x10 after the field
        shape.word(0x30, 1 | 0x10 << 16);
        shape.floats(0x40, &[1.0]);
        let mut data = system_data();
        let Target::Run(body) = &mut data.slots[1].target else { unreachable!() };
        body.bytes[0x14..0x18].copy_from_slice(&layer.to_le_bytes());
        let image = PackfileImage {
            version: 11,
            rules: Rules::WINDOWS_64,
            user_tag: 0,
            contents_version: "hk_2014.1.0-r1".into(),
            filler: [0, 21],
            predicate_region: Vec::new(),
            signatures: vec![("hknpPhysicsSystemData".into(), 1), ("hknpSphereShape".into(), 2)],
            objects: vec![
                ImageObject { class: "hknpPhysicsSystemData".into(), block: data },
                ImageObject { class: "hknpSphereShape".into(), block: Block::run(shape.0) },
            ],
            types: Vec::new(),
            root: 0,
        };
        let file = image.write().unwrap();
        [&(file.len() as u32).to_le_bytes()[..], &file].concat()
    }

    #[test]
    fn placed_shapes_read_back() {
        let [small, large] = [0.5, 2.0].map(|r| Statics::parse(&sphere(r, STATIC)).unwrap());
        let poses = [
            Pose { rot: UPRIGHT, t: [10.0, 0.0, 0.0], scale: 1.0 },
            Pose { rot: TURNED, t: [0.0, 0.0, 0.0], scale: 3.0 },
            Pose { rot: UPRIGHT, t: [0.0, 5.0, 0.0], scale: 1.0 },
        ];
        let mut cell = Compound::default();
        assert!(cell.add(&small, &[(0, poses[0])]) && cell.add(&small, &[(0, poses[1])]) && cell.add(&large, &[(0, poses[2])]));
        assert!(!cell.add(&small, &[(1, poses[0])]));
        let (system, origin) = cell.finish().unwrap();
        // spheres at (11, 0, 0), (0, 3, 0) and (1, 5, 0) with radii 0.5, 1.5 and 2
        assert_eq!(origin, [5.0, 3.25, 0.0]);

        let back = Statics::parse(&system).unwrap();
        let [parts] = &back.bodies[..] else { panic!("{} bodies", back.bodies.len()) };
        assert!(parts[0].0.hash == parts[1].0.hash && parts[0].0.hash != parts[2].0.hash);
        for ((_, pose), want) in parts.iter().zip(&poses) {
            assert_eq!((pose.rot, pose.scale), (want.rot, want.scale));
            assert_eq!(pose.t, std::array::from_fn(|k| want.t[k] - origin[k]));
        }
        assert!(Compound::default().finish().is_none());
    }

    #[test]
    fn other_layers_stay_apart() {
        assert!(Statics::parse(&sphere(1.0, 9)).is_none());
        assert!(Statics::parse(&[0; 8]).is_none());
    }

    #[test]
    fn trees_hold_their_children() {
        let boxes: Vec<Aabb> = (0..500u16).map(|i| [f32::from(i * 37 % 101), f32::from(i * 53 % 89), f32::from(i % 7)]).map(|p| [p, p.map(|v| v + 1.5)]).collect();
        let tree = Tree::build(&boxes);
        assert_eq!(tree.nodes.len(), 1000);
        for (i, &leaf) in tree.leaves.iter().enumerate() {
            let mut node = leaf as usize;
            assert_eq!((tree.nodes[node].children, tree.nodes[node].bounds), ([0, i as u16], boxes[i]));
            while node != 1 {
                let parent = tree.nodes[node].parent as usize;
                assert!(tree.nodes[parent].children.contains(&(node as u16)));
                assert_eq!(union(tree.nodes[parent].bounds, tree.nodes[node].bounds), tree.nodes[parent].bounds);
                node = parent;
            }
        }
    }
}
