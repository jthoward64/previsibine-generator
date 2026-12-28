// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Collision laid out for another platform. A packfile holds objects as they are in memory, so where a field is depends on
//! the compiler of the platform: the size of a pointer, and whether a class starts in the padding that ends its parent.

use std::collections::{BTreeMap, HashMap, HashSet};

use Type::{Array, Class, Pointer, Raw, RelArray};

use crate::havok::{Packfile, u16_at, u32_at};

/// How a platform lays out a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rules {
    pointer: usize,
    reuse_padding: bool,
}

const PC: Rules = Rules { pointer: 8, reuse_padding: false };
const PS4: Rules = Rules { pointer: 8, reuse_padding: true };

impl Rules {
    /// As a packfile's header has them: pointer size, little endian, padding reused, empty bases without size.
    fn header(self) -> [u8; 4] {
        [self.pointer as u8, 1, self.reuse_padding.into(), 1]
    }
}

/// Objects, arrays and what follows an object in its own memory start at multiples of this.
const ALIGNMENT: usize = 16;

#[derive(Clone, Copy, Debug)]
enum Type {
    /// Size and alignment of fields that are laid out alike everywhere.
    Raw(usize, usize),
    /// To an object, or to a string.
    Pointer,
    /// `hkArray`: a pointer, a length and a capacity.
    Array(&'static Type),
    /// `hkRelArray`: a u16 length and a u16 distance from the field to its elements, which follow the object.
    RelArray,
    Class(&'static Layout),
}

/// A class: its parent and its own fields, each with an alignment it has at least.
#[derive(Debug)]
struct Layout {
    parent: Option<&'static Layout>,
    fields: &'static [(Type, usize)],
}

const fn root(fields: &'static [(Type, usize)]) -> Layout {
    Layout { parent: None, fields }
}

const fn of(parent: &'static Layout, fields: &'static [(Type, usize)]) -> Layout {
    Layout { parent: Some(parent), fields }
}

const BYTE: Type = Raw(1, 1);
const HALF: Type = Raw(2, 2);
const WORD: Type = Raw(4, 4);
const LONG: Type = Raw(8, 8);
const VECTOR: Type = Raw(16, 16);
const AABB: Type = Raw(32, 16);

// virtual table, memory size and reference count
static REFERENCED: Layout = root(&[(Pointer, 1), (WORD, 1)]);

static SHAPE: Layout = of(&REFERENCED, &[(Raw(8, 4), 16), (LONG, 1), (Pointer, 1)]);
static CONVEX: Layout = of(&SHAPE, &[(RelArray, 1)]);
static POLYTOPE: Layout = of(&CONVEX, &[(RelArray, 1), (RelArray, 1), (RelArray, 1)]);
static CAPSULE: Layout = of(&POLYTOPE, &[(VECTOR, 1), (VECTOR, 1)]);
static DECORATOR: Layout = of(&SHAPE, &[(Pointer, 1), (WORD, 1)]);
static SCALED: Layout = of(&DECORATOR, &[(VECTOR, 1), (VECTOR, 1), (Class(&SIGNALS), 1)]);
static SIGNALS: Layout = root(&[(Pointer, 1), (Pointer, 1)]);

static COMPACT_MAP: Layout = root(&[(WORD, 1), (WORD, 1), (Array(&HALF), 1), (Array(&HALF), 1)]);
static COMPOSITE: Layout = of(&SHAPE, &[(Class(&COMPACT_MAP), 1), (WORD, 1)]);

static BIT_FIELD: Layout = root(&[(Array(&WORD), 1), (WORD, 1)]);
static MESH: Layout = of(&COMPOSITE, &[(Pointer, 1), (Class(&BIT_FIELD), 1), (Class(&BIT_FIELD), 1), (WORD, 1), (WORD, 1)]);
static MESH_SECTION: Layout = root(&[(Array(&Raw(4, 1)), 1), (AABB, 1), (Raw(48, 4), 1)]);
static MESH_TREE: Layout = root(&[
    (Array(&Raw(5, 1)), 1),
    (AABB, 1),
    (Raw(12, 4), 1),
    (Array(&Class(&MESH_SECTION)), 1),
    (Array(&Raw(4, 1)), 1),
    (Array(&HALF), 1),
]);
static MESH_TREE_VERTICES: Layout = of(&MESH_TREE, &[(Array(&WORD), 1), (Array(&LONG), 1), (Array(&Raw(4, 2)), 1)]);
static SIMD_TREE: Layout = root(&[(Pointer, 1), (Array(&Raw(0x70, 16)), 1)]);
static MESH_DATA: Layout = of(&REFERENCED, &[(Class(&MESH_TREE_VERTICES), 1), (Class(&SIMD_TREE), 1)]);

static INSTANCE: Layout = root(&[(Raw(0x50, 16), 1), (Pointer, 1), (Raw(34, 2), 1)]);
static INSTANCES: Layout = root(&[(Array(&Class(&INSTANCE)), 1), (WORD, 1)]);
static COMPOUND: Layout = of(&COMPOSITE, &[(Class(&INSTANCES), 16), (AABB, 1), (BYTE, 1), (Class(&SIGNALS), 1)]);
static COMPOUND_IN_TREE: Layout = of(&COMPOUND, &[(Pointer, 1)]);
static DYNAMIC_NODES: Layout = root(&[(Array(&AABB), 1), (HALF, 1)]);
static DYNAMIC_TREE: Layout = of(&DYNAMIC_NODES, &[(WORD, 1), (WORD, 1), (HALF, 1)]);
static DYNAMIC_DATA: Layout = of(&REFERENCED, &[(Class(&DYNAMIC_TREE), 1)]);
static STATIC_TREE: Layout = root(&[(Array(&Raw(6, 2)), 1), (AABB, 1)]);
static STATIC_DATA: Layout = of(&REFERENCED, &[(Class(&STATIC_TREE), 1)]);

static PROPERTY: Layout = root(&[(Pointer, 1), (HALF, 1), (HALF, 1)]);
static PROPERTIES: Layout = root(&[(Array(&Class(&PROPERTY)), 1)]);
static MASS: Layout = of(&REFERENCED, &[(Raw(32, 4), 8)]);
static BS_MATERIAL: Layout = of(&REFERENCED, &[(WORD, 1), (WORD, 1)]);
static BS_MATERIALS: Layout = of(&REFERENCED, &[(Array(&Class(&BS_MATERIAL)), 1)]);

static MATERIAL: Layout =
    root(&[(Pointer, 16), (Raw(37, 4), 1), (Pointer, 1), (HALF, 1), (LONG, 1), (BYTE, 1)]);
static BODY: Layout = root(&[(Pointer, 1), (Raw(24, 4), 1), (Pointer, 1), (LONG, 1), (Raw(33, 16), 1), (Pointer, 1)]);
static CONSTRAINT: Layout = root(&[(Pointer, 1), (WORD, 1), (WORD, 1), (BYTE, 1)]);
static SYSTEM: Layout = of(
    &REFERENCED,
    &[
        (Array(&Class(&MATERIAL)), 1),
        (Array(&Raw(0x40, 16)), 1),
        (Array(&Raw(0x70, 16)), 1),
        (Array(&Class(&BODY)), 1),
        (Array(&Class(&CONSTRAINT)), 1),
        (Array(&Pointer), 1),
        (Pointer, 1),
    ],
);

fn class(name: &str) -> Option<&'static Layout> {
    Some(match name {
        "hknpPhysicsSystemData" => &SYSTEM,
        "hknpConvexShape" | "hknpSphereShape" => &CONVEX,
        "hknpConvexPolytopeShape" => &POLYTOPE,
        "hknpCapsuleShape" => &CAPSULE,
        "hknpScaledConvexShape" => &SCALED,
        "hknpCompressedMeshShape" => &MESH,
        "hknpCompressedMeshShapeData" => &MESH_DATA,
        "hknpStaticCompoundShape" | "hknpDynamicCompoundShape" => &COMPOUND_IN_TREE,
        "hknpStaticCompoundShapeData" => &STATIC_DATA,
        "hknpDynamicCompoundShapeData" => &DYNAMIC_DATA,
        "hknpShapeMassProperties" => &MASS,
        "hkRefCountedProperties" => &PROPERTIES,
        "hknpBSMaterialProperties" => &BS_MATERIALS,
        _ => return None,
    })
}

impl Type {
    fn size(self, rules: Rules) -> usize {
        match self {
            Raw(size, _) => size,
            Pointer => rules.pointer,
            Array(_) => rules.pointer + 8,
            RelArray => 4,
            Class(c) => c.size(rules),
        }
    }

