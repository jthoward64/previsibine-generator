// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which pieces of free space each target can be seen from, in one submission.

use rayon::prelude::*;

use super::{EXACT, Gpu, MAX_GROUPS, OVERLAP, pipeline};
use crate::scene::Tri;
use crate::voxel::Grid;

const HEAD: &str = "
struct Params { ox: f32, oy: f32, oz: f32, size: f32, dx: u32, dy: u32, dz: u32, near: u32, reach: u32, tris: u32, room: u32, zero: u32, half: f32, thin: u32 }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> tris: array<f32>;
const B = 8u;
const ROW = 65535u;
// what a cube has in place of where its labels start
const ONE = 0xffffffffu;
const SOLID = 0xfffffffeu;
// with every cube about it solid too
const DEAD = 0xfffffffdu;

fn origin() -> vec3<f32> { return vec3(p.ox, p.oy, p.oz); }
fn dims() -> vec3<u32> { return vec3(p.dx, p.dy, p.dz); }

fn at(v: vec3<f32>) -> vec3<u32> {
    let d = v - origin();
    return min(vec3<u32>(max(vec3(div(d.x, p.size), div(d.y, p.size), div(d.z, p.size)), vec3(0.0))), dims() - 1u);
}

fn low(t: array<vec3<f32>, 3>) -> vec3<u32> { return at(min(min(t[0], t[1]), t[2]) - 0.01); }
fn high(t: array<vec3<f32>, 3>) -> vec3<u32> { return at(max(max(t[0], t[1]), t[2]) + 0.01); }
fn normal(t: array<vec3<f32>, 3>) -> vec3<f32> { return crossed(t[1] - t[0], t[2] - t[0]); }

// where the chain of a run's triangles in a cube starts, of `n`, a power of two; others may be in it
fn chain(run: u32, cube: u32, n: u32) -> u32 {
    var h = (run * 0x9e3779b1u) ^ (cube * 0x85ebca6bu);
    h = (h ^ (h >> 15u)) * 0xc2b2ae35u;
    return (h ^ (h >> 13u)) & (n - 1u);
}
";

/// Each triangle's cubes, as `queue` with the place of the next in its chain and 1, and which way it faces.
const SPREAD: &str = "
@group(0) @binding(2) var<storage, read_write> ways: array<u32>;
@group(0) @binding(3) var<storage, read_write> queue: array<u32>;
// workgroups, then how many `queue` was given
@group(0) @binding(4) var<storage, read_write> args: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read> cubes: array<vec2<u32>>;
@group(0) @binding(6) var<storage, read> run_of: array<u32>;
@group(0) @binding(7) var<storage, read_write> chains: array<atomic<u32>>;

// to the nearest whole number, halves away from 0, as an i8
fn byte(f: f32) -> u32 {
    let c = clamp(f, -128.0, 127.0);
    let whole = i32(c);
    let over = c - f32(whole);
    return u32(whole + i32(over >= 0.5) - i32(over <= -0.5)) & 0xffu;
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let i = (wg.x + wg.y * ROW) * 64u + li;
    if i >= p.tris { return; }
    let t = tri(i);
    let n = normal(t);
    ways[i] = (byte(n.x * 4.0) << 16u) | (byte(n.y * 4.0) << 8u) | byte(n.z * 4.0);
    let c0 = low(t) / B;
    let c1 = high(t) / B;
    let long = abs(n.x) + abs(n.y) + abs(n.z);
    let e = array(t[1] - t[0], t[2] - t[1], t[0] - t[2]);
    // the plane of one far longer than high goes by rounding
    let sliver = max(max(dot(e[0], e[0]), dot(e[1], e[1])), dot(e[2], e[2])) > 64.0 * length(n);
    let cut = !sliver && any(c0 != c1);
    let nb = dims() / B;
    for (var z = c0.z; z <= c1.z; z++) {
        for (var y = c0.y; y <= c1.y; y++) {
            for (var x = c0.x; x <= c1.x; x++) {
                let c = vec3(x, y, z);
                if cut && abs(dot(n, origin() + (vec3<f32>(c) + 0.5) * f32(B) * p.size - t[0])) > f32(B / 2u + 2u) * p.size * long { continue; }
                let id = x + nb.x * (y + nb.y * z);
                if cubes[id].y == DEAD { continue; }
                let to = atomicAdd(&args[3], 1u);
                if to < p.room {
                    queue[3u * to] = i;
                    queue[3u * to + 1u] = id;
                    queue[3u * to + 2u] = atomicExchange(&chains[chain(run_of[i], id, arrayLength(&chains))], to + 1u);
                }
            }
        }
    }
}
";

