// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ray casting on the GPU's ray tracing hardware.

use std::ops::Deref;
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;

use crate::repair::Door;
use crate::scene::Tri;
use crate::sight::{Eye, FAR, Geometry, Hit, Ray, Seen, Sight};

mod clock;
mod held;
pub(crate) mod listing;
pub(crate) mod naming;
pub(crate) mod voxels;

use held::{Hold, Share};

/// What a run panics with once its GPU has stopped working, and why.
pub struct DeviceLost(pub String);

/// A device that can trace rays, shared by every scene.
pub struct Gpu {
    parts: Arc<Parts>,
    share: Share,
    /// Most bytes of what rays saw in one buffer.
    pub(crate) window: usize,
}

impl Deref for Gpu {
    type Target = Parts;

    fn deref(&self) -> &Parts {
        &self.parts
    }
}

/// What every tome uses of a [`Gpu`].
pub struct Parts {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Why the device was lost.
    lost: Arc<OnceLock<String>>,
    cast: wgpu::ComputePipeline,
    fall: wgpu::ComputePipeline,
    look: wgpu::ComputePipeline,
    aim: wgpu::ComputePipeline,
    views: wgpu::ComputePipeline,
    pick: wgpu::ComputePipeline,
    count: wgpu::ComputePipeline,
    met: wgpu::ComputePipeline,
    reach: wgpu::ComputePipeline,
    behind: wgpu::ComputePipeline,
    sweep: wgpu::ComputePipeline,
    farthest: wgpu::ComputePipeline,
    beside: wgpu::ComputePipeline,
    sealed: wgpu::ComputePipeline,
    about: wgpu::ComputePipeline,
    pair: wgpu::ComputePipeline,
    gather: wgpu::ComputePipeline,
    choose: wgpu::ComputePipeline,
    short: wgpu::ComputePipeline,
    ends: wgpu::ComputePipeline,
    past: wgpu::ComputePipeline,
    loose: wgpu::ComputePipeline,
    clear: wgpu::ComputePipeline,
    walk: wgpu::ComputePipeline,
    check: wgpu::ComputePipeline,
    tally: wgpu::ComputePipeline,
    mark: wgpu::ComputePipeline,
    listing: listing::Passes,
    naming: naming::Passes,
    voxels: voxels::Passes,
    work: Mutex<voxels::Work>,
    clock: Option<clock::Clock>,
}

/// Room a scene or sight leaves for what else the GPU is given meanwhile.
const SPARE: usize = 1 << 28;

const COMMON: &str = "
enable wgpu_ray_query;
@group(0) @binding(0) var scene: acceleration_structure;

// instance masks: one sided, two sided, see-through
const SOLID = 3u;
const SOFT = 4u;
const CULL_BACK = 0x11u;
// as candidates, all of them
const EVERY = 0x12u;
const CULL_FRONT = 0x21u;
// any surface will do
const FIRST = 0x4u;
const LAYERS = 4u;
// how far behind an opaque surface a decal on it may lie
const SKIN = 2.0;

fn nearest(at: vec3<f32>, dir: vec3<f32>, flags: u32, mask: u32, near: f32, far: f32) -> RayIntersection {
    var q: ray_query;
    rayQueryInitialize(&q, scene, RayDesc(flags, mask, near, far, at, dir));
    while (rayQueryProceed(&q)) {}
    return rayQueryGetCommittedIntersection(&q);
}
";

const CAST: &str = "
struct Ray { at: vec3<f32>, far: f32, dir: vec3<f32>, pad: f32 }
struct Hit { t: f32, tri: u32 }
@group(0) @binding(1) var<storage, read> rays: array<Ray>;
@group(0) @binding(2) var<storage, read_write> hits: array<Hit>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&rays)) { return; }
    let r = rays[id.x];
    let h = nearest(r.at, r.dir, CULL_BACK, SOLID, 0.0, r.far);
    if (h.kind == 0u) { hits[id.x] = Hit(r.far, 0xffffffffu); } else { hits[id.x] = Hit(h.t, (h.instance_custom_data << 8u) + h.primitive_index); }
}
";

/// Each ray on from where it meets a surface, by what [`crate::sight::stand`] has for it.
const FALL: &str = "
struct Ray { at: vec3<f32>, far: f32, dir: vec3<f32>, pad: f32 }
struct Hit { t: f32, tri: u32 }
@group(0) @binding(1) var<storage, read> rays: array<Ray>;
@group(0) @binding(2) var<storage, read_write> hits: array<Hit>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&rays)) { return; }
    let r = rays[id.x];
    var z = r.at.z;
    var far = r.far;
    var layer = 0u;
    while (layer < FLOORS) {
        let h = nearest(vec3(r.at.xy, z), r.dir, CULL_BACK, SOLID, 0.0, far);
        if (h.kind == 0u) { break; }
        hits[id.x * FLOORS + layer] = Hit(h.t, (h.instance_custom_data << 8u) + h.primitive_index);
        layer++;
        let left = far - h.t;
        if (!(left > LEAST)) { break; }
        let on = z - h.t;
        z = on - UNDER;
        far = left - UNDER;
    }
    for (; layer < FLOORS; layer++) { hits[id.x * FLOORS + layer] = Hit(far, 0xffffffffu); }
}
";

/// Lines a point of [`Scene::behind`] has at most.
pub const LINES_BEHIND: usize = 32;

/// The noise of [`crate::fine`], and directions from it.
const NOISE: &str = "
// 64 bits are two words, low first
fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let al = a.x & 0xffffu;
    let ah = a.x >> 16u;
    let bl = b.x & 0xffffu;
    let bh = b.x >> 16u;
    let p = ah * bl + ((al * bl) >> 16u);
    let q = al * bh + (p & 0xffffu);
    return vec2(a.x * b.x, ah * bh + (p >> 16u) + (q >> 16u) + a.x * b.y + a.y * b.x);
}

fn add64(a: vec2<u32>, b: u32) -> vec2<u32> {
    let low = a.x + b;
    return vec2(low, a.y + select(0u, 1u, low < b));
}

fn folded(z: vec2<u32>, by: u32) -> vec2<u32> {
    return z ^ vec2((z.x >> by) | (z.y << (32u - by)), z.y >> by);
}

// the top 24 bits of the noise of i
fn noise(i: vec2<u32>) -> u32 {
    var z = mul64(add64(i, 1u), vec2(0x7f4a7c15u, 0x9e3779b9u));
    z = mul64(folded(z, 30u), vec2(0x1ce4e5b9u, 0xbf58476du));
    z = mul64(folded(z, 27u), vec2(0x133111ebu, 0x94d049bbu));
    return z.y >> 8u;
}

// all of it, over `n`, under 2^31: what is left
fn noise_of(i: vec2<u32>, n: u32) -> u32 {
    var z = mul64(add64(i, 1u), vec2(0x7f4a7c15u, 0x9e3779b9u));
    z = mul64(folded(z, 30u), vec2(0x1ce4e5b9u, 0xbf58476du));
    z = folded(mul64(folded(z, 27u), vec2(0x133111ebu, 0x94d049bbu)), 31u);
    var left = z.y % n;
    for (var b = 32u; b > 0u; b--) {
        left = (left << 1u) | ((z.x >> (b - 1u)) & 1u);
        if (left >= n) { left -= n; }
    }
    return left;
}

// x and y a share of a turn of 2^24 round: whole quarters, and up to an eighth either way by series, as sin and cos are inexact
fn turned(share: u32) -> vec2<f32> {
    let t = share + 0x200000u;
    let a = f32(i32(t & 0x3fffffu) - 0x200000) * 3.7450704e-7;
    let x = a * a;
    let s = a * (1.0 + x * (-1.0 / 6.0 + x * (1.0 / 120.0 + x * (-1.0 / 5040.0 + x * (1.0 / 362880.0)))));
    let c = 1.0 + x * (-0.5 + x * (1.0 / 24.0 + x * (-1.0 / 720.0 + x * (1.0 / 40320.0))));
    switch (t >> 22u) & 3u {
        case 0u: { return vec2(c, s); }
        case 1u: { return vec2(-s, c); }
        case 2u: { return vec2(-c, -s); }
        default: { return vec2(s, -c); }
    }
}
";

/// Per point, how many of its lines meet a surface of `backs` before any of the scene, or, with params[3], nothing of the scene.
/// Its lines are those of its voxel, as [`crate::fine`]'s noise has them.
const BEHIND: &str = "
struct Point { at: vec3<f32>, voxel: u32 }
@group(0) @binding(1) var backs: acceleration_structure;
@group(0) @binding(2) var<storage, read> points: array<Point>;
@group(0) @binding(3) var<storage, read> before: array<u32>;
@group(0) @binding(4) var<storage, read> params: array<u32>;
@group(0) @binding(5) var<storage, read_write> counts: array<u32>;

// params: the first line, the end of them, more than how many of all of a point's decide it, whether one that meets nothing
// counts, how far they go, floats as bits
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&points)) { return; }
    let p = points[id.x];
    let most = bitcast<f32>(params[2]);
    let far = bitcast<f32>(params[4]);
    let first = mul64(vec2(p.voxel, 0u), vec2(2u * LINES, 0u));
    var n = before[id.x];
    for (var i = params[0]; i < params[1] && f32(n) <= most && f32(n + LINES - i) > most; i++) {
        let s = add64(first, 2u * i);
        let z = 1.0 - f32(noise(s)) * 1.1920929e-7;
        let dir = vec3(sqrt(1.0 - z * z) * turned(noise(add64(s, 1u))), z);
        let f = nearest(p.at, dir, CULL_BACK, SOLID, 0.0, far);
        if (f.kind == 0u && params[3] != 0u) { n++; continue; }
        var q: ray_query;
        rayQueryInitialize(&q, backs, RayDesc(CULL_BACK, SOLID, 0.0, far, p.at, dir));
        while (rayQueryProceed(&q)) {}
        let b = rayQueryGetCommittedIntersection(&q);
        if (b.kind != 0u && (f.kind == 0u || b.t < f.t)) { n++; }
    }
    counts[id.x] = n;
}
";

/// Per part of a space, how many of its lines meet nothing `drawn`, or a wall before that: no more are cast than tell whether as many as asked do.
const SEALED: &str = "
// seeded with two words, low first; how many voxels it has, and its runs of them
struct Part { low: u32, high: u32, voxels: u32, first: u32, runs: u32 }
// the voxels before it, its first along x and its row
struct Run { before: u32, lo: u32, row: u32 }
@group(0) @binding(1) var drawn: acceleration_structure;
@group(0) @binding(2) var<storage, read> parts: array<Part>;
@group(0) @binding(3) var<storage, read_write> counts: array<u32>;
@group(0) @binding(4) var<storage, read> runs: array<Run>;
// where the grid starts, its voxels' side, rows a layer, how far lines go, how many are asked for, of how many
@group(0) @binding(5) var<storage, read> params: array<u32>;

fn share(i: vec2<u32>) -> f32 { return f32(noise(i)) * 5.9604645e-8; }

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&parts)) { return; }
    let p = parts[id.x];
    let origin = vec3(bitcast<f32>(params[0]), bitcast<f32>(params[1]), bitcast<f32>(params[2]));
    let size = bitcast<f32>(params[3]);
    let far = bitcast<f32>(params[5]);
    let need = params[6];
    let lines = params[7];
    var n = 0u;
    for (var i = 0u; i < lines && (need > lines || (n < need && n + lines - i >= need)); i++) {
        let s = vec2(p.low | (6u * i), p.high);
        let at = noise_of(s, p.voxels);
        // the last run with no more before it
        var lo = p.first;
        var hi = p.first + p.runs;
        while (lo + 1u < hi) {
            let mid = (lo + hi) / 2u;
            if (runs[mid].before <= at) { lo = mid; } else { hi = mid; }
        }
        let r = runs[lo];
        let v = vec3(f32(r.lo + at - r.before), f32(r.row % params[4]), f32(r.row / params[4]));
        let z = 1.0 - f32(noise(add64(s, 1u))) * 1.1920929e-7;
        let dir = vec3(sqrt(1.0 - z * z) * turned(noise(add64(s, 2u))), z);
        let start = origin + (v + vec3(share(add64(s, 3u)), share(add64(s, 4u)), share(add64(s, 5u)))) * size;
        var q: ray_query;
        rayQueryInitialize(&q, drawn, RayDesc(CULL_BACK, SOLID, 0.0, far, start, dir));
        while (rayQueryProceed(&q)) {}
        let d = rayQueryGetCommittedIntersection(&q);
        if (d.kind == 0u) { n++; continue; }
        // a wall nearer by more than rounding
        let wall = nearest(start, dir, CULL_BACK, SOLID, 0.0, far);
        if (wall.kind != 0u && wall.t < d.t - 0.1) { n++; }
    }
    counts[id.x] = n;
}
";

/// Per run, a bit for each of its lines that meets nothing.
const CLEAR: &str = "
// way: axis | length << 2
struct Run { at: vec3<f32>, way: u32 }
@group(0) @binding(1) var<storage, read> runs: array<Run>;
@group(0) @binding(2) var<storage, read_write> masks: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> lines: array<u32>;
// how far off a run lines are, then how far they go by its length
@group(0) @binding(4) var<storage, read> params: array<f32, 16>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&runs)) { return; }
    let r = runs[id.x];
    let k = r.way & 3u;
    var dir = vec3<f32>(0.0);
    dir[k] = 1.0;
    let far = params[8u + (r.way >> 2u)];
    var mask = vec2<u32>(0u);
    for (var i = 0u; i < arrayLength(&lines); i++) {
        let n = lines[i];
        var at = r.at;
        at[(k + 1u) % 3u] += params[n % 8u];
        at[(k + 2u) % 3u] += params[n / 8u];
        if (nearest(at, dir, CULL_BACK, SOLID, 0.0, far).kind == 0u) { mask[n / 32u] |= 1u << (n % 32u); }
    }
    masks[id.x] = mask;
}
";

/// Per target and eye a bit, set when a line from one of the target's spots to the eye meets nothing.
const REACH: &str = "
struct Spot { at: vec3<f32>, pad: f32, facing: vec3<f32>, pad2: f32 }
@group(0) @binding(1) var<storage, read> spots: array<Spot>;
@group(0) @binding(2) var<storage, read_write> seen: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read> eyes: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> starts: array<u32>;
@group(0) @binding(5) var<storage, read> params: array<u32>;
// a box, and from how far off it eyes count
struct Extent { lo: vec4<f32>, hi: vec4<f32> }
@group(0) @binding(6) var<storage, read> boxes: array<Extent>;
// per target the square of how far its box is from the farthest eye that sees it so far, as bits
@group(0) @binding(7) var<storage, read_write> far: array<atomic<u32>>;

// params: first target, targets, eyes, words per target
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let eye = 64u * group.y + lid;
    if (eye >= params[2] || group.x >= params[1]) { return; }
    let tg = params[0] + group.x;
    let word = tg * params[3] + (eye >> 5u);
    let bit = 1u << (eye & 31u);
    let e = eyes[eye].xyz;
    let b = boxes[tg];
    let w = clamp(e, b.lo.xyz, b.hi.xyz) - e;
    let away = dot(w, w);
    // nearer by more than rounding errors make
    if (away < 0.9999 * max(b.lo.w * b.lo.w, bitcast<f32>(atomicLoad(&far[tg])))) { return; }
    for (var i = starts[tg]; i < starts[tg + 1u]; i++) {
        let s = spots[i];
        let v = e - s.at;
        let len = sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
        if (len > 0.0 && v.x * s.facing.x + v.y * s.facing.y + v.z * s.facing.z >= 0.0) {
            let dir = vec3(v.x / len, v.y / len, v.z / len);
            if (nearest(s.at, dir, CULL_BACK | FIRST, SOLID, 0.0, len).kind == 0u) {
                atomicOr(&seen[word], bit);
                atomicMax(&far[tg], bitcast<u32>(away));
                return;
            }
        }
    }
}
";

/// A direction in 32 bits, as [`crate::sight::unpack_dir`] has it.
const DIRECTION: &str = "
fn pack_dir(d: vec3<f32>) -> u32 {
    let l = abs(d.x) + abs(d.y) + abs(d.z);
    var v = d.xy / l;
    if (d.z < 0.0) { v = (1.0 - abs(v.yx)) * select(vec2(-1.0), vec2(1.0), v >= vec2(0.0)); }
    return pack2x16snorm(v);
}

fn unpack_dir(p: u32) -> vec3<f32> {
    let f = unpack2x16snorm(p);
    var v = vec3(f, 1.0 - abs(f.x) - abs(f.y));
    let t = max(-v.z, 0.0);
    v.x += select(t, -t, v.x >= 0.0);
    v.y += select(t, -t, v.y >= 0.0);
    return normalize(v);
}
";

const SEE: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(1) var<storage, read> eyes: array<Eye>;
@group(0) @binding(2) var<storage, read_write> seen: array<Seen>;
@group(0) @binding(4) var<storage, read> targets: array<u32>;
@group(0) @binding(5) var<storage, read> params: array<u32>;

fn see(at: vec3<f32>, dir: vec3<f32>, layers: u32) -> Seen {
    var s = Seen(FAR, 0xffffffffu, FAR, 0xffffffffu);
    let a = nearest(at, dir, CULL_BACK, SOLID, 0.0, FAR);
    if (a.kind != 0u) {
        s.t = a.t;
        s.tgt = targets[(a.instance_custom_data << 8u) + a.primitive_index];
    }
    var near = 0.0;
    for (var layer = 0u; layer <= layers; layer++) {
        let b = nearest(at, dir, CULL_BACK, 4u, near, s.t + SKIN);
        if (b.kind == 0u) { break; }
        s.soft_t = b.t;
        s.soft = targets[(b.instance_custom_data << 8u) + b.primitive_index];
        near = b.t + max(0.01, b.t * 1e-5);
        if (near >= s.t + SKIN) { break; }
    }
    if (nearest(at, dir, CULL_FRONT | FIRST, 1u, 0.0, s.t).kind != 0u) { s.t = -s.t; }
    return s;
}
";

const LOOK: &str = "
@group(0) @binding(3) var<storage, read> dirs: array<vec4<f32>>;

// params: rays per eye
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&dirs) || id.y >= arrayLength(&eyes)) { return; }
    let e = eyes[id.y];
    let d = dirs[id.x].xyz;
    // each ray keeps one see-through layer, neighbouring rays different ones
    seen[id.y * params[0] + id.x] = see(e.at.xyz, vec3(dot(e.x.xyz, d), dot(e.y.xyz, d), dot(e.z.xyz, d)), id.x % LAYERS);
}
";

/// Per eye what [`MET`] and [`COUNT`] find of its rays, which are not kept, and the targets of `veils` a ray meets before the
/// rest, but for eyes with over a quarter of the rays counted, which may lack some. A direction's fourth number is the see-through layer it keeps.
const SWEEP: &str = "
@group(0) @binding(3) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> met: array<atomic<u32>>;
@group(0) @binding(7) var<storage, read_write> counts: array<atomic<u32>>;
@group(0) @binding(8) var veils: acceleration_structure;
@group(0) @binding(9) var<storage, read> veiled: array<u32>;
var<workgroup> back: atomic<u32>;
var<workgroup> empty: atomic<u32>;

fn meet(row: u32, tg: u32) {
    if ((tg >> 5u) >= params[0]) { return; }
    let bit = 1u << (tg & 31u);
    if ((atomicLoad(&met[row + (tg >> 5u)]) & bit) == 0u) { atomicOr(&met[row + (tg >> 5u)], bit); }
}

// whether an eye still counts by the rays told of
fn counted(at: u32) -> bool { return 4u * (atomicLoad(&counts[2u * at]) + atomicLoad(&counts[2u * at + 1u])) <= arrayLength(&dirs); }

// params: words per eye, the first eye, eyes, the first one of those `met` is for, the first direction
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    if (id.y >= params[2]) { return; }
    let at = params[1] + id.y;
    let i = params[4] + id.x;
    if (i < arrayLength(&dirs) && counted(at)) {
        let e = eyes[params[3] + at];
        let d = dirs[i].xyz;
        let dir = vec3(dot(e.x.xyz, d), dot(e.y.xyz, d), dot(e.z.xyz, d));
        let s = see(e.at.xyz, dir, u32(dirs[i].w));
        if (s.t < 0.0) { atomicAdd(&back, 1u); } else { meet(at * params[0], s.tgt); }
        if (!(s.soft_t < 0.0)) { meet(at * params[0], s.soft); }
        if (abs(s.t) >= FAR) { atomicAdd(&empty, 1u); }
        if (counted(at)) {
            var q: ray_query;
            rayQueryInitialize(&q, veils, RayDesc(CULL_BACK, SOLID, 0.0, abs(s.t), e.at.xyz, dir));
            while (rayQueryProceed(&q)) {}
            let v = rayQueryGetCommittedIntersection(&q);
            // a back somewhere before the rest may still be behind the veil
            if (v.kind != 0u && v.t < abs(s.t) && (s.t >= 0.0 || nearest(e.at.xyz, dir, CULL_FRONT | FIRST, 1u, 0.0, v.t).kind == 0u)) {
                meet(at * params[0], veiled[(v.instance_custom_data << 8u) + v.primitive_index]);
            }
        }
    }
    workgroupBarrier();
    if (lid == 0u) {
        atomicAdd(&counts[2u * at], atomicLoad(&back));
        atomicAdd(&counts[2u * at + 1u], atomicLoad(&empty));
    }
}
";