    fn alignment(self, rules: Rules) -> usize {
        match self {
            Raw(_, alignment) => alignment,
            Pointer | Array(_) => rules.pointer,
            RelArray => 2,
            Class(c) => c.place(rules, &mut |_, _| ()).1,
        }
    }
}

impl Layout {
    /// Calls `with` for every field and where it is; returns where the last one ends and the alignment.
    fn place(&self, rules: Rules, with: &mut dyn FnMut(Type, usize)) -> (usize, usize) {
        let (mut at, mut alignment) = self.parent.map_or((0, 1), |p| {
            let (end, alignment) = p.place(rules, with);
            (if rules.reuse_padding { end } else { end.next_multiple_of(alignment) }, alignment)
        });
        for &(field, least) in self.fields {
            let own = field.alignment(rules).max(least);
            at = at.next_multiple_of(own);
            with(field, at);
            at += field.size(rules);
            alignment = alignment.max(own);
        }
        (at, alignment)
    }

    fn size(&self, rules: Rules) -> usize {
        let (end, alignment) = self.place(rules, &mut |_, _| ());
        end.next_multiple_of(alignment)
    }

    fn offsets(&self, rules: Rules) -> Vec<(Type, usize)> {
        let mut fields = Vec::new();
        self.place(rules, &mut |field, at| fields.push((field, at)));
        fields
    }
}

/// What starts at an offset of the data: this many of a type.
#[derive(Clone, Copy)]
struct Run {
    of: Type,
    n: usize,
    /// Whether it is an object, which elements of its own can follow.
    object: bool,
}

/// The data of a packfile as it is taken from one platform to another.
struct Move<'a> {
    data: &'a [u8],
    pf: &'a Packfile,
    objects: HashSet<u32>,
    from: Rules,
    to: Rules,
    /// By offset, found so far.
    runs: BTreeMap<usize, Run>,
    out: Vec<u8>,
    /// Where each pointer went.
    pointers: HashMap<u32, u32>,
    /// Fields of `hkRelArray` and where they went, in the object being moved.
    rel: Vec<(usize, usize)>,
}

