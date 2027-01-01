// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What casts the shadows of the sun: the combined meshes of cells against the references they stand for.

use super::*;

/// Vertex attributes by their bits in a vertex descriptor.
const ATTRIBUTES: [(u64, &str); 5] = [(1, "position"), (2, "uv"), (8, "normal"), (0x10, "tangent"), (0x20, "colour")];
const LIT: u64 = 1 | 2 | 8 | 0x10;
const COLOUR: u64 = 0x20;

/// How the meshes' shapes cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rules {
    /// By their geometry, flags and alpha tests.
    Files,
    /// As the game was seen to draw them: one that lacks a vertex attribute its shader declares casts nothing, and one hidden from all
    /// but shadow passes casts as if its alpha test were off.
    Game,
}

/// A shape that lacks vertex attributes its shader declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lacking {
    pub mesh: u32,
    /// Its place in the mesh.
    pub shape: usize,
    pub material: String,
    pub shadow_only: bool,
    pub lacks: Vec<&'static str>,
    pub triangles: usize,
}

/// Geometry that casts, each vertex tagged with the line of [`Scene::labels`] that says what it is of. What is not combined and the
/// terrain have [`OTHER`].
pub struct Casters {
    /// The references that were combined, as placed.
    pub source: Scene,
    /// The combined meshes.
    pub combined: Scene,
    /// By mesh and shape, whatever the rules.
    pub lacking: Vec<Lacking>,
    /// Shapes only shadow passes draw, and how many of them are alpha tested.
    pub shadow_only: [usize; 2],
    pub notes: Vec<String>,
}

struct Side {
    scene: Scene,
    mats: Materials,
    untestable: BTreeMap<String, usize>,
}

impl Side {
    fn add(&mut self, part: &DrawPart, solid: bool, door: bool, vertices: &[[f32; 3]], place: impl Fn([f32; 3]) -> [f32; 3], id: u32) {
        let alpha = match &part.drawn.alpha {
            _ if !part.drawn.casts => return,
            Alpha::Tested { texture, .. } if !solid => {
                if self.mats.mips.get(texture).is_none_or(Option::is_none) {
                    *self.untestable.entry(texture.clone()).or_default() += 1;
                    return;
                }
                &part.drawn.alpha
            }
            _ => &Alpha::Opaque,
        };
        let Some(mat) = self.mats.slot(alpha, part.drawn.two_sided, false, door) else { return };
        let base = self.scene.vertices.len() as u32;
        let all = vertices.iter().zip(&part.uvs).zip(&part.alphas);
        self.scene.vertices.extend(all.map(|((v, uv), &alpha)| Vertex { pos: place(*v), uv: *uv, id, mat, alpha }));
        self.scene.indices.extend(part.triangles.iter().flat_map(|t| t.map(|i| base + u32::from(i))));
    }

    fn label(&mut self, label: String) -> u32 {
        self.scene.labels.push(label);
        self.scene.labels.len() as u32 - 1
    }

    fn done(mut self) -> (Scene, BTreeMap<String, usize>) {
        self.scene.targets = self.scene.labels.len();
        self.scene.front = Some(wgpu::FrontFace::Ccw);
        self.scene.mats = std::mem::take(&mut self.mats.slots);
        self.scene.texels = std::mem::take(&mut self.mats.texels);
        (self.scene, self.untestable)
    }
}

/// The attributes that the shader of a shape declares and vertices laid out by `desc` lack.
fn lacks(desc: u64, coloured: bool) -> Vec<&'static str> {
    let wanted = if coloured { LIT | COLOUR } else { LIT };
    ATTRIBUTES.iter().filter(|(bit, _)| wanted & !(desc >> 44) & bit != 0).map(|(_, name)| *name).collect()
}