/// Per way a bit for each of the 64 lines beside it that meet nothing, 8 by 8 of them, params off its middle.
const BESIDE: &str = "
struct Way { at: vec3<f32>, far: f32, dir: vec3<f32>, pad: f32, x: vec3<f32>, pad2: f32, y: vec3<f32>, pad3: f32 }
@group(0) @binding(1) var<storage, read> ways: array<Way>;
@group(0) @binding(2) var<storage, read_write> open: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> params: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= arrayLength(&ways)) { return; }
    let w = ways[id.x];
    var bits = vec2(0u);
    for (var i = 0u; i < 64u; i++) {
        let at = w.at + w.x * params[i & 7u] + w.y * params[i >> 3u];
        if (nearest(at, w.dir, CULL_BACK | FIRST, SOLID, 0.0, w.far).kind == 0u) { bits[i >> 5u] |= 1u << (i & 31u); }
    }
    open[id.x] = bits;
}
";

/// See-through surfaces a line of [`Scene::about`] is followed past.
const LAYERS_ABOUT: usize = 8;
/// See-through targets it meets at most where it is followed past all.
const VEILS_ABOUT: usize = 31;

/// Most lines of a spot at a target that are followed.
const FOLLOWED: usize = 4;

/// Cells [`SHORT`] is led to at most.
const CELLS_SHORT: usize = 64;

/// What [`ABOUT`], [`PAIR`], [`GATHER`], [`CHOOSE`] and [`SHORT`] share. A line has room for the targets it meets, each once, and the first of them NONE after the last.
const LINE: &str = "
const NONE = 0xffffffffu;
struct Met { t: f32, tgt: u32 }
struct Spot { at: vec3<f32>, cell: u32 }
struct Pair { tgt: u32, first: u32, lines: u32 }
struct Chosen { line: u32, tgt: u32, t: f32 }
struct Params { eyes: u32, per: u32, targets: u32, fill: u32, zero: u32, far: f32, slack: f32, first: u32, room: u32 }
";

/// The direction of a line of all spots', by its number, to the bit [`direction`]'s. Sines are by the series of glibc's `sinf` and `cosf`, in
/// whole numbers of 2^-64, as what the GPU rounds is not told.
const SPHERE: &str = "
// all but the last of the whole quarters a turn is told by start at an eighth more, as bits
const EIGHTHS = array(0x3f490fdbu, 0x4016cbe4u, 0x407b53d2u, 0x40afede0u);
const QUARTERS = array(0x3fc90fdbu, 0x40490fdbu, 0x4096cbe4u, 0x40c90fdbu);
// of a quarter turn, past 1
const QUARTER = vec2(0x42d18000u, 0x921fb544u);
const SIN = array(vec2(0x2b4c0600u, 0x2aaaa8b3u), vec2(0xa4617880u, 0x02220ec0u), vec2(0x9bba6792u, 0x000cca75u));
const COS = array(vec2(0x31887000u, 0x7ffffff4u), vec2(0x83478c80u, 0x0aaaa9f0u), vec2(0xa268d674u, 0x005b021fu), vec2(0x3027bf8cu, 0x00019934u));

fn wide(a: u32, b: u32) -> vec2<u32> {
    let p = (a >> 16u) * (b & 0xffffu) + (((a & 0xffffu) * (b & 0xffffu)) >> 16u);
    let q = (a & 0xffffu) * (b >> 16u) + (p & 0xffffu);
    return vec2(a * b, (a >> 16u) * (b >> 16u) + (p >> 16u) + (q >> 16u));
}

// the high half of a product
fn high64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let m = wide(a.x, b.y);
    let n = wide(a.y, b.x);
    let low = wide(a.x, b.x).y + m.x;
    let carry = u32(low < m.x) + u32(low + n.x < n.x);
    return add64(add64(add64(wide(a.y, b.y), m.y), n.y), carry);
}

fn sub64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    return vec2(a.x - b.x, a.y - b.y - u32(a.x < b.x));
}

// half is rounded down: all that is given is a little too much
fn rounded(v: vec2<u32>) -> f32 {
    if (v.x == 0u && v.y == 0u) { return 0.0; }
    let z = select(countLeadingZeros(v.y), 32u + countLeadingZeros(v.x), v.y == 0u);
    var n = v;
    if (z >= 32u) { n = vec2(0u, v.x << (z - 32u)); } else if (z > 0u) { n = vec2(v.x << z, (v.y << z) | (v.x >> (32u - z))); }
    let up = (n.y & 0xffu) > 0x80u || ((n.y & 0xffu) == 0x80u && n.x != 0u);
    return f32((n.y >> 8u) + u32(up)) * bitcast<f32>((103u - z) << 23u);
}

// x and y a turn of `a` round, which is 0 or from 2^-32 to 7
fn turned_to(a: f32) -> vec2<f32> {
    let b = bitcast<u32>(a);
    if (b == 0u) { return vec2(1.0, 0.0); }
    var n = 0u;
    while (n < 4u && b >= EIGHTHS[n]) { n++; }
    let by = (b >> 23u) - 86u;
    let m = (b & 0x7fffffu) | 0x800000u;
    var x = vec2(m << (by & 31u), m >> (32u - by));
    if (by >= 32u) { x = vec2(0u, m << (by - 32u)); }
    x = sub64(x, mul64(QUARTER, vec2(n, 0u)));
    let below = n > 0u && b < QUARTERS[n - 1u];
    if (below) { x = sub64(vec2(0u), x); }
    let xx = high64(x, x);
    var s = rounded(sub64(x, high64(x, high64(xx, sub64(SIN[0], high64(xx, sub64(SIN[1], high64(xx, SIN[2]))))))));
    let less = high64(xx, sub64(COS[0], high64(xx, sub64(COS[1], high64(xx, sub64(COS[2], high64(xx, COS[3])))))));
    var c = 1.0;
    if (any(less != vec2(0u))) { c = rounded(sub64(vec2(0u), less)); }
    if (below) { s = -s; }
    switch n & 3u {
        case 0u: { return vec2(c, s); }
        case 1u: { return vec2(-s, c); }
        case 2u: { return vec2(-c, -s); }
        default: { return vec2(s, -c); }
    }
}

fn direction(line: u32) -> vec3<f32> {
    let at = vec2(line << 1u, line >> 31u);
    let share = vec2(f32(noise(at)), f32(noise(add64(at, 1u)))) * 5.9604645e-8;
    let z = 1.0 - (f32(line % 64u) + share.x) * 0.03125;
    let rings = p.per / 64u;
    let xy = turned_to(mul(div(f32(line / 64u % rings) + share.y, f32(rings)), 6.2831855));
    return vec3(mul3(vec3(xy, 0.0), root(1.0 - mul(z, z))).xy, z);
}

// each line of a spot in turn, 8 by 8 of those side by side after each other
fn turn(i: u32) -> u32 {
    if (p.per % 512u != 0u) { return i; }
    let group = i / 64u;
    let at = i % 64u;
    return (group / 8u * 8u + at / 8u) * 64u + group % 8u * 8u + at % 8u;
}
";

/// Per line the targets it meets and how far off, the opaque one and see-through ones before it, and per eye and target the lines that do.
const ABOUT: &str = "
// all see-through surfaces, those laid on others before them, where lines meet every one
@group(0) @binding(1) var veils: acceleration_structure;
@group(0) @binding(2) var<storage, read> spots: array<Spot>;
@group(0) @binding(3) var<storage, read> targets: array<u32>;
@group(0) @binding(4) var<storage, read> veiled: array<u32>;
@group(0) @binding(5) var<storage, read> p: Params;
@group(0) @binding(6) var<storage, read_write> met: array<Met>;
@group(0) @binding(7) var<storage, read_write> counts: array<atomic<u32>>;
var<private> own: array<Met, MOST>;
var<private> n: u32;

fn meet(t: f32, tgt: u32) {
    if (tgt == NONE) { return; }
    for (var i = 0u; i < n; i++) {
        if (own[i].tgt == tgt) {
            own[i].t = min(own[i].t, t);
            return;
        }
    }
    if (n == MOST) { return; }
    own[n] = Met(t, tgt);
    n++;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.per || id.y >= p.eyes) { return; }
    let line = id.y * p.per + turn(id.x);
    let at = spots[id.y].at;
    let dir = direction(p.first + line);
    let h = nearest(at, dir, CULL_BACK, SOLID, 0.0, p.far);
    var end = p.far;
    if (h.kind != 0u) {
        end = h.t;
        meet(h.t, targets[(h.instance_custom_data << 8u) + h.primitive_index]);
    }
    if (p.room > LAYERS_ABOUT + 1u) {
        var q: ray_query;
        rayQueryInitialize(&q, veils, RayDesc(EVERY, SOLID, 0.0, end, at, dir));
        while (rayQueryProceed(&q)) {
            let v = rayQueryGetCandidateIntersection(&q);
            meet(v.t, veiled[(v.instance_custom_data << 8u) + v.primitive_index]);
        }
        end = 0.0;
    }
    var near = 0.0;
    for (var layer = 0u; layer < LAYERS_ABOUT && near < end; layer++) {
        var q: ray_query;
        rayQueryInitialize(&q, scene, RayDesc(CULL_BACK, SOFT, 0.0, end - near, at + mul3(dir, near), dir));
        while (rayQueryProceed(&q)) {}
        let v = rayQueryGetCommittedIntersection(&q);
        if (v.kind == 0u || (layer == 0u && v.t >= end)) { break; }
        let t = near + v.t;
        meet(t, targets[(v.instance_custom_data << 8u) + v.primitive_index]);
        near = t + 0.05;
    }
    for (var i = 0u; i < n; i++) {
        met[line * p.room + i] = own[i];
        atomicAdd(&counts[id.y * p.targets + own[i].tgt], 1u);
    }
    if (n < p.room) { met[line * p.room + n].tgt = NONE; }
}
";

/// Whether a cell has a target, by where the faces of each and its targets start.
const LISTED: &str = "
fn listed(cell: u32, tgt: u32) -> bool {
    var lo = cells[cell].y;
    let end = cells[cell + 1u].y;
    var hi = end;
    while (lo < hi) {
        let mid = (lo + hi) / 2u;
        if (lists[mid] < tgt) { lo = mid + 1u; } else { hi = mid; }
    }
    return lo < end && lists[lo] == tgt;
}
";

/// Whether the runtime takes in a portal along a line up to `far`, with `more` past what it is grown by.
const TAKEN: &str = "
struct Face { plane: f32, to: u32, lo: vec2<f32>, hi: vec2<f32>, axis: u32, side: u32 }

// where a line is between two planes, within x to y
fn within(span: vec2<f32>, lo: f32, hi: f32, d: f32) -> vec2<f32> {
    if (d == 0.0) { return select(vec2(1.0, 0.0), span, lo <= 0.0 && hi >= 0.0); }
    let a = div(lo, d);
    let b = div(hi, d);
    return vec2(max(span.x, min(a, b)), min(span.y, max(a, b)));
}

fn taken(at: vec3<f32>, dir: vec3<f32>, f: Face, far: f32, more: f32) -> bool {
    let d = dir[f.axis];
    if (d == 0.0 || (d > 0.0) != (f.side == 1u)) { return false; }
    let u = (f.axis + 1u) % 3u;
    let v = (f.axis + 2u) % 3u;
    var span = within(vec2(0.0, far), f.plane - (p.slack + more) - at[f.axis], f.plane + (p.slack + more) - at[f.axis], d);
    span = within(span, f.lo.x - more - at[u], f.hi.x + more - at[u], dir[u]);
    span = within(span, f.lo.y - more - at[v], f.hi.y + more - at[v], dir[v]);
    return span.x <= span.y;
}
";

/// Room for the lines of each eye that meet a target, for targets at least `fill` do that the eye's own cell does not have; and per target with
/// room in `total` past its first the square of how far from its box the farthest eye is that any of its lines meet it from, as bits.
const PAIR: &str = "
@group(0) @binding(0) var<storage, read> p: Params;
// the lines that meet it, then where the room for them starts
@group(0) @binding(1) var<storage, read_write> counts: array<u32>;
// the workgroups for the pairs, 64 each, how many there are, and their lines
@group(0) @binding(2) var<storage, read_write> args: array<atomic<u32>, 5>;
@group(0) @binding(3) var<storage, read_write> pairs: array<Pair>;
@group(0) @binding(4) var<storage, read> spots: array<Spot>;
@group(0) @binding(5) var<storage, read> cells: array<vec2<u32>>;
@group(0) @binding(6) var<storage, read> lists: array<u32>;
struct Extent { lo: vec4<f32>, hi: vec4<f32> }
@group(0) @binding(7) var<storage, read> boxes: array<Extent>;
@group(0) @binding(8) var<storage, read_write> total: array<atomic<u32>>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.targets || id.y >= p.eyes) { return; }
    let at = id.y * p.targets + id.x;
    let lines = counts[at];
    counts[at] = NONE;
    if (lines > 0u && id.x + 1u < arrayLength(&total)) {
        let e = spots[id.y].at;
        let v = clamp(e, boxes[id.x].lo.xyz, boxes[id.x].hi.xyz) - e;
        atomicMax(&total[id.x + 1u], bitcast<u32>(v.x * v.x + v.y * v.y + v.z * v.z));
    }
    let cell = spots[id.y].cell;
    if (lines == 0u || lines < p.fill || cell == NONE || listed(cell, id.x)) { return; }
    let first = atomicAdd(&args[4], lines);
    counts[at] = first;
    let n = atomicAdd(&args[3], 1u);
    pairs[n] = Pair(id.x, first, lines);
    if (n % 64u == 0u) {
        atomicMax(&args[0], min(n / 64u + 1u, 65535u));
        atomicMax(&args[1], n / 64u / 65535u + 1u);
        atomicStore(&args[2], 1u);
    }
}
";

/// The lines of each pair, in no order.
const GATHER: &str = "
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read_write> counts: array<atomic<u32>>;
@group(0) @binding(2) var<storage, read> met: array<Met>;
@group(0) @binding(3) var<storage, read_write> lines: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.per || id.y >= p.eyes) { return; }
    let line = id.y * p.per + id.x;
    for (var i = 0u; i < p.room; i++) {
        let tgt = met[line * p.room + i].tgt;
        if (tgt == NONE) { break; }
        let at = id.y * p.targets + tgt;
        // only what has no room stays at it
        if (atomicLoad(&counts[at]) != NONE) { lines[atomicAdd(&counts[at], 1u)] = line; }
    }
}
";

/// Of the lines of a pair, up to [`FOLLOWED`] evenly among them.
const CHOOSE: &str = "
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> pairs: array<Pair>;
@group(0) @binding(2) var<storage, read> found: array<u32>;
@group(0) @binding(3) var<storage, read> lines: array<u32>;
@group(0) @binding(4) var<storage, read> met: array<Met>;
// the workgroups for those chosen, 64 each, and how many are
@group(0) @binding(5) var<storage, read_write> args: array<atomic<u32>, 4>;
@group(0) @binding(6) var<storage, read_write> chosen: array<Chosen>;
// lines of each 64 in a row, and of those with one that is chosen which there are
var<private> some: array<u32, 64>;
var<private> row: array<u32, FOLLOWED>;
var<private> left: array<u32, FOLLOWED>;
var<private> there: array<vec2<u32>, FOLLOWED>;

fn choose(line: u32, tgt: u32) {
    var i = line * p.room;
    while (met[i].tgt != tgt) { i++; }
    let n = atomicAdd(&args[3], 1u);
    chosen[n] = Chosen(line, tgt, met[i].t);
    if (n % 64u == 0u) {
        atomicMax(&args[0], min(n / 64u + 1u, 65535u));
        atomicMax(&args[1], n / 64u / 65535u + 1u);
        atomicStore(&args[2], 1u);
    }
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = id.y * 65535u * 64u + id.x;
    if (n >= found[3]) { return; }
    let pair = pairs[n];
    let end = pair.first + pair.lines;
    if (pair.lines <= FOLLOWED) {
        for (var i = pair.first; i < end; i++) { choose(lines[i], pair.tgt); }
        return;
    }
    for (var i = pair.first; i < end; i++) { some[(lines[i] % p.per) >> 6u]++; }
    let step = (pair.lines + FOLLOWED - 1u) / FOLLOWED;
    let many = (pair.lines + step - 1u) / step;
    var at = 0u;
    var before = 0u;
    for (var k = 0u; k < many; k++) {
        while (before + some[at] <= k * step) {
            before += some[at];
            at++;
        }
        row[k] = at;
        left[k] = k * step - before;
    }
    for (var i = pair.first; i < end; i++) {
        let line = lines[i] % p.per;
        for (var k = 0u; k < many; k++) {
            if (row[k] == line >> 6u) { there[k][(line >> 5u) & 1u] |= 1u << (line & 31u); }
        }
    }
    let eye = lines[pair.first] / p.per * p.per;
    for (var k = 0u; k < many; k++) {
        let low = countOneBits(there[k].x);
        let high = left[k] >= low;
        var bits = select(there[k].x, there[k].y, high);
        for (var i = select(left[k], left[k] - low, high); i > 0u; i--) { bits &= bits - 1u; }
        choose(eye + row[k] * 64u + select(0u, 32u, high) + firstTrailingBit(bits), pair.tgt);
    }
}
";

/// Per line chosen the last cell portals lead to along it, if none on the way has its target; NONE for one led to more cells than there is
/// room for.
const SHORT: &str = "
struct Face { plane: f32, to: u32, lo: vec2<f32>, hi: vec2<f32>, axis: u32, side: u32 }
struct Short { line: u32, tgt: u32, t: f32, cell: u32, ends: vec2<f32> }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> args: array<u32>;
@group(0) @binding(2) var<storage, read> chosen: array<Chosen>;
@group(0) @binding(3) var<storage, read> spots: array<Spot>;
// where the faces of a cell and its targets start
@group(0) @binding(4) var<storage, read> cells: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read> faces: array<Face>;
@group(0) @binding(6) var<storage, read> lists: array<u32>;
@group(0) @binding(7) var<storage, read_write> total: atomic<u32>;
@group(0) @binding(8) var<storage, read_write> short: array<Short>;
var<private> on: array<u32, CELLS>;
var<private> met: array<f32, CELLS>;

// in the order of f32::total_cmp
fn ordered(f: f32) -> i32 {
    let b = bitcast<i32>(f);
    return select(b, b ^ 0x7fffffff, b < 0);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.y * 65535u * 64u + id.x;
    if (i >= args[3]) { return; }
    let c = chosen[i];
    let spot = spots[c.line / p.per];
    let dir = direction(p.first + c.line);
    let far = c.t + p.slack;
    on[0] = spot.cell;
    met[0] = 0.0;
    var n = 1u;
    var over = false;
    for (var k = 0u; k < n; k++) {
        if (listed(on[k], c.tgt)) { return; }
        let end = cells[on[k] + 1u].x;
        for (var j = cells[on[k]].x; j < end; j++) {
            let f = faces[j];
            let d = dir[f.axis];
            if (d == 0.0 || (d > 0.0) != (f.side == 1u)) { continue; }
            let t = div(f.plane - spot.at[f.axis], d);
            if (!(t >= -p.slack && t <= far)) { continue; }
            let u = (f.axis + 1u) % 3u;
            let v = (f.axis + 2u) % 3u;
            let x = vec2(spot.at[u] + mul(dir[u], t), spot.at[v] + mul(dir[v], t));
            if (!(all(x >= f.lo) && all(x <= f.hi))) { continue; }
            var o = 0u;
            while (o < n && on[o] != f.to) { o++; }
            if (o < n) {
                met[o] = max(met[o], t);
            } else if (n < CELLS) {
                on[n] = f.to;
                met[n] = t;
                n++;
            } else {
                over = true;
            }
        }
    }
    var last = 0u;
    for (var k = 1u; k < n; k++) {
        if (ordered(met[k]) >= ordered(met[last])) { last = k; }
    }
    let at = atomicAdd(&total, 1u);
    if (at < arrayLength(&short)) { short[at] = Short(p.first + c.line, c.tgt, c.t, select(on[last], NONE, over), vec2(0.0)); }
}
";

/// Per short line where portals the runtime grows stop leading along it, as [`Short::ends`] tells it.
const ENDS: &str = "
struct Short { line: u32, tgt: u32, t: f32, cell: u32, ends: vec2<f32> }
struct Voxels { at: vec3<f32>, size: f32, dims: vec3<u32>, n: u32 }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> grid: Voxels;
@group(0) @binding(2) var<storage, read> spots: array<Spot>;
@group(0) @binding(3) var<storage, read> cells: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read> faces: array<Face>;
@group(0) @binding(5) var<storage, read> lists: array<u32>;
@group(0) @binding(6) var<storage, read> cubes: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> labels: array<u32>;
// by piece
@group(0) @binding(8) var<storage, read> cell_of: array<u32>;
@group(0) @binding(9) var<storage, read_write> short: array<Short>;
const B = 8u;
const ONE = 0xffffffffu;
const DEAD = 0xfffffffdu;
const NEVER = 3e38;
var<private> on: array<u32, CELLS>;
var<private> n: u32;

fn is_on(cell: u32) -> bool {
    for (var o = 0u; o < n; o++) { if (on[o] == cell) { return true; } }
    return false;
}