impl Move<'_> {
    /// Adds the arrays in what is at `at`.
    fn find(&mut self, of: Type, at: usize) -> Result<(), String> {
        match of {
            Raw(..) | RelArray => {}
            Pointer => {
                // an object, unless it is within the file as a string is
                if let Some(&to) = self.pf.pointers.get(&(at as u32)).filter(|to| !self.objects.contains(to)) {
                    self.runs.entry(to as usize).or_insert(Run { of: BYTE, n: 0, object: false });
                }
            }
            Array(of) => {
                let n = u32_at(self.data, at + self.from.pointer)? as usize;
                let to = self.pf.pointers.get(&(at as u32)).map(|&to| to as usize);
                match (to, n) {
                    (None, 0) => {}
                    (None, _) => return Err(format!("array at {at:#x} has no fixup")),
                    (Some(to), n) => {
                        if self.runs.insert(to, Run { of: *of, n, object: false }).is_some() {
                            return Err(format!("array at {at:#x} is in use twice"));
                        }
                        let size = of.size(self.from);
                        if n.checked_mul(size).and_then(|all| all.checked_add(to)).is_none_or(|end| end > self.data.len()) {
                            return Err(format!("array at {at:#x} past the end"));
                        }
                        if !matches!(of, Raw(..)) {
                            (0..n).try_for_each(|i| self.find(*of, to + i * size))?;
                        }
                    }
                }
            }
            Class(c) => c.offsets(self.from).into_iter().try_for_each(|(field, o)| self.find(field, at + o))?,
        }
        Ok(())
    }

    fn copy(&mut self, from: usize, to: usize, n: usize) -> Result<(), String> {
        let bytes = self.data.get(from..from + n).ok_or_else(|| format!("field past the end at {from:#x}"))?;
        self.out[to..to + n].copy_from_slice(bytes);
        Ok(())
    }

    /// Writes what is at `from` to `to`, where there is room.
    fn field(&mut self, of: Type, from: usize, to: usize) -> Result<(), String> {
        match of {
            Raw(size, _) => self.copy(from, to, size),
            Pointer => {
                self.pointers.insert(from as u32, to as u32);
                Ok(())
            }
            Array(_) => {
                self.pointers.insert(from as u32, to as u32);
                self.copy(from + self.from.pointer, to + self.to.pointer, 8)
            }
            RelArray => {
                self.rel.push((from, to));
                self.copy(from, to, 4)
            }
            Class(c) => {
                let fields = c.offsets(self.from).into_iter().zip(c.offsets(self.to));
                fields.into_iter().try_for_each(|((field, a), (_, b))| self.field(field, from + a, to + b))
            }
        }
    }

    /// Writes the run at `at`, which ends by `end`, after what there is.
    fn run(&mut self, run: Run, at: usize, end: usize) -> Result<(), String> {
        let (size, new) = (run.of.size(self.from), run.of.size(self.to));
        let to = self.out.len();
        // a string has no length but to the next run
        let n = if matches!(run.of, Raw(1, 1)) && run.n == 0 { end - at } else { run.n };
        self.out.resize(to + n * new, 0);
        (0..n).try_for_each(|i| self.field(run.of, at + i * size, to + i * new))?;
        self.out.resize(self.out.len().next_multiple_of(ALIGNMENT), 0);
        let rel = std::mem::take(&mut self.rel);
        if run.object {
            let (tail, new_tail) = ((at + size).next_multiple_of(ALIGNMENT), self.out.len());
            self.out.extend_from_slice(self.data.get(tail..end).unwrap_or_default());
            for (field, new_field) in rel {
                if u16_at(self.data, field)? == 0 {
                    continue;
                }
                let elements = field + u16_at(self.data, field + 2)? as usize;
                if !(tail..end).contains(&elements) {
                    return Err(format!("elements of {field:#x} are not after their object"));
                }
                let distance = u16::try_from(new_tail + (elements - tail) - new_field).map_err(|_| "elements too far from their object")?;
                self.out[new_field + 2..new_field + 4].copy_from_slice(&distance.to_le_bytes());
            }
        }
        Ok(())
    }
}

