// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which triangles nobody can see: no way out of them leads to where someone can be, directly or past the fronts of
//! other triangles. What is behind an opaque surface is out of sight.

use previsibine::scene::Tri;
use previsibine::sight::normal;
use rayon::prelude::*;

type V = [f32; 3];

fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: V, b: V) -> V {
    std::array::from_fn(|k| a[k] - b[k])
}

fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn unit(a: V) -> V {
    let l = dot(a, a).sqrt();
    a.map(|v| v / l)
}

/// An opaque triangle that blocks sight, and whether it is drawn from behind too.
pub struct Blocker {
    pub tri: Tri,
    pub two_sided: bool,
    /// Its index among the triangles asked about.
    pub id: usize,
}

struct Node {
    lo: V,
    hi: V,
    /// First triangle and count, or second child and 0; the first child is the next node.
    at: u32,
    n: u32,
}

/// What a way out that meets nothing leads to.
#[derive(Clone, Copy, PartialEq)]
pub enum Beyond {
    Open,
    /// Open sky, solid ground.
    Ground,
    /// Someone is only where the eyes given are.
    Void,
}

pub struct Bvh {
    beyond: Beyond,
    nodes: Vec<Node>,
    blockers: Vec<Blocker>,
}

const LEAF: usize = 4;
/// Two surfaces facing each other closer than this have nothing but the gap between them to be seen from.
const GAP: f32 = 4.0;
const LIFT: f32 = 0.05;

fn centre(b: &Blocker, k: usize) -> f32 {
    b.tri[0][k] + b.tri[1][k] + b.tri[2][k]
}

fn split(b: &mut [Blocker], first: usize, out: &mut Vec<Node>) {
    let (mut lo, mut hi, mut clo, mut chi) = ([f32::MAX; 3], [f32::MIN; 3], [f32::MAX; 3], [f32::MIN; 3]);
    for t in b.iter() {
        for k in 0..3 {
            for v in &t.tri {
                (lo[k], hi[k]) = (lo[k].min(v[k]), hi[k].max(v[k]));
            }
            let c = centre(t, k);
            (clo[k], chi[k]) = (clo[k].min(c), chi[k].max(c));
        }
    }
    let at = out.len();
    out.push(Node { lo, hi, at: first as u32, n: b.len() as u32 });
    if b.len() <= LEAF {
        return;
    }
    let k = (0..3).max_by(|&i, &j| (chi[i] - clo[i]).total_cmp(&(chi[j] - clo[j]))).unwrap();
    let mid = b.len() / 2;
    b.select_nth_unstable_by(mid, |x, y| centre(x, k).total_cmp(&centre(y, k)));
    let (l, r) = b.split_at_mut(mid);
    split(l, first, out);
    (out[at].at, out[at].n) = (out.len() as u32, 0);
    split(r, first + mid, out);
}

impl Bvh {
    pub fn new(mut blockers: Vec<Blocker>, beyond: Beyond) -> Self {
        let mut nodes = Vec::new();
        if !blockers.is_empty() {
            split(&mut blockers, 0, &mut nodes);
        }
        Self { beyond, nodes, blockers }
    }

    /// The triangle whose front the way from `o` along `d` meets, `None` behind one, or whether it leads out into the open.
    fn meet(&self, o: V, d: V) -> Result<Option<usize>, bool> {
        let inv = d.map(|v| 1.0 / v);
        let mut best = f32::MAX;
        let mut met = Err(match self.beyond {
            Beyond::Open => true,
            // flatter ways can pass below the end of the terrain
            Beyond::Ground => d[2] > 0.1,
            Beyond::Void => false,
        });
        let mut stack = [0u32; 64];
        let mut top = usize::from(!self.nodes.is_empty());
        while top > 0 {
            top -= 1;
            let i = stack[top] as usize;
            let n = &self.nodes[i];
            let (mut near, mut far) = (0f32, best);
            for k in 0..3 {
                let (a, b) = ((n.lo[k] - o[k]) * inv[k], (n.hi[k] - o[k]) * inv[k]);
                (near, far) = (near.max(a.min(b)), far.min(a.max(b)));
            }
            if near > far {
                continue;
            }
            if n.n == 0 {
                (stack[top], stack[top + 1]) = (n.at, i as u32 + 1);
                top += 2;
                continue;
            }
            for b in &self.blockers[n.at as usize..(n.at + n.n) as usize] {
                let (e1, e2) = (sub(b.tri[1], b.tri[0]), sub(b.tri[2], b.tri[0]));
                let p = cross(d, e2);
                let det = dot(e1, p);
                if det.abs() < 1e-9 {
                    continue;
                }
                let s = sub(o, b.tri[0]);
                let u = dot(s, p) / det;
                let q = cross(s, e1);
                let v = dot(d, q) / det;
                let t = dot(e2, q) / det;
                if u < 0.0 || v < 0.0 || u + v > 1.0 || t <= 0.0 || t >= best {
                    continue;
                }
                // det is positive for a front met head on
                (best, met) = (t, Ok(((det > 0.0 || b.two_sided) && t > GAP).then_some(b.id)));
            }
        }
        met
    }
}

/// Directions over the half space of +z.
fn dome(n: usize) -> Vec<V> {
    (0..n)
        .map(|i| {
            let z = (i as f32 + 0.5) / n as f32;
            let (s, c) = (i as f32 * 2.399_963).sin_cos();
            let r = (1.0 - z * z).sqrt();
            [r * c, r * s, z]
        })
        .collect()
}