const ARGS: &str = "
struct Params { ox: f32, oy: f32, oz: f32, size: f32, dx: u32, dy: u32, dz: u32, near: u32, reach: u32, tris: u32, room: u32, zero: u32, half: f32, thin: u32 }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read_write> args: array<u32>;
@compute @workgroup_size(1)
fn main() {
    let groups = (min(args[3], p.room) + 63u) / 64u;
    args[0] = min(groups, 1024u);
    args[1] = 1u;
    args[2] = 1u;
}
";

/// Per voxel a triangle touches, in the cube of a place in `queue`: a free one's piece is marked; of a solid one those of the
/// free voxels in front of the triangle within the least distance there are any, if none before it in its run that faces
/// the same way touches the voxel. In a thin layer a voxel's middle is what is in front, and a free one with its middle behind is as a solid one.
const SEE: &str = "
@group(0) @binding(2) var<storage, read> ways: array<u32>;
@group(0) @binding(3) var<storage, read> queue: array<u32>;
@group(0) @binding(4) var<storage, read> args: array<u32>;
@group(0) @binding(5) var<storage, read> cubes: array<vec2<u32>>;
@group(0) @binding(6) var<storage, read> labels: array<u32>;
@group(0) @binding(7) var<storage, read> bits: array<u32>;
@group(0) @binding(8) var<storage, read> run_of: array<u32>;
struct Run { first: u32, x: u32, y: u32, z: u32, ny: u32, rows: u32 }
@group(0) @binding(9) var<storage, read> runs: array<Run>;
// by y and z in a target's box of cubes, what a piece's number is from its bit in `marks`
@group(0) @binding(10) var<storage, read> rows: array<u32>;
@group(0) @binding(11) var<storage, read_write> marks: array<atomic<u32>>;
@group(0) @binding(12) var<storage, read> chains: array<u32>;

fn middle(v: vec3<u32>) -> vec3<f32> {
    let a = origin() + mul3(vec3<f32>(v), p.size);
    return (a + (a + p.size)) * 0.5;
}

fn holds(t: array<vec3<f32>, 3>, c: vec3<f32>) -> bool {
    let h = vec3(p.size * 0.5);
    return all(abs(t[0] - c) < h) || all(abs(t[1] - c) < h) || all(abs(t[2] - c) < h);
}

fn is_solid(v: vec3<u32>) -> bool {
    let i = v.x + p.dx * (v.y + p.dy * v.z);
    return ((bits[i / 32u] >> (i % 32u)) & 1u) != 0u;
}

fn piece(v: vec3<u32>) -> u32 {
    let c = v / B;
    let nb = dims() / B;
    let cube = cubes[c.x + nb.x * (c.y + nb.y * c.z)];
    if cube.y == ONE { return cube.x; }
    let l = v % B;
    let i = l.x + B * (l.y + B * l.z);
    return cube.x + ((labels[cube.y + i / 2u] >> (16u * (i % 2u))) & 0xffffu);
}

fn mark_of(r: Run, v: vec3<u32>, own: u32) -> u32 {
    return rows[r.rows + (v.z / B - r.z) * r.ny + v.y / B - r.y] + own;
}

fn marked(m: u32) -> bool {
    return ((atomicLoad(&marks[m / 32u]) >> (m % 32u)) & 1u) != 0u;
}