/// A copy of a `bhkPhysicsSystem` block body for the PS4, or why there is none.
pub fn for_ps4(body: &[u8]) -> Result<Vec<u8>, String> {
    convert(body, PC, PS4)
}

fn convert(body: &[u8], from: Rules, to: Rules) -> Result<Vec<u8>, String> {
    let p = body.get(4..).ok_or("empty physics system")?;
    if p.get(0x10..0x14) != Some(&from.header()) {
        return Err("a packfile of another platform".into());
    }
    let pf = Packfile::parse(p)?;
    let [start, local, global, objects, exports, imports, end] = pf.bounds;
    if start + end != p.len() || exports != end || imports != end {
        return Err("a packfile with more than its data at the end".into());
    }
    let data = &p[start..start + local];
    let known = pf.objects.iter().map(|o| o.0).collect();
    let mut m =
        Move { data, pf: &pf, objects: known, from, to, runs: BTreeMap::new(), out: Vec::new(), pointers: HashMap::new(), rel: Vec::new() };
    for (at, name) in &pf.objects {
        let of = Class(class(name).ok_or_else(|| name.clone())?);
        m.runs.insert(*at as usize, Run { of, n: 1, object: true });
        m.find(of, *at as usize)?;
    }

    // where each run went
    let mut moved: HashMap<u32, u32> = HashMap::new();
    let runs: Vec<(usize, Run)> = m.runs.iter().map(|(&at, &run)| (at, run)).collect();
    if runs.first().is_none_or(|r| r.0 != 0) {
        return Err("data before the first object".into());
    }
    for (i, &(at, run)) in runs.iter().enumerate() {
        let next = runs.get(i + 1).map_or(data.len(), |r| r.0);
        if at + run.n * run.of.size(from) > next {
            return Err(format!("what is at {at:#x} runs into the next"));
        }
        moved.insert(at as u32, m.out.len() as u32);
        m.run(run, at, next)?;
    }
    let (mut out, pointers) = (m.out, m.pointers);

    // the tables keep their records' order and padding
    let tables = local..end;
    let shift = out.len() as i64 - data.len() as i64;
    let mut table = p[start + tables.start..start + tables.end].to_vec();
    let mut renew = |range: std::ops::Range<usize>, record: usize, words: &[(usize, &HashMap<u32, u32>)]| {
        for o in range.step_by(record) {
            let o = o - tables.start;
            if o + record > table.len() || u32_at(&table, o)? == u32::MAX {
                continue;
            }
            for &(word, to) in words {
                let old = u32_at(&table, o + word)?;
                let new = to.get(&old).ok_or_else(|| format!("a fixup of {old:#x}, which is no field or object known"))?;
                table[o + word..o + word + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
        Ok::<_, String>(())
    };
    renew(local..global, 8, &[(0, &pointers), (4, &moved)])?;
    renew(global..objects, 12, &[(0, &pointers), (8, &moved)])?;
    renew(objects..exports, 12, &[(0, &moved)])?;
    out.extend(table);

    let mut file = p[..start].to_vec();
    file[0x10..0x14].copy_from_slice(&to.header());
    for bound in 1..7 {
        let o = pf.bounds_at + 4 * bound;
        let new = (i64::from(u32_at(p, o)?) + shift) as u32;
        file[o..o + 4].copy_from_slice(&new.to_le_bytes());
    }
    file.extend(out);
    Ok([&(file.len() as u32).to_le_bytes()[..], &file].concat())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::nifraw::Nif;

    /// As the Creation Kit lays collision out of its own accord.
    const WIN32: Rules = Rules { pointer: 4, reuse_padding: false };

    fn offsets(name: &str, rules: Rules) -> Vec<usize> {
        class(name).unwrap().offsets(rules).into_iter().map(|f| f.1).collect()
    }

    #[test]
    fn classes_start_in_the_padding_of_their_parent() {
        let sizes = |rules| ["hknpSphereShape", "hknpConvexPolytopeShape", "hknpCapsuleShape", "hknpCompressedMeshShape", "hknpDynamicCompoundShape", "hknpDynamicCompoundShapeData"].map(|c| class(c).unwrap().size(rules));
        assert_eq!(sizes(PC), [0x40, 0x50, 0x70, 0xA0, 0xD0, 0x38]);
        assert_eq!(sizes(PS4), [0x30, 0x40, 0x60, 0xA0, 0xC0, 0x30]);
        assert_eq!(offsets("hknpConvexPolytopeShape", PC), [0, 8, 0x10, 0x18, 0x20, 0x30, 0x40, 0x44, 0x48]);
        assert_eq!(offsets("hknpConvexPolytopeShape", PS4), [0, 8, 0x10, 0x18, 0x20, 0x28, 0x2C, 0x30, 0x34]);
        assert_eq!(offsets("hknpScaledConvexShape", PS4)[5..], [0x28, 0x30, 0x40, 0x50, 0x60]);
        assert_eq!(offsets("hknpCompressedMeshShape", PS4)[5..], [0x28, 0x50, 0x58, 0x60, 0x78, 0x90, 0x94]);
        assert_eq!(offsets("hknpStaticCompoundShape", PS4)[5..], [0x28, 0x50, 0x60, 0x80, 0xA0, 0xA8, 0xB8]);
        assert_eq!(offsets("hknpShapeMassProperties", PS4), offsets("hknpShapeMassProperties", PC));
        assert_eq!(offsets("hknpPhysicsSystemData", PS4), offsets("hknpPhysicsSystemData", PC));
    }

    /// A block body for the PC of one object, from its data.
    fn alone(class: &str, data: &[u8]) -> Vec<u8> {
        let mut names = [class.as_bytes(), &[0]].concat();
        names.resize(names.len().next_multiple_of(16), 0xFF);
        let start = 0xC0 + names.len();
        let mut p = vec![0; 0xC0];
        let mut put = |at: usize, words: &[usize]| words.iter().enumerate().for_each(|(i, &w)| p[at + 4 * i..at + 4 * i + 4].copy_from_slice(&(w as u32).to_le_bytes()));
        put(0, &[0x57E0_E057, 0x10C0_C010, 0, 11, 0x0100_0108, 2]);
        put(0x3C, &[0xFFFF]);
        put(0x54, &[0xC0]);
        let (tables, end) = (data.len(), data.len() + 16);
        put(0x94, &[start, tables, tables, tables, end, end, end]);
        p[0x40..0x4E].copy_from_slice(b"__classnames__");
        p[0x80..0x88].copy_from_slice(b"__data__");
        p.extend(names);
        p.extend(data);
        p.extend([0; 12]);
        p.extend([0xFF; 4]);
        [&(p.len() as u32).to_le_bytes()[..], &p].concat()
    }

    #[test]
    fn elements_after_an_object_stay_in_its_reach() {
        let mut d = vec![0; 0x90];
        d[0x14..0x18].copy_from_slice(&0.5f32.to_le_bytes());
        // vertices, planes, faces and indices, and the first byte of each
        for (field, n, at, what) in [(0x30, 1u16, 0x50, 1), (0x40, 1, 0x60, 2), (0x44, 1, 0x70, 3), (0x48, 3, 0x74, 4)] {
            d[field..field + 2].copy_from_slice(&n.to_le_bytes());
            d[field + 2..field + 4].copy_from_slice(&(at as u16 - field as u16).to_le_bytes());
            d[at] = what;
        }
        let body = alone("hknpConvexPolytopeShape", &d);
        let made = for_ps4(&body).unwrap();
        assert_eq!(made[0x14..0x18], [8, 1, 1, 1]);
        assert_eq!(u32_at(&made, 0).unwrap() as usize, made.len() - 4);
        let pf = Packfile::parse(&made[4..]).unwrap();
        let data = &made[4 + pf.bounds[0]..][..pf.bounds[1]];
        assert_eq!(data.len(), 0x80);
        assert_eq!(data[0x14..0x18], 0.5f32.to_le_bytes());
        for (field, n, what) in [(0x28, 1, 1), (0x2C, 1, 2), (0x30, 1, 3), (0x34, 3, 4)] {
            assert_eq!(u16_at(data, field).unwrap(), n);
            assert_eq!(data[field + u16_at(data, field + 2).unwrap() as usize], what);
        }
        assert_eq!(convert(&made, PS4, PC).unwrap(), body);
    }

    #[test]
    fn what_is_not_known_is_refused() {
        assert_eq!(for_ps4(&alone("hkpRagdollConstraintData", &[0; 0x40])).unwrap_err(), "hkpRagdollConstraintData");
        assert!(for_ps4(&for_ps4(&alone("hknpSphereShape", &[0; 0x40])).unwrap()).is_err());
        assert!(for_ps4(&[0; 8]).is_err());
        // cut short anywhere
        let whole = alone("hknpSphereShape", &[0; 0x40]);
        assert!((0..whole.len()).all(|n| for_ps4(&whole[..n]).is_err()));
    }

    /// The physics systems of every NIF in a folder, by file name and place.
    fn systems(dir: &Path, out: &mut BTreeMap<(String, usize), Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                systems(&path, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("nif")) {
                let bytes = std::fs::read(&path).unwrap();
                let nif = Nif::parse(&bytes).unwrap();
                let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
                let found = (0..nif.blocks.len()).filter(|&b| nif.type_name(b) == "bhkPhysicsSystem");
                out.extend(found.map(|b| ((name.clone(), b), nif.blocks[b].1.to_vec())));
            }
        }
    }

    /// The body without what is past the last bit of a mesh's bit fields, which the Creation Kit leaves unset.
    fn without_spare_bits(body: &[u8], rules: Rules) -> Vec<u8> {
        let mut out = body.to_vec();
        // the tables, all that is read here, are alike for any size of pointer
        out[0x14] = 8;
        let pf = Packfile::parse(&out[4..]).unwrap();
        out[0x14] = body[0x14];
        let data = &mut out[4 + pf.bounds[0]..];
        for (at, _) in pf.objects.iter().filter(|o| o.1 == "hknpCompressedMeshShape") {
            let fields = MESH.offsets(rules);
            for (_, field) in &fields[fields.len() - 4..fields.len() - 2] {
                let field = *at as usize + field;
                let bits = u32_at(data, field + Array(&WORD).size(rules)).unwrap() as usize;
                if !bits.is_multiple_of(32) {
                    let word = pf.pointers[&(field as u32)] as usize + bits / 32 * 4;
                    let used = u32_at(data, word).unwrap() & ((1 << (bits % 32)) - 1);
                    data[word..word + 4].copy_from_slice(&used.to_le_bytes());
                }
            }
        }
        out
    }

    /// Against what the Creation Kit wrote for both, in folders `pc` and `stock` of each folder of `HAVOK_SAMPLES`.
    #[test]
    fn files_of_the_creation_kit() {
        let dirs = std::env::var_os("HAVOK_SAMPLES").map(|v| std::env::split_paths(&v).collect::<Vec<_>>());
        let home = || {
            let data = PathBuf::from(std::env::var_os("HOME")?).join("Projects/Scratch/previsibine-generator/data");
            Some(["ck-havok-pair", "ck-havok-pair-large"].map(|d| data.join(d)).to_vec())
        };
        let (mut wrong, mut all) = (Vec::new(), 0);
        for dir in dirs.or_else(home).unwrap_or_default().iter().filter(|d| d.join("stock").is_dir() && d.join("pc").is_dir()) {
            let [pc, stock] = ["pc", "stock"].map(|which| {
                let mut found = BTreeMap::new();
                systems(&dir.join(which), &mut found);
                found
            });
            assert!(!pc.is_empty() && pc.keys().eq(stock.keys()));
            all += pc.len();
            for (at, body) in &pc {
                assert!(convert(body, PC, PC).unwrap() == *body, "{at:?} is not kept");
                assert!(convert(&for_ps4(body).unwrap(), PS4, PC).unwrap() == *body, "{at:?} does not come back from the PS4");
                let made = convert(body, PC, WIN32).unwrap();
                let [made, stock] = [&made, &stock[at]].map(|b| without_spare_bits(b, WIN32));
                let apart: Vec<usize> = (0..made.len().max(stock.len())).filter(|&i| made.get(i) != stock.get(i)).collect();
                if !apart.is_empty() {
                    wrong.push(format!("{at:?}: {:#x} bytes for {:#x}, {} apart: {:#x?}", made.len(), stock.len(), apart.len(), &apart[..apart.len().min(8)]));
                }
            }
        }
        assert!(wrong.is_empty(), "{} of {all}\n{}", wrong.len(), wrong.join("\n"));
    }
}