fn cell_at(v: vec3<u32>) -> u32 {
    let c = v / B;
    let nb = grid.dims / B;
    let cube = cubes[c.x + nb.x * (c.y + nb.y * c.z)];
    if (cube.y == ONE) { return cell_of[cube.x]; }
    if (cube.y >= DEAD) { return NONE; }
    let l = v % B;
    let i = l.x + B * (l.y + B * l.z);
    let own = (labels[cube.y + i / 2u] >> (16u * (i % 2u))) & 0xffffu;
    if (own == 0xffffu) { return NONE; }
    return cell_of[cube.x + own];
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.y * 65535u * 64u + id.x;
    if (i >= grid.n) { return; }
    let s = short[i];
    let spot = spots[s.line / p.per];
    let dir = direction(s.line);
    on[0] = spot.cell;
    n = 1u;
    for (var k = 0u; k < n; k++) {
        if (listed(on[k], s.tgt)) {
            short[i].ends = vec2(-1.0);
            return;
        }
        let end = cells[on[k] + 1u].x;
        for (var j = cells[on[k]].x; j < end; j++) {
            let f = faces[j];
            if (!taken(spot.at, dir, f, s.t, 0.0) || is_on(f.to)) { continue; }
            if (n == CELLS) {
                short[i].cell = NONE;
                return;
            }
            on[n] = f.to;
            n++;
        }
    }
    let from0 = spot.at - grid.at;
    var v = vec3<i32>(floor(vec3(div(from0.x, grid.size), div(from0.y, grid.size), div(from0.z, grid.size))));
    let step = select(vec3(-1), vec3(1), dir > vec3(0.0));
    var cell = on[0];
    var ends = vec2(0.0, -1.0);
    var next = NONE;
    var there = NONE;
    var led = false;
    var t = 0.0;
    while (t < s.t && all(v >= vec3(0)) && all(v < vec3<i32>(grid.dims))) {
        var k = 0u;
        var out = NEVER;
        for (var a = 0u; a < 3u; a++) {
            if (dir[a] == 0.0) { continue; }
            let to = div(grid.at[a] + mul(f32(v[a] + i32(dir[a] > 0.0)), grid.size) - spot.at[a], dir[a]);
            if (to < out) {
                out = to;
                k = a;
            }
        }
        let c = cell_at(vec3<u32>(v));
        if (c != NONE) {
            if (c != there) {
                led = is_on(c);
                if (led) {
                    cell = c;
                    next = NONE;
                    ends.y = -1.0;
                } else if (next == NONE) {
                    next = c;
                    ends.y = t;
                }
            }
            if (led) { ends.x = min(out, s.t); }
        }
        there = c;
        t = out;
        v[k] += step[k];
    }
    if (next != NONE) {
        let end = cells[cell + 1u].x;
        for (var j = cells[cell].x; j < end; j++) {
            // a little more than what is widened
            if (faces[j].to == next && taken(spot.at, dir, faces[j], s.t, max(grid.size - p.slack, 0.0) + 1.0)) {
                cell = NONE;
                break;
            }
        }
    }
    short[i].cell = cell;
    short[i].ends = ends;
}
";

/// Per row a bit for each target that a line from one of the row's places meets, on the side of the place its way goes to, where the place's cell
/// does not have it and no portal of that cell takes the line in as the runtime grows them.
const PAST: &str = "
struct Place { at: vec3<f32>, cell: u32, way: vec3<f32>, row: u32 }
@group(0) @binding(1) var veils: acceleration_structure;
@group(0) @binding(2) var<storage, read> places: array<Place>;
@group(0) @binding(3) var<storage, read> targets: array<u32>;
@group(0) @binding(4) var<storage, read> veiled: array<u32>;
@group(0) @binding(5) var<storage, read> p: Params;
@group(0) @binding(6) var<storage, read> cells: array<vec2<u32>>;
@group(0) @binding(7) var<storage, read> faces: array<Face>;
@group(0) @binding(8) var<storage, read> lists: array<u32>;
@group(0) @binding(9) var<storage, read_write> past: array<atomic<u32>>;

fn led(at: vec3<f32>, dir: vec3<f32>, cell: u32) -> bool {
    let end = cells[cell + 1u].x;
    for (var j = cells[cell].x; j < end; j++) {
        if (taken(at, dir, faces[j], p.far, 0.0)) { return true; }
    }
    return false;
}

fn mark(place: Place, tgt: u32) {
    if (tgt == NONE || listed(place.cell, tgt)) { return; }
    let at = place.row * ((p.targets + 31u) / 32u) + tgt / 32u;
    let bit = 1u << (tgt % 32u);
    if ((atomicLoad(&past[at]) & bit) == 0u) { atomicOr(&past[at], bit); }
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.per || id.y >= p.eyes) { return; }
    let place = places[id.y];
    let dir = direction(p.first + id.y * p.per + turn(id.x));
    if (mul(dir.x, place.way.x) + mul(dir.y, place.way.y) + mul(dir.z, place.way.z) <= 0.0 || led(place.at, dir, place.cell)) { return; }
    let h = nearest(place.at, dir, CULL_BACK, SOLID, 0.0, p.far);
    var end = p.far;
    if (h.kind != 0u) {
        end = h.t;
        mark(place, targets[(h.instance_custom_data << 8u) + h.primitive_index]);
    }
    if (p.room > LAYERS_ABOUT + 1u) {
        var q: ray_query;
        rayQueryInitialize(&q, veils, RayDesc(EVERY, SOLID, 0.0, end, place.at, dir));
        while (rayQueryProceed(&q)) {
            let v = rayQueryGetCandidateIntersection(&q);
            mark(place, veiled[(v.instance_custom_data << 8u) + v.primitive_index]);
        }
        return;
    }
    var near = 0.0;
    for (var layer = 0u; layer < LAYERS_ABOUT && near < end; layer++) {
        var q: ray_query;
        rayQueryInitialize(&q, scene, RayDesc(CULL_BACK, SOFT, 0.0, end - near, place.at + mul3(dir, near), dir));
        while (rayQueryProceed(&q)) {}
        let v = rayQueryGetCommittedIntersection(&q);
        if (v.kind == 0u || (layer == 0u && v.t >= end)) { break; }
        mark(place, targets[(v.instance_custom_data << 8u) + v.primitive_index]);
        near += v.t + 0.05;
    }
}
";

/// Of how many lines that do not get to a shape [`Scene::loose`] tells of one.
pub const BLOCKED: u32 = 16;

/// The lines from spots to shapes on whose way no cell portals lead to reaches as far as the ball around the shape, with the last of those cells:
/// all that get there, and of the others one in [`BLOCKED`], without a spot. Fewer and fewer start further off a shape than it is large.
const LOOSE: &str = "
struct Face { plane: f32, to: u32, lo: vec2<f32>, hi: vec2<f32>, axis: u32, side: u32 }
struct Shape { lo: vec3<f32>, radius: f32, hi: vec3<f32>, size: f32, centre: vec3<f32>, both: u32 }
struct Found { n: atomic<u32>, lines: array<vec4<u32>> }
@group(0) @binding(1) var<storage, read> p: Params;
@group(0) @binding(2) var<storage, read> shapes: array<Shape>;
// two per point: where it is and the way it faces
@group(0) @binding(3) var<storage, read> points: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> spots: array<Spot>;
@group(0) @binding(5) var<storage, read> cells: array<vec2<u32>>;
@group(0) @binding(6) var<storage, read> faces: array<Face>;
// two per cell: its lowest and its highest corner
@group(0) @binding(7) var<storage, read> boxes: array<vec4<f32>>;
@group(0) @binding(8) var<storage, read_write> found: Found;
var<private> on: array<u32, CELLS>;
var<private> met: array<f32, CELLS>;

fn ordered(f: f32) -> i32 {
    let b = bitcast<i32>(f);
    return select(b, b ^ 0x7fffffff, b < 0);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.eyes || id.y >= p.targets) { return; }
    let spot = spots[id.x];
    if (spot.cell == NONE) { return; }
    let shape = p.first + id.y;
    let s = shapes[shape];
    let off = max(max(s.lo - spot.at, spot.at - s.hi), vec3(0.0));
    let away = root(dot3(off, off));
    if (!(away < mul(p.far, s.size))) { return; }
    let chance = noise(vec2(id.x, shape));
    if (mul(mul(f32(chance), 5.9604645e-8), away) >= s.size) { return; }
    let point = (id.x + shape) % p.per;
    let at = 2u * (shape * p.per + point);
    let to = points[at].xyz - spot.at;
    let len = root(dot3(to, to));
    if (!(len > 0.0)) { return; }
    let dir = vec3(div(to.x, len), div(to.y, len), div(to.z, len));
    let toward = -dot3(dir, points[at + 1u].xyz);
    if (!(select(toward, abs(toward), s.both == 1u) > 0.0)) { return; }
    let near = dot3(s.centre - spot.at, dir) - s.radius;
    let far = clamp(near, 0.0, len) + p.slack;
    on[0] = spot.cell;
    met[0] = 0.0;
    var n = 1u;
    for (var k = 0u; k < n; k++) {
        let lo = boxes[2u * on[k]].xyz - spot.at;
        let hi = boxes[2u * on[k] + 1u].xyz - spot.at;
        if (max(mul(lo.x, dir.x), mul(hi.x, dir.x)) + max(mul(lo.y, dir.y), mul(hi.y, dir.y)) + max(mul(lo.z, dir.z), mul(hi.z, dir.z)) >= near) { return; }
        let end = cells[on[k] + 1u].x;
        for (var j = cells[on[k]].x; j < end; j++) {
            let f = faces[j];
            let d = dir[f.axis];
            if (d == 0.0 || (d > 0.0) != (f.side == 1u)) { continue; }
            let t = div(f.plane - spot.at[f.axis], d);
            if (!(t >= -p.slack && t <= far)) { continue; }
            let u = (f.axis + 1u) % 3u;
            let v = (f.axis + 2u) % 3u;
            let x = vec2(spot.at[u] + mul(dir[u], t), spot.at[v] + mul(dir[v], t));
            if (!(all(x >= f.lo) && all(x <= f.hi))) { continue; }
            var o = 0u;
            while (o < n && on[o] != f.to) { o++; }
            if (o < n) {
                met[o] = max(met[o], t);
            } else if (n < CELLS) {
                on[n] = f.to;
                met[n] = t;
                n++;
            } else {
                return;
            }
        }
    }
    let there = nearest(spot.at, dir, CULL_BACK | FIRST, SOLID, 0.0, len).kind == 0u;
    if (!there && chance % SHARE != 0u) { return; }
    var last = 0u;
    for (var k = 1u; k < n; k++) {
        if (ordered(met[k]) >= ordered(met[last])) { last = k; }
    }
    let i = atomicAdd(&found.n, 1u);
    if (i < p.room) { found.lines[i] = vec4(shape, on[last], select(NONE, id.x, there), point); }
}
";

/// Per target the square of how far from its box the farthest eye is that meets it, as bits, and how many do, of those with no more than a
/// quarter of their rays counted.
const FARTHEST: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Extent { lo: vec4<f32>, hi: vec4<f32> }
@group(0) @binding(0) var<storage, read> met: array<u32>;
@group(0) @binding(1) var<storage, read> counts: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> eyes: array<Eye>;
@group(0) @binding(3) var<storage, read> boxes: array<Extent>;
@group(0) @binding(4) var<storage, read> params: array<u32>;
@group(0) @binding(5) var<storage, read_write> far: array<atomic<u32>>;

// params: words per eye, rays per eye, the first eye, eyes, targets
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[0] || id.y >= params[3]) { return; }
    if ((counts[id.y].x + counts[id.y].y) * 4u > params[1]) { return; }
    let e = eyes[params[2] + id.y].at.xyz;
    var bits = met[id.y * params[0] + id.x];
    while (bits != 0u) {
        let t = 32u * id.x + firstTrailingBit(bits);
        bits &= bits - 1u;
        if (t >= params[4]) { return; }
        let v = clamp(e, boxes[t].lo.xyz, boxes[t].hi.xyz) - e;
        let d = bitcast<u32>(v.x * v.x + v.y * v.y + v.z * v.z);
        // mostly no farther than one before
        if (atomicLoad(&far[2u * t]) < d) { atomicMax(&far[2u * t], d); }
        atomicAdd(&far[2u * t + 1u], 1u);
    }
}
";

/// The rays of its own of each kept eye.
const AIM: &str = "
@group(0) @binding(3) var<storage, read> index: array<u32>;
@group(0) @binding(6) var<storage, read> aims: array<u32>;

// params: rays per eye, those of its own, which come last, the first eye, eyes, the row seen starts at
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[1] || id.y >= params[3]) { return; }
    let e = params[2] + id.y;
    let aim = aims[e * params[1] + id.x];
    let to = (index[e] - params[4] + 1u) * params[0] - params[1] + id.x;
    if (aim == 0u) { seen[to] = Seen(0.0, 0xffffffffu, 0.0, 0xffffffffu); return; }
    seen[to] = see(eyes[e].at.xyz, unpack_dir(aim), id.x % LAYERS);
}
";

/// Per kept eye, the targets its rays meet, each with the first ray on it and how far off, [`VIEWS_MOST`] at most.
const VIEWS: &str = "
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(0) var<storage, read> index: array<u32>;
@group(0) @binding(1) var<storage, read> seen: array<Seen>;
// target << 11 | ray * 2 + whether see-through, or NONE, then distance bits
@group(0) @binding(2) var<storage, read_write> views: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> params: array<u32>;

const NONE = 0xffffffffu;
const TABLE = 2048u;
var<workgroup> table_tgt: array<atomic<u32>, TABLE>;
var<workgroup> table_key: array<atomic<u32>, TABLE>;
// the keys kept, scattered so that a cap leaves out any alike, and how many are before each word
const WORDS = TABLE / 32u;
var<workgroup> kept: array<atomic<u32>, WORDS>;
var<workgroup> before: array<u32, WORDS + 1u>;

fn place(e: u32, key: u32) -> u32 {
    return (key * (((e * 2654435761u) >> 16u) | 1u)) & (TABLE - 1u);
}

// params: first eye, rays per eye, the row seen starts at
@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    for (var i = lid; i < TABLE; i += 256u) {
        atomicStore(&table_tgt[i], NONE);
        atomicStore(&table_key[i], NONE);
    }
    if (lid < WORDS) { atomicStore(&kept[lid], 0u); }
    workgroupBarrier();
    let e = params[0] + wg.x;
    let base = (index[e] - params[2]) * params[1];
    for (var d = lid; d < params[1]; d += 256u) {
        let s = seen[base + d];
        for (var slot = 0u; slot < 2u; slot++) {
            let tg = select(s.tgt, s.soft, slot == 1u);
            if (tg == NONE) { continue; }
            var h = (tg * 2654435761u) >> 21u;
            loop {
                let r = atomicCompareExchangeWeak(&table_tgt[h], NONE, tg);
                if (r.exchanged || r.old_value == tg) { break; }
                if (r.old_value != NONE) { h = (h + 1u) & (TABLE - 1u); }
            }
            atomicMin(&table_key[h], 2u * d + slot);
        }
    }
    workgroupBarrier();
    for (var i = lid; i < TABLE; i += 256u) {
        if (atomicLoad(&table_tgt[i]) == NONE) { continue; }
        let at = place(e, atomicLoad(&table_key[i]));
        atomicOr(&kept[at / 32u], 1u << (at % 32u));
    }
    workgroupBarrier();
    if (lid == 0u) {
        before[0] = 0u;
        for (var w = 0u; w < WORDS; w++) { before[w + 1u] = before[w] + countOneBits(atomicLoad(&kept[w])); }
    }
    workgroupBarrier();
    for (var i = lid; i < TABLE; i += 256u) {
        let tg = atomicLoad(&table_tgt[i]);
        if (tg == NONE) { continue; }
        let key = atomicLoad(&table_key[i]);
        let at = place(e, key);
        let o = before[at / 32u] + countOneBits(atomicLoad(&kept[at / 32u]) & ((1u << (at % 32u)) - 1u));
        let s = seen[base + key / 2u];
        if (o < VIEWS_MOST) { views[e * VIEWS_MOST + o] = vec2(tg << 11u | key, bitcast<u32>(select(abs(s.t), s.soft_t, (key & 1u) == 1u))); }
    }
    workgroupBarrier();
    for (var i = lid; i < VIEWS_MOST; i += 256u) {
        if (i >= before[WORDS]) { views[e * VIEWS_MOST + i].x = NONE; }
    }
}
";

/// Aims rays of each kept eye at where some eyes near it see targets it does not.
const PICK: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Params {
    first: u32, own: u32, lo: u32, hi: u32,
    ask: u32, seed: u32, side: f32, size: f32,
    at: vec2<f32>, bins: vec2<u32>,
}
@group(0) @binding(0) var<storage, read> eyes: array<Eye>;
@group(0) @binding(1) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> aims: array<u32>;
@group(0) @binding(3) var<storage, read> views: array<vec2<u32>>;
// the eyes by the square of the plane they are in, x fastest, and where each square's start
@group(0) @binding(4) var<storage, read> order: array<u32>;
@group(0) @binding(5) var<storage, read> starts: array<u32>;
// how long each target is
@group(0) @binding(6) var<storage, read> sizes: array<f32>;
@group(0) @binding(7) var<storage, read> p: Params;

const NONE = 0xffffffffu;
const TABLE = 2048u;
const PROBES = 64u;
var<workgroup> table_tgt: array<atomic<u32>, TABLE>;
// 0 when the eye sees it, else 1 + where in the lists of the eyes asked
var<workgroup> table_key: array<atomic<u32>, TABLE>;
// the views picked, scattered, and how many are before each word
const WORDS = 64u * VIEWS_MOST / 32u;
var<workgroup> kept: array<atomic<u32>, WORDS>;
var<workgroup> before: array<u32, WORDS>;
var<workgroup> near: array<u32, 64>;

fn scramble(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn place(e: u32, key: u32) -> u32 {
    return ((key - 1u) * (scramble(e ^ p.seed) | 1u)) & (32u * WORDS - 1u);
}

// one of the eyes within reach, any in the nine squares around as likely
fn neighbour(e: u32, n: u32) -> u32 {
    let c = vec2<i32>((eyes[e].at.xy - p.at) / p.side);
    let x0 = u32(max(c.x - 1, 0));
    let x1 = min(u32(c.x + 1), p.bins.x - 1u);
    var lo: array<u32, 3>;
    var len: array<u32, 3>;
    var all = 0u;
    for (var r = 0; r < 3; r++) {
        let y = c.y + r - 1;
        if (y < 0 || y >= i32(p.bins.y)) { continue; }
        lo[r] = starts[u32(y) * p.bins.x + x0];
        len[r] = starts[u32(y) * p.bins.x + x1 + 1u] - lo[r];
        all += len[r];
    }
    var seed = scramble(e ^ scramble(n ^ p.seed));
    for (var attempt = 0u; attempt < 6u; attempt++) {
        seed = scramble(seed);
        var i = seed % all;
        var r = 0u;
        while (i >= len[r]) { i -= len[r]; r++; }
        let j = order[lo[r] + i];
        if (j != e && distance(eyes[j].at.xyz, eyes[e].at.xyz) <= p.side) { return j; }
    }
    return NONE;
}

fn put(e: u32, tg: u32, key: u32) {
    var h = ((tg ^ scramble(e)) * 2654435761u) >> 21u;
    for (var i = 0u; i < PROBES; i++) {
        let r = atomicCompareExchangeWeak(&table_tgt[h], NONE, tg);
        if (r.exchanged || r.old_value == tg) { atomicMin(&table_key[h], key); return; }
        if (r.old_value != NONE) { h = (h + 1u) & (TABLE - 1u); }
    }
}

// from an eye to what a view of an eye near it is on
fn towards(e: u32, j: u32, v: vec2<u32>) -> vec3<f32> {
    let ray = (v.x & 2047u) >> 1u;
    var d: vec3<f32>;
    if (ray < arrayLength(&dirs)) {
        let b = dirs[ray].xyz;
        d = vec3(dot(eyes[j].x.xyz, b), dot(eyes[j].y.xyz, b), dot(eyes[j].z.xyz, b));
    } else {
        d = unpack_dir(aims[j * p.own + ray - arrayLength(&dirs)]);
    }
    return eyes[j].at.xyz + d * bitcast<f32>(v.y) - eyes[e].at.xyz;
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let e = p.first + wg.x;
    for (var i = lid; i < TABLE; i += 256u) {
        atomicStore(&table_tgt[i], NONE);
        atomicStore(&table_key[i], NONE);
    }
    for (var i = lid; i < WORDS; i += 256u) { atomicStore(&kept[i], 0u); }
    if (lid < p.ask) { near[lid] = neighbour(e, lid); }
    workgroupBarrier();
    for (var i = lid; i < VIEWS_MOST; i += 256u) {
        let v = views[e * VIEWS_MOST + i];
        if (v.x != NONE) { put(e, v.x >> 11u, 0u); }
    }
    workgroupBarrier();
    for (var i = lid; i < p.ask * VIEWS_MOST; i += 256u) {
        let j = near[i / VIEWS_MOST];
        if (j == NONE) { continue; }
        let v = views[j * VIEWS_MOST + i % VIEWS_MOST];
        if (v.x == NONE || sizes[v.x >> 11u] < p.size * length(towards(e, j, v))) { continue; }
        put(e, v.x >> 11u, 1u + i);
    }
    workgroupBarrier();
    for (var i = lid; i < TABLE; i += 256u) {
        let key = atomicLoad(&table_key[i]);
        if (key == 0u || key == NONE) { continue; }
        let at = place(e, key);
        atomicOr(&kept[at / 32u], 1u << (at % 32u));
    }
    workgroupBarrier();
    if (lid == 0u) {
        before[0] = 0u;
        for (var w = 1u; w < WORDS; w++) { before[w] = before[w - 1u] + countOneBits(atomicLoad(&kept[w - 1u])); }
    }
    workgroupBarrier();
    for (var i = lid; i < TABLE; i += 256u) {
        let key = atomicLoad(&table_key[i]);
        if (key == 0u || key == NONE) { continue; }
        let at = place(e, key);
        let o = p.lo + before[at / 32u] + countOneBits(atomicLoad(&kept[at / 32u]) & ((1u << (at % 32u)) - 1u));
        if (o >= p.hi) { continue; }
        let j = near[(key - 1u) / VIEWS_MOST];
        aims[e * p.own + o] = pack_dir(normalize(towards(e, j, views[j * VIEWS_MOST + (key - 1u) % VIEWS_MOST])));
    }
}
";

/// What both portal walks read: eyes looked from and kept, where each one's rays are in `seen`, the directions, the
/// cells' world boxes and their doors by side (see `repair::Graph`), and `params` per dispatch.
const GRAPH: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
struct Door { lo: vec2<f32>, hi: vec2<f32>, to: u32, portal: u32 }
@group(0) @binding(0) var<storage, read> eyes: array<Eye>;
@group(0) @binding(1) var<storage, read> index: array<u32>;
@group(0) @binding(2) var<storage, read> seen: array<Seen>;
@group(0) @binding(3) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> boxes: array<f32>;
@group(0) @binding(5) var<storage, read> sides: array<u32>;
@group(0) @binding(6) var<storage, read> doors: array<Door>;
@group(0) @binding(7) var<storage, read> params: array<u32>;
// per kept eye, its rays of its own, as pack_dir has them; 0 for none
@group(0) @binding(8) var<storage, read> aims: array<u32>;

fn own() -> u32 {
    return params[arrayLength(&params) - 2u];
}

fn per() -> u32 {
    return arrayLength(&dirs) + own();
}

// the last of params is the row `seen` starts at
fn row(e: u32) -> u32 {
    return index[e] - params[arrayLength(&params) - 1u];
}

// whether an eye's rays are bound
fn here(e: u32) -> bool {
    return row(e) < arrayLength(&seen) / per();
}

const NONE = 0xffffffffu;
const MAX_HOPS = 1000000u;

fn turned(e: u32, d: u32) -> vec3<f32> {
    if (d >= arrayLength(&dirs)) { return unpack_dir(aims[e * own() + d - arrayLength(&dirs)]); }
    let v = dirs[d].xyz;
    return vec3(dot(eyes[e].x.xyz, v), dot(eyes[e].y.xyz, v), dot(eyes[e].z.xyz, v));
}

struct Exit { t: f32, k: u32, x: vec2<f32> }

// where a ray in a cell leaves it, as repair::Graph::exit
fn exit(cell: u32, at0: vec3<f32>, dir0: vec3<f32>) -> Exit {
    var at = at0;
    var dir = dir0;
    var t = 3.0e38;
    var k = 0u;
    for (var a = 0u; a < 3u; a++) {
        if (dir[a] != 0.0) {
            let s = (boxes[6u * cell + select(0u, 3u, dir[a] > 0.0) + a] - at[a]) / dir[a];
            if (s < t) { t = s; k = a; }
        }
    }
    let u = (k + 1u) % 3u;
    let v = (k + 2u) % 3u;
    return Exit(t, k, vec2(at[u] + dir[u] * t, at[v] + dir[v] * t));
}

// the first door of a cell's side holding x, as repair::Graph::door
fn door(cell: u32, k: u32, up: u32, x: vec2<f32>) -> u32 {
    let side = 6u * cell + 2u * k + up;
    for (var i = sides[side]; i < sides[side + 1u]; i++) {
        if (all(doors[i].lo <= x) && all(x <= doors[i].hi)) { return i; }
    }
    return NONE;
}
";

const WALK: &str = "
@group(0) @binding(9) var<storage, read> starts: array<u32>;
// per door slot: aimed and through of the directions all eyes share, then, of every ray, low and high x and y as ordered bits
@group(0) @binding(10) var<storage, read_write> uses: array<atomic<u32>>;

fn ordered(f: f32) -> u32 {
    let b = bitcast<u32>(f);
    return select(b | 0x80000000u, ~b, (b & 0x80000000u) != 0u);
}

// params: first eye, eyes, then how soon after a door a ray ends without being through it, as bits
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = per();
    if (id.x >= n || id.y >= params[1]) { return; }
    let e = params[0] + id.y;
    let skim = bitcast<f32>(params[2]);
    var cell = starts[e];
    if (cell == NONE) { return; }
    var dir = turned(e, id.x);
    let at = eyes[e].at.xyz;
    let end = abs(seen[row(e) * n + id.x].t);
    for (var hop = 0u; hop < MAX_HOPS; hop++) {
        let o = exit(cell, at, dir);
        let up = select(0u, 1u, dir[o.k] > 0.0);
        let q = door(cell, o.k, up, o.x);
        if (q == NONE) { return; }
        let slot = 6u * (2u * doors[q].portal + up);
        if (id.x < arrayLength(&dirs)) { atomicAdd(&uses[slot], 1u); }
        if (o.t + skim >= end) { return; }
        if (id.x < arrayLength(&dirs)) { atomicAdd(&uses[slot + 1u], 1u); }
        atomicMin(&uses[slot + 2u], ordered(o.x.x));
        atomicMin(&uses[slot + 3u], ordered(o.x.y));
        atomicMax(&uses[slot + 4u], ordered(o.x.x));
        atomicMax(&uses[slot + 5u], ordered(o.x.y));
        cell = doors[q].to;
    }
}
";