fn faces(n: vec3<f32>, o: vec3<f32>, u: vec3<u32>) -> bool {
    let a = origin() + mul3(vec3<f32>(u), p.size);
    return dot3(n, select(select(a, a + p.size, n > vec3(0.0)), a + p.size * 0.5, p.thin != 0u) - o) > 0.0;
}

fn earlier(first: u32, i: u32, id: u32, v: vec3<u32>, c: vec3<f32>) -> bool {
    let way = ways[i];
    var next = chains[chain(run_of[i], id, arrayLength(&chains))];
    for (var n = 0u; n < p.room && next != 0u; n++) {
        let q = 3u * (next - 1u);
        next = queue[q + 2u];
        let j = queue[q];
        if j < first || j >= i || queue[q + 1u] != id || ways[j] != way { continue; }
        let t = tri(j);
        if any(v < low(t)) || any(v > high(t)) { continue; }
        if holds(t, c) { return true; }
        let over = sat_overlaps(sat_of(t), t[0], c, p.half);
        if over == 1u || over == 2u && tri_box_overlap(c, vec3(p.half), t) { return true; }
    }
    return false;
}

fn before(r: Run, i: u32, id: u32, t: array<vec3<f32>, 3>, n: vec3<f32>, v: vec3<u32>, c: vec3<f32>) {
    var alone = false;
    var last = 0xffffffffu;
    for (var d = p.near; d <= p.reach; d++) {
        var found = false;
        let lo = max(v, vec3(d)) - d;
        let hi = min(v + d, dims() - 1u);
        let wide = min(hi.x - lo.x, 16u);
        for (var z = lo.z; z <= hi.z; z++) {
            for (var y = lo.y; y <= hi.y; y++) {
                let at = lo.x + p.dx * (y + p.dy * z);
                let w = at / 32u;
                var row = bits[w] >> (at % 32u);
                if at % 32u + wide > 31u && w + 1u < arrayLength(&bits) { row |= bits[w + 1u] << (32u - at % 32u); }
                row = ~row & (0xffffffffu >> (31u - wide));
                // those nearer were looked at
                let dz = max(z, v.z) - min(z, v.z);
                let dy = max(y, v.y) - min(y, v.y);
                if d > p.near && max(dy, dz) < d {
                    row &= select(0u, 1u, v.x >= d) | select(0u, 1u << ((v.x + d - lo.x) & 31u), v.x + d - lo.x <= wide);
                }
                // from the end the triangle faces, as none past one it does not is one it does; voxels in a row in a cube are of one piece
                while row != 0u {
                    let i0 = select(firstTrailingBit(row), firstLeadingBit(row), n.x > 0.0);
                    let u = vec3(lo.x + i0, y, z);
                    if !faces(n, t[0], u) { break; }
                    found = true;
                    if n.x > 0.0 {
                        let least = max(u.x / B * B, lo.x) - lo.x;
                        let gaps = ~row & ((1u << i0) - 1u);
                        row &= (1u << max(least, select(firstLeadingBit(gaps) + 1u, 0u, gaps == 0u))) - 1u;
                    } else {
                        let gaps = ~row & (0xfffffffeu << i0);
                        row &= 0xffffffffu << min(min((u.x / B + 1u) * B - lo.x, 31u), firstTrailingBit(gaps));
                    }
                    let own = piece(u);
                    if own == last { continue; }
                    last = own;
                    let m = mark_of(r, u, own);
                    if marked(m) { continue; }
                    if !alone {
                        if earlier(r.first, i, id, v, c) { return; }
                        alone = true;
                    }
                    atomicOr(&marks[m / 32u], 1u << (m % 32u));
                }
            }
        }
        if found { return; }
    }
}