/// Points spread over a triangle, more on larger ones.
fn samples(t: &Tri) -> Vec<V> {
    let n = normal(t);
    let steps = (dot(n, n).sqrt() / 2.0 / 1024.0).sqrt().ceil().clamp(2.0, 12.0) as usize;
    let mut out = Vec::new();
    for i in 0..=steps {
        for j in 0..=steps - i {
            // drawn in from the edges, which often touch what they join
            let (u, v) = (0.02 + 0.94 * i as f32 / steps as f32, 0.02 + 0.94 * j as f32 / steps as f32);
            out.push(std::array::from_fn(|k| t[0][k] + u * (t[1][k] - t[0][k]) + v * (t[2][k] - t[0][k])));
        }
    }
    out
}

/// Whether each of `tris` is hidden from everywhere, looking at both sides of those `two_sided`. `eyes` are places
/// someone can be.
pub fn hidden(scene: &Bvh, tris: &[(Tri, bool)], eyes: &[V], rays: usize) -> Vec<bool> {
    let dome = dome(rays);
    let mut seen = vec![false; tris.len()];
    for (eye, d) in eyes.iter().flat_map(|e| dome.iter().flat_map(move |d| [(e, *d), (e, d.map(|v| -v))])) {
        if let Ok(Some(id)) = scene.meet(*eye, d) {
            seen[id] = true;
        }
    }
    loop {
        let more = spread(scene, tris, &dome, &seen);
        if more == seen {
            return seen.into_iter().map(|s| !s).collect();
        }
        seen = more;
    }
}

/// `seen` and the triangles from which there is a way into the open or to the front of a seen one.
fn spread(scene: &Bvh, tris: &[(Tri, bool)], dome: &[V], seen: &[bool]) -> Vec<bool> {
    tris.par_iter()
        .zip(seen)
        .map(|((t, two_sided), already)| {
            let n = normal(t);
            if *already || dot(n, n) < 1e-12 {
                return *already;
            }
            let n = unit(n);
            let points = samples(t);
            let sides = if *two_sided { &[1.0, -1.0][..] } else { &[1.0] };
            sides.iter().any(|side| {
                let z = n.map(|v| v * side);
                let x = unit(cross(z, if z[0].abs() < 0.7 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] }));
                let y = cross(z, x);
                dome.iter().any(|d| {
                    let d = std::array::from_fn(|k| x[k] * d[0] + y[k] * d[1] + z[k] * d[2]);
                    points.iter().any(|p| match scene.meet(std::array::from_fn(|k| p[k] + LIFT * z[k]), d) {
                        Ok(met) => met.is_some_and(|id| seen[id]),
                        Err(open) => open,
                    })
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Around `lo..hi` on all axes, facing out.
    fn cube(lo: f32, hi: f32) -> Vec<Tri> {
        let mut out = Vec::new();
        for k in 0..3 {
            for (end, flip) in [(lo, true), (hi, false)] {
                let at = |u: f32, v: f32| {
                    let mut p = [0.0; 3];
                    (p[k], p[(k + 1) % 3], p[(k + 2) % 3]) = (end, u, v);
                    p
                };
                let q = [at(lo, lo), at(hi, lo), at(hi, hi), at(lo, hi)];
                for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                    out.push(if flip { [t[0], t[2], t[1]] } else { t });
                }
            }
        }
        out
    }

    #[test]
    fn what_is_inside_or_pressed_against_something_is_hidden() {
        let (outer, inner) = (cube(-50.0, 50.0), cube(-10.0, 10.0));
        let neighbour: Vec<Tri> = outer.iter().map(|t| t.map(|v| [v[0] + 100.0, v[1], v[2]])).collect();
        let all: Vec<Tri> = [outer, inner, neighbour].concat();
        let blockers = all.iter().enumerate().map(|(id, &tri)| Blocker { tri, two_sided: false, id }).collect();
        let seen = hidden(&Bvh::new(blockers, Beyond::Open), &all.iter().map(|&t| (t, false)).collect::<Vec<_>>(), &[], 32);
        // the face towards +x of the first, all of the second, the face towards -x of the third
        let want: Vec<bool> = (0..36).map(|i| matches!(i, 2..4 | 12..24 | 24..26)).collect();
        assert_eq!(seen, want);
        // a room with a pillar, seen from within only when someone is there
        let room: Vec<Tri> = cube(-50.0, 50.0).iter().map(|t| [t[0], t[2], t[1]]).chain(cube(-10.0, 10.0)).collect();
        let blockers = |ts: &[Tri]| ts.iter().enumerate().map(|(id, &tri)| Blocker { tri, two_sided: false, id }).collect();
        let shut = Bvh::new(blockers(&room), Beyond::Void);
        let tris: Vec<_> = room.iter().map(|&t| (t, false)).collect();
        assert_eq!(hidden(&shut, &tris, &[], 32), [true; 24]);
        assert_eq!(hidden(&shut, &tris, &[[30.0, 0.0, 0.0]], 32), [false; 24]);
        // see-through from outside: nothing blocks
        assert_eq!(hidden(&Bvh::new(Vec::new(), Beyond::Open), &[(all[12], false)], &[], 32), [false]);
    }
}