/// A ray's walk past the doors, as `repair::Graph::follow`, for a module that defines its hooks: `crossing` for each
/// cell, `ended` where it ends short of a cell listing the target, and `face` for each closed face, which stops it on
/// false.
const FOLLOW: &str = "
// eye, start cell, then the range of its targets in filters, or NONE for every target it sees
@group(0) @binding(9) var<storage, read> checks: array<vec4<u32>>;
// per cell, words of target bits
@group(0) @binding(10) var<storage, read> lists: array<u32>;
// per cell, voxel low then high corner
@group(0) @binding(11) var<storage, read> vboxes: array<u32>;
// per node: axis (3 for a leaf), plane or cell, first child
@group(0) @binding(12) var<storage, read> tree: array<u32>;
// see Follow::grid
@group(0) @binding(13) var<storage, read> grid: array<f32>;

// the square of the tome's side a ray leaves by, as a target after its own; NONE when the ray ends before or leaves by
// the top or bottom
fn outward(at0: vec3<f32>, dir0: vec3<f32>, end: f32) -> u32 {
    let first = bitcast<u32>(grid[6]);
    if (first == NONE) { return NONE; }
    var at = at0;
    var dir = dir0;
    let dims = vec3(params[3], params[4], params[5]);
    var t = 3.0e38;
    var k = 3u;
    for (var a = 0u; a < 3u; a++) {
        if (dir[a] == 0.0) { continue; }
        let s = (grid[a] + select(0.0, f32(dims[a]) * grid[3], dir[a] > 0.0) - at[a]) / dir[a];
        if (s < t) { t = s; k = a; }
    }
    if (k > 1u || t >= end) { return NONE; }
    let side = bitcast<u32>(grid[7]);
    let v = vox(at, dir, t, vec3(0u), dims) / side;
    let u = 1u - k;
    return first + 2u * k + select(0u, 1u, dir[k] > 0.0) + 4u * (v[u] + (dims[u] / side + 1u) * v.z);
}

// how far a ray goes for a target: as far as it sees it, or out of the tome
fn end_for(s: Seen, soft: bool, tg: u32) -> f32 {
    if (tg >= bitcast<u32>(grid[6])) { return 3.0e38; }
    return select(abs(s.t), s.soft_t, soft);
}

fn listed(cell: u32, tg: u32) -> bool {
    if (tg >= bitcast<u32>(grid[6])) { return false; }
    return ((lists[cell * params[2] + tg / 32u] >> (tg % 32u)) & 1u) != 0u;
}

fn cell_at(w0: vec3<u32>) -> u32 {
    var w = w0;
    var i = 0u;
    for (var depth = 0u; depth < MAX_HOPS; depth++) {
        let a = tree[3u * i];
        if (a == 3u) { break; }
        i = tree[3u * i + 2u] + select(0u, 1u, w[a] >= tree[3u * i + 1u]);
    }
    return tree[3u * i + 1u];
}

fn linear(v: vec3<u32>) -> u32 {
    return v.x + params[3] * (v.y + params[4] * v.z);
}

// the voxel of a cell between lo and hi a ray is in at t
fn vox(at: vec3<f32>, dir: vec3<f32>, t: f32, lo: vec3<u32>, hi: vec3<u32>) -> vec3<u32> {
    var v = vec3(0u);
    for (var a = 0u; a < 3u; a++) {
        v[a] = clamp(u32(max((at[a] + dir[a] * t - grid[a]) / grid[3], 0.0)), lo[a], hi[a] - 1u);
    }
    return v;
}

// faces * 2 + (ends in a cell not listing it)
fn follow(start: u32, at: vec3<f32>, dir0: vec3<f32>, end: f32, tg: u32) -> u32 {
    var dir = dir0;
    var cell = start;
    var faces = 0u;
    var entered = 0.0;
    let origin = vec3(grid[0], grid[1], grid[2]);
    let size = grid[3];
    let dims = vec3(params[3], params[4], params[5]);
    for (var hop = 0u; hop < MAX_HOPS; hop++) {
        if (listed(cell, tg)) { return 2u * faces; }
        let o = exit(cell, at, dir);
        let up = dir[o.k] > 0.0;
        var lo = vec3(vboxes[6u * cell], vboxes[6u * cell + 1u], vboxes[6u * cell + 2u]);
        var hi = vec3(vboxes[6u * cell + 3u], vboxes[6u * cell + 4u], vboxes[6u * cell + 5u]);
        crossing(cell, at, dir, entered, min(o.t, end), lo, hi);
        if (o.t >= end) {
            ended(vox(at, dir, end, lo, hi), tg);
            return 2u * faces + 1u;
        }
        if ((up && hi[o.k] >= dims[o.k]) || (!up && lo[o.k] == 0u)) { return 2u * faces; }
        let q = door(cell, o.k, select(0u, 1u, up), o.x);
        if (q != NONE) {
            cell = doors[q].to;
            entered = o.t;
            continue;
        }
        if (faces == 0u && end - o.t <= grid[4] * size) {
            ended(vox(at, dir, o.t, lo, hi), tg);
            return 1u;
        }
        let u = (o.k + 1u) % 3u;
        let v = (o.k + 2u) % 3u;
        var w = vec3(0u);
        w[u] = clamp(u32(max(floor((o.x.x - origin[u]) / size), 0.0)), lo[u], hi[u] - 1u);
        w[v] = clamp(u32(max(floor((o.x.y - origin[v]) / size), 0.0)), lo[v], hi[v] - 1u);
        w[o.k] = select(lo[o.k] - 1u, hi[o.k], up);
        // the face is named by the voxel below it
        var f = w;
        if (up) { f[o.k] -= 1u; }
        if (!face(o.k * dims.x * dims.y * dims.z + linear(f), vox(at, dir, o.t, lo, hi), tg, o.t)) { return 2u * faces + 1u; }
        cell = cell_at(w);
        entered = o.t;
        faces += 1u;
    }
    return 2u * faces;
}
";

const CHECK: &str = "
@group(0) @binding(14) var<storage, read> filters: array<u32>;
// targets each check's eye sees
@group(0) @binding(15) var<storage, read_write> ns: array<u32>;
// per pair not reached: check, target, key, direction
@group(0) @binding(16) var<storage, read_write> lost: array<vec4<u32>>;
@group(0) @binding(17) var<storage, read_write> lost_n: array<atomic<u32>>;

const TABLE = 2048u;
var<workgroup> table_tgt: array<atomic<u32>, TABLE>;
var<workgroup> table_key: array<atomic<u32>, TABLE>;
var<workgroup> found: atomic<u32>;

fn crossing(cell: u32, at: vec3<f32>, dir: vec3<f32>, t0: f32, t1: f32, lo: vec3<u32>, hi: vec3<u32>) {}
fn ended(v: vec3<u32>, tg: u32) {}
fn face(f: u32, before: vec3<u32>, tg: u32, t: f32) -> bool { return true; }

fn wanted(c: vec4<u32>, tg: u32) -> bool {
    if (c.z == NONE) { return true; }
    var lo = c.z;
    var hi = c.w;
    while (lo < hi) {
        let mid = (lo + hi) / 2u;
        if (filters[mid] < tg) { lo = mid + 1u; } else { hi = mid; }
    }
    return lo < c.w && filters[lo] == tg;
}

fn slot_of(tg: u32) -> u32 {
    var h = (tg * 2654435761u) >> 21u;
    loop {
        let r = atomicCompareExchangeWeak(&table_tgt[h], NONE, tg);
        if (r.exchanged || r.old_value == tg) { break; }
        // a weak exchange may fail with nothing there
        if (r.old_value != NONE) { h = (h + 1u) & (TABLE - 1u); }
    }
    return h;
}

// params: first check, checks, target words per cell, grid dims, room in lost
@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    for (var i = lid; i < TABLE; i += 256u) {
        atomicStore(&table_tgt[i], NONE);
        atomicStore(&table_key[i], NONE);
    }
    if (lid == 0u) { atomicStore(&found, 0u); }
    workgroupBarrier();
    let c = params[0] + wg.x;
    let ch = checks[c];
    let e = ch.x;
    let n = per();
    let at = eyes[e].at.xyz;
    for (var d = lid; d < n; d += 256u) {
        let s = seen[row(e) * n + d];
        let dir = turned(e, d);
        for (var slot = 0u; slot < 3u; slot++) {
            var tg = select(s.tgt, s.soft, slot == 1u);
            if (slot == 2u) { tg = outward(at, dir, abs(s.t)); }
            if (tg == NONE || !wanted(ch, tg)) { continue; }
            let h = slot_of(tg);
            // nothing beats reaching it, and which ray did then does not matter
            if ((atomicLoad(&table_key[h]) >> 11u) == 0u) { continue; }
            let cost = follow(ch.y & 0xFFFFFFu, at, dir, end_for(s, slot == 1u, tg), tg);
            atomicMin(&table_key[h], (cost << 11u) | (2u * d + (slot & 1u)));
        }
    }
    workgroupBarrier();
    var mine = 0u;
    for (var i = lid; i < TABLE; i += 256u) {
        let tg = atomicLoad(&table_tgt[i]);
        if (tg == NONE) { continue; }
        mine++;
        let key = atomicLoad(&table_key[i]);
        if ((key >> 11u) == 0u) { continue; }
        let o = atomicAdd(&lost_n[0], 1u);
        if (o < params[6]) { lost[o] = vec4(c, tg, key, pack_dir(turned(e, (key & 2047u) >> 1u))); }
    }
    atomicAdd(&found, mine);
    workgroupBarrier();
    if (lid == 0u) { ns[c] = atomicLoad(&found); }
}
";

/// Walks each lost pair's ray, from [`Gpu::check`]'s lost list.
const PAIRS: &str = "
@group(0) @binding(14) var<storage, read> lost: array<vec4<u32>>;
// how many pairs this one counts as
var<private> weight: u32;

// params: first pair, pairs, target words per cell, grid dims, pairs a face needs, room for faces, boxes, listings
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[1]) { return; }
    let l = lost[params[0] + id.x];
    let e = checks[l.x].x;
    let n = per();
    let d = (l.z & 2047u) >> 1u;
    if (!here(e)) { return; }
    let s = seen[row(e) * n + d];
    weight = max(checks[l.x].y >> 24u, 1u);
    follow(checks[l.x].y & 0xFFFFFFu, eyes[e].at.xyz, turned(e, d), end_for(s, (l.z & 1u) == 1u, l.y), l.y);
}
";

/// How many pairs need each closed face, a byte each, up to params[6]; that many at once when a pair's eye is within
/// grid[5] of it.
const TALLY: &str = "
@group(0) @binding(15) var<storage, read_write> needed: array<atomic<u32>>;

fn crossing(cell: u32, at: vec3<f32>, dir: vec3<f32>, t0: f32, t1: f32, lo: vec3<u32>, hi: vec3<u32>) {}
fn ended(v: vec3<u32>, tg: u32) {}
fn face(f: u32, before: vec3<u32>, tg: u32, t: f32) -> bool {
    let shift = 8u * (f % 4u);
    let step = select(select(1u, weight, t < grid[8]), params[6], t < grid[5]);
    var old = atomicLoad(&needed[f / 4u]);
    loop {
        let n = (old >> shift) & 255u;
        if (n >= params[6]) { break; }
        let r = atomicCompareExchangeWeak(&needed[f / 4u], old, old + ((min(n + step, params[6]) - n) << shift));
        if (r.exchanged) { break; }
        old = r.old_value;
    }
    return true;
}
";

/// What each lost pair opens: faces enough pairs need, the solid boxes before the first one too few need, and where
/// the target is listed: before that face, or where the ray ends.
const MARK: &str = "
@group(0) @binding(15) var<storage, read> needed: array<u32>;
// a bit per solid cell
@group(0) @binding(16) var<storage, read> solid: array<u32>;
@group(0) @binding(17) var<storage, read_write> opened: array<atomic<u32>>;
// faces, boxes and listings written, which may pass their rooms
@group(0) @binding(18) var<storage, read_write> written: array<atomic<u32>>;
@group(0) @binding(19) var<storage, read_write> faces: array<u32>;
@group(0) @binding(20) var<storage, read_write> crossed: array<u32>;
@group(0) @binding(21) var<storage, read_write> listings: array<vec2<u32>>;

fn crossing(cell: u32, at: vec3<f32>, dir: vec3<f32>, t0: f32, t1: f32, lo: vec3<u32>, hi: vec3<u32>) {
    if (((solid[cell / 32u] >> (cell % 32u)) & 1u) == 0u) { return; }
    let p = vox(at, dir, t0, lo, hi);
    let q = vox(at, dir, t1, lo, hi);
    let i = atomicAdd(&written[1], 1u);
    if (i >= params[8]) { return; }
    let a = min(p, q);
    let b = max(p, q);
    crossed[6u * i] = a.x;
    crossed[6u * i + 1u] = a.y;
    crossed[6u * i + 2u] = a.z;
    crossed[6u * i + 3u] = b.x;
    crossed[6u * i + 4u] = b.y;
    crossed[6u * i + 5u] = b.z;
}

fn ended(v: vec3<u32>, tg: u32) {
    let i = atomicAdd(&written[2], 1u);
    if (i < params[9]) { listings[i] = vec2(linear(v), tg); }
}

fn face(f: u32, before: vec3<u32>, tg: u32, t: f32) -> bool {
    let need = params[6];
    if (need > 0u && ((needed[f / 4u] >> (8u * (f % 4u))) & 255u) < need) {
        ended(before, tg);
        return false;
    }
    let bit = 1u << (f % 32u);
    if ((atomicOr(&opened[f / 32u], bit) & bit) == 0u) {
        let i = atomicAdd(&written[0], 1u);
        if (i < params[7]) { faces[i] = f; }
    }
    return true;
}
";

const COUNT: &str = "
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(0) var<storage, read> seen: array<Seen>;
@group(0) @binding(1) var<storage, read_write> counts: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> params: array<u32>;

// per eye: rays that meet a back first, rays that meet nothing; params: rays per eye, eyes, the first of them, rays that count
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[1]) { return; }
    let n = params[0];
    var back = 0u;
    var empty = 0u;
    for (var d = 0u; d < params[3]; d++) {
        let t = seen[id.x * n + d].t;
        if (t < 0.0) { back++; }
        if (abs(t) >= FAR) { empty++; }
    }
    counts[params[2] + id.x] = vec2(back, empty);
}
";

/// Per eye a bit a target, set when a ray of the eye meets it from the front, opaque or see-through.
const MET: &str = "
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(0) var<storage, read> seen: array<Seen>;
@group(0) @binding(1) var<storage, read_write> met: array<u32>;
@group(0) @binding(2) var<storage, read> params: array<u32>;

// params: rays per eye, eyes, the first of them, words per eye
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[1]) { return; }
    let n = params[0];
    let words = params[3];
    let row = (params[2] + id.x) * words;
    for (var d = 0u; d < n; d++) {
        let s = seen[id.x * n + d];
        if (!(s.t < 0.0) && (s.tgt >> 5u) < words) { met[row + (s.tgt >> 5u)] |= 1u << (s.tgt & 31u); }
        if (!(s.soft_t < 0.0) && (s.soft >> 5u) < words) { met[row + (s.soft >> 5u)] |= 1u << (s.soft & 31u); }
    }
}
";

/// [`Gpu::walk`]'s order on float bits, as in the shader.
fn ordered(f: f32) -> u32 {
    let b = f.to_bits();
    if b & 0x8000_0000 != 0 { !b } else { b | 0x8000_0000 }
}

fn unordered(b: u32) -> f32 {
    f32::from_bits(if b & 0x8000_0000 != 0 { b & 0x7FFF_FFFF } else { !b })
}

/// `boxes` as the shaders take them.
fn extents(boxes: &[crate::cells::WBox]) -> Vec<[f32; 8]> {
    boxes.iter().map(|b| [b.min[0], b.min[1], b.min[2], 0.0, b.max[0], b.max[1], b.max[2], 0.0]).collect()
}

/// A face of a cell as [`Scene::about`] crosses it, its rectangle grown by the slack.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Way {
    pub plane: f32,
    pub to: u32,
    pub lo: [f32; 2],
    pub hi: [f32; 2],
    pub axis: u32,
    pub side: u32,
}

/// Cells and what they list, as [`Scene::about`] walks them.
#[derive(Default)]
pub struct Ways {
    /// Where each cell's faces and targets start, and the ends of the last's.
    pub cells: Vec<[u32; 2]>,
    pub faces: Vec<Way>,
    /// In order in each cell.
    pub targets: Vec<u32>,
    pub slack: f32,
}

/// A place lines start from, and its cell or [`crate::sight::NONE`].
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Spot {
    pub at: [f32; 3],
    pub cell: u32,
}

/// A place at an opening lines go through one `way`, its cell, and the row what they meet goes to.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Place {
    pub at: [f32; 3],
    pub cell: u32,
    pub way: [f32; 3],
    pub row: u32,
}

/// The direction of line `i` of all that spots have, `per` each in turn: one in each of as many equal parts of the sphere.
pub fn direction(i: usize, per: usize) -> [f32; 3] {
    let unit = |i: u64| (crate::fine::noise(i) >> 40) as f32 / (1u64 << 24) as f32;
    let (at, rings) = ((i * 2) as u64, per / 64);
    let z = 1.0 - 2.0 * ((i % 64) as f32 + unit(at)) / 64.0;
    let (sin, cos) = (((i / 64 % rings) as f32 + unit(at + 1)) / rings as f32 * std::f32::consts::TAU).sin_cos();
    let r = (1.0 - z * z).max(0.0).sqrt();
    [r * cos, r * sin, z]
}