// each goes through many of `queue`, a voxel a turn, as those side by side wait for the one with the most to do
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let nb = dims() / B;
    let all = min(args[3], p.room);
    var q = (wg.x + wg.y * ROW) * 64u + li;
    if q >= all { return; }
    let stride = args[0] * args[1] * 64u;
    var i: u32;
    var id: u32;
    var t: array<vec3<f32>, 3>;
    var n: vec3<f32>;
    var r: Run;
    var lo: vec3<u32>;
    var hi: vec3<u32>;
    var sat: Sat;
    var v: vec3<u32>;
    var c: vec3<f32>;
    var at: vec3<u32>;
    var left = false;
    loop {
        // on to the next that has to look about itself
        var found = false;
        while !found {
            if !left {
                if q >= all { break; }
                i = queue[3u * q];
                id = queue[3u * q + 1u];
                q += stride;
                let o = vec3(id % nb.x, id / nb.x % nb.y, id / (nb.x * nb.y)) * B;
                t = tri(i);
                n = normal(t);
                r = runs[run_of[i]];
                lo = max(low(t), o);
                hi = min(high(t), o + B - 1u);
                if any(lo > hi) { continue; }
                sat = sat_of(t);
                v = lo;
                left = true;
            }
            at = v;
            v.x++;
            if v.x > hi.x {
                v.x = lo.x;
                v.y++;
                if v.y > hi.y {
                    v.y = lo.y;
                    v.z++;
                    left = v.z <= hi.z;
                }
            }
            c = middle(at);
            let past = is_solid(at) || (p.thin != 0u && dot3(n, c - t[0]) < 0.0);
            var m = 0u;
            if !past {
                m = mark_of(r, at, piece(at));
                if marked(m) { continue; }
            }
            var over = select(sat_overlaps(sat, t[0], c, p.half), 1u, holds(t, c));
            if over == 2u { over = u32(tri_box_overlap(c, vec3(p.half), t)); }
            if over == 0u { continue; }
            if past {
                found = true;
            } else if p.thin == 0u || !earlier(r.first, i, id, at, c) {
                atomicOr(&marks[m / 32u], 1u << (m % 32u));
            }
        }
        if !found { return; }
        before(r, i, id, t, n, at, c);
    }
}
";

/// Every pipeline's shader, in the order of [`Passes`]'s fields.
pub(super) fn sources() -> [String; 3] {
    [format!("{HEAD}{EXACT}{OVERLAP}{SPREAD}"), ARGS.to_string(), format!("{HEAD}{EXACT}{OVERLAP}{SEE}")]
}

pub(super) struct Passes {
    spread: wgpu::ComputePipeline,
    args: wgpu::ComputePipeline,
    see: wgpu::ComputePipeline,
}

impl Passes {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let [spread, args, see] = sources().map(|s| pipeline(device, s));
        Self { spread, args, see }
    }

    pub(super) fn names(&self) -> [(&wgpu::ComputePipeline, &'static str); 3] {
        [(&self.spread, "listing spread"), (&self.args, "listing args"), (&self.see, "listing see")]
    }
}

/// The free space of a grid as cubes of 8 voxels.
pub(crate) struct Cubes {
    /// By cube, x fastest: how many pieces are before its own and half of where its labels start, or one of the below. One more
    /// has all pieces before it.
    pub cubes: Vec<[u32; 2]>,
    /// By voxel of a cube with more than one label, x fastest, its piece from the cube's first, or [`Self::NONE`] if solid.
    pub labels: Vec<u16>,
}

impl Cubes {
    pub const ONE: u32 = u32::MAX;
    pub const SOLID: u32 = u32::MAX - 1;
    pub const DEAD: u32 = u32::MAX - 2;
    pub const NONE: u16 = u16::MAX;
}

/// [`Cubes`] on the GPU, for all that goes by them.
pub(crate) struct Space {
    pub(super) cubes: wgpu::Buffer,
    pub(super) labels: wgpu::Buffer,
    /// The grid's.
    pub(super) bits: wgpu::Buffer,
}

/// Triangles of a target in a row, of which the first that faces a way counts in each voxel.
pub(crate) type Run<'a> = (u32, &'a [Tri]);

/// Where a target's pieces are in what is read back.
struct Place {
    target: u32,
    /// By row of cubes, its first piece, how many it has and the bit of the first.
    rows: Vec<[u32; 3]>,
}