/// What casts in `cells`. `refs` are the cells' references as dumped. Without `sources`, [`Casters::source`] stays empty.
pub fn load(cells: &[(CellLists, Vec<Reference>)], refs: &[Vec<Ref>], src: &dyn AssetSource, csgs: &[Csg], rules: Rules, sources: bool, max_texture: usize) -> Result<Casters, String> {
    let mut notes = Vec::new();
    let drawn_loose = |r: &Ref| r.precombined.is_none() && (r.occludes() || stands(r, 3));
    let used = |r: &&Ref| sources && r.precombined.is_some() || drawn_loose(r);
    let mut models: Vec<&scene::Model> = refs.iter().flatten().filter(used).map(|r| &r.model).collect();
    models.sort_unstable();
    models.dedup();
    let meshes = scene::load_meshes(models.iter().copied(), src, 1.0);
    let parts = draw_parts(&models, &meshes, src);
    let mut shapes = Vec::new();
    for (lists, _) in cells {
        let names: Vec<String> = lists.xcri.iter().map(|&h| previsibine::precombine::oc_path(&lists.plugin, lists.cell, h)).collect();
        for (&hash, bytes) in lists.xcri.iter().zip(src.read_all(&names)) {
            let Some(bytes) = bytes else {
                notes.push(format!("missing: combined mesh {hash:08x} of cell {:06X}:{}", lists.cell, lists.plugin));
                continue;
            };
            let (of, missing) = combined::shapes(&[&bytes], csgs, src, true).map_err(|e| format!("combined mesh {hash:08x}: {e}"))?;
            notes.extend(missing.iter().map(|m| format!("missing: {m}, in combined mesh {hash:08x}")));
            shapes.extend(of.into_iter().enumerate().map(|(n, s)| (hash, n, s)));
        }
    }
    let side = |of: &mut dyn Iterator<Item = &DrawPart>| Side { scene: Scene::default(), mats: Materials::new(of, 8, src, max_texture), untestable: BTreeMap::new() };
    let mut source = side(&mut parts.values().flatten());
    let mut combined = side(&mut parts.values().flatten().chain(shapes.iter().flat_map(|s| &s.2).map(|o| &o.part)));
    for r in refs.iter().flatten().filter(used) {
        let (Some(dp), Some(Ok(mesh))) = (parts.get(&r.model), meshes.get(&r.model)) else {
            notes.push(format!("missing: {} of {:08x}", r.model.path, r.form_id));
            continue;
        };
        let at = r.placement();
        let (m, door) = (at.matrix(), r.opens());
        for (j, (part, mp)) in dp.iter().zip(&mesh.parts).enumerate() {
            let place = |v| at.apply(&m, v);
            if r.precombined.is_some() {
                let id = source.label(format!("{:08x} {}#{j} {}", r.form_id, r.model.path, part.shader));
                source.add(part, false, door, &mp.vertices, place, id);
            } else {
                if sources {
                    source.add(part, false, door, &mp.vertices, place, OTHER);
                }
                combined.add(part, false, door, &mp.vertices, place, OTHER);
            }
        }
    }
    let (mut lacking, mut shadow_only) = (Vec::new(), [0; 2]);
    for (hash, n, shape) in &shapes {
        let Some(first) = shape.first() else { continue };
        let part = &first.part;
        let tested = matches!(part.drawn.alpha, Alpha::Tested { .. });
        if part.hidden {
            shadow_only[0] += 1;
            shadow_only[1] += usize::from(tested);
        }
        // an effect's shader declares others
        let lit = !matches!(part.drawn.alpha, Alpha::Through { .. });
        let mut missing: Vec<&str> = if lit { shape.iter().flat_map(|o| lacks(o.desc, o.part.coloured)).collect() } else { Vec::new() };
        missing.sort_unstable();
        missing.dedup();
        let refused = !missing.is_empty();
        if refused {
            let triangles = shape.iter().map(|o| o.part.triangles.len() * o.instances.len()).sum();
            lacking.push(Lacking { mesh: *hash, shape: *n, material: part.shader.clone(), shadow_only: part.hidden, lacks: missing, triangles });
        }
        let id = combined.label(format!("mesh {hash:08x} shape {n}{} {}", if part.hidden { " (shadows only)" } else { "" }, part.shader));
        if refused && rules == Rules::Game {
            continue;
        }
        for o in shape {
            for i in &o.instances {
                combined.add(&o.part, part.hidden && rules == Rules::Game, false, &o.vertices, |v| combined::place(i, v), id);
            }
        }
    }
    for (lists, own) in cells {
        if let Some((vertices, triangles)) = lib_cell(lists, own).land_grid() {
            let part = terrain(vertices.len(), triangles);
            [&mut source, &mut combined].into_iter().skip(usize::from(!sources)).for_each(|s| s.add(&part, false, false, &vertices, |v| v, OTHER));
        }
    }
    notes.sort_unstable();
    notes.dedup();
    let ((source, a), (combined, b)) = (source.done(), combined.done());
    notes.extend(a.into_iter().map(|(t, n)| format!("missing: texture {t} of the alpha test of {n} parts of references, left out")));
    notes.extend(b.into_iter().map(|(t, n)| format!("missing: texture {t} of the alpha test of {n} parts of combined meshes, left out")));
    Ok(Casters { source, combined, lacking, shadow_only, notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_lacks_what_the_shader_reads() {
        // positions; positions and uvs; what shadow passes draw as written; full vertices with colours
        assert_eq!(lacks(0x0000_1000_0000_0002, false), ["uv", "normal", "tangent"]);
        assert_eq!(lacks(0x0000_3000_0000_0203, false), ["normal", "tangent"]);
        assert_eq!(lacks(0x0001_b000_0022_0203, false), [""; 0]);
        assert_eq!(lacks(0x0001_b000_0043_0205, true), ["colour"]);
        assert_eq!(lacks(0x0003_b000_0043_0205, true), [""; 0]);
    }

    fn part(alpha: Alpha, casts: bool) -> DrawPart {
        let drawn = Drawn { alpha, two_sided: false, decal: false, tree: false, casts };
        DrawPart { uvs: vec![[0.0; 2]; 3], alphas: vec![1.0; 3], triangles: vec![[0, 1, 2]], drawn, hidden: false, coloured: false, shader: String::new(), bound: None }
    }

    struct Nothing;
    impl AssetSource for Nothing {
        fn read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    #[test]
    fn only_what_casts_is_there_and_solid_needs_no_texture() {
        let test = || Alpha::Tested { cutoff: 0.5, texture: "textures/a.dds".into(), uv: [0.0, 0.0, 1.0, 1.0], tile: [true; 2] };
        let parts = [part(Alpha::Opaque, true), part(Alpha::Opaque, false), part(test(), true)];
        let side = || Side { scene: Scene::default(), mats: Materials::new(parts.iter(), 8, &Nothing, 1024), untestable: BTreeMap::new() };
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let (mut tests, mut solid) = (side(), side());
        for p in &parts {
            tests.add(p, false, false, &corners, |v| v, 0);
            solid.add(p, true, false, &corners, |v| v, 0);
        }
        let ((tests, left), (solid, none)) = (tests.done(), solid.done());
        assert_eq!((tests.indices.len(), left.len()), (3, 1));
        assert_eq!((solid.indices.len(), none.len()), (6, 0));
        let mut doors = side();
        [false, true].iter().for_each(|&door| doors.add(&parts[0], false, door, &corners, |v| v, 0));
        let (doors, _) = doors.done();
        assert_eq!([0, 3].map(|v| doors.mats[doors.vertices[v].mat as usize].flags & DOOR), [0, DOOR]);
    }
}