/// What lines [`Scene::about`] casts from each spot and which it follows.
pub struct Lines<'a> {
    pub per: usize,
    pub far: f32,
    /// How many there are of targets.
    pub targets: usize,
    /// Fewest lines of a spot at a target, of which [`FOLLOWED`] at most are followed.
    pub fill: u32,
    /// See-through surfaces all of which a line meets before its end, up to [`VEILS_ABOUT`] targets, not the first [`LAYERS_ABOUT`] of the
    /// scene's own that are apart.
    pub veils: Option<&'a Scene<'a>>,
}

impl Lines<'_> {
    /// Targets there is room for a line to meet.
    fn room(&self) -> usize {
        1 + if self.veils.is_some() { VEILS_ABOUT } else { LAYERS_ABOUT }
    }
}

/// A line that meets a target no cell on its way has, and the last of those, or [`crate::sight::NONE`] where the GPU had no room for them.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Short {
    /// Among those of all spots.
    pub line: u32,
    pub target: u32,
    pub t: f32,
    pub cell: u32,
    /// With [`Voxels`], up to where on the line `cell` is, the last portals the runtime grows lead to, and where the next cell on it starts, -1
    /// without one; -1 both if they lead to one with the target. `cell` is none where a portal to the next is near or there was no room.
    pub ends: [f32; 2],
}

/// The free voxels of a grid, and the cell of each piece as [`Ways`] numbers them.
pub(crate) struct Voxels<'a> {
    pub grid: &'a crate::voxel::Grid,
    pub space: &'a listing::Space,
    pub cell_of: &'a [u32],
}

/// What rays from eyes saw, kept on the GPU: per eye looked from and direction.
pub struct Looked {
    /// The rays of `span` eyes each, as many as one binding holds.
    seen: Vec<wgpu::Buffer>,
    eyes: usize,
    per: usize,
    span: usize,
    _hold: Hold,
}

impl Looked {
    /// Rays per eye.
    pub fn per(&self) -> usize {
        self.per
    }
}

/// A sight's eyes, rows, directions and rays of each eye's own, kept on the GPU for every pass over it.
pub struct Kept([wgpu::Buffer; 4]);

/// The cells as [`Gpu::walk`] and [`Gpu::check`] cross them: world boxes, low corner first, and where each cell's six
/// sides start in `doors`.
pub(crate) struct Walls<'a> {
    pub boxes: &'a [[[f32; 3]; 2]],
    pub sides: &'a [u32],
    pub doors: &'a [Door],
}

/// What [`Gpu::check`] follows rays through past the doors.
pub(crate) struct Follow<'a> {
    /// Cell by target bits.
    pub lists: &'a [u64],
    pub words: usize,
    /// Voxel boxes of the cells, low corner first.
    pub cells: &'a [[u32; 6]],
    /// See [`crate::cells::Node::flat`].
    pub tree: &'a [[u32; 3]],
    pub dims: [u32; 3],
    /// Origin, voxel size, the reach past a closed face in voxels and how near an eye opens a face; then as bits the
    /// number of the first target after the tome's own (NONE: what is past its sides is not asked after) and how many
    /// voxels of a side count as one target; how near an eye a face is for a pair to count as more than one.
    pub grid: [f32; 9],
    /// A bit per solid cell.
    pub solid: &'a [u32],
    /// Pairs a closed face needs to be opened.
    pub need: u32,
}

/// What rays open, as [`Gpu::check`] finds it, in no order: faces once each, by axis then the voxel below them with x
/// fastest; the solid voxel boxes crossed (low then high, both inside) and where targets are listed (voxel, x fastest,
/// and target), both with repeats.
#[derive(Default)]
pub(crate) struct Opened {
    pub faces: Vec<u32>,
    pub crossed: Vec<[u32; 6]>,
    pub listings: Vec<[u32; 2]>,
}

/// Marks the voxels of a brick its triangles cover enough, a part of [`voxels`]'s.
const RASTER: &str = "
const B = 8u;
// per voxel of the brick, three 64 bit masks as low and high words
var<workgroup> acc: array<atomic<u32>, 3072>;

struct Poly { n: u32, p: array<vec3<f32>, 9> }
";

/// Arithmetic that rounds as the CPU's does, with a `p.zero` of 0.
const EXACT: &str = "
// a * b rounded on its own, never fused into an add
fn mul(a: f32, b: f32) -> f32 {
    return bitcast<f32>(bitcast<u32>(a * b) | p.zero);
}

fn mul3(a: vec3<f32>, b: f32) -> vec3<f32> {
    return vec3(mul(a.x, b), mul(a.y, b), mul(a.z, b));
}

fn dot3(a: vec3<f32>, b: vec3<f32>) -> f32 {
    return mul(a.x, b.x) + mul(a.y, b.y) + mul(a.z, b.z);
}

// a / b, rounded as the CPU rounds it
fn div(a: f32, b: f32) -> f32 {
    let q = a / b;
    return q + fma(-q, b, a) / b;
}

// rounded as the CPU rounds it
fn root(x: f32) -> f32 {
    let s = sqrt(x);
    if !(s > 0.0) { return 0.0; }
    let near = s + fma(-s, s, x) / (2.0 * s);
    // half way between two is told by their product
    let under = bitcast<f32>(bitcast<u32>(near) - 1u);
    return select(near, under, fma(-near, under, x) <= 0.0);
}
";

const CLIP: &str = "
fn clip_axis(src: Poly, k: u32, lo: f32, hi: f32) -> Poly {
    var poly = src;
    for (var s = 0u; s < 2u; s++) {
        if poly.n == 0u { return poly; }
        let above = s == 0u;
        let bound = select(hi, lo, above);
        var next: Poly;
        next.n = 0u;
        for (var i = 0u; i < poly.n; i++) {
            let a = poly.p[i];
            let b = poly.p[(i + 1u) % poly.n];
            let ia = select(a[k] <= bound, a[k] >= bound, above);
            let ib = select(b[k] <= bound, b[k] >= bound, above);
            if ia { next.p[next.n] = a; next.n++; }
            if ia != ib {
                let f = div(bound - a[k], b[k] - a[k]);
                next.p[next.n] = a + mul3(b - a, f);
                next.n++;
            }
        }
        poly = next;
    }
    return poly;
}

fn project_mask(poly: Poly, a: u32, lo: vec3<f32>, size: f32) -> vec2<u32> {
    if poly.n < 3u { return vec2(0u); }
    let u = (a + 1u) % 3u;
    let v = (a + 2u) % 3u;
    var q: array<vec2<f32>, 9>;
    for (var i = 0u; i < poly.n; i++) {
        q[i] = vec2(div(poly.p[i][u] - lo[u], size) * 8.0, div(poly.p[i][v] - lo[v], size) * 8.0);
    }
    var area2 = 0.0;
    var u0 = 8.0; var u1 = 0.0; var v0 = 8.0; var v1 = 0.0;
    for (var i = 0u; i < poly.n; i++) {
        let s = q[i];
        let t = q[(i + 1u) % poly.n];
        area2 += mul(s.x, t.y) - mul(t.x, s.y);
        u0 = min(u0, s.x); u1 = max(u1, s.x); v0 = min(v0, s.y); v1 = max(v1, s.y);
    }
    if abs(area2) < 1e-6 { return vec2(0u); }
    let sgn = sign(area2);
    let c_lo = i32(max(ceil(u0 - 0.5), 0.0));
    let c_hi = i32(min(floor(u1 - 0.5), 7.0));
    var cols = 0u;
    for (var i = c_lo; i <= c_hi; i++) { cols |= 1u << u32(i); }
    if cols == 0u { return vec2(0u); }
    var mask = vec2(0u);
    let r_lo = i32(max(ceil(v0 - 0.5), 0.0));
    let r_hi = i32(min(floor(v1 - 0.5), 7.0));
    for (var j = r_lo; j <= r_hi; j++) {
        let c1 = f32(j) + 0.5;
        var row = cols;
        for (var k = 0u; k < poly.n; k++) {
            let s = q[k];
            let t = q[(k + 1u) % poly.n];
            let w = mul(t.x - s.x, c1 - s.y);
            let dy = t.y - s.y;
            for (var i = 0u; i < 8u; i++) {
                if !((w - mul(dy, f32(i) + 0.5 - s.x)) * sgn >= 0.0) { row &= ~(1u << i); }
            }
        }
        let at = 8u * u32(j);
        if at < 32u { mask.x |= row << at; } else { mask.y |= row << (at - 32u); }
    }
    return mask;
}

";

/// Whether a triangle of `tris` meets a cube, as [`crate::voxel::tri_box_overlap`] has it.
const OVERLAP: &str = "
fn tri(i: u32) -> array<vec3<f32>, 3> {
    var t: array<vec3<f32>, 3>;
    for (var j = 0u; j < 3u; j++) {
        t[j] = vec3(tris[9u * i + 3u * j], tris[9u * i + 3u * j + 1u], tris[9u * i + 3u * j + 2u]);
    }
    return t;
}

fn crossed(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return vec3(mul(a.y, b.z) - mul(a.z, b.y), mul(a.z, b.x) - mul(a.x, b.z), mul(a.x, b.y) - mul(a.y, b.x));
}

fn tri_box_overlap(c: vec3<f32>, h: vec3<f32>, t: array<vec3<f32>, 3>) -> bool {
    var v: array<vec3<f32>, 3>;
    for (var i = 0u; i < 3u; i++) { v[i] = t[i] - c; }
    var e: array<vec3<f32>, 3>;
    for (var i = 0u; i < 3u; i++) { e[i] = v[(i + 1u) % 3u] - v[i]; }
    for (var k = 0u; k < 13u; k++) {
        var axis = vec3(0.0);
        if k == 12u {
            axis = crossed(e[0], e[1]);
        } else if k % 4u == 0u {
            axis[k / 4u] = 1.0;
        } else {
            var unit = vec3(0.0);
            unit[k / 4u] = 1.0;
            axis = crossed(unit, e[k % 4u - 1u]);
            if all(axis == vec3(0.0)) { continue; }
        }
        let d = vec3(dot3(v[0], axis), dot3(v[1], axis), dot3(v[2], axis));
        let r = mul(h.x, abs(axis.x)) + mul(h.y, abs(axis.y)) + mul(h.z, abs(axis.z));
        if min(min(d.x, d.y), d.z) > r || max(max(d.x, d.y), d.z) < -r { return false; }
    }
    return true;
}

// by axis across which the edges are: their parts along the two others, and the middle and half the width of the triangle along
// each of the three such; then those along the axes and the normal, all from its first corner
struct Sat {
    xu: vec3<f32>, xw: vec3<f32>, xm: vec3<f32>, xh: vec3<f32>,
    yu: vec3<f32>, yw: vec3<f32>, ym: vec3<f32>, yh: vec3<f32>,
    zu: vec3<f32>, zw: vec3<f32>, zm: vec3<f32>, zh: vec3<f32>,
    bm: vec3<f32>, bh: vec3<f32>, n: vec3<f32>, nm: f32, nh: f32,
}

fn sat_of(t: array<vec3<f32>, 3>) -> Sat {
    var s: Sat;
    let a = t[1] - t[0];
    let b = t[2] - t[1];
    let c = t[0] - t[2];
    let e = transpose(mat3x3(a, b, c));
    let zero = vec3(0.0);
    s.xu = e[1]; s.xw = e[2];
    let x1 = e[1] * a.z - e[2] * a.y;
    let x2 = e[2] * c.y - e[1] * c.z;
    let y1 = e[2] * a.x - e[0] * a.z;
    let y2 = e[0] * c.z - e[2] * c.x;
    let z1 = e[0] * a.y - e[1] * a.x;
    let z2 = e[1] * c.x - e[0] * c.y;
    s.yu = e[2]; s.yw = e[0];
    s.zu = e[0]; s.zw = e[1];
    let xl = min(min(x1, x2), zero); let xt = max(max(x1, x2), zero);
    let yl = min(min(y1, y2), zero); let yt = max(max(y1, y2), zero);
    let zl = min(min(z1, z2), zero); let zt = max(max(z1, z2), zero);
    s.xm = (xl + xt) * 0.5; s.xh = (xt - xl) * 0.5;
    s.ym = (yl + yt) * 0.5; s.yh = (yt - yl) * 0.5;
    s.zm = (zl + zt) * 0.5; s.zh = (zt - zl) * 0.5;
    let bl = min(min(a, -c), zero); let bt = max(max(a, -c), zero);
    s.bm = (bl + bt) * 0.5; s.bh = (bt - bl) * 0.5;
    s.n = crossed(a, b);
    let n1 = dot(s.n, a);
    let n2 = dot(s.n, -c);
    let nl = min(min(n1, n2), 0.0); let nt = max(max(n1, n2), 0.0);
    s.nm = (nl + nt) * 0.5; s.nh = (nt - nl) * 0.5;
    return s;
}

// 0 apart, 1 overlapping, 2 within rounding
fn sat_overlaps(s: Sat, o: vec3<f32>, c: vec3<f32>, h: f32) -> u32 {
    let d = c - o;
    let x = abs(s.xu * d.z - s.xw * d.y - s.xm) - s.xh;
    let y = abs(s.yu * d.x - s.yw * d.z - s.ym) - s.yh;
    let z = abs(s.zu * d.y - s.zw * d.x - s.zm) - s.zh;
    let b = abs(d - s.bm) - s.bh;
    let n = abs(dot(s.n, d) - s.nm) - s.nh;
    let rx = h * (abs(s.xu) + abs(s.xw));
    let ry = h * (abs(s.yu) + abs(s.yw));
    let rz = h * (abs(s.zu) + abs(s.zw));
    let rn = h * (abs(s.n.x) + abs(s.n.y) + abs(s.n.z));
    const OUT = 1.01;
    const IN = 0.99;
    if any(x > rx * OUT) || any(y > ry * OUT) || any(z > rz * OUT) || any(b > vec3(h * OUT)) || n > rn * OUT { return 0u; }
    // an edge along an axis has none across the two
    let zero = vec3(0.0);
    let sure = all((x < rx * IN) | (rx == zero)) && all((y < ry * IN) | (ry == zero)) && all((z < rz * IN) | (rz == zero)) && all(b < vec3(h * IN)) && (n < rn * IN || rn == 0.0);
    return select(2u, 1u, sure);
}
";

const COVER: &str = "
fn voxel_lo(v: vec3<u32>) -> vec3<f32> {
    return vec3(planes[v.x], planes[p.dx + v.y], planes[p.dx + p.dy + v.z]);
}

fn bit(v: vec3<u32>) -> u32 {
    return v.x + p.dx * (v.y + p.dy * v.z);
}

fn cover(e: vec2<u32>, o: vec3<u32>) {
    let t = tri(e.x);
    let r0 = o + (vec3(e.y) >> vec3(0u, 3u, 6u)) % B;
    let r1 = o + (vec3(e.y) >> vec3(9u, 12u, 15u)) % B;
    let half = p.size * 0.5;
    let sat = sat_of(t);
    var whole: Poly;
    whole.n = 3u;
    for (var i = 0u; i < 3u; i++) { whole.p[i] = t[i]; }
    let n = crossed(t[1] - t[0], t[2] - t[0]);
    let m = abs(n);
    // the axis it faces most first, ties in axis order
    var axes = vec3(0u, 1u, 2u);
    if m[axes.y] > m[axes.x] { axes = axes.yxz; }
    if m[axes.z] > m[axes.y] { axes = axes.xzy; }
    if m[axes.y] > m[axes.x] { axes = axes.yxz; }
    let skip = p.need > 0u;
    for (var x = r0.x; x <= r1.x; x++) {
        let lx = voxel_lo(vec3(x, 0u, 0u)).x;
        var px: Poly;
        if skip { px = clip_axis(whole, 0u, lx, lx + p.size); }
        if px.n == 0u && skip { continue; }
        for (var y = r0.y; y <= r1.y; y++) {
            let ly = voxel_lo(vec3(0u, y, 0u)).y;
            var py: Poly;
            if skip { py = clip_axis(px, 1u, ly, ly + p.size); }
            if py.n == 0u && skip { continue; }
            for (var z = r0.z; z <= r1.z; z++) {
                let v = vec3(x, y, z);
                let i = bit(v);
                if (atomicLoad(&bits[i / 32u]) & (1u << (i % 32u))) != 0u { continue; }
                let vlo = voxel_lo(v);
                let c = vlo + half;
                var over = sat_overlaps(sat, t[0], c, half);
                if over == 2u { over = u32(tri_box_overlap(c, vec3(half), t)); }
                if over == 0u { continue; }
                // any touch will do
                if p.need == 0u { atomicOr(&bits[i / 32u], 1u << (i % 32u)); continue; }
                let poly = clip_axis(py, 2u, vlo.z, vlo.z + p.size);
                var masks: array<vec2<u32>, 3>;
                var enough = false;
                for (var k = 0u; k < 3u; k++) {
                    let a = axes[k];
                    masks[a] = project_mask(poly, a, vlo, p.size);
                    if countOneBits(masks[a].x) + countOneBits(masks[a].y) >= p.need { enough = true; break; }
                }
                if enough {
                    atomicOr(&bits[i / 32u], 1u << (i % 32u));
                } else {
                    let l = v - o;
                    let at = 6u * (l.x + B * (l.y + B * l.z));
                    for (var a = 0u; a < 3u; a++) {
                        if masks[a].x != 0u { atomicOr(&acc[at + 2u * a], masks[a].x); }
                        if masks[a].y != 0u { atomicOr(&acc[at + 2u * a + 1u], masks[a].y); }
                    }
                }
            }
        }
    }
}

@compute @workgroup_size(64)
fn raster(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let g = wg.x + wg.y * WIDE;
    let live = g < atomicLoad(&tally[BRICKED]);
    if p.need > 0u { for (var i = li; i < 3072u; i += 64u) { atomicStore(&acc[i], 0u); } }
    workgroupBarrier();
    var o = vec3(0u);
    if live {
        let nbx = (p.dx + B - 1u) / B;
        let nby = (p.dy + B - 1u) / B;
        let b = bricks[g];
        o = vec3(b % nbx, b / nbx % nby, b / (nbx * nby)) * B;
        let end = atomicLoad(&heads[b + 1u]);
        for (var i = atomicLoad(&heads[b]) + li; i < end; i += 64u) { cover(list[i], o); }
    }
    workgroupBarrier();
    if live && p.need > 0u {
        for (var l = li; l < 512u; l += 64u) {
            let v = o + vec3(l % B, l / B % B, l / (B * B));
            if any(v >= vec3(p.dx, p.dy, p.dz)) { continue; }
            var most = 0u;
            for (var a = 0u; a < 3u; a++) {
                most = max(most, countOneBits(atomicLoad(&acc[6u * l + 2u * a])) + countOneBits(atomicLoad(&acc[6u * l + 2u * a + 1u])));
            }
            if most >= p.need {
                let i = bit(v);
                atomicOr(&bits[i / 32u], 1u << (i % 32u));
            }
        }
    }
}
";

/// Workgroups per dispatch along an axis.
const MAX_GROUPS: usize = 65_535;

/// Every pipeline's shader, in the order of [`Gpu`]'s fields.
fn sources() -> [String; 27] {
    let far = format!("const FAR: f32 = {FAR:?};\n");
    [
        format!("{COMMON}{far}{CAST}"),
        format!("{COMMON}const FLOORS = {}u;\nconst LEAST: f32 = {:?};\nconst UNDER: f32 = {:?};\n{FALL}", crate::sight::LAYERS, crate::sight::LEAST_BELOW, crate::sight::UNDER),
        format!("{COMMON}{far}{SEE}{LOOK}"),
        format!("{COMMON}{far}{DIRECTION}{SEE}{AIM}"),
        format!("const VIEWS_MOST = {VIEWS_MOST}u;\n{VIEWS}"),
        format!("const VIEWS_MOST = {VIEWS_MOST}u;\n{DIRECTION}{PICK}"),
        format!("{far}{COUNT}"),
        format!("{DIRECTION}{GRAPH}{WALK}"),
        format!("{DIRECTION}{GRAPH}{FOLLOW}{CHECK}"),
        format!("{DIRECTION}{GRAPH}{FOLLOW}{PAIRS}{TALLY}"),
        format!("{DIRECTION}{GRAPH}{FOLLOW}{PAIRS}{MARK}"),
        MET.to_string(),
        format!("{COMMON}{REACH}"),
        format!("{COMMON}const LINES = {LINES_BEHIND}u;\n{NOISE}{BEHIND}"),
        format!("{COMMON}{far}{SEE}{SWEEP}"),
        format!("{COMMON}{CLEAR}"),
        FARTHEST.to_string(),
        format!("{COMMON}{BESIDE}"),
        format!("{COMMON}{NOISE}{SEALED}"),
        format!("{COMMON}const MOST = {}u;\nconst LAYERS_ABOUT = {LAYERS_ABOUT}u;\n{LINE}{EXACT}{NOISE}{SPHERE}{ABOUT}", VEILS_ABOUT + 1),
        format!("{LINE}{LISTED}{PAIR}"),
        format!("{LINE}{GATHER}"),
        format!("const FOLLOWED = {FOLLOWED}u;\n{LINE}{CHOOSE}"),
        format!("{LINE}const CELLS = {CELLS_SHORT}u;\n{EXACT}{NOISE}{SPHERE}{LISTED}{SHORT}"),
        format!("{LINE}const CELLS = {CELLS_SHORT}u;\n{EXACT}{NOISE}{SPHERE}{LISTED}{TAKEN}{ENDS}"),
        format!("{COMMON}const LAYERS_ABOUT = {LAYERS_ABOUT}u;\n{LINE}{EXACT}{NOISE}{SPHERE}{LISTED}{TAKEN}{PAST}"),
        format!("{COMMON}{LINE}const CELLS = {CELLS_SHORT}u;\nconst SHARE = {BLOCKED}u;\n{EXACT}{NOISE}{LOOSE}"),
    ]
}