/// An answer under way.
pub(crate) struct Listed<'a> {
    gpu: &'a Gpu,
    read: wgpu::Buffer,
    done: Option<wgpu::SubmissionIndex>,
    places: Vec<Place>,
    room: usize,
}

impl Gpu {
    /// `free`, the free space of `grid`, once and for all.
    pub(crate) fn space(&self, grid: &Grid, free: &Cubes) -> Space {
        let [cubes, labels, bits] = [bytemuck::cast_slice(&free.cubes), bytemuck::cast_slice(&free.labels), bytemuck::cast_slice(&grid.words())].map(|b: &[u8]| self.storage(b));
        Space { cubes, labels, bits }
    }

    /// Asks which pieces of `free`, the free space of `grid`, each target's `runs` are seen from: `near` and `reach` as
    /// [`crate::fine::Fine`] has them, in a `thin` layer or not. `room` places are kept for pairs of a triangle and a cube.
    pub(crate) fn list(&self, grid: &Grid, free: &Cubes, space: &Space, runs: &[Run], near: usize, reach: usize, thin: bool, room: usize) -> Listed<'_> {
        let nb = grid.dims.map(|d| d / 8);
        let n: usize = runs.iter().map(|r| r.1.len()).sum();
        let bounds: Vec<[[usize; 3]; 2]> = runs
            .par_iter()
            .map(|(_, tris)| {
                let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
                for v in tris.iter().flatten() {
                    (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(v[k]), hi[k].max(v[k])));
                }
                // with what is within `reach` of them and a voxel for rounding
                let cube = |v: f32, k: usize| (((v - grid.origin[k]) / (8.0 * grid.size)).max(0.0) as usize).min(nb[k] - 1);
                let by = (reach.max(near) + 1) as f32 * grid.size;
                [std::array::from_fn(|k| cube(lo[k] - by, k)), std::array::from_fn(|k| cube(hi[k] + by, k))]
            })
            .collect();
        let mut boxes: rustc_hash::FxHashMap<u32, ([[usize; 3]; 2], u32)> = Default::default();
        for ((target, _), b) in runs.iter().zip(&bounds) {
            let e = boxes.entry(*target).or_insert((*b, 0));
            (0..3).for_each(|k| (e.0[0][k], e.0[1][k]) = (e.0[0][k].min(b[0][k]), e.0[1][k].max(b[1][k])));
        }
        let (mut rows, mut bit, mut places) = (Vec::new(), 0u32, Vec::new());
        for (&target, (b, at)) in &mut boxes {
            *at = rows.len() as u32;
            let mut own = Vec::new();
            for z in b[0][2]..=b[1][2] {
                for y in b[0][1]..=b[1][1] {
                    let row = nb[0] * (y + nb[1] * z);
                    let (from, upto) = (free.cubes[row + b[0][0]][0], free.cubes[row + b[1][0] + 1][0]);
                    rows.push(bit.wrapping_sub(from));
                    own.push([from, upto - from, bit]);
                    bit += upto - from;
                }
            }
            places.push(Place { target, rows: own });
        }
        let mut of = Vec::with_capacity(n);
        let mut table: Vec<[u32; 6]> = Vec::with_capacity(runs.len());
        for (r, (target, tris)) in runs.iter().enumerate() {
            let (b, at) = &boxes[target];
            table.push([of.len() as u32, b[0][0] as u32, b[0][1] as u32, b[0][2] as u32, (b[1][1] - b[0][1] + 1) as u32, *at]);
            of.resize(of.len() + tris.len(), r as u32);
        }
        use wgpu::BufferUsages as U;
        let [ox, oy, oz] = grid.origin.map(f32::to_bits);
        let [dx, dy, dz] = grid.dims.map(|d| d as u32);
        let params = self.storage(bytemuck::cast_slice(&[ox, oy, oz, grid.size.to_bits(), dx, dy, dz, near as u32, reach.max(near) as u32, n as u32, room as u32, 0, (grid.size / 2.0 + 0.01).to_bits(), u32::from(thin)]));
        let tris = self.triangles(runs, n);
        let marks = bit.div_ceil(32) as usize * 4;
        let [ways, queue, marked] = [n * 4, room * 12, marks].map(|bytes| self.buffer(bytes, U::STORAGE | U::COPY_SRC));
        let chains = self.buffer((2 * n).next_power_of_two().max(1 << 10) * 4, U::STORAGE);
        let args = self.buffer(16, U::STORAGE | U::INDIRECT | U::COPY_SRC);
        let [of, table, rows] = [bytemuck::cast_slice(&of), bytemuck::cast_slice(&table), bytemuck::cast_slice(&rows)].map(|b: &[u8]| self.storage(b));
        let read = self.buffer(marks + 4, U::MAP_READ | U::COPY_DST);
        let bind = |p: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
            self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &p.get_bind_group_layout(0), entries: &entries })
        };
        let l = &self.listing;
        let [spread, sized, see] = [
            bind(&l.spread, &[&params, &tris, &ways, &queue, &args, &space.cubes, &of, &chains]),
            bind(&l.args, &[&params, &args]),
            bind(&l.see, &[&params, &tris, &ways, &queue, &args, &space.cubes, &space.labels, &space.bits, &of, &table, &rows, &marked, &chains]),
        ];
        let mut enc = self.device.create_command_encoder(&Default::default());
        for (pipeline, group, groups) in [(&l.spread, &spread, Some(n.div_ceil(64))), (&l.args, &sized, Some(1)), (&l.see, &see, None)] {
            let mut p = enc.begin_compute_pass(&Default::default());
            p.set_pipeline(pipeline);
            p.set_bind_group(0, group, &[]);
            match groups {
                Some(n) => self.timed(&mut p, pipeline, |p| p.dispatch_workgroups(n.min(MAX_GROUPS) as u32, n.div_ceil(MAX_GROUPS) as u32, 1)),
                None => self.timed(&mut p, pipeline, |p| p.dispatch_workgroups_indirect(&args, 0)),
            }
        }
        if marks > 0 {
            enc.copy_buffer_to_buffer(&marked, 0, &read, 0, marks as u64);
        }
        enc.copy_buffer_to_buffer(&args, 12, &read, marks as u64, 4);
        let done = self.queue.submit([enc.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        Listed { gpu: self, read, done, places, room }
    }

    fn triangles(&self, runs: &[Run], n: usize) -> wgpu::Buffer {
        let b = self.fit(0, || self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (n * size_of::<Tri>()).max(16) as u64, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: true }));
        if let Ok(mut to) = b.get_mapped_range_mut(..) {
            let mut at = 0;
            for (_, tris) in runs {
                let from: &[u8] = bytemuck::cast_slice(tris);
                to.slice(at..at + from.len()).copy_from_slice(from);
                at += from.len();
            }
        }
        b.unmap();
        b
    }
}

impl Listed<'_> {
    /// Adds each target's pieces to its list in `out`, in order; or gives the room it takes, having had too little.
    pub(crate) fn read(self, out: &mut [Vec<u32>]) -> Result<(), usize> {
        self.gpu.device.poll(wgpu::PollType::Wait { submission_index: self.done, timeout: None }).expect("GPU device lost");
        let mapped = self.read.slice(..).get_mapped_range().expect("mapped");
        let words: &[u32] = bytemuck::cast_slice(&mapped);
        let asked = words[words.len() - 1] as usize;
        if asked > self.room {
            return Err(asked);
        }
        for p in self.places {
            let to = &mut out[p.target as usize];
            for [first, n, bit] in p.rows {
                let mut at = bit;
                while at < bit + n {
                    let end = (at / 32 * 32 + 32).min(bit + n);
                    let mut w = words[at as usize / 32] >> (at % 32) & u32::MAX >> (32 - (end - at));
                    while w != 0 {
                        to.push(first + at - bit + w.trailing_zeros());
                        w &= w - 1;
                    }
                    at = end;
                }
            }
        }
        Ok(())
    }
}