/// `source` with its bounds checked, and without checks for what no shader here may do: divide integers by 0, loop without end, or ask a
/// ray for its hit before it is done.
fn module(device: &wgpu::Device, source: String) -> wgpu::ShaderModule {
    let checks = wgpu::ShaderRuntimeChecks { force_loop_bounding: false, ray_query_initialization_tracking: false, int_div_checks: false, ..wgpu::ShaderRuntimeChecks::checked() };
    // SAFETY: all shaders are this crate's own, and do none of that
    unsafe { device.create_shader_module_trusted(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) }, checks) }
}

fn pipeline(device: &wgpu::Device, source: String) -> wgpu::ComputePipeline {
    let module = module(device, source);
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// One of each of `sources`, made side by side.
fn pipelines<const N: usize>(device: &wgpu::Device, sources: [String; N]) -> [wgpu::ComputePipeline; N] {
    let made: Vec<_> = sources.into_par_iter().map(|s| pipeline(device, s)).collect();
    made.try_into().expect("one of each")
}

/// Wine waits for itself forever when Vulkan is the first of a process to need its display driver, as in a console program.
#[cfg(windows)]
fn load_display_driver() {
    #[link(name = "user32")]
    unsafe extern "system" {
        safe fn GetDesktopWindow() -> *mut std::ffi::c_void;
    }
    GetDesktopWindow();
}

/// Bytes of the adapter's largest own heap.
fn own_memory(adapter: &wgpu::Adapter) -> u64 {
    use ash::vk;
    // SAFETY: nothing of the adapter is destroyed or changed
    let Some(adapter) = (unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }) else { return 0 };
    // SAFETY: the instance made the physical device
    let all = unsafe { adapter.shared_instance().raw_instance().get_physical_device_memory_properties(adapter.raw_physical_device()) };
    let heaps = &all.memory_heaps[..all.memory_heap_count as usize];
    heaps.iter().filter(|h| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)).map(|h| h.size).max().unwrap_or_default()
}

/// A GPU there is.
#[derive(Debug, Clone)]
pub struct Adapter {
    pub name: String,
    /// Bytes of its own memory, 0 when the driver does not say.
    pub memory: u64,
    /// Whether tomes can be checked with it.
    pub ray_queries: bool,
}

impl Gpu {
    /// Fails without an adapter that has ray queries.
    pub fn new() -> Result<Self, String> {
        Self::made(false, None)
    }

    /// [`Self::new`] with the adapter at `n` of [`Self::adapters`].
    pub fn nth(n: usize) -> Result<Self, String> {
        Self::made(false, Some(n))
    }

    /// One that keeps [`Self::times`], for a while: it holds on to every timestamp.
    pub fn with_clock() -> Result<Self, String> {
        Self::made(true, None)
    }

    /// Why [`Self::new`] would fail for want of an adapter, without making it.
    pub fn there() -> Result<(), String> {
        Self::adapter(None).map(drop)
    }

    /// All there are, in the order [`Self::nth`] counts them.
    pub fn adapters() -> Vec<Adapter> {
        let adapters = pollster::block_on(Self::instance().enumerate_adapters(wgpu::Backends::VULKAN));
        adapters
            .iter()
            .map(|a| Adapter { name: a.get_info().name, memory: own_memory(a), ray_queries: a.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY) })
            .collect()
    }

    fn instance() -> wgpu::Instance {
        // the Vulkan loader can crash when instances are made at once
        static MAKING: Mutex<()> = Mutex::new(());
        let making = MAKING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        #[cfg(windows)]
        load_display_driver();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        drop(making);
        instance
    }

    /// The one at `n` of [`Self::adapters`], or else the fastest by the driver's account.
    fn adapter(n: Option<usize>) -> Result<wgpu::Adapter, String> {
        let instance = Self::instance();
        let adapter = match n {
            Some(n) => pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN)).into_iter().nth(n).ok_or_else(|| "no GPU adapter at that place".to_owned())?,
            None => pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            }))
            .map_err(|e| format!("no GPU adapter: {e}"))?,
        };
        if !adapter.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY) {
            return Err(format!("{} has no ray queries", adapter.get_info().name));
        }
        Ok(adapter)
    }

    fn made(clock: bool, n: Option<usize>) -> Result<Self, String> {
        let adapter = Self::adapter(n)?;
        let al = adapter.limits();
        let limits = wgpu::Limits {
            max_buffer_size: al.max_buffer_size,
            max_storage_buffer_binding_size: al.max_storage_buffer_binding_size,
            max_storage_buffers_per_shader_stage: al.max_storage_buffers_per_shader_stage,
            max_compute_workgroup_storage_size: al.max_compute_workgroup_storage_size,
            ..wgpu::Limits::default()
        }
        .using_acceleration_structure_values(al);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: wgpu::Features::EXPERIMENTAL_RAY_QUERY | if clock { clock::FEATURES } else { wgpu::Features::empty() },
            required_limits: limits,
            // SAFETY: ray queries are only used through wgpu's validated API
            experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;
        let lost = Arc::new(OnceLock::new());
        let heard = lost.clone();
        device.set_device_lost_callback(move |_, why| {
            let _ = heard.set(why);
        });
        let window = device.limits().max_storage_buffer_binding_size as usize;
        let ((own, voxels), (listing, naming)) = rayon::join(
            || rayon::join(|| pipelines(&device, sources()), || voxels::Passes::new(&device)),
            || rayon::join(|| listing::Passes::new(&device), || naming::Passes::new(&device)),
        );
        let [cast, fall, look, aim, views, pick, count, walk, check, tally, mark, met, reach, behind, sweep, clear, farthest, beside, sealed, about, pair, gather, choose, short, ends, past, loose] = own;
        let parts = Parts {
            cast,
            fall,
            look,
            aim,
            views,
            pick,
            count,
            walk,
            check,
            tally,
            mark,
            listing,
            naming,
            voxels,
            work: Default::default(),
            clock: clock.then(Default::default),
            met,
            reach,
            behind,
            sweep,
            farthest,
            beside,
            sealed,
            about,
            pair,
            gather,
            choose,
            short,
            ends,
            past,
            loose,
            clear,
            device,
            queue,
            lost,
        };
        Ok(Self { parts: Arc::new(parts), share: Share::default(), window })
    }

    /// The same for a tome begun now, until dropped, that can be begun again: short of memory, it may unwind with
    /// [`crate::at_once::GaveWay`]. Without this, what is built waits longer and panics.
    pub fn tome(&self) -> Self {
        Self { parts: self.parts.clone(), share: self.share.tome(), window: self.window }
    }

    fn name_of(&self, pipeline: &wgpu::ComputePipeline) -> &'static str {
        let own = [(&self.cast, "cast"), (&self.fall, "fall"), (&self.look, "look"), (&self.aim, "aim"), (&self.views, "views"), (&self.pick, "pick"), (&self.count, "count"), (&self.walk, "walk"), (&self.check, "check"), (&self.tally, "tally"), (&self.mark, "mark"), (&self.met, "met"), (&self.reach, "reach"), (&self.behind, "behind"), (&self.sweep, "sweep"), (&self.clear, "clear"), (&self.farthest, "farthest"), (&self.beside, "beside"), (&self.sealed, "sealed"), (&self.about, "about"), (&self.pair, "pair"), (&self.gather, "gather"), (&self.choose, "choose"), (&self.short, "short"), (&self.ends, "ends"), (&self.past, "past")];
        let parts = self.listing.names().into_iter().chain(self.naming.names()).chain(self.voxels.names());
        own.into_iter().chain(parts).find(|(p, _)| *p == pipeline).map_or("?", |(_, n)| n)
    }

    /// Bytes of its own memory free for this process, None when the driver does not say.
    pub fn free_memory(&self) -> Option<u64> {
        use ash::vk;
        // SAFETY: nothing of the device is destroyed or changed
        let device = unsafe { self.device.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let instance = device.shared_instance();
        if instance.instance_api_version() < vk::API_VERSION_1_1 || !device.enabled_device_extensions().contains(&ash::ext::memory_budget::NAME) {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut all = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        // SAFETY: the instance made the physical device, and both the version and the extension are there
        unsafe { instance.raw_instance().get_physical_device_memory_properties2(device.raw_physical_device(), &mut all) };
        let heaps = all.memory_properties;
        // the largest, as some devices have a small one besides that the processor writes to
        let own = (0..heaps.memory_heap_count as usize).filter(|&i| heaps.memory_heaps[i].flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL)).max_by_key(|&i| heaps.memory_heaps[i].size)?;
        Some(budget.heap_budget[own].saturating_sub(budget.heap_usage[own]))
    }

    /// A binding may not be empty, so nothing is a zero word.
    fn storage(&self, contents: &[u8]) -> wgpu::Buffer {
        self.storage_as(contents, wgpu::BufferUsages::STORAGE)
    }

    fn storage_as(&self, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let contents = if contents.is_empty() { &[0; 16][..] } else { contents };
        let make = || {
            let size = (contents.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
            let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: true });
            // `create_buffer_init` panics here when out of memory, before `fit` can wait for some
            if let Ok(mut to) = b.get_mapped_range_mut(..) {
                to.slice(..contents.len()).copy_from_slice(contents);
                drop(to);
                b.unmap();
            }
            b
        };
        self.fit(0, make)
    }

    fn buffer(&self, bytes: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.fit(0, || self.alloc(bytes, usage))
    }

    /// For [`Self::fit`]'s `make`, which may not call it again.
    fn alloc(&self, bytes: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes.max(16) as u64, usage, mapped_at_creation: false })
    }

    /// What `make` allocates, once there is room for it and [`SPARE`] beside it, waiting for scenes and sights to go
    /// until there is.
    fn room<T>(&self, make: impl Fn() -> T) -> (T, Hold) {
        // allocating that much to see that it fits takes longer than most of what is made
        let ample = self.free_memory().is_some_and(|f| f >= 8 * SPARE as u64);
        (self.fit(if ample { 0 } else { SPARE }, make), self.share.hold())
    }

    /// Whether it has stopped working for this process, as after a driver reset.
    pub fn is_lost(&self) -> bool {
        self.lost.get().is_some()
    }

    /// Panics if the device is lost: what is made on it then is invalid, without an error.
    fn check_lost(&self) {
        if let Some(why) = self.lost.get() {
            std::panic::panic_any(DeviceLost(format!("the GPU stopped working for this program: {why}")));
        }
    }

    /// What `make` allocates, once there is room for it and `spare` bytes beside it, waiting for memory to be freed until there is.
    fn fit<T>(&self, spare: usize, make: impl Fn() -> T) -> T {
        let attempt = || {
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let made = make();
            let spare = (spare > 0).then(|| self.alloc(spare, wgpu::BufferUsages::STORAGE));
            let full = pollster::block_on(scope.pop()).is_some();
            // destroying it would take a lock that every wait for the GPU holds
            drop(spare);
            self.check_lost();
            (!full).then_some(made)
        };
        self.share.wait(attempt, || {
            self.device.poll(wgpu::PollType::Poll).expect("GPU device lost");
        })
    }

    /// Runs `pipeline` with `buffers` bound in order from 0.
    fn dispatch(&self, pipeline: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer], groups: [usize; 2]) -> Option<wgpu::SubmissionIndex> {
        let entries: Vec<_> = buffers
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
            .collect();
        let layout = pipeline.get_bind_group_layout(0);
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut p = enc.begin_compute_pass(&Default::default());
            p.set_pipeline(pipeline);
            p.set_bind_group(0, &bind, &[]);
            self.timed(&mut p, pipeline, |p| p.dispatch_workgroups(groups[0] as u32, groups[1] as u32, 1));
        }
        self.queue.submit([enc.finish()])
    }

    /// The first `n` values of `buffer`, once everything submitted is done.
    fn read<T: bytemuck::Pod>(&self, buffer: &wgpu::Buffer, n: usize) -> Vec<T> {
        if n == 0 {
            return Vec::new();
        }
        let bytes = (n * size_of::<T>()) as u64;
        let read = self.buffer(bytes as usize, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(buffer, 0, &read, 0, bytes);
        let done = self.queue.submit([enc.finish()]);
        read.slice(..bytes).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        self.device.poll(wgpu::PollType::Wait { submission_index: done, timeout: None }).expect("GPU device lost");
        bytemuck::cast_slice(&read.slice(..bytes).get_mapped_range().expect("mapped")).to_vec()
    }

    /// Every eye's rays of `looked`, in order.
    pub fn read_seen(&self, looked: &Looked) -> Vec<Seen> {
        self.read_seen_rows(looked, looked.eyes)
    }

    /// The rays of the first `rows` eyes of `looked`, in order.
    pub fn read_seen_rows(&self, looked: &Looked, rows: usize) -> Vec<Seen> {
        let rows = rows.min(looked.eyes);
        let parts = looked.seen.iter().zip((0..rows).step_by(looked.span));
        parts.flat_map(|(seen, first)| self.read(seen, looked.span.min(rows - first) * looked.per)).collect()
    }

    /// Per eye of `looked`, in order, a bit for each of `targets`, low bit of a word first, [`Self::words`] a row: set
    /// when a ray of the eye meets the target from the front.
    pub fn read_met(&self, looked: &Looked, targets: usize) -> Vec<u32> {
        let words = Self::words(targets);
        let met = self.buffer(4 * words * looked.eyes, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        for (i, seen) in looked.seen.iter().enumerate() {
            let eyes = looked.span.min(looked.eyes - i * looked.span);
            let params = self.storage(bytemuck::cast_slice(&[looked.per as u32, eyes as u32, (i * looked.span) as u32, words as u32]));
            self.dispatch(&self.met, &[seen, &met, &params], [eyes.div_ceil(GROUP as usize), 1]);
        }
        self.read(&met, words * looked.eyes)
    }

    /// Words of a row of [`Self::read_met`].
    pub fn words(targets: usize) -> usize {
        targets.div_ceil(32).max(1)
    }

    /// What every pass over `sight` binds first, as the shaders' GRAPH has it, but for `seen` and the params.
    fn graph(&self, walls: &Walls) -> [wgpu::Buffer; 3] {
        [
            self.storage(bytemuck::cast_slice(walls.boxes)),
            self.storage(bytemuck::cast_slice(walls.sides)),
            self.storage(bytemuck::cast_slice(walls.doors)),
        ]
    }

    /// Runs `pipeline` with [`Self::graph`]'s buffers, one of those of what `sight` saw and `params` bound first, then
    /// `rest`.
    #[allow(clippy::too_many_arguments)] // the buffers of one dispatch
    fn dispatch_graph(&self, pipeline: &wgpu::ComputePipeline, sight: &Sight, part: usize, graph: &[wgpu::Buffer; 3], params: &[u32], rest: &[&wgpu::Buffer], groups: [usize; 2]) {
        let k = &sight.kept.0;
        let params = self.storage(bytemuck::cast_slice(&[params, &[(sight.seen.per - sight.dirs.len()) as u32, (part * sight.seen.span) as u32]].concat()));
        let g = [&k[0], &k[1], &sight.seen.seen[part], &k[2], &graph[0], &graph[1], &graph[2], &params, &k[3]];
        self.dispatch(pipeline, &[&g[..], rest].concat(), groups);
    }

    /// Per buffer of what `sight` saw, which of `n` things in the order of their kept eye it is for, `eye` naming that.
    fn split(sight: &Sight, n: usize, eye: impl Fn(usize) -> usize) -> Vec<std::ops::Range<usize>> {
        let before = |row: usize| {
            let (mut lo, mut hi) = (0, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if (sight.rows[eye(mid)] as usize) < row { lo = mid + 1 } else { hi = mid }
            }
            lo
        };
        (0..sight.seen.seen.len()).map(|i| before(i * sight.seen.span)..before((i + 1) * sight.seen.span)).collect()
    }

    /// Each ray of `sight` from its eye's start cell (None: not walked) through `walls` up to what it sees: per door
    /// slot (two per portal, down then up) the rays aimed at it, those through it and the bounds of where they cross.
    /// A ray that ends within `skim` after a door is not through it: the cell before lists what it meets.
    pub(crate) fn walk(&self, walls: &Walls, sight: &Sight, starts: &[Option<u32>], slots: usize, skim: f32) -> Vec<(u32, u32, [f32; 2], [f32; 2])> {
        let per = sight.seen.per;
        let (lo, hi) = (ordered(f32::INFINITY), ordered(f32::NEG_INFINITY));
        let init = vec![[0, 0, lo, lo, hi, hi]; slots];
        let uses = self.storage_as(bytemuck::cast_slice(&init), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let starts: Vec<u32> = starts.iter().map(|s| s.unwrap_or(u32::MAX)).collect();
        let starts = self.storage(bytemuck::cast_slice(&starts));
        let batch = (MOST / per.max(1)).clamp(1, MAX_GROUPS);
        let graph = self.graph(walls);
        for (part, eyes) in Self::split(sight, sight.eyes.len(), |e| e).into_iter().enumerate() {
            for first in eyes.clone().step_by(batch) {
                let n = batch.min(eyes.end - first);
                let params = [first as u32, n as u32, skim.to_bits()];
                self.dispatch_graph(&self.walk, sight, part, &graph, &params, &[&starts, &uses], [per.div_ceil(GROUP as usize), n]);
            }
        }
        let raw: Vec<[u32; 6]> = self.read(&uses, slots);
        raw.into_iter()
            .map(|u| (u[0], u[1], [unordered(u[2]), unordered(u[3])], [unordered(u[4]), unordered(u[5])]))
            .collect()
    }

    /// For each of `checks` (eye, in order, start cell, and the range of `filters` holding the targets it asks after, or NONE
    /// for all its eye sees), the rays of `sight` that need the fewest faces opened to reach each target, following
    /// them through `walls` and `follow`: how many targets each sees, the pairs not reached as (check, target,
    /// faces * 2 + whether it ends in a cell not listing it, then direction * 2 + whether see-through, in 11 bits,
    /// that direction packed), sorted, and what those rays open.
    pub(crate) fn check(
        &self,
        walls: &Walls,
        follow: &Follow,
        sight: &Sight,
        checks: &[[u32; 4]],
        filters: &[u32],
    ) -> (Vec<u32>, Vec<[u32; 4]>, Opened) {
        assert!(sight.seen.per <= 1024, "a ray's index has 10 bits");
        assert!(follow.grid[6].to_bits() == u32::MAX || 3 * sight.seen.per < 2048, "an eye's table holds what its rays see");
        let rw = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let graph = self.graph(walls);
        let own = [
            self.storage(bytemuck::cast_slice(checks)),
            self.storage(bytemuck::cast_slice(follow.lists)),
            self.storage(bytemuck::cast_slice(follow.cells)),
            self.storage(bytemuck::cast_slice(follow.tree)),
            self.storage(bytemuck::cast_slice(&follow.grid)),
        ];
        let filters = self.storage(bytemuck::cast_slice(filters));
        let ns = self.buffer(4 * checks.len(), rw);
        let mut room = (4 * checks.len()).max(1 << 16);
        loop {
            let lost = self.buffer(16 * room, rw);
            let lost_n = self.storage_as(&[0; 4], rw);
            for (part, checks) in Self::split(sight, checks.len(), |c| checks[c][0] as usize).into_iter().enumerate() {
                for first in checks.clone().step_by(MAX_GROUPS) {
                    let n = MAX_GROUPS.min(checks.end - first);
                    let [x, y, z] = follow.dims;
                    let p = [first as u32, n as u32, 2 * follow.words as u32, x, y, z, room as u32];
                    let rest = [&own[0], &own[1], &own[2], &own[3], &own[4], &filters, &ns, &lost, &lost_n];
                    self.dispatch_graph(&self.check, sight, part, &graph, &p, &rest, [n, 1]);
                }
            }
            let found = self.read::<u32>(&lost_n, 1)[0] as usize;
            if found <= room {
                let opened = self.open(&graph, &own, follow, sight, &lost, found);
                let mut lost: Vec<[u32; 4]> = self.read(&lost, found);
                lost.par_sort_unstable();
                return (self.read(&ns, checks.len()), lost, opened);
            }
            room = found;
        }
    }

    /// What the rays of the first `pairs` of `lost` open, given what [`Self::check`] bound.
    fn open(&self, graph: &[wgpu::Buffer; 3], own: &[wgpu::Buffer; 5], follow: &Follow, sight: &Sight, lost: &wgpu::Buffer, pairs: usize) -> Opened {
        if pairs == 0 {
            return Opened::default();
        }
        let rw = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let [x, y, z] = follow.dims;
        let faces = 3 * x as usize * y as usize * z as usize;
        assert!(faces <= u32::MAX as usize, "a face's index has 32 bits");
        let words = faces.div_ceil(32);
        assert!(follow.need < 256, "pairs are counted in 8 bits");
        let need = if follow.need > 1 { follow.need } else { 0 };
        let needed = self.buffer(if need > 0 { faces.next_multiple_of(4) } else { 0 }, wgpu::BufferUsages::STORAGE);
        let per = MAX_GROUPS * 64;
        let run = |pipeline: &wgpu::ComputePipeline, rest: &[&wgpu::Buffer], room: [usize; 3]| {
            for first in (0..pairs).step_by(per) {
                let n = per.min(pairs - first);
                let p = [first, n, 2 * follow.words, x as usize, y as usize, z as usize, need as usize, room[0], room[1], room[2]];
                let bound = [&[&own[0], &own[1], &own[2], &own[3], &own[4], lost][..], rest].concat();
                for part in 0..sight.seen.seen.len() {
                    self.dispatch_graph(pipeline, sight, part, graph, &p.map(|v| v as u32), &bound, [n.div_ceil(64), 1]);
                }
            }
        };
        if need > 0 {
            run(&self.tally, &[&needed], [0; 3]);
        }
        let solid = self.storage(bytemuck::cast_slice(follow.solid));
        // a pair lists its target once at most
        let mut room = [pairs; 3];
        loop {
            let opened = self.buffer(4 * words, wgpu::BufferUsages::STORAGE);
            let written = self.storage_as(&[0; 12], rw);
            let (faces, crossed, listings) = (self.buffer(4 * room[0], rw), self.buffer(24 * room[1], rw), self.buffer(8 * room[2], rw));
            run(&self.mark, &[&needed, &solid, &opened, &written, &faces, &crossed, &listings], room);
            let w: Vec<u32> = self.read(&written, 3);
            if (0..3).all(|i| w[i] as usize <= room[i]) {
                return Opened {
                    faces: self.read(&faces, w[0] as usize),
                    crossed: self.read(&crossed, w[1] as usize),
                    listings: self.read(&listings, w[2] as usize),
                };
            }
            room = std::array::from_fn(|i| room[i].max(w[i] as usize));
        }
    }

    /// `g`, ready to cast rays against.
    pub fn scene(&self, g: &Geometry) -> Scene<'_> {
        self.scene_with(g.surfaces().map(|s| (&s.tris[..], Sides::Front)), g.surfaces().map(|s| &s.target[..]))
    }

    /// The opaque triangles of `g`, those of one side turned, as lines from what is looked at to an eye meet what faces the eye.
    pub(crate) fn scene_to_eyes(&self, g: &Geometry) -> Scene<'_> {
        self.scene_with([(&g.opaque.tris, Sides::Back), (&g.sheets.tris, Sides::Front), (&[], Sides::Front)], [&[]; 3])
    }

    /// `tris`, which are no target's, ready to cast rays against.
    pub(crate) fn scene_of(&self, tris: &[Tri], sides: Sides) -> Scene<'_> {
        self.scene_with([(tris, sides), (&[], Sides::Front), (&[], Sides::Front)], [&[]; 3])
    }

    /// Triangles past the end of their `targets` have none.
    fn scene_with(&self, surfaces: [(&[Tri], Sides); 3], targets: [&[u32]; 3]) -> Scene<'_> {
        let far_off: [Tri; 1] = [[[1e9, 1e9, 1e9], [1e9 + 1e3, 1e9, 1e9], [1e9, 1e9 + 1e3, 1e9]]];
        let counts = surfaces.map(|(tris, sides)| tris.len() * if sides == Sides::Both { 2 } else { 1 });
        let starts = starts(counts);
        let ((tlas, built), hold) = self.room(|| {
            let mut tlas = self.device.create_tlas(&wgpu::CreateTlasDescriptor {
                label: None,
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                max_instances: 3,
            });
            let mut built = Vec::new();
            for (i, n) in counts.into_iter().enumerate() {
                let n = n.max(far_off.len());
                let vertices = self.alloc(n * size_of::<Tri>(), wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::COPY_DST);
                let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                    vertex_format: wgpu::VertexFormat::Float32x3,
                    vertex_count: 3 * n as u32,
                    index_format: None,
                    index_count: None,
                    flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
                };
                let blas = self.device.create_blas(
                    &wgpu::CreateBlasDescriptor {
                        label: None,
                        flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                        update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                    },
                    wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] },
                );
                let place = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
                tlas[i] = Some(wgpu::TlasInstance::new(&blas, place, starts[i].0 >> 8, 1 << i, 0, wgpu::AccelerationStructureInstanceFlags::empty()));
                built.push((blas, vertices, size));
            }
            (tlas, built)
        });
        let back = |t: &Tri| [t[0], t[2], t[1]];
        for ((_, vertices, _), (tris, sides)) in built.iter().zip(surfaces) {
            let (tris, sides) = if tris.is_empty() { (&far_off[..], Sides::Front) } else { (tris, sides) };
            let (mut turned, mut at) = (Vec::new(), 0);
            for some in tris.chunks(1 << 19) {
                let some = match sides {
                    Sides::Front => some,
                    Sides::Back => {
                        some.par_iter().map(back).collect_into_vec(&mut turned);
                        &turned
                    }
                    Sides::Both => {
                        turned.resize(2 * some.len(), far_off[0]);
                        turned.par_chunks_mut(2).zip(some).for_each(|(to, t)| to.copy_from_slice(&[*t, back(t)]));
                        &turned
                    }
                };
                self.queue.write_buffer(vertices, at, bytemuck::cast_slice(some));
                at += size_of_val(some) as u64;
            }
        }
        let entries: Vec<_> = built
            .iter()
            .map(|(blas, vertices, size)| wgpu::BlasBuildEntry {
                blas,
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                    size,
                    vertex_buffer: vertices,
                    first_vertex: 0,
                    vertex_stride: 12,
                    index_buffer: None,
                    first_index: None,
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }]),
            })
            .collect();
        // what building takes besides is allocated as it is recorded
        let build = self.fit(
            0,
            || {
                let mut enc = self.device.create_command_encoder(&Default::default());
                self.timed_as(&mut enc, "build", |enc| enc.build_acceleration_structures(entries.iter(), std::iter::once(&tlas)));
                enc.finish()
            },
        );
        self.queue.submit([build]);
        // a binding may not be empty
        let mut all = vec![crate::sight::NONE; starts[2].0 as usize + counts[2] + 1];
        for (some, (at, _)) in targets.into_iter().zip(starts) {
            all[at as usize..][..some.len()].copy_from_slice(some);
        }
        let targets = self.storage(bytemuck::cast_slice(&all));
        Scene { gpu: self, tlas, targets, starts, _hold: hold }
    }
}

/// Where each surface's triangles start, on the GPU and in their order one after another. An instance has 24 bits for
/// the first, so it is a multiple of 256 and kept without its low byte.
fn starts(counts: [usize; 3]) -> [(u32, u32); 3] {
    let (mut gpu, mut own) = (0, 0);
    counts.map(|n| {
        let at = (gpu, own);
        gpu = (gpu + n as u32).next_multiple_of(256);
        own += n as u32;
        at
    })
}

/// Which way round a scene has triangles: a cast passes their backs. Those of both sides are in twice, one after the other.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Sides {
    Front,
    Back,
    Both,
}

pub struct Scene<'a> {
    gpu: &'a Gpu,
    tlas: wgpu::Tlas,
    /// Target of each triangle, instance after instance.
    targets: wgpu::Buffer,
    starts: [(u32, u32); 3],
    _hold: Hold,
}

/// Most targets of an eye that others are told of.
const VIEWS_MOST: usize = 128;

/// Rays per workgroup, as in the shaders.
const GROUP: u32 = 64;

/// Results per dispatch.
const MOST: usize = 1 << 21;

impl<'a> Scene<'a> {
    pub fn gpu(&self) -> &'a Gpu {
        self.gpu
    }

    /// `eyes`, `rows` and `dirs` on the GPU, for a [`Sight`] of them, with room for `own` rays more of each eye.
    pub fn keep(&self, eyes: &[crate::sight::Eye], rows: &[u32], dirs: &[[f32; 4]], own: usize) -> Kept {
        let g = self.gpu;
        Kept([g.storage(bytemuck::cast_slice(eyes)), g.storage(bytemuck::cast_slice(rows)), g.storage(bytemuck::cast_slice(dirs)), g.buffer(4 * own * eyes.len(), wgpu::BufferUsages::STORAGE)])
    }

    pub fn cast(&self, rays: &[Ray]) -> Vec<Hit> {
        let batches = rays.chunks(MOST).map(|r| {
            let input = self.gpu.storage(bytemuck::cast_slice(r));
            (vec![input], r.len(), [(r.len() as u32).div_ceil(GROUP), 1])
        });
        self.owned(self.run(&self.gpu.cast, batches, &[]))
    }

    /// What each of `rays`, straight down, meets, then from [`crate::sight::UNDER`] below that and so on, [`crate::sight::LAYERS`] for each: none
    /// once it meets nothing or has no more than [`crate::sight::LEAST_BELOW`] to go.
    pub fn fall(&self, rays: &[Ray]) -> Vec<Hit> {
        let batches = rays.chunks(MOST / crate::sight::LAYERS).map(|r| {
            let input = self.gpu.storage(bytemuck::cast_slice(r));
            (vec![input], r.len() * crate::sight::LAYERS, [(r.len() as u32).div_ceil(GROUP), 1])
        });
        self.owned(self.run(&self.gpu.fall, batches, &[]))
    }

    /// With triangles by their place in the surfaces given.
    fn owned(&self, mut hits: Vec<Hit>) -> Vec<Hit> {
        for h in hits.iter_mut().filter(|h| h.tri != u32::MAX) {
            let (gpu, own) = self.starts.iter().rev().find(|s| s.0 <= h.tri).unwrap();
            h.tri = h.tri - gpu + own;
        }
        hits
    }

    /// Per part of `parts`, given as the two words its lines are seeded with, its voxels, its first run of `runs` and how many it has, how many
    /// of `lines` lines from its voxels meet nothing of `drawn`, or something of this scene well before that, but only up to where it is known
    /// whether `need` do, or all of them for a `need` of more than there are. A run is the part's voxels before it, its first along x and its row.
    pub fn sealed(&self, drawn: &Scene, parts: &[[u32; 5]], runs: &[[u32; 3]], grid: &crate::voxel::Grid, far: f32, need: u32, lines: u32) -> Vec<u32> {
        let g = self.gpu;
        let [x, y, z] = grid.origin.map(f32::to_bits);
        let params = [x, y, z, grid.size.to_bits(), grid.dims[1] as u32, far.to_bits(), need, lines];
        let shared = [g.storage(bytemuck::cast_slice(runs)), g.storage(bytemuck::cast_slice(&params))];
        let batches = parts.chunks(MOST / lines as usize).map(|p| (vec![g.storage(bytemuck::cast_slice(p))], p.len(), [(p.len() as u32).div_ceil(GROUP), 1]));
        self.run_with(&g.sealed, Some(drawn), batches, &shared)
    }

    /// Per way, given as where it starts and how far it goes, its direction and two ways across it, a bit for each of 64 lines beside it that
    /// meets nothing: line `n` is `offs[n % 8]` and `offs[n / 8]` off across it.
    pub fn beside(&self, ways: &[[[f32; 4]; 4]], offs: [f32; 8]) -> Vec<u64> {
        let g = self.gpu;
        let batches = ways.chunks(MOST / 64).map(|w| (vec![g.storage(bytemuck::cast_slice(w))], w.len(), [(w.len() as u32).div_ceil(GROUP), 1]));
        let masks: Vec<[u32; 2]> = self.run(&g.beside, batches, &[g.storage(bytemuck::cast_slice(&offs))]);
        masks.into_iter().map(|[lo, hi]| u64::from(lo) | u64::from(hi) << 32).collect()
    }

    /// Per run, given as the bits of where it starts and its axis | length << 2, a bit for each of `lines` along it that [`Self::cast`]
    /// has meet nothing. Line `n` is `offs[n % 8]` and `offs[n / 8]` off on the next two axes, and as long as `fars` has for the run's length.
    pub fn clear(&self, runs: &[[u32; 4]], lines: &[u32], offs: [f32; 8], fars: [f32; 8]) -> Vec<u64> {
        let g = self.gpu;
        let shared = [g.storage(bytemuck::cast_slice(lines)), g.storage(bytemuck::cast_slice(&[offs, fars]))];
        let batches = runs.chunks(MOST / lines.len()).map(|r| (vec![g.storage(bytemuck::cast_slice(r))], r.len(), [(r.len() as u32).div_ceil(GROUP), 1]));
        let masks: Vec<[u32; 2]> = self.run(&g.clear, batches, &shared);
        masks.into_iter().map(|[lo, hi]| u64::from(lo) | u64::from(hi) << 32).collect()
    }

    /// Per target and eye a bit, low bit of a word first, [`Gpu::words`] of the eyes a target: set when a line to the eye from one of
    /// the target's spots, on the side the spot faces, meets nothing. Only for the farthest eye from the target's of `boxes` it is sure
    /// to be, among those as far as its of `least`: nearer ones may or may not have theirs, and so may any a rounding error short of
    /// `least`. Target `i` has the spots from `starts[i]` up to `starts[i + 1]`.
    pub fn reach(&self, spots: &[crate::sight::Spotted], starts: &[u32], boxes: &[crate::cells::WBox], least: &[f32], eyes: &[[f32; 3]]) -> Vec<u32> {
        let g = self.gpu;
        let (targets, words) = (starts.len().saturating_sub(1), Gpu::words(eyes.len()));
        assert_eq!([boxes.len(), least.len()], [targets; 2]);
        if targets == 0 || eyes.is_empty() {
            return vec![0; targets * words];
        }
        let seen = g.buffer(4 * targets * words, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let eyes4: Vec<[f32; 4]> = eyes.iter().map(|e| [e[0], e[1], e[2], 0.0]).collect();
        let shared = [g.storage(bytemuck::cast_slice(spots)), g.storage(bytemuck::cast_slice(&eyes4)), g.storage(bytemuck::cast_slice(starts))];
        let mut extents = extents(boxes);
        extents.iter_mut().zip(least).for_each(|(e, l)| e[3] = *l);
        let (extents, far) = (g.storage(bytemuck::cast_slice(&extents)), g.buffer(4 * targets, wgpu::BufferUsages::STORAGE));
        let layout = g.reach.get_bind_group_layout(0);
        let mut first = 0;
        while first < targets {
            // lines enough for a moment's work, and no more rows than a dispatch may have
            let mut n = 1;
            while first + n < targets && n < MAX_GROUPS && (starts[first + n + 1] - starts[first]) as usize * eyes.len() <= MOST << 4 {
                n += 1;
            }
            let params = g.storage(bytemuck::cast_slice(&[first as u32, n as u32, eyes.len() as u32, words as u32]));
            let entries: Vec<_> = std::iter::once(self.tlas.as_binding())
                .chain([&shared[0], &seen, &shared[1], &shared[2], &params, &extents, &far].map(|b| b.as_entire_binding()))
                .enumerate()
                .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                .collect();
            let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
            let mut enc = g.device.create_command_encoder(&Default::default());
            {
                let mut p = enc.begin_compute_pass(&Default::default());
                p.set_pipeline(&g.reach);
                p.set_bind_group(0, &bind, &[]);
                g.timed(&mut p, &g.reach, |p| p.dispatch_workgroups(n as u32, (eyes.len() as u32).div_ceil(GROUP), 1));
            }
            g.queue.submit([enc.finish()]);
            first += n;
        }
        g.read(&seen, targets * words)
    }

    /// Per point of `batches`, each its place as bits and the number of its voxel, with how many of its lines counted before, how many do up to the
    /// end of `lines`: those `far` long that meet a surface of `backs` before any of the scene, or, `open`, nothing of the
    /// scene. A point stops once it is told whether more than `most` of all [`LINES_BEHIND`] would. A batch is made while the GPU is at
    /// those before it.
    pub fn behind(&self, backs: &Scene, batches: impl Iterator<Item = (Vec<[u32; 4]>, Vec<u32>)>, lines: std::ops::Range<usize>, most: f32, far: f32, open: bool) -> Vec<u32> {
        let g = self.gpu;
        let params = g.storage(bytemuck::cast_slice(&[lines.start as u32, lines.end as u32, most.to_bits(), u32::from(open), far.to_bits()]));
        let batches = batches.map(|(points, before)| (vec![g.storage(bytemuck::cast_slice(&points)), g.storage(bytemuck::cast_slice(&before)), params.clone()], points.len(), [(points.len() as u32).div_ceil(GROUP), 1]));
        self.run_with(&g.behind, Some(backs), batches, &[])
    }

    /// Of the lines of each of `spots`, each its [`direction`], those that meet a target, or a see-through one before it, are followed
    /// through `ways`, evenly among each spot's at a target. Those short of a cell with it, in no order, with their [`Short::ends`] in `voxels`;
    /// and per box of `boxes`, of every target or none, how far from it the farthest spot is that any of its lines meet the target from, 0
    /// without one.
    pub(crate) fn about(&self, spots: &[Spot], ways: &Ways, l: &Lines, boxes: &[crate::cells::WBox], voxels: Option<&Voxels>) -> (Vec<Short>, Vec<f32>) {
        // spots at a time at most
        const PART: usize = 1024;
        // the shader's binding is there without them too
        let veils = l.veils.unwrap_or(self);
        assert!(l.per <= 1 << 12 && l.per * spots.len() <= u32::MAX as usize, "a line's number has 12 bits, and 32 among all");
        let g = self.gpu;
        // bytes a spot takes: what its lines meet, its counts, its pairs and their lines, and those chosen
        let met_row = 8 * l.room() * l.per;
        let counts_row = 4 * l.targets;
        let lines = l.room() * l.per;
        let (pairs_row, lines_row) = (12 * lines.min(l.targets), 4 * lines);
        let most = lines.min(FOLLOWED * l.targets);
        let chosen_row = 12 * most;
        let row = met_row + counts_row + pairs_row + lines_row + chosen_row;
        // others need room as well
        let room = g.free_memory().map_or(1 << 30, |f| f as usize / 4);
        let part = PART.min(spots.len()).min(room / row).min(g.window / met_row.max(counts_row)).max(1);
        type U = wgpu::BufferUsages;
        let [met, counts, pairs, lines, chosen, total] = [met_row * part, counts_row * part, pairs_row * part, lines_row * part, chosen_row * part, 4 * (1 + boxes.len())].map(|n| g.buffer(n, U::STORAGE | U::COPY_SRC | U::COPY_DST));
        let [found, args] = [20, 16].map(|n| g.buffer(n, U::STORAGE | U::INDIRECT | U::COPY_DST));
        // a binding holds one at least
        let faces = if ways.faces.is_empty() { &[bytemuck::Zeroable::zeroed()][..] } else { &ways.faces };
        let [cells, faces, lists] = [bytemuck::cast_slice(&ways.cells), bytemuck::cast_slice(faces), bytemuck::cast_slice(&ways.targets)].map(|b| g.storage(b));
        let mut extents = extents(boxes);
        extents.resize(boxes.len().max(1), [0.0; 8]);
        let extents = g.storage(bytemuck::cast_slice(&extents));
        let bind = |pipeline: &wgpu::ComputePipeline, scenes: &[&wgpu::Tlas], buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = scenes
                .iter()
                .map(|t| t.as_binding())
                .chain(buffers.iter().map(|b| b.as_entire_binding()))
                .enumerate()
                .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                .collect();
            g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries })
        };
        // room for more than are mostly short, or once for all that turned out to be
        let mut most = 1 << 20;
        loop {
            let short = g.buffer(size_of::<Short>() * most, U::STORAGE | U::COPY_SRC);
            for (some, first) in spots.chunks(part).zip((0..).step_by(part)) {
                let from = g.storage(bytemuck::cast_slice(some));
                let p = g.storage(bytemuck::cast_slice(&[some.len() as u32, l.per as u32, l.targets as u32, l.fill, 0, l.far.to_bits(), ways.slack.to_bits(), (first * l.per) as u32, l.room() as u32]));
                let binds = [
                    bind(&g.about, &[&self.tlas, &veils.tlas], &[&from, &self.targets, &veils.targets, &p, &met, &counts]),
                    bind(&g.pair, &[], &[&p, &counts, &found, &pairs, &from, &cells, &lists, &extents, &total]),
                    bind(&g.gather, &[], &[&p, &counts, &met, &lines]),
                    bind(&g.choose, &[], &[&p, &pairs, &found, &lines, &met, &args, &chosen]),
                    bind(&g.short, &[], &[&p, &args, &chosen, &from, &cells, &faces, &lists, &total, &short]),
                ];
                let mut enc = g.device.create_command_encoder(&Default::default());
                for b in [&counts, &found, &args].into_iter().chain((first == 0).then_some(&total)) {
                    enc.clear_buffer(b, 0, None);
                }
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    let mut run = |pipeline, bind: &wgpu::BindGroup, go: &dyn Fn(&mut wgpu::ComputePass)| {
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, bind, &[]);
                        g.timed(&mut pass, pipeline, |p| go(p));
                    };
                    let each = |n: usize| move |p: &mut wgpu::ComputePass| p.dispatch_workgroups((n as u32).div_ceil(GROUP), some.len() as u32, 1);
                    run(&g.about, &binds[0], &each(l.per));
                    run(&g.pair, &binds[1], &each(l.targets));
                    run(&g.gather, &binds[2], &each(l.per));
                    run(&g.choose, &binds[3], &|p| p.dispatch_workgroups_indirect(&found, 0));
                    run(&g.short, &binds[4], &|p| p.dispatch_workgroups_indirect(&args, 0));
                }
                g.queue.submit([enc.finish()]);
            }
            let told = g.read::<u32>(&total, 1 + boxes.len());
            let n = told[0] as usize;
            if n <= most {
                if let (Some(v), true) = (voxels, n > 0) {
                    let [x, y, z] = v.grid.dims.map(|d| d as u32);
                    let [ox, oy, oz] = v.grid.origin.map(f32::to_bits);
                    let grid = g.storage(bytemuck::cast_slice(&[ox, oy, oz, v.grid.size.to_bits(), x, y, z, n as u32]));
                    let p = g.storage(bytemuck::cast_slice(&[spots.len() as u32, l.per as u32, l.targets as u32, l.fill, 0, l.far.to_bits(), ways.slack.to_bits(), 0, l.room() as u32]));
                    let (spots, cell_of) = (g.storage(bytemuck::cast_slice(spots)), g.storage(bytemuck::cast_slice(v.cell_of)));
                    let groups = n.div_ceil(GROUP as usize);
                    g.dispatch(&g.ends, &[&p, &grid, &spots, &cells, &faces, &lists, &v.space.cubes, &v.space.labels, &cell_of, &short], [groups.min(MAX_GROUPS), groups.div_ceil(MAX_GROUPS)]);
                }
                return (g.read(&short, n), told[1..].iter().map(|d| f32::from_bits(*d).sqrt()).collect());
            }
            most = n;
        }
    }

    /// What [`LOOSE`] finds, in no order, of the lines from spots no further off a shape than `far` times its size: each a shape of `loose`, a cell, a
    /// spot or [`crate::sight::NONE`] and a point of [`crate::sight::Loose::at`]. `boxes` has the corners of each cell of `ways`.
    pub fn loose(&self, loose: &[crate::sight::Loose], spots: &[Spot], ways: &Ways, boxes: &[[[f32; 4]; 2]], far: f32) -> Vec<[u32; 4]> {
        // lines read along with their number, which mostly are all
        const FEW: usize = 1 << 12;
        type U = wgpu::BufferUsages;
        if loose.is_empty() || spots.is_empty() {
            return Vec::new();
        }
        let g = self.gpu;
        let mut shapes: Vec<u32> = Vec::with_capacity(12 * loose.len());
        let mut points: Vec<[f32; 4]> = Vec::with_capacity(2 * loose.len() * crate::sight::Loose::POINTS);
        for l in loose {
            let size = (0..3).map(|k| (l.aabb.max[k] - l.aabb.min[k]).powi(2)).sum::<f32>().sqrt();
            for (v, last) in [(l.aabb.min, l.radius.to_bits()), (l.aabb.max, size.to_bits()), (l.centre, l.two_sided.into())] {
                shapes.extend(v.map(f32::to_bits).into_iter().chain([last]));
            }
            points.extend(l.at.iter().flat_map(|(p, n)| [[p[0], p[1], p[2], 0.0], [n[0], n[1], n[2], 0.0]]));
        }
        // a binding holds one at least
        let faces = if ways.faces.is_empty() { &[bytemuck::Zeroable::zeroed()][..] } else { &ways.faces };
        let [cells, faces, shapes, points, from, boxes] =
            [bytemuck::cast_slice(&ways.cells), bytemuck::cast_slice(faces), bytemuck::cast_slice(&shapes), bytemuck::cast_slice(&points), bytemuck::cast_slice(spots), bytemuck::cast_slice(boxes)].map(|b| g.storage(b));
        let mut room = 1 << 16;
        loop {
            let found = g.buffer(16 * (1 + room), U::STORAGE | U::COPY_SRC);
            for first in (0..loose.len()).step_by(MAX_GROUPS) {
                let some = (loose.len() - first).min(MAX_GROUPS) as u32;
                let p = g.storage(bytemuck::cast_slice(&[spots.len() as u32, crate::sight::Loose::POINTS as u32, some, 0, 0, far.to_bits(), ways.slack.to_bits(), first as u32, room as u32]));
                let entries: Vec<_> = std::iter::once(self.tlas.as_binding())
                    .chain([&p, &shapes, &points, &from, &cells, &faces, &boxes, &found].map(|b| b.as_entire_binding()))
                    .enumerate()
                    .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                    .collect();
                let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &g.loose.get_bind_group_layout(0), entries: &entries });
                let mut enc = g.device.create_command_encoder(&Default::default());
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&g.loose);
                    pass.set_bind_group(0, &bind, &[]);
                    g.timed(&mut pass, &g.loose, |p| p.dispatch_workgroups((spots.len() as u32).div_ceil(GROUP), some, 1));
                }
                g.queue.submit([enc.finish()]);
            }
            let mut told = g.read::<[u32; 4]>(&found, 1 + FEW);
            let n = told[0][0] as usize;
            if n > room {
                room = n;
                continue;
            }
            if n > FEW {
                told = g.read(&found, 1 + n);
            }
            told.truncate(1 + n);
            told.remove(0);
            return told;
        }
    }

    /// Per row of `rows` the targets, as bits, that lines from its `places` meet as those of [`Self::about`] do, by [`PAST`].
    pub fn past(&self, places: &[Place], rows: usize, ways: &Ways, l: &Lines) -> Vec<u32> {
        // places at a time
        const PART: usize = 1024;
        let veils = l.veils.unwrap_or(self);
        let g = self.gpu;
        let words = rows * l.targets.div_ceil(32);
        let past = g.buffer(4 * words, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        // a binding holds one at least
        let faces = if ways.faces.is_empty() { &[bytemuck::Zeroable::zeroed()][..] } else { &ways.faces };
        let [cells, faces, lists] = [bytemuck::cast_slice(&ways.cells), bytemuck::cast_slice(faces), bytemuck::cast_slice(&ways.targets)].map(|b| g.storage(b));
        let layout = g.past.get_bind_group_layout(0);
        for (some, first) in places.chunks(PART).zip((0..).step_by(PART)) {
            let from = g.storage(bytemuck::cast_slice(some));
            let p = g.storage(bytemuck::cast_slice(&[some.len() as u32, l.per as u32, l.targets as u32, l.fill, 0, l.far.to_bits(), ways.slack.to_bits(), (first * l.per) as u32, l.room() as u32]));
            let entries: Vec<_> = [self.tlas.as_binding(), veils.tlas.as_binding()]
                .into_iter()
                .chain([&from, &self.targets, &veils.targets, &p, &cells, &faces, &lists, &past].map(|b| b.as_entire_binding()))
                .enumerate()
                .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                .collect();
            let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
            let mut enc = g.device.create_command_encoder(&Default::default());
            {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&g.past);
                pass.set_bind_group(0, &bind, &[]);
                g.timed(&mut pass, &g.past, |p| p.dispatch_workgroups((l.per as u32).div_ceil(GROUP), some.len() as u32, 1));
            }
            g.queue.submit([enc.finish()]);
        }
        g.read(&past, words)
    }

    /// What each of `eyes` sees along each of `dirs`, with room for `own` rays more, and per eye the rays that meet the back of a surface first and
    /// those that meet nothing.
    pub fn look(&self, eyes: &[Eye], dirs: &[[f32; 4]], own: usize) -> (Looked, Vec<[u32; 2]>) {
        let g = self.gpu;
        let (shared, per) = (dirs.len(), dirs.len() + own);
        let stride = g.storage(bytemuck::cast_slice(&[per as u32]));
        let row = per * size_of::<Seen>();
        // whole multiples of 16 eyes start where a binding may
        let most = g.window / row.max(1);
        let batch = (MOST / per.max(1)).min(most).clamp(16, MAX_GROUPS) / 16 * 16;
        let span = (most / batch * batch).max(batch);
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let (seen, hold) = g.room(|| eyes.chunks(span).map(|e| g.alloc(e.len() * row, usage)).collect::<Vec<_>>());
        let dirs = g.storage(bytemuck::cast_slice(dirs));
        let layout = g.look.get_bind_group_layout(0);
        for (b, e) in eyes.chunks(batch).enumerate() {
            let input = g.storage(bytemuck::cast_slice(e));
            let out = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &seen[b * batch / span],
                offset: (b * batch % span * row) as u64,
                size: std::num::NonZeroU64::new((e.len() * row) as u64),
            });
            let entries: Vec<_> = [self.tlas.as_binding(), input.as_entire_binding(), out, dirs.as_entire_binding(), self.targets.as_entire_binding(), stride.as_entire_binding()]
                .into_iter()
                .enumerate()
                .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                .collect();
            let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
            let mut enc = g.device.create_command_encoder(&Default::default());
            {
                let mut p = enc.begin_compute_pass(&Default::default());
                p.set_pipeline(&g.look);
                p.set_bind_group(0, &bind, &[]);
                g.timed(&mut p, &g.look, |p| p.dispatch_workgroups((shared as u32).div_ceil(GROUP), e.len() as u32, 1));
            }
            g.queue.submit([enc.finish()]);
        }
        let counts = g.buffer(8 * eyes.len(), usage);
        for (i, e) in eyes.chunks(span).enumerate() {
            let params = g.storage(bytemuck::cast_slice(&[per as u32, e.len() as u32, (i * span) as u32, shared as u32]));
            g.dispatch(&g.count, &[&seen[i], &counts, &params], [e.len().div_ceil(GROUP as usize), 1]);
        }
        let counts = g.read(&counts, eyes.len());
        (Looked { seen, eyes: eyes.len(), per, span, _hold: hold }, counts)
    }

    /// Per box of `boxes` how far from it the farthest of `eyes` is that sees its target along any of `dirs`, and how many do: eyes with no more
    /// than a quarter of their rays counted by [`Self::look`]. A target of `veils` is seen too where a surface of it is before all of this
    /// scene. The fourth number of a direction is the see-through layer its rays keep.
    pub fn farthest(&self, veils: &Scene, eyes: &[Eye], dirs: &[[f32; 4]], boxes: &[crate::cells::WBox]) -> Vec<(f32, u32)> {
        // eyes at a time, and how many times that many the GPU has before it at once: others' work waits behind them
        const PART: usize = 4096;
        const AHEAD: usize = 2;
        let (g, words) = (self.gpu, Gpu::words(boxes.len()));
        let batch = (MOST / dirs.len().max(1)).clamp(16, PART);
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let room = PART.min(eyes.len());
        let (met, counts) = (g.buffer(4 * words * room, usage), g.buffer(8 * room, usage));
        let far = g.buffer(8 * boxes.len(), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let (input, dirs_in, extents) = (g.storage(bytemuck::cast_slice(eyes)), g.storage(bytemuck::cast_slice(dirs)), g.storage(bytemuck::cast_slice(&extents(boxes))));
        let layout = g.sweep.get_bind_group_layout(0);
        // more than a quarter in the first
        let mut turns = [0, 3, 5].map(|n| (dirs.len() as u32).div_ceil(GROUP) * n / 8).to_vec();
        turns.dedup();
        let mut under_way = std::collections::VecDeque::new();
        for part in (0..eyes.len()).step_by(PART) {
            let of = PART.min(eyes.len() - part);
            let mut enc = g.device.create_command_encoder(&Default::default());
            enc.clear_buffer(&met, 0, None);
            enc.clear_buffer(&counts, 0, None);
            g.queue.submit([enc.finish()]);
            for first in (0..of).step_by(batch) {
                let n = batch.min(of - first);
                let mut enc = g.device.create_command_encoder(&Default::default());
                // an eye that no longer counts after some of its rays casts no more
                for (i, &from) in turns.iter().enumerate() {
                    let to = turns.get(i + 1).copied().unwrap_or((dirs.len() as u32).div_ceil(GROUP));
                    let params = g.storage(bytemuck::cast_slice(&[words as u32, first as u32, n as u32, part as u32, from * GROUP]));
                    let bound = [&input, &dirs_in, &self.targets, &params, &met, &counts, &veils.targets].into_iter().zip([1, 3, 4, 5, 6, 7, 9]);
                    let scenes = [(0, &self.tlas), (8, &veils.tlas)].map(|(binding, t)| wgpu::BindGroupEntry { binding, resource: t.as_binding() });
                    let entries: Vec<_> = scenes
                        .into_iter()
                        .chain(bound.map(|(b, binding)| wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }))
                        .collect();
                    let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
                    let mut p = enc.begin_compute_pass(&Default::default());
                    p.set_pipeline(&g.sweep);
                    p.set_bind_group(0, &bind, &[]);
                    g.timed(&mut p, &g.sweep, |p| p.dispatch_workgroups(to - from, n as u32, 1));
                }
                g.queue.submit([enc.finish()]);
            }
            let params = g.storage(bytemuck::cast_slice(&[words, dirs.len(), part, of, boxes.len()].map(|v| v as u32)));
            under_way.push_back(g.dispatch(&g.farthest, &[&met, &counts, &input, &extents, &params, &far], [words.div_ceil(GROUP as usize), of]));
            if under_way.len() > AHEAD {
                let submission_index = under_way.pop_front().flatten();
                g.device.poll(wgpu::PollType::Wait { submission_index, timeout: None }).expect("GPU device lost");
            }
        }
        let far: Vec<[u32; 2]> = g.read(&far, boxes.len());
        far.iter().zip(boxes).map(|(f, b)| if b.min[0] <= b.max[0] { (f32::from_bits(f[0]).sqrt(), f[1]) } else { (0.0, 0) }).collect()
    }

    /// Gives each of `eyes`, those kept of `looked`, rays of its own at targets that some near it see and it does not, and
    /// casts them. `sizes` are the targets'.
    pub fn guide(&self, looked: &Looked, eyes: &[Eye], rows: &[u32], kept: &Kept, sizes: &[f32], s: &crate::sight::Sampling) {
        if eyes.is_empty() {
            return;
        }
        assert!(looked.per <= 1024 && sizes.len() < 1 << 21, "a view's ray has 10 bits and its target 21");
        let g = self.gpu;
        let side = s.near.1;
        let [lo, hi] = [(f32::INFINITY, f32::min as fn(f32, f32) -> f32), (f32::NEG_INFINITY, f32::max)]
            .map(|(from, f)| [0, 1].map(|k| eyes.iter().fold(from, |a, e| f(a, e.at[k]))));
        let bins = [0, 1].map(|k| ((hi[k] - lo[k]) / side) as usize + 1);
        let bin = |e: &Eye| ((e.at[0] - lo[0]) / side) as usize + bins[0] * ((e.at[1] - lo[1]) / side) as usize;
        let mut starts = vec![0u32; bins[0] * bins[1] + 1];
        for e in eyes {
            starts[bin(e) + 1] += 1;
        }
        let mut sum = 0;
        for s in &mut starts {
            sum += *s;
            *s = sum;
        }
        let (mut next, mut order) = (starts.clone(), vec![0u32; eyes.len()]);
        for (i, e) in eyes.iter().enumerate() {
            let at = &mut next[bin(e)];
            order[*at as usize] = i as u32;
            *at += 1;
        }
        let views = g.buffer(8 * VIEWS_MOST * eyes.len(), wgpu::BufferUsages::STORAGE);
        let (order, starts, sizes) =
            (g.storage(bytemuck::cast_slice(&order)), g.storage(bytemuck::cast_slice(&starts)), g.storage(bytemuck::cast_slice(sizes)));
        // rays not cast yet are none
        self.aim(looked, rows, kept, s.aims);
        for round in 0..s.rounds {
            for (part, seen) in looked.seen.iter().enumerate() {
                let [first, end] = [part, part + 1].map(|p| rows.partition_point(|&r| (r as usize) < p * looked.span));
                for e in (first..end).step_by(MAX_GROUPS) {
                    let params = g.storage(bytemuck::cast_slice(&[e, looked.per, part * looked.span].map(|v| v as u32)));
                    g.dispatch(&g.views, &[&kept.0[1], seen, &views, &params], [MAX_GROUPS.min(end - e), 1]);
                }
            }
            let slots = [round, round + 1].map(|r| (s.aims * r / s.rounds) as u32);
            for e in (0..eyes.len()).step_by(MAX_GROUPS) {
                let params = [
                    [e as u32, s.aims as u32, slots[0], slots[1]],
                    [s.near.0.min(64) as u32, round as u32, side.to_bits(), s.size.to_bits()],
                    [lo[0].to_bits(), lo[1].to_bits(), bins[0] as u32, bins[1] as u32],
                ];
                let params = g.storage(bytemuck::cast_slice(&params));
                let bound = [&kept.0[0], &kept.0[2], &kept.0[3], &views, &order, &starts, &sizes, &params];
                g.dispatch(&g.pick, &bound, [MAX_GROUPS.min(eyes.len() - e), 1]);
            }
            self.aim(looked, rows, kept, s.aims);
        }
    }

    /// Casts the kept eyes' own rays, `own` each, into the room `looked` has for them.
    fn aim(&self, looked: &Looked, rows: &[u32], kept: &Kept, own: usize) {
        let g = self.gpu;
        let layout = g.aim.get_bind_group_layout(0);
        let batch = (MOST / own).clamp(1, MAX_GROUPS);
        for (part, seen) in looked.seen.iter().enumerate() {
            let [first, end] = [part, part + 1].map(|p| rows.partition_point(|&r| (r as usize) < p * looked.span));
            for e in (first..end).step_by(batch) {
                let n = batch.min(end - e);
                let params = g.storage(bytemuck::cast_slice(&[looked.per, own, e, n, part * looked.span].map(|v| v as u32)));
                let bound = [&kept.0[0], seen, &kept.0[1], &self.targets, &params, &kept.0[3]];
                let entries: Vec<_> = std::iter::once(self.tlas.as_binding())
                    .chain(bound.iter().map(|b| b.as_entire_binding()))
                    .enumerate()
                    .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                    .collect();
                let bind = g.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
                let mut enc = g.device.create_command_encoder(&Default::default());
                {
                    let mut p = enc.begin_compute_pass(&Default::default());
                    p.set_pipeline(&g.aim);
                    p.set_bind_group(0, &bind, &[]);
                    g.timed(&mut p, &g.aim, |p| p.dispatch_workgroups((own as u32).div_ceil(GROUP), n as u32, 1));
                }
                g.queue.submit([enc.finish()]);
            }
        }
    }

    fn run<T: bytemuck::Pod>(&self, pipeline: &wgpu::ComputePipeline, batches: impl Iterator<Item = (Vec<wgpu::Buffer>, usize, [u32; 2])>, shared: &[wgpu::Buffer]) -> Vec<T> {
        self.run_with(pipeline, None, batches, shared)
    }

    /// Runs `pipeline` over batches of (inputs, result count, workgroups), each bound as scene, `other` if any, input,
    /// results, then `shared`.
    fn run_with<T: bytemuck::Pod>(
        &self,
        pipeline: &wgpu::ComputePipeline,
        other: Option<&Scene>,
        batches: impl Iterator<Item = (Vec<wgpu::Buffer>, usize, [u32; 2])>,
        shared: &[wgpu::Buffer],
    ) -> Vec<T> {
        let d = &self.gpu.device;
        let mut pending = Vec::new();
        let mut submission_index = None;
        for (inputs, n, [x, y]) in batches {
            let bytes = (n * size_of::<T>()) as u64;
            let buffer = |usage| self.gpu.buffer(bytes as usize, usage);
            let results = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
            let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
            let buffers = inputs.iter().chain([&results]).chain(shared);
            let entries: Vec<_> = std::iter::once(self.tlas.as_binding())
                .chain(other.map(|o| o.tlas.as_binding()))
                .chain(buffers.map(|b| b.as_entire_binding()))
                .enumerate()
                .map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource })
                .collect();
            let layout = pipeline.get_bind_group_layout(0);
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
            let mut enc = d.create_command_encoder(&Default::default());
            {
                let mut p = enc.begin_compute_pass(&Default::default());
                p.set_pipeline(pipeline);
                p.set_bind_group(0, &bind, &[]);
                self.gpu.timed(&mut p, pipeline, |p| p.dispatch_workgroups(x, y, 1));
            }
            enc.copy_buffer_to_buffer(&results, 0, &read, 0, bytes);
            submission_index = self.gpu.queue.submit([enc.finish()]);
            read.slice(..bytes).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
            pending.push((read, n));
        }
        let mut out = Vec::with_capacity(pending.iter().map(|p| p.1).sum());
        // not for what other threads have submitted since
        d.poll(wgpu::PollType::Wait { submission_index, timeout: None }).expect("GPU device lost");
        for (read, n) in pending {
            out.extend_from_slice(bytemuck::cast_slice(&read.slice(..(n * size_of::<T>()) as u64).get_mapped_range().expect("mapped")));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use wgpu::naga;

    use super::{EXACT, GROUP, LINE, NOISE, SPHERE};

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_lost_device_is_named() {
        let g = super::Gpu::new().unwrap();
        g.device.destroy();
        g.device.poll(wgpu::PollType::Poll).unwrap();
        let why = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| g.storage(&[1; 64]))).unwrap_err();
        assert!(why.downcast_ref::<super::DeviceLost>().is_some());
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn a_listed_gpu_can_be_chosen() {
        let all = super::Gpu::adapters();
        let n = all.iter().position(|a| a.ray_queries).unwrap();
        assert!(!all[n].name.is_empty() && all[n].memory > 0, "{all:?}");
        super::Gpu::nth(n).unwrap();
        assert!(super::Gpu::nth(all.len()).is_err());
    }

    #[test]
    #[cfg_attr(pvb_no_gpu, ignore = "needs a GPU")]
    fn directions_are_the_cpus() {
        const PER: usize = 4096;
        let g = super::Gpu::new().unwrap();
        let own = "
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read_write> out: array<f32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.y * p.per + turn(id.x);
    let d = direction(p.first + i);
    out[3u * i] = d.x;
    out[3u * i + 1u] = d.y;
    out[3u * i + 2u] = d.z;
}
";
        let pipeline = super::pipeline(&g.device, format!("{LINE}{EXACT}{NOISE}{SPHERE}{own}"));
        let out = g.buffer(12 * 64 * PER, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        for first in [0, 16000 * PER] {
            let p = g.storage(bytemuck::cast_slice(&[64, PER as u32, 0, 0, 0, 0, 0, first as u32, 0]));
            g.dispatch(&pipeline, &[&p, &out], [PER.div_ceil(GROUP as usize), 64]);
            let made: Vec<[f32; 3]> = g.read(&out, 64 * PER);
            let off: Vec<_> = made.iter().zip(first..).filter(|&(d, i)| *d != super::direction(i, PER)).map(|(d, i)| (i, *d, super::direction(i, PER))).collect();
            assert!(off.is_empty(), "{} from {first}, {:?}", off.len(), &off[..off.len().min(4)]);
        }
    }

    #[test]
    fn shaders_validate() {
        for (i, source) in super::sources().iter().chain(&super::listing::sources()).chain(&super::naming::sources()).chain([&super::voxels::source()]).enumerate() {
            let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("shader {i}: {}", e.emit_to_string(source)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
                .validate(&module)
                .unwrap_or_else(|e| panic!("shader {i}: {}", e.emit_to_string(source)));
        }
    }
}
