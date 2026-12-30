// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! From triangles to filled voxels in one submission: what one step finds stays on the GPU for the next, and only the grid
//! is read back.

use super::listing::{Cubes, Space};
use super::{CLIP, COVER, EXACT, Gpu, Hold, OVERLAP, RASTER, Scene};
use crate::scene::Tri;
use crate::voxel::Grid;

/// Declares the bindings for Rust and, by the same names in lower case, for WGSL.
macro_rules! bindings {
    ($($name:ident $n:literal $how:literal $wgsl:literal;)*) => {
        $(const $name: usize = $n;)*
        const BINDINGS: &[(&str, usize, &str, &str)] = &[$((stringify!($name), $n, $how, $wgsl)),*];
    };
}

bindings! {
    WALLS 0 "" "acceleration_structure";
    P 1 "<storage, read>" "Params";
    TRIS 2 "<storage, read_write>" "array<f32>";
    BITS 3 "<storage, read_write>" "array<atomic<u32>>";
    // the low side of each voxel along x, then y, then z
    PLANES 4 "<storage, read>" "array<f32>";
    // by brick, where its triangles start in `list`, and how many are placed
    HEADS 5 "<storage, read_write>" "array<atomic<u32>>";
    PLACED 6 "<storage, read_write>" "array<atomic<u32>>";
    LIST 7 "<storage, read_write>" "array<vec2<u32>>";
    BRICKS 8 "<storage, read_write>" "array<u32>";
    TALLY 9 "<storage, read_write>" "array<atomic<u32>, 16>";
    ARGS 10 "<storage, read_write>" "array<u32>";
    // runs of solid voxels between free ones: the free voxel before, then axis | length << 2
    SOLID 11 "<storage, read_write>" "array<vec2<u32>>";
    OPEN 12 "<storage, read_write>" "array<vec2<u32>>";
    // the voxels in open runs, those a wall shuts again, those opened
    ASKED 13 "<storage, read_write>" "array<atomic<u32>>";
    SHUT 14 "<storage, read_write>" "array<atomic<u32>>";
    FREED 15 "<storage, read_write>" "array<atomic<u32>>";
    // each voxel of `asked` once, and a bit for each of its sides with a wall before a free voxel
    FRESH 16 "<storage, read_write>" "array<vec2<u32>>";
    BELOW 17 "<storage, read>" "array<u32>";
    // runs of free voxels along x: by row where its own start, then by run its ends, its row and its group
    FIRST 18 "<storage, read_write>" "array<u32>";
    LOWS 19 "<storage, read_write>" "array<u32>";
    ENDS 20 "<storage, read_write>" "array<u32>";
    ROWS 21 "<storage, read_write>" "array<u32>";
    GROUP 22 "<storage, read_write>" "array<atomic<u32>>";
    // by the first run of a group: its voxels, those under the ground, what becomes of it
    SIZES 23 "<storage, read_write>" "array<atomic<u32>>";
    DEEP 24 "<storage, read_write>" "array<atomic<u32>>";
    STATE 25 "<storage, read_write>" "array<atomic<u32>>";
    // by run, its place among those of groups to cast lines from, and that of the group
    PICK 26 "<storage, read_write>" "array<u32>";
    ORDER 27 "<storage, read_write>" "array<u32>";
    KEYS 28 "<storage, read_write>" "array<u32>";
    VALS 29 "<storage, read_write>" "array<u32>";
    KEYS2 30 "<storage, read_write>" "array<u32>";
    VALS2 31 "<storage, read_write>" "array<u32>";
    HIST 32 "<storage, read_write>" "array<u32>";
    BEFORE 33 "<storage, read_write>" "array<u32>";
    STARTS 34 "<storage, read_write>" "array<vec2<u32>>";
    // as [`super::SEALED`] has them
    PARTS 35 "<storage, read_write>" "array<u32>";
    PART_RUNS 36 "<storage, read_write>" "array<u32>";
    COUNTS 37 "<storage, read_write>" "array<u32>";
    SUMS 38 "<storage, read_write>" "array<u32>";
    LEVEL 39 "<storage, read>" "array<u32>";
    // the corners of each triangle, then those the other way round
    TURNED 40 "<storage, read_write>" "array<u32>";
    // the pieces of cubes of 8 voxels, as `Cubes` has them, by cube with labels which it is, and its pieces, then those before
    CUBES 41 "<storage, read_write>" "array<vec2<u32>>";
    LABELS 42 "<storage, read_write>" "array<u32>";
    MIXED 43 "<storage, read_write>" "array<u32>";
    PIECES 44 "<storage, read_write>" "array<u32>";
    // by cube its contacts, then those before, and the contacts, 6 each
    TOUCHES 45 "<storage, read_write>" "array<u32>";
    CONTACTS 46 "<storage, read_write>" "array<u32>";
}

/// Of [`TALLY`].
const FAIL: usize = 8;
const SETTLED: usize = 9;
const COUNTED: [&str; 13] = ["PAIRS", "BRICKED", "SOLIDS", "OPENS", "FRESHES", "FREES", "SORTED", "SPACES", "FAIL", "UNSETTLED", "MAYBE", "MIXES", "MEETS"];

/// Workgroups along x before more go along y.
const WIDE: usize = 32_768;
/// Elements a [`SUMS`] pass takes at once, and [`HIST`] counts at once.
const BLOCK: usize = 256;
/// Digits of 4 bits groups are sorted by.
const DIGITS: usize = 4;

const HEAD: &str = "
struct Params {
    ox: f32, oy: f32, oz: f32, size: f32, dx: u32, dy: u32, dz: u32, need: u32, zero: u32, tris: u32, flags: u32, flush: f32,
    side: u32, low: u32, high: u32, probes: u32, crumb: u32, under: f32, asked: u32, depth: u32,
    cap_list: u32, cap_solid: u32, cap_open: u32, cap_fresh: u32, cap_free: u32, cap_sorted: u32, cap_spaces: u32, bricks: u32, cap_mixed: u32, cap_contacts: u32, wide: f32,
    offs: array<f32, 8>, fars: array<f32, 8>, lines: array<u32, 64>,
}
const SNAP = 1u;
const FLUSH = 2u;
const CLOSED = 4u;
const SEALED = 8u;
const SIDES = 16u;
const TOP = 1u;
const FILL = 2u;
const ASK = 4u;

fn at_of(i: u32) -> vec3<u32> { return vec3(i % p.dx, i / p.dx % p.dy, i / (p.dx * p.dy)); }
fn solid_at(i: u32) -> bool { return (atomicLoad(&bits[i / 32u]) & (1u << (i % 32u))) != 0u; }
fn stride(k: u32) -> u32 { return select(select(p.dx * p.dy, p.dx, k == 1u), 1u, k == 0u); }
fn dim(k: u32) -> u32 { return select(select(p.dz, p.dy, k == 1u), p.dx, k == 0u); }
";

/// [`Grid::rasterise_thin`] by brick. What it sorts the triangles that meet a line for is the least and the most of them.
const THIN: &str = "
// lines along an axis of a brick, with those out of the grid's top
const LINES = B * B * (B + 1u);
const UNMET = 0xffffffffu;
// by line, how far along it is met first, and last, in 65535ths over 1 if from its front
var<workgroup> least: array<atomic<u32>, 3u * LINES>;
var<workgroup> most: array<atomic<u32>, 3u * LINES>;

// the line under voxel v along k is met by a front towards v, or its back
fn met(v: vec3<u32>, k: u32, o: vec3<u32>, near: u32, far: u32, up: bool) {
    // under o wraps to past the brick
    let l = v - o;
    if l[k] >= B && !(l[k] == B && v[k] == dim(k)) { return; }
    let at = k * LINES + l[(k + 1u) % 3u] + B * (l[(k + 2u) % 3u] + B * l[k]);
    atomicMin(&least[at], (near << 1u) | u32(up));
    atomicMax(&most[at], (far << 1u) | u32(up));
}

fn part_of(x: f32) -> u32 { return u32(mul(x - floor(x), 65535.0)); }

fn meet_lines(t: array<vec3<f32>, 3>, o: vec3<u32>) {
    let n = crossed(t[1] - t[0], t[2] - t[0]);
    let lo = min(min(t[0], t[1]), t[2]);
    let hi = max(max(t[0], t[1]), t[2]);
    let zero = vec3(p.ox, p.oy, p.oz);
    // the middles within the bounds and the brick
    var first: vec3<u32>;
    var end: vec3<u32>;
    for (var k = 0u; k < 3u; k++) {
        first[k] = max(u32(max(ceil(div(lo[k] - p.wide - zero[k], p.size) - 0.5), 0.0)), o[k]);
        let last = floor(div(hi[k] + p.wide - zero[k], p.size) - 0.5);
        end[k] = min(select(u32(max(last, 0.0)) + 1u, 0u, last < 0.0), min(dim(k), o[k] + B));
    }
    for (var k = 0u; k < 3u; k++) {
        if n[k] == 0.0 { continue; }
        let u = (k + 1u) % 3u;
        let w = (k + 2u) % 3u;
        let spread = div(mul(p.wide, abs(n[u]) + abs(n[w])), abs(n[k]));
        for (var iw = first[w]; iw < end[w]; iw++) {
            for (var iu = first[u]; iu < end[u]; iu++) {
                let cu = zero[u] + mul(f32(iu) + 0.5, p.size);
                let cw = zero[w] + mul(f32(iw) + 0.5, p.size);
                let x = t[0][k] - div(mul(n[u], cu - t[0][u]) + mul(n[w], cw - t[0][w]), n[k]);
                // in voxels from the first middle
                let a = div(clamp(x - spread, lo[k], hi[k]) - zero[k], p.size) - 0.5;
                let b = div(clamp(x + spread, lo[k], hi[k]) - zero[k], p.size) - 0.5;
                let bottom = i32(floor(a));
                let top = i32(floor(b));
                let i0 = max(bottom, i32(o[k]) - 1);
                let i1 = min(top, min(i32(dim(k)) - 1, i32(o[k] + B)));
                if i0 > i1 { continue; }
                var c: vec3<f32>;
                var h = vec3(p.wide);
                c[u] = cu;
                c[w] = cw;
                c[k] = (lo[k] + hi[k]) / 2.0;
                h[k] = (hi[k] - lo[k]) / 2.0 + 0.01;
                if !tri_box_overlap(c, h, t) { continue; }
                for (var i = i0; i <= i1; i++) {
                    let near = select(0u, part_of(a), i == bottom);
                    var v: vec3<u32>;
                    v[u] = iu;
                    v[w] = iw;
                    v[k] = u32(i + 1);
                    met(v, k, o, near, select(65535u, part_of(b), i == top), n[k] > 0.0);
                    // on a middle: at the end of the line under it too
                    if near == 0u && i == bottom && i >= 0 {
                        v[k] = u32(i);
                        met(v, k, o, 65535u, 65535u, n[k] > 0.0);
                    }
                }
            }
        }
    }
}

fn solidify(v: vec3<u32>) {
    let i = bit(v);
    atomicOr(&bits[i / 32u], 1u << (i % 32u));
}

@compute @workgroup_size(64)
fn thin(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let g = wg.x + wg.y * WIDE;
    if g >= atomicLoad(&tally[BRICKED]) { return; }
    for (var i = li; i < 3u * LINES; i += 64u) {
        atomicStore(&least[i], UNMET);
        atomicStore(&most[i], 0u);
    }
    workgroupBarrier();
    let nb = bricks_along();
    let b = bricks[g];
    let o = vec3(b % nb.x, b / nb.x % nb.y, b / (nb.x * nb.y)) * B;
    let end = atomicLoad(&heads[b + 1u]);
    for (var i = atomicLoad(&heads[b]) + li; i < end; i += 64u) { meet_lines(tri(list[i].x), o); }
    workgroupBarrier();
    for (var i = li; i < 3u * LINES; i += 64u) {
        let near = atomicLoad(&least[i]);
        let far = atomicLoad(&most[i]);
        if near == UNMET { continue; }
        let k = i / LINES;
        let l = i % LINES;
        var v: vec3<u32>;
        v[(k + 1u) % 3u] = l % B;
        v[(k + 2u) % 3u] = l / B % B;
        v[k] = l / (B * B);
        v += o;
        let has_low = v[k] > 0u;
        let has_high = v[k] < dim(k);
        // a front at the same place as a back is what is seen
        var low = (near & 1u) == 1u;
        var high = (far & 1u) == 0u;
        if !low && !high {
            // a side is at 32767
            let half = select(65536u, 65534u, (p.flags & SIDES) != 0u);
            low = near < half || !has_high;
            high = near >= half || !has_low;
        }
        if high && has_high { solidify(v); }
        if low && has_low {
            v[k] -= 1u;
            solidify(v);
        }
    }
}
";

const STEPS: &str = "
fn half_away(x: f32) -> f32 {
    let t = trunc(x);
    return select(t, t + sign(x), abs(x - t) >= 0.5);
}

@compute @workgroup_size(64)
fn snap(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= p.tris { return; }
    var t = tri(i);
    for (var c = 0u; c < 3u; c++) {
        for (var k = 0u; k < 3u; k++) { t[c][k] = half_away(t[c][k] * 64.0) / 64.0; }
    }
    if (p.flags & FLUSH) != 0u {
        let n = crossed(t[1] - t[0], t[2] - t[0]);
        let least = mul(0.9, root(mul(n.x, n.x) + mul(n.y, n.y) + mul(n.z, n.z)));
        for (var k = 0u; k < 3u; k++) {
            if !(abs(n[k]) > least) { continue; }
            let side = mul(half_away(div(t[0][k], p.size)), p.size);
            if abs(t[0][k] - side) <= p.flush && abs(t[1][k] - side) <= p.flush && abs(t[2][k] - side) <= p.flush {
                let at = side - select(-0.25, 0.25, n[k] > 0.0);
                for (var c = 0u; c < 3u; c++) { t[c][k] = at; }
            }
            break;
        }
    }
    for (var c = 0u; c < 3u; c++) {
        for (var k = 0u; k < 3u; k++) { tris[9u * i + 3u * c + k] = t[c][k]; }
    }
}

@compute @workgroup_size(64)
fn turn(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= p.tris { return; }
    let corners = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 1u);
    for (var c = 0u; c < 6u; c++) { turned[6u * i + c] = 3u * i + corners[c]; }
}

struct Span { on: bool, lo: vec3<u32>, hi: vec3<u32> }

// the voxels the bounds of a triangle span, as Grid::voxel_range has them, or those over all lines it may be met by in a thin layer
fn span_of(i: u32) -> Span {
    let t = tri(i);
    let lo = min(min(t[0], t[1]), t[2]);
    let hi = max(max(t[0], t[1]), t[2]);
    let o = vec3(p.ox, p.oy, p.oz);
    var s: Span;
    s.on = true;
    for (var k = 0u; k < 3u; k++) {
        if p.wide > 0.0 {
            let low = div(lo[k] - p.wide - o[k], p.size);
            let top = div(hi[k] + p.wide - o[k], p.size) + 1.0;
            if !(top >= 0.0) || low >= f32(dim(k) + 1u) { s.on = false; }
            s.lo[k] = min(u32(max(low, 0.0)), dim(k) - 1u);
            s.hi[k] = min(u32(max(top, 0.0)), dim(k) - 1u);
            continue;
        }
        var v = u32(max(div(lo[k] - o[k], p.size), 0.0));
        if v > 0u && o[k] + mul(f32(v), p.size) > lo[k] { v -= 1u; }
        let top = div(hi[k] - o[k], p.size);
        if !(top >= 0.0) || v >= dim(k) { s.on = false; }
        s.lo[k] = min(v, dim(k) - 1u);
        s.hi[k] = min(u32(max(top, 0.0)), dim(k) - 1u);
    }
    return s;
}

fn bricks_along() -> vec2<u32> { return vec2((p.dx + B - 1u) / B, (p.dy + B - 1u) / B); }

@compute @workgroup_size(64)
fn count(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= p.tris { return; }
    let s = span_of(i);
    if !s.on { return; }
    let nb = bricks_along();
    for (var z = s.lo.z / B; z <= s.hi.z / B; z++) {
        for (var y = s.lo.y / B; y <= s.hi.y / B; y++) {
            for (var x = s.lo.x / B; x <= s.hi.x / B; x++) { atomicAdd(&heads[x + nb.x * (y + nb.y * z)], 1u); }
        }
    }
}

@compute @workgroup_size(64)
fn place(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= p.tris { return; }
    let s = span_of(i);
    if !s.on { return; }
    let nb = bricks_along();
    for (var z = s.lo.z / B; z <= s.hi.z / B; z++) {
        for (var y = s.lo.y / B; y <= s.hi.y / B; y++) {
            for (var x = s.lo.x / B; x <= s.hi.x / B; x++) {
                let b = x + nb.x * (y + nb.y * z);
                let o = vec3(x, y, z) * B;
                let l = max(s.lo, o) - o;
                let h = min(s.hi - o, vec3(B - 1u));
                let n = atomicLoad(&heads[b]) + atomicAdd(&placed[b], 1u);
                if n < p.cap_list { list[n] = vec2(i, l.x | (l.y << 3u) | (l.z << 6u) | (h.x << 9u) | (h.y << 12u) | (h.z << 15u)); }
            }
        }
    }
}

@compute @workgroup_size(64)
fn name(@builtin(global_invocation_id) id: vec3<u32>) {
    let b = id.x + id.y * SPAN;
    if b >= p.bricks { return; }
    if b == 0u { atomicStore(&tally[PAIRS], atomicLoad(&heads[p.bricks])); }
    if atomicLoad(&heads[b + 1u]) > atomicLoad(&heads[b]) { bricks[atomicAdd(&tally[BRICKED], 1u)] = b; }
}

fn over(n: u32, cap: u32) -> bool { return atomicLoad(&tally[n]) > cap; }

fn ask(slot: u32, n: u32, per: u32, go: bool) {
    let g = select(0u, (n + per - 1u) / per, go);
    if g <= WIDE { args[3u * slot] = g; args[3u * slot + 1u] = 1u; } else { args[3u * slot] = WIDE; args[3u * slot + 1u] = (g + WIDE - 1u) / WIDE; }
    args[3u * slot + 2u] = 1u;
}

// how many workgroups what is counted so far needs, none once something had no room
@compute @workgroup_size(1)
fn plan() {
    let no_room = over(PAIRS, p.cap_list) || over(SOLIDS, p.cap_solid) || over(OPENS, p.cap_open) || over(FRESHES, p.cap_fresh)
        || over(FREES, p.cap_free) || over(SORTED, p.cap_sorted) || over(SPACES, p.cap_spaces)
        || over(MIXES, p.cap_mixed);
    if no_room { atomicStore(&tally[FAIL], 1u); }
    let go = !no_room && atomicLoad(&tally[UNSETTLED]) == 0u;
    ask(0u, atomicLoad(&tally[BRICKED]), 1u, go);
    ask(1u, atomicLoad(&tally[SOLIDS]), 64u, go);
    ask(2u, atomicLoad(&tally[OPENS]), 64u, go);
    ask(3u, atomicLoad(&tally[FRESHES]), 64u, go);
    ask(4u, atomicLoad(&tally[FREES]), 64u, go);
    ask(5u, atomicLoad(&tally[SORTED]), 64u, go);
    ask(6u, atomicLoad(&tally[SPACES]), 64u, go);
    ask(7u, atomicLoad(&tally[MIXES]), 64u, go);
}

const DEEPEST = 6u;

// 32 voxels of a row, which starts at a word: solid ones, or 0 past the grid
fn word(x: u32, y: u32, z: u32) -> vec2<u32> {
    if x >= p.dx / 32u || y >= p.dy || z >= p.dz { return vec2(0u); }
    return vec2(atomicLoad(&bits[x + p.dx / 32u * (y + p.dy * z)]), 0xffffffffu);
}

@compute @workgroup_size(64)
fn between(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    let nx = p.dx / 32u;
    if i >= nx * p.dy * p.dz { return; }
    let x = i % nx;
    let y = i / nx % p.dy;
    let z = i / (nx * p.dy);
    let here = word(x, y, z);
    let after = word(x + 1u, y, z);
    for (var k = 0u; k < 3u; k++) {
        var on = ~here.x;
        for (var d = 1u; d <= DEEPEST + 1u; d++) {
            if on == 0u { break; }
            var w: vec2<u32>;
            if k == 0u { w = (here >> vec2(d)) | (after << vec2(32u - d)); } else if k == 1u { w = word(x, y + d, z); } else { w = word(x, y, z + d); }
            var ends = select(0u, on & ~w.x & w.y, d > 1u);
            let n = countOneBits(ends);
            if n > 0u {
                let at = atomicAdd(&tally[SOLIDS], n);
                for (var j = 0u; j < n; j++) {
                    if at + j < p.cap_solid { solid[at + j] = vec2(32u * i + firstTrailingBit(ends), k | (d << 2u)); }
                    ends &= ends - 1u;
                }
            }
            on &= w.x;
        }
    }
}

fn reach(r: vec2<u32>) -> u32 { return min(r.y >> 2u, DEEPEST + 1u); }

// front: that it is one as it faces, not turned
struct Met { hit: bool, front: bool }

fn meets(at: vec3<f32>, dir: vec3<f32>, far: f32) -> Met {
    var q: ray_query;
    rayQueryInitialize(&q, walls, RayDesc(0x11u, 1u, 0.0, far, at, dir));
    while (rayQueryProceed(&q)) {}
    let h = rayQueryGetCommittedIntersection(&q);
    return Met(h.kind != 0u, h.kind != 0u && h.primitive_index % 2u == 0u);
}

fn low_of(v: vec3<u32>) -> vec3<f32> { return vec3(planes[v.x], planes[p.dx + v.y], planes[p.dx + p.dy + v.z]); }

fn clear_line(low: vec3<f32>, k: u32, long: u32, n: u32) -> bool {
    var at = low;
    at[k] += p.size;
    at[(k + 1u) % 3u] += p.offs[n % 8u];
    at[(k + 2u) % 3u] += p.offs[n / 8u];
    var dir = vec3(0.0);
    dir[k] = 1.0;
    return !meets(at, dir, p.fars[long]).hit;
}

// whether free voxels within one of the run join its ends
fn joined_about(v: vec3<u32>, k: u32, long: u32) -> bool {
    let u = (k + 1u) % 3u;
    let w = (k + 2u) % 3u;
    var free: array<u32, 9>;
    var seen: array<u32, 9>;
    for (var c = 0u; c < 9u; c++) {
        var q = v;
        // under 0 wraps to past the grid
        q[u] = v[u] + c % 3u - 1u;
        q[w] = v[w] + c / 3u - 1u;
        if q[u] >= dim(u) || q[w] >= dim(w) { continue; }
        let first = q.x + p.dx * (q.y + p.dy * q.z);
        for (var l = 0u; l <= long; l++) { free[c] |= select(1u, 0u, solid_at(first + l * stride(k))) << l; }
    }
    seen[4] = 1u;
    // a round that goes on sees one more of 72
    for (var r = 0u; r < 72u; r++) {
        var more = false;
        for (var c = 0u; c < 9u; c++) {
            var s = seen[c] | (seen[c] << 1u) | (seen[c] >> 1u);
            if c % 3u > 0u { s |= seen[c - 1u]; }
            if c % 3u < 2u { s |= seen[c + 1u]; }
            if c > 2u { s |= seen[c - 3u]; }
            if c < 6u { s |= seen[c + 3u]; }
            s &= free[c];
            more = more || s != seen[c];
            seen[c] = s;
        }
        if ((seen[4] >> long) & 1u) != 0u { return true; }
        if !more { return false; }
    }
    return false;
}

@compute @workgroup_size(64)
fn probe(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[SOLIDS]) { return; }
    let r = solid[i];
    let k = r.y & 3u;
    let long = reach(r);
    let v = at_of(r.x);
    let low = low_of(v);
    var maybe = false;
    for (var n = 0u; n < min(p.probes, 64u) && !maybe; n++) { maybe = clear_line(low, k, long, p.lines[n]); }
    if !maybe || joined_about(v, k, long) { return; }
    atomicAdd(&tally[MAYBE], 1u);
    var rows: array<u32, 8>;
    for (var n = 0u; n < 64u; n++) { rows[n / 8u] |= select(0u, 1u, clear_line(low, k, long, n)) << (n % 8u); }
    let side = (1u << p.side) - 1u;
    for (var j = p.low; j <= min(p.high, 7u); j++) {
        for (var c = p.low; c <= min(p.high, 7u); c++) {
            var all = true;
            for (var o = 0u; o < min(p.side, 8u); o++) { all = all && (rows[j + o] & (side << c)) == side << c; }
            if all {
                let at = atomicAdd(&tally[OPENS], 1u);
                if at < p.cap_open { open[at] = r; }
                return;
            }
        }
    }
}

@compute @workgroup_size(64)
fn gather(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[OPENS]) { return; }
    let r = open[i];
    for (var l = 1u; l < reach(r); l++) {
        let v = r.x + l * stride(r.y & 3u);
        let bit = 1u << (v % 32u);
        if (atomicOr(&asked[v / 32u], bit) & bit) == 0u {
            let at = atomicAdd(&tally[FRESHES], 1u);
            if at < p.cap_fresh { fresh[at] = vec2(v, 0u); }
        }
    }
}

const PAST = 0.05;

fn across(a: vec3<u32>, k: u32, up: bool, n: u32) -> Met {
    var at = vec3(p.ox, p.oy, p.oz) + mul3(vec3<f32>(a) + 0.5, p.size);
    at[(k + 1u) % 3u] += mul((f32(n % 4u) + 0.5) / 4.0 - 0.5, p.size);
    at[(k + 2u) % 3u] += mul((f32(n / 4u) + 0.5) / 4.0 - 0.5, p.size);
    var dir = vec3(0.0);
    dir[k] = select(-1.0, 1.0, up);
    at[k] -= dir[k] * PAST;
    return meets(at, dir, p.size + 2.0 * PAST);
}

@compute @workgroup_size(64)
fn wall(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FRESHES]) { return; }
    let v = fresh[i].x;
    let a = at_of(v);
    var past = 0u;
    for (var s = 0u; s < 6u; s++) {
        let k = s / 2u;
        let up = s % 2u == 1u;
        if select(a[k] == 0u, a[k] + 1u >= dim(k), up) { continue; }
        let u = select(v - stride(k), v + stride(k), up);
        let both = (atomicLoad(&asked[u / 32u]) & (1u << (u % 32u))) != 0u;
        if solid_at(u) && !(up && both) { continue; }
        var whole = true;
        var there = 0u;
        for (var n = 0u; n < 16u && whole; n++) {
            let m = across(a, k, up, n);
            whole = m.hit;
            there += u32(m.front);
        }
        if !whole { continue; }
        if both {
            var back = 0u;
            for (var n = 0u; n < 16u; n++) { let m = across(at_of(u), k, !up, n); back += u32(m.front); }
            let o = select(u, v, there < back);
            atomicOr(&shut[o / 32u], 1u << (o % 32u));
        } else {
            past |= 1u << s;
        }
    }
    fresh[i].y = past;
}

@compute @workgroup_size(64)
fn unlock(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[OPENS]) { return; }
    let r = open[i];
    let by = stride(r.y & 3u);
    for (var l = 1u; l < reach(r); l++) {
        let v = r.x + l * by;
        if (atomicLoad(&shut[v / 32u]) & (1u << (v % 32u))) != 0u { return; }
    }
    for (var l = 1u; l < reach(r); l++) {
        let v = r.x + l * by;
        atomicOr(&freed[v / 32u], 1u << (v % 32u));
    }
}

@compute @workgroup_size(64)
fn clear(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FRESHES]) { return; }
    let v = fresh[i].x;
    let bit = 1u << (v % 32u);
    if (atomicLoad(&freed[v / 32u]) & bit) == 0u { return; }
    atomicAnd(&bits[v / 32u], ~bit);
    for (var s = 0u; s < 6u; s++) {
        if (fresh[i].y & (1u << s)) == 0u { continue; }
        let u = select(v - stride(s / 2u), v + stride(s / 2u), s % 2u == 1u);
        atomicOr(&bits[u / 32u], 1u << (u % 32u));
    }
}

@compute @workgroup_size(64)
fn bury(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= p.dx * p.dy { return; }
    let top = min(below[i], p.dz);
    for (var z = top - min(top, p.depth); z < top; z++) {
        let v = i + p.dx * p.dy * z;
        atomicOr(&bits[v / 32u], 1u << (v % 32u));
    }
}

// the free voxels of a word no free one is before, and those no free one is after
fn ends_of(row: u32, x: u32) -> vec2<u32> {
    let nx = p.dx / 32u;
    let w = ~atomicLoad(&bits[row * nx + x]);
    var before = 0u;
    var after = 0u;
    if x > 0u { before = ~atomicLoad(&bits[row * nx + x - 1u]) >> 31u; }
    if x + 1u < nx { after = ~atomicLoad(&bits[row * nx + x + 1u]) << 31u; }
    return vec2(w & ~((w << 1u) | before), w & ~((w >> 1u) | after));
}

@compute @workgroup_size(64)
fn tell(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = id.x + id.y * SPAN;
    if r >= p.dy * p.dz { return; }
    var n = 0u;
    for (var x = 0u; x < p.dx / 32u; x++) { n += countOneBits(ends_of(r, x).x); }
    first[r] = n;
}

@compute @workgroup_size(64)
fn runs(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = id.x + id.y * SPAN;
    if r >= p.dy * p.dz { return; }
    if r == 0u { atomicStore(&tally[FREES], first[p.dy * p.dz]); }
    var lo = first[r];
    var hi = lo;
    for (var x = 0u; x < p.dx / 32u; x++) {
        var e = ends_of(r, x);
        for (var j = 0u; j < 16u && e.x != 0u; j++) {
            if lo < p.cap_free { lows[lo] = 32u * x + firstTrailingBit(e.x); rows[lo] = r; }
            lo++;
            e.x &= e.x - 1u;
        }
        for (var j = 0u; j < 16u && e.y != 0u; j++) {
            if hi < p.cap_free { ends[hi] = 32u * x + firstTrailingBit(e.y) + 1u; }
            hi++;
            e.y &= e.y - 1u;
        }
    }
}

// the first run of a row that ends past `lo`
fn reaching(row: u32, lo: u32) -> u32 {
    var a = first[row];
    var b = first[row + 1u];
    for (var s = 0u; s < 32u && a < b; s++) {
        let mid = a + (b - a) / 2u;
        if ends[mid] > lo { b = mid; } else { a = mid + 1u; }
    }
    return a;
}

@compute @workgroup_size(64)
fn hook(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    let r = rows[i];
    var least = i;
    if r % p.dy > 0u {
        let j = reaching(r - 1u, lows[i]);
        if j < first[r] && lows[j] < ends[i] { least = j; }
    }
    if r >= p.dy {
        let j = reaching(r - p.dy, lows[i]);
        if j < first[r - p.dy + 1u] && lows[j] < ends[i] { least = min(least, j); }
    }
    atomicStore(&group[i], least);
}

@compute @workgroup_size(64)
fn jump(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    var a = atomicLoad(&group[i]);
    for (var s = 0u; s < 8u; s++) {
        let b = atomicLoad(&group[a]);
        if b == a { break; }
        a = b;
    }
    atomicStore(&group[i], a);
}

// steps an invocation may take before it gives up
var<private> left: u32;

// a group's first run leads to itself, the others to one before them
fn find(i: u32) -> u32 {
    var a = i;
    while left > 0u {
        left--;
        let b = atomicLoad(&group[a]);
        if b == a { break; }
        let c = atomicLoad(&group[b]);
        if c != b { atomicMin(&group[a], c); }
        a = b;
    }
    return a;
}

fn unite(i: u32, j: u32) {
    var a = find(i);
    var b = find(j);
    while left > 0u && a != b {
        left--;
        let hi = max(a, b);
        let lo = min(a, b);
        let was = atomicCompareExchangeWeak(&group[hi], hi, lo);
        if was.exchanged { return; }
        a = find(hi);
        b = find(lo);
    }
}

@compute @workgroup_size(64)
fn join(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    left = 65536u;
    let r = rows[i];
    for (var k = 0u; k < 2u; k++) {
        if select(r < p.dy, r % p.dy == 0u, k == 0u) { continue; }
        let o = select(r - p.dy, r - 1u, k == 0u);
        let end = first[o + 1u];
        for (var j = reaching(o, lows[i]); j < end && left > 0u; j++) {
            if lows[j] >= ends[i] { break; }
            unite(i, j);
        }
    }
    if left == 0u { atomicStore(&tally[UNSETTLED], 1u); }
}

@compute @workgroup_size(64)
fn settle(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    left = 65536u;
    let g = find(i);
    if left == 0u { atomicStore(&tally[UNSETTLED], 1u); return; }
    atomicStore(&group[i], g);
    atomicAdd(&sizes[g], ends[i] - lows[i]);
    if rows[i] / p.dy == p.dz - 1u { atomicOr(&state[g], TOP); }
}

@compute @workgroup_size(64)
fn sound(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    let g = atomicLoad(&group[i]);
    if (atomicLoad(&state[g]) & TOP) != 0u { return; }
    var n = 0u;
    let z = rows[i] / p.dy;
    let row = p.dx * (rows[i] % p.dy);
    for (var x = lows[i]; x < min(ends[i], p.dx); x++) { n += select(0u, 1u, z < below[row + x]); }
    if n > 0u { atomicAdd(&deep[g], n); }
}

@compute @workgroup_size(64)
fn judge(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) || atomicLoad(&group[i]) != i { return; }
    let n = atomicLoad(&sizes[i]);
    let inside = (p.flags & CLOSED) != 0u && (atomicLoad(&state[i]) & TOP) == 0u;
    var is = 0u;
    if n < p.crumb {
        is = FILL;
    } else if inside {
        let buried = p.under > 0.0 && !(f32(atomicLoad(&deep[i])) < mul(p.under, f32(n)));
        is = select(ASK, FILL, (p.flags & SEALED) == 0u || buried);
    }
    atomicOr(&state[i], is);
}

@compute @workgroup_size(64)
fn choose(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    let g = atomicLoad(&group[i]);
    let asks = (atomicLoad(&state[g]) & ASK) != 0u;
    pick[i] = u32(asks);
    order[i] = u32(asks && g == i);
}

@compute @workgroup_size(64)
fn pack(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) { return; }
    if i == 0u {
        atomicStore(&tally[SORTED], pick[p.cap_free]);
        atomicStore(&tally[SPACES], order[p.cap_free]);
    }
    let g = atomicLoad(&group[i]);
    if (atomicLoad(&state[g]) & ASK) == 0u || pick[i] >= p.cap_sorted { return; }
    keys[pick[i]] = order[g];
    vals[pick[i]] = i;
}

var<workgroup> digits: array<atomic<u32>, 16>;
var<workgroup> own: array<u32, 256>;

// level: how far the digit is shifted
@compute @workgroup_size(256)
fn tick(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) l: u32) {
    let i = wg.x * 256u + l;
    if i < atomicLoad(&tally[SORTED]) { atomicAdd(&digits[(keys[i] >> level[0]) & 15u], 1u); }
    workgroupBarrier();
    if l < 16u { hist[l * (p.cap_sorted / 256u) + wg.x] = atomicLoad(&digits[l]); }
}

@compute @workgroup_size(256)
fn scatter(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) l: u32) {
    let i = wg.x * 256u + l;
    let live = i < atomicLoad(&tally[SORTED]);
    own[l] = select(16u, (keys[i] >> level[0]) & 15u, live);
    workgroupBarrier();
    if !live { return; }
    var before = 0u;
    for (var j = 0u; j < l; j++) { before += select(0u, 1u, own[j] == own[l]); }
    let to = hist[own[l] * (p.cap_sorted / 256u) + wg.x] + before;
    keys2[to] = keys[i];
    vals2[to] = vals[i];
}

@compute @workgroup_size(64)
fn measure(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[SORTED]) { return; }
    before[i] = ends[vals[i]] - lows[vals[i]];
    if i == 0u || keys[i - 1u] != keys[i] { starts[keys[i]] = vec2(i, atomicLoad(&group[vals[i]])); }
}

@compute @workgroup_size(64)
fn part(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[SPACES]) { return; }
    let s = starts[i];
    var end = atomicLoad(&tally[SORTED]);
    if i + 1u < atomicLoad(&tally[SPACES]) { end = starts[i + 1u].x; }
    parts[5u * i] = s.y << 12u;
    parts[5u * i + 1u] = s.y >> 20u;
    parts[5u * i + 2u] = atomicLoad(&sizes[s.y]);
    parts[5u * i + 3u] = s.x;
    parts[5u * i + 4u] = end - s.x;
}

@compute @workgroup_size(64)
fn part_run(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[SORTED]) { return; }
    part_runs[3u * i] = before[i] - before[starts[keys[i]].x];
    part_runs[3u * i + 1u] = lows[vals[i]];
    part_runs[3u * i + 2u] = rows[vals[i]];
}

@compute @workgroup_size(64)
fn decide(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[SPACES]) { return; }
    if counts[i] >= p.asked { atomicOr(&state[starts[i].y], FILL); }
}

@compute @workgroup_size(64)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[FREES]) || (atomicLoad(&state[atomicLoad(&group[i])]) & FILL) == 0u { return; }
    let row = rows[i] * (p.dx / 32u);
    let lo = lows[i];
    let hi = min(ends[i], p.dx);
    if lo >= hi { return; }
    for (var w = lo / 32u; w <= (hi - 1u) / 32u; w++) {
        let a = max(lo, 32u * w) - 32u * w;
        let b = min(hi, 32u * w + 32u) - 32u * w;
        atomicOr(&bits[row + w], (0xffffffffu >> (32u - (b - a))) << a);
    }
}
";

/// The pieces of each cube, numbered by cube and then by their first voxel, and where they touch across the sides of cubes.
const PARTED: &str = "
fn cubes_along() -> vec3<u32> { return vec3(p.dx, p.dy, p.dz) / 8u; }

fn cube_at(i: u32) -> vec3<u32> {
    let nb = cubes_along();
    return vec3(i % nb.x, i / nb.x % nb.y, i / (nb.x * nb.y));
}

// the free voxels of four rows of a cube
fn free_rows(c: vec3<u32>, j: u32) -> u32 {
    var m = 0u;
    for (var r = 0u; r < 4u; r++) {
        let i = 8u * c.x + p.dx * (8u * c.y + 4u * (j % 2u) + r + p.dy * (8u * c.z + j / 2u));
        m |= ((~atomicLoad(&bits[i / 32u]) >> (i % 32u)) & 0xffu) << (8u * r);
    }
    return m;
}

@compute @workgroup_size(64)
fn sort(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    let nb = cubes_along();
    if i >= nb.x * nb.y * nb.z { return; }
    let c = cube_at(i);
    var any = 0u;
    var all = 0xffffffffu;
    for (var j = 0u; j < 16u; j++) {
        let f = free_rows(c, j);
        any |= f;
        all &= f;
    }
    pieces[i] = u32(any != 0u);
    if any == 0u { cubes[i].y = FULL; } else if all == 0xffffffffu { cubes[i].y = ONE; } else {
        let at = atomicAdd(&tally[MIXES], 1u);
        cubes[i].y = 0u;
        if at < p.cap_mixed {
            mixed[at] = i;
            cubes[i].y = 256u * at;
        }
    }
}

@compute @workgroup_size(64)
fn cut(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    if i >= atomicLoad(&tally[MIXES]) { return; }
    let c = cube_at(mixed[i]);
    var left: array<u32, 16>;
    for (var j = 0u; j < 16u; j++) { left[j] = free_rows(c, j); }
    for (var j = 0u; j < 256u; j++) { labels[256u * i + j] = 0xffffffffu; }
    var start = 0u;
    var n = 0u;
    // no more than 256 pieces, and 16 steps past words with none left
    for (var r = 0u; r < 272u; r++) {
        if start >= 16u { break; }
        if left[start] == 0u { start++; continue; }
        var own: array<u32, 16>;
        own[start] = left[start] & (~left[start] + 1u);
        // a round that goes on adds one of 512
        for (var s = 0u; s < 512u; s++) {
            var more = false;
            for (var j = start; j < 16u; j++) {
                let o = own[j];
                var m = o | ((o << 1u) & 0xfefefefeu) | ((o >> 1u) & 0x7f7f7f7fu) | (o << 8u) | (o >> 8u);
                if j % 2u == 1u { m |= own[j - 1u] >> 24u; } else { m |= own[j + 1u] << 24u; }
                if j >= 2u { m |= own[j - 2u]; }
                if j < 14u { m |= own[j + 2u]; }
                m &= left[j];
                if m != o { own[j] = m; more = true; }
            }
            if !more { break; }
        }
        for (var j = start; j < 16u; j++) {
            var m = own[j];
            left[j] &= ~m;
            for (var b = 0u; b < 32u; b++) {
                if m == 0u { break; }
                let v = 32u * j + firstTrailingBit(m);
                m &= m - 1u;
                let w = 256u * i + v / 2u;
                if v % 2u == 0u { labels[w] = (labels[w] & 0xffff0000u) | n; } else { labels[w] = (labels[w] & 0xffffu) | (n << 16u); }
            }
        }
        n++;
    }
    pieces[mixed[i]] = n;
}

// once `pieces` are those before
@compute @workgroup_size(64)
fn number(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    let nb = cubes_along();
    let n = nb.x * nb.y * nb.z;
    if i > n { return; }
    cubes[i].x = pieces[i];
    if i == n { cubes[i].y = DEAD; return; }
    let c = cube_at(i);
    let lo = max(c, vec3(1u)) - 1u;
    let hi = min(c + 1u, nb - 1u);
    for (var z = lo.z; z <= hi.z; z++) {
        for (var y = lo.y; y <= hi.y; y++) {
            for (var x = lo.x; x <= hi.x; x++) {
                let o = x + nb.x * (y + nb.y * z);
                if pieces[o + 1u] != pieces[o] { return; }
            }
        }
    }
    cubes[i].y = DEAD;
}

const NO = 0xffffffffu;

fn piece_at(c: u32, v: u32) -> u32 {
    let cube = cubes[c];
    if cube.y == ONE { return cube.x; }
    let l = (labels[cube.y + v / 2u] >> (16u * (v % 2u))) & 0xffffu;
    return select(cube.x + l, NO, l == 0xffffu);
}

fn touch(i: u32, side: u32, at: u32, put: bool) -> u32 {
    let c = cube_at(i);
    let nb = cubes_along();
    let k = side % 3u;
    let low = side / 3u;
    let edge = select(c[k] + 1u == nb[k], c[k] == 0u, low == 1u);
    if low == 1u && !edge { return 0u; }
    var there = i;
    if !edge { there += select(select(nb.x * nb.y, nb.x, k == 1u), 1u, k == 0u); }
    let mine = cubes[i].y;
    let its = cubes[there].y;
    if mine == FULL || mine == DEAD || its == FULL || its == DEAD { return 0u; }
    let single = mine == ONE && its == ONE;
    var a: array<u32, 64>;
    var b: array<u32, 64>;
    var left = vec2(0u);
    if single {
        a[0] = cubes[i].x;
        b[0] = select(cubes[there].x, OUTSIDE, edge);
        left = vec2(1u, 0u);
    } else {
        let u = select(0u, 1u, k == 2u) + select(0u, 8u, k == 0u) + select(0u, 64u, k == 1u);
        let w = select(0u, 64u, k == 0u) + select(0u, 1u, k == 1u) + select(0u, 8u, k == 2u);
        let last = select(7u, 0u, low == 1u) * select(select(64u, 8u, k == 1u), 1u, k == 0u);
        for (var j = 0u; j < 64u; j++) {
            let v = u * (j % 8u) + w * (j / 8u);
            a[j] = piece_at(i, v + last);
            b[j] = OUTSIDE;
            if !edge { b[j] = piece_at(there, v); }
            if a[j] != NO && b[j] != NO { left[j / 32u] |= 1u << (j % 32u); }
        }
    }
    var n = 0u;
    for (var r = 0u; r < 64u; r++) {
        if all(left == vec2(0u)) { break; }
        let first = select(32u + firstTrailingBit(left.y), firstTrailingBit(left.x), left.x != 0u);
        var same = vec2(0u);
        for (var j = first; j < 64u; j++) {
            if a[j] == a[first] && b[j] == b[first] { same[j / 32u] |= 1u << (j % 32u); }
        }
        same &= left;
        left &= ~same;
        if put && at + n < p.cap_contacts {
            let t = 6u * (at + n);
            contacts[t] = a[first];
            contacts[t + 1u] = b[first];
            contacts[t + 2u] = k | (low << 8u) | (c.x << 16u);
            contacts[t + 3u] = c.y | (c.z << 16u);
            if single { same = vec2(0xffffffffu); }
            contacts[t + 4u] = same.x;
            contacts[t + 5u] = same.y;
        }
        n++;
    }
    return n;
}

@compute @workgroup_size(64)
fn meet(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    let nb = cubes_along();
    if i >= nb.x * nb.y * nb.z { return; }
    var n = 0u;
    for (var side = 0u; side < 6u; side++) { n += touch(i, side, 0u, false); }
    touches[i] = n;
}

// once `touches` are those before
@compute @workgroup_size(64)
fn list_meets(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * SPAN;
    let nb = cubes_along();
    let all = nb.x * nb.y * nb.z;
    if i >= all { return; }
    if i == 0u { atomicStore(&tally[MEETS], touches[all]); }
    var at = touches[i];
    if touches[i + 1u] == at { return; }
    for (var side = 0u; side < 6u; side++) { at += touch(i, side, at, true); }
}
";

/// Sums of all before each, 256 to a block and the blocks' own after them. `level` is how many, where they start and where the
/// sums of their blocks go.
const SUM: &str = "
var<workgroup> some: array<u32, 256>;

@compute @workgroup_size(256)
fn up(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) l: u32) {
    let g = wg.x + wg.y * WIDE;
    let i = g * 256u + l;
    some[l] = 0u;
    if i < level[0] { some[l] = sums[level[1] + i]; }
    for (var s = 0u; s < 8u; s++) {
        workgroupBarrier();
        if ((l >> s) & 1u) != 0u { some[l] += some[((l >> s) << s) - 1u]; }
    }
    workgroupBarrier();
    if i < level[0] {
        var before = 0u;
        if l > 0u { before = some[l - 1u]; }
        sums[level[1] + i] = before;
    }
    if l == 255u && g * 256u < level[0] { sums[level[2] + g] = some[255]; }
}

@compute @workgroup_size(256)
fn down(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) l: u32) {
    let g = wg.x + wg.y * WIDE;
    let i = g * 256u + l;
    if i < level[0] { sums[level[1] + i] += sums[level[2] + g]; }
}
";

/// Each entry point with what it binds.
const PASSES: &[(&str, &[usize])] = &[
    ("snap", &[P, TRIS]),
    ("turn", &[P, TURNED]),
    ("count", &[P, TRIS, HEADS]),
    ("place", &[P, TRIS, HEADS, PLACED, LIST]),
    ("name", &[P, HEADS, BRICKS, TALLY]),
    ("plan", &[P, TALLY, ARGS]),
    ("raster", &[P, TRIS, BITS, PLANES, HEADS, LIST, BRICKS, TALLY]),
    ("thin", &[P, TRIS, BITS, HEADS, LIST, BRICKS, TALLY]),
    ("between", &[P, BITS, TALLY, SOLID]),
    ("probe", &[WALLS, P, BITS, PLANES, TALLY, SOLID, OPEN]),
    ("gather", &[P, TALLY, OPEN, ASKED, FRESH]),
    ("wall", &[WALLS, P, BITS, TALLY, ASKED, SHUT, FRESH]),
    ("unlock", &[P, TALLY, OPEN, SHUT, FREED]),
    ("clear", &[P, BITS, TALLY, FREED, FRESH]),
    ("bury", &[P, BITS, BELOW]),
    ("tell", &[P, BITS, FIRST]),
    ("runs", &[P, BITS, TALLY, FIRST, LOWS, ENDS, ROWS]),
    ("hook", &[P, TALLY, FIRST, LOWS, ENDS, ROWS, GROUP]),
    ("jump", &[TALLY, GROUP]),
    ("join", &[P, TALLY, FIRST, LOWS, ENDS, ROWS, GROUP]),
    ("settle", &[P, TALLY, LOWS, ENDS, ROWS, GROUP, SIZES, STATE]),
    ("sound", &[P, TALLY, BELOW, LOWS, ENDS, ROWS, GROUP, DEEP, STATE]),
    ("judge", &[P, TALLY, GROUP, SIZES, DEEP, STATE]),
    ("choose", &[TALLY, GROUP, STATE, PICK, ORDER]),
    ("pack", &[P, TALLY, GROUP, STATE, PICK, ORDER, KEYS, VALS]),
    ("tick", &[P, TALLY, KEYS, HIST, LEVEL]),
    ("scatter", &[P, TALLY, KEYS, VALS, KEYS2, VALS2, HIST, LEVEL]),
    ("measure", &[TALLY, LOWS, ENDS, GROUP, KEYS, VALS, BEFORE, STARTS]),
    ("part", &[TALLY, SIZES, STARTS, PARTS]),
    ("part_run", &[TALLY, LOWS, ROWS, KEYS, VALS, BEFORE, STARTS, PART_RUNS]),
    ("decide", &[P, TALLY, STATE, STARTS, COUNTS]),
    ("fill", &[P, BITS, TALLY, LOWS, ENDS, ROWS, GROUP, STATE]),
    ("sort", &[P, BITS, TALLY, CUBES, MIXED, PIECES]),
    ("cut", &[P, BITS, TALLY, LABELS, MIXED, PIECES]),
    ("number", &[P, CUBES, PIECES]),
    ("meet", &[P, CUBES, LABELS, TOUCHES, CONTACTS]),
    ("list_meets", &[P, TALLY, CUBES, LABELS, TOUCHES, CONTACTS]),
    ("up", &[SUMS, LEVEL]),
    ("down", &[SUMS, LEVEL]),
];

pub(super) fn source() -> String {
    let bound: String = BINDINGS.iter().map(|(name, n, how, what)| format!("@group(0) @binding({n}) var{how} {}: {what};\n", name.to_lowercase())).collect();
    let counted: String = COUNTED.iter().enumerate().map(|(i, name)| format!("const {name} = {i}u;\n")).collect();
    let cubes = format!("const ONE = {}u;\nconst FULL = {}u;\nconst DEAD = {}u;\nconst OUTSIDE = {}u;\n", Cubes::ONE, Cubes::SOLID, Cubes::DEAD, crate::fine::OUTSIDE);
    format!("enable wgpu_ray_query;\n{bound}{counted}const WIDE = {WIDE}u;\nconst SPAN = {}u;\n{cubes}{HEAD}{RASTER}{EXACT}{CLIP}{OVERLAP}{COVER}{THIN}{STEPS}{PARTED}{SUM}", 64 * WIDE)
}

/// How gaps are looked for, see [`crate::fine`].
pub(crate) struct Gaps {
    /// Of the square that must go through, in lines, and where its least corner may be.
    pub side: usize,
    pub low: usize,
    pub high: usize,
    /// The lines a run is ruled out by.
    pub probes: Vec<u32>,
    pub offs: [f32; 8],
    pub fars: [f32; 8],
}

/// Which free groups are filled.
pub(crate) struct Fill<'a> {
    /// By column, its voxels under the ground, of which the top `depth` are made solid.
    pub below: &'a [u32],
    pub depth: usize,
    /// Whether those that do not reach the top layer are.
    pub closed: bool,
    /// Only those of such from which enough lines end so, or enough of which is under the ground.
    pub sealed: Option<Sealed<'a>>,
    /// Those of fewer voxels are, too.
    pub crumb: u32,
}

pub(crate) struct Sealed<'a> {
    pub drawn: &'a Scene<'a>,
    pub far: f32,
    /// Of `lines`.
    pub need: u32,
    pub lines: u32,
    pub under: f32,
}

#[derive(Default)]
pub(crate) struct Steps<'a> {
    /// Samples of 64 of a side that make a voxel solid, 0 for any touch.
    pub need: u32,
    /// How wide the lines are that make a thin layer, as [`Grid::rasterise_thin`] has them, in place of that; 0 for none.
    pub thin: f32,
    pub sides: bool,
    /// Triangles are put to 64ths of a unit first, and those within this of a voxel's side and along it behind it.
    pub snap: Option<f32>,
    /// Whether a scene of the triangles is wanted, which gaps and sealed spaces need.
    pub walls: bool,
    pub gaps: Option<Gaps>,
    pub fill: Option<Fill<'a>>,
    /// Whether the pieces of the free space are, too.
    pub pieces: bool,
}

/// The free space in pieces.
pub(crate) struct Parts {
    pub cubes: Cubes,
    /// Where they touch, as [`crate::fine`] has them.
    pub contacts: Vec<[u64; 3]>,
    pub space: Space,
}

/// How many of each there were: solid runs, those not shut by the first lines, open ones, runs of free voxels, spaces lines were
/// cast from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    pub solid: u32,
    pub maybe: u32,
    pub open: u32,
    pub free: u32,
    pub spaces: u32,
}

/// Room for what counts are only known on the GPU, which grows when it was too little.
#[derive(Clone, Copy)]
struct Room {
    list: usize,
    solid: usize,
    open: usize,
    fresh: usize,
    free: usize,
    sorted: usize,
    mixed: usize,
    contacts: usize,
}

impl Room {
    fn grow(&mut self, to: &Self) {
        let Self { list, solid, open, fresh, free, sorted, mixed, contacts } = self;
        for (had, to) in [(list, to.list), (solid, to.solid), (open, to.open), (fresh, to.fresh), (free, to.free), (sorted, to.sorted), (mixed, to.mixed), (contacts, to.contacts)] {
            *had = (*had).max(to);
        }
    }
}

const SPACES_MOST: usize = 1 << (4 * DIGITS);

/// The buffers of one run, kept for the next.
pub(super) struct Work {
    buffers: Vec<Option<wgpu::Buffer>>,
    args: Option<wgpu::Buffer>,
    read: Option<wgpu::Buffer>,
    room: Room,
}

impl Default for Work {
    fn default() -> Self {
        let room = Room { list: 1 << 20, solid: 1 << 22, open: 1 << 17, fresh: 1 << 18, free: 1 << 21, sorted: 1 << 19, mixed: 3 << 14, contacts: 5 << 19 };
        Self { buffers: vec![None; BINDINGS.len()], args: None, read: None, room }
    }
}

pub(super) struct Passes(Vec<wgpu::ComputePipeline>);

impl Passes {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = super::module(device, source());
        let make = |(name, _): &(&'static str, &[usize])| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(*name),
                layout: None,
                module: &module,
                entry_point: Some(*name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        use rayon::prelude::*;
        Self(PASSES.par_iter().map(make).collect())
    }

    pub fn names(&self) -> impl Iterator<Item = (&wgpu::ComputePipeline, &'static str)> {
        self.0.iter().zip(PASSES.iter().map(|p| p.0))
    }
}

/// Where the sums of each level of `n` start, and the words they all take.
fn levels(n: usize) -> (Vec<[u32; 3]>, usize) {
    let (mut out, mut at, mut n) = (Vec::new(), 0, n);
    loop {
        out.push([n as u32, at as u32, (at + n) as u32]);
        at += n;
        if n <= BLOCK {
            return (out, at + 1);
        }
        n = n.div_ceil(BLOCK);
    }
}

/// How many workgroups a pass has.
#[derive(Clone, Copy)]
enum Groups {
    For(usize),
    /// As many as [`ARGS`] has there.
    At(u64),
}

struct Recorder<'a> {
    gpu: &'a Gpu,
    buffers: Vec<Option<wgpu::Buffer>>,
    walls: Option<&'a wgpu::Tlas>,
    args: &'a wgpu::Buffer,
}

impl Recorder<'_> {
    /// Runs entry point `name`; `swapped` binds other buffers in the place of its own.
    fn run(&self, pass: &mut wgpu::ComputePass, name: &str, groups: Groups, swapped: &[(usize, &wgpu::Buffer)]) {
        let i = PASSES.iter().position(|p| p.0 == name).expect("a pass");
        let pipeline = &self.gpu.voxels.0[i];
        let entries: Vec<_> = PASSES[i]
            .1
            .iter()
            .map(|&b| {
                let resource = if b == WALLS {
                    self.walls.expect("walls are made").as_binding()
                } else {
                    let own = || if b == ARGS { self.args } else { self.buffers[b].as_ref().expect("a buffer") };
                    swapped.iter().find(|s| s.0 == b).map_or_else(own, |s| s.1).as_entire_binding()
                };
                wgpu::BindGroupEntry { binding: b as u32, resource }
            })
            .collect();
        let bind = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &pipeline.get_bind_group_layout(0), entries: &entries });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[]);
        self.gpu.timed(pass, pipeline, |pass| match groups {
            Groups::For(n) if n <= WIDE => pass.dispatch_workgroups(n as u32, 1, 1),
            Groups::For(n) => pass.dispatch_workgroups(WIDE as u32, n.div_ceil(WIDE) as u32, 1),
            Groups::At(slot) => pass.dispatch_workgroups_indirect(self.args, 12 * slot),
        });
    }

    fn of(&self, b: usize) -> &wgpu::Buffer {
        self.buffers[b].as_ref().expect("a buffer")
    }

    /// Makes each of the first `n` of `b` the sum of all before it.
    fn sum(&self, pass: &mut wgpu::ComputePass, b: usize, n: usize) {
        let made: Vec<_> = levels(n).0.into_iter().map(|l| (l[0] as usize, self.gpu.storage(bytemuck::cast_slice(&l)))).collect();
        for (n, l) in &made {
            self.run(pass, "up", Groups::For(n.div_ceil(BLOCK)), &[(SUMS, self.of(b)), (LEVEL, l)]);
        }
        for (n, l) in made.iter().rev().skip(1) {
            self.run(pass, "down", Groups::For(n.div_ceil(BLOCK)), &[(SUMS, self.of(b)), (LEVEL, l)]);
        }
    }
}

const BRICKED: u64 = 0;
const SOLIDS: u64 = 1;
const OPENS: u64 = 2;
const FRESHES: u64 = 3;
const FREES: u64 = 4;
const SORTED: u64 = 5;
const SPACES: u64 = 6;
const MIXES: u64 = 7;

/// The acceleration structure of walls met from either side, each triangle followed by itself turned, as [`crate::fine`] has them: a line
/// along an edge, or one that meets two at once, may end otherwise in any other.
struct Walls {
    tlas: wgpu::Tlas,
    blas: wgpu::Blas,
    size: wgpu::BlasTriangleGeometrySizeDescriptor,
}

impl Gpu {
    /// Marks the voxels of `grid`, which has none yet, that `tris` block as [`Grid::rasterise`] or [`Grid::rasterise_thin`] does, then does what `how` asks for. None,
    /// with the grid as it was, where the GPU has no room for that or the grid is none for it.
    pub(crate) fn voxelise(&self, grid: &Grid, tris: &[Tri], how: &Steps) -> Option<(Option<Scene<'_>>, Found, Option<Parts>)> {
        let [nx, ny, nz] = grid.dims;
        let voxels = nx * ny * nz;
        let further = how.gaps.is_some() || how.fill.is_some() || how.pieces;
        let cast = how.gaps.is_some() || how.fill.as_ref().is_some_and(|f| f.sealed.is_some());
        if voxels > u32::MAX as usize || tris.is_empty() || tris.len() > 1 << 28 || further && (nx % 32 != 0 || ny % 8 != 0 || nz % 8 != 0) || cast && !how.walls {
            return None;
        }
        let limits = self.device.limits();
        let most = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size) as usize;
        if size_of_val(tris) > most {
            return None;
        }
        let vertices = {
            let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | if how.walls { wgpu::BufferUsages::BLAS_INPUT } else { wgpu::BufferUsages::empty() };
            self.try_make(|| self.alloc(size_of_val(tris), usage))?
        };
        self.queue.write_buffer(&vertices, 0, bytemuck::cast_slice(tris));
        let walls = how.walls.then(|| self.room(|| self.walls_for(tris.len())));
        let planes: Vec<f32> = (0..3).flat_map(|k| (0..grid.dims[k]).map(move |v| grid.origin[k] + v as f32 * grid.size)).collect();
        let planes = self.storage(bytemuck::cast_slice(&planes));
        let below = self.storage(bytemuck::cast_slice(how.fill.as_ref().map_or(&[][..], |f| f.below)));

        let mut build = walls.as_ref().map(|w| &w.0);
        loop {
            let done = self.once(grid, tris.len(), how, [&vertices, &planes, &below], walls.as_ref().map(|w| &w.0), build.take(), most)?;
            match done {
                Ok((found, parts)) => {
                    let scene = walls.map(|(w, hold): (Walls, Hold)| {
                        let after = (2 * tris.len() as u32, 2 * tris.len() as u32);
                        Scene { gpu: self, tlas: w.tlas, targets: self.storage(bytemuck::cast_slice(&[crate::sight::NONE])), starts: [(0, 0), after, after], _hold: hold }
                    });
                    return Some((scene, found, parts));
                }
                Err(None) => return None,
                Err(Some(room)) => self.work().room.grow(&room),
            }
        }
    }

    fn work(&self) -> std::sync::MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Leaves next to no room for what the next run finds.
    #[cfg(test)]
    pub(crate) fn cramp(&self) {
        let mut work = self.work.lock().unwrap();
        *work = Work::default();
        work.room = Room { list: BLOCK, solid: BLOCK, open: BLOCK, fresh: BLOCK, free: BLOCK, sorted: BLOCK, mixed: BLOCK, contacts: BLOCK };
    }

    /// What `make` allocates, or None when there is no memory for it.
    fn try_make<T>(&self, make: impl Fn() -> T) -> Option<T> {
        for wait in 0..20 {
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let made = make();
            let full = pollster::block_on(scope.pop()).is_some();
            self.check_lost();
            if !full {
                return Some(made);
            }
            drop(made);
            self.device.poll(wgpu::PollType::Poll).expect("GPU device lost");
            std::thread::sleep(std::time::Duration::from_millis(5 * wait));
        }
        None
    }

    fn walls_for(&self, tris: usize) -> Walls {
        let size = wgpu::BlasTriangleGeometrySizeDescriptor {
            vertex_format: wgpu::VertexFormat::Float32x3,
            vertex_count: 3 * tris as u32,
            index_format: Some(wgpu::IndexFormat::Uint32),
            index_count: Some(6 * tris as u32),
            flags: wgpu::AccelerationStructureGeometryFlags::OPAQUE,
        };
        let how = (wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE, wgpu::AccelerationStructureUpdateMode::Build);
        let blas = self.device.create_blas(&wgpu::CreateBlasDescriptor { label: None, flags: how.0, update_mode: how.1 }, wgpu::BlasGeometrySizeDescriptors::Triangles { descriptors: vec![size.clone()] });
        let mut tlas = self.device.create_tlas(&wgpu::CreateTlasDescriptor { label: None, flags: how.0, update_mode: how.1, max_instances: 1 });
        let place = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        tlas[0] = Some(wgpu::TlasInstance::new(&blas, place, 0, 1, 0, wgpu::AccelerationStructureInstanceFlags::empty()));
        Walls { tlas, blas, size }
    }

    /// One try: None without the memory, otherwise what was found, or the room there should have been, if that would help.
    #[allow(clippy::too_many_arguments)] // one run's inputs
    fn once(&self, grid: &Grid, tris: usize, how: &Steps, [vertices, planes, below]: [&wgpu::Buffer; 3], walls: Option<&Walls>, build: Option<&Walls>, most: usize) -> Option<Result<(Found, Option<Parts>), Option<Room>>> {
        let [nx, ny, nz] = grid.dims;
        let (words, rows) = (grid.words_len(), ny * nz);
        let bricks: usize = grid.dims.map(|d| d.div_ceil(8)).iter().product();
        // the buffers are the next run's once this one's work is submitted, which the GPU does in order
        let mut own = self.work();
        let work = &mut *own;
        work.room.list = work.room.list.max(tris * 2);
        let room = work.room;
        let sums = |n: usize| 4 * levels(n).1;
        let blocks = room.sorted / BLOCK;
        let sealed = how.fill.as_ref().and_then(|f| f.sealed.as_ref());
        // bytes of each, and whether it starts as zeros
        let mut sizes: Vec<(usize, usize, bool)> = vec![(BITS, 4 * words, true), (HEADS, sums(bricks + 1), true), (PLACED, 4 * bricks, true), (LIST, 8 * room.list, false), (BRICKS, 4 * bricks, false), (TALLY, 64, true)];
        if build.is_some() {
            sizes.push((TURNED, 24 * tris, false));
        }
        if how.gaps.is_some() {
            sizes.extend([(SOLID, 8 * room.solid, false), (OPEN, 8 * room.open, false), (ASKED, 4 * words, true), (SHUT, 4 * words, true), (FREED, 4 * words, true), (FRESH, 8 * room.fresh, false)]);
        }
        if how.fill.is_some() {
            sizes.push((FIRST, sums(rows + 1), true));
            sizes.extend([LOWS, ENDS, ROWS, GROUP].map(|b| (b, 4 * room.free, false)));
            sizes.extend([SIZES, DEEP, STATE].map(|b| (b, 4 * room.free, true)));
        }
        if sealed.is_some() {
            sizes.extend([PICK, ORDER].map(|b| (b, sums(room.free + 1), true)));
            sizes.extend([KEYS, VALS, KEYS2, VALS2].map(|b| (b, 4 * room.sorted, false)));
            sizes.extend([(HIST, sums(16 * blocks), false), (BEFORE, sums(room.sorted), true), (STARTS, 8 * SPACES_MOST, false), (PARTS, 20 * SPACES_MOST, true), (PART_RUNS, 12 * room.sorted, false), (COUNTS, 4 * SPACES_MOST, false)]);
        }
        let cubes: usize = grid.dims.map(|d| d / 8).iter().product();
        if how.pieces {
            sizes.extend([(CUBES, 8 * (cubes + 1), false), (LABELS, 1024 * room.mixed, false), (MIXED, 4 * room.mixed, false), (PIECES, sums(cubes + 1), true), (TOUCHES, sums(cubes + 1), true), (CONTACTS, 24 * room.contacts, false)]);
        }
        if sizes.iter().any(|s| s.1 > most) {
            return None;
        }
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        for &(b, bytes, _) in &sizes {
            if work.buffers[b].as_ref().is_none_or(|w| w.size() < bytes as u64) {
                work.buffers[b] = None;
                work.buffers[b] = Some(self.try_make(|| self.alloc(bytes, if b == TURNED { storage | wgpu::BufferUsages::BLAS_INPUT } else { storage }))?);
            }
        }
        if work.args.is_none() {
            work.args = Some(self.try_make(|| self.alloc(12 * 8, storage | wgpu::BufferUsages::INDIRECT))?);
        }
        let parts: [(usize, usize); 3] = [(CUBES, 8 * (cubes + 1)), (LABELS, 1024 * room.mixed), (CONTACTS, 24 * room.contacts)];
        let bytes = 64 + 4 * words + if how.pieces { parts.iter().map(|p| p.1).sum() } else { 0 };
        if work.read.as_ref().is_none_or(|r| r.size() < bytes as u64) {
            work.read = None;
            work.read = Some(self.try_make(|| self.alloc(bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST))?);
        }
        let read = &work.read.take().expect("made");

        let gaps = how.gaps.as_ref();
        let fill = how.fill.as_ref();
        let flags = u32::from(how.snap.is_some()) | u32::from(how.snap.is_some_and(|f| f > 0.0)) << 1 | u32::from(fill.is_some_and(|f| f.closed)) << 2 | u32::from(sealed.is_some()) << 3 | u32::from(how.sides) << 4;
        let [ox, oy, oz] = grid.origin.map(f32::to_bits);
        let mut params = vec![ox, oy, oz, grid.size.to_bits(), nx as u32, ny as u32, nz as u32, how.need, 0, tris as u32, flags, how.snap.unwrap_or(0.0).to_bits()];
        params.extend(gaps.map_or([0; 4], |g| [g.side, g.low, g.high, g.probes.len()].map(|v| v as u32)));
        params.extend([fill.map_or(0, |f| f.crumb), sealed.map_or(0.0, |s| s.under).to_bits(), sealed.map_or(0, |s| s.need), fill.map_or(0, |f| f.depth as u32)]);
        params.extend([room.list, room.solid, room.open, room.fresh, room.free, room.sorted, SPACES_MOST, bricks, room.mixed, room.contacts].map(|v| v as u32));
        params.push(how.thin.to_bits());
        params.extend(gaps.map_or([0.0; 8], |g| g.offs).map(f32::to_bits));
        params.extend(gaps.map_or([0.0; 8], |g| g.fars).map(f32::to_bits));
        params.extend(gaps.map_or(&[][..], |g| &g.probes));
        params.resize(31 + 16 + 64, 0);

        let mut buffers = work.buffers.clone();
        (buffers[P], buffers[TRIS], buffers[PLANES], buffers[BELOW]) = (Some(self.storage(bytemuck::cast_slice(&params))), Some(vertices.clone()), Some(planes.clone()), Some(below.clone()));
        let args = work.args.as_ref().expect("made");
        let r = Recorder { gpu: self, buffers, walls: walls.map(|w| &w.tlas), args };
        let each = |n: usize| Groups::For(n.div_ceil(64));

        let (mut enc, mut before) = (self.device.create_command_encoder(&Default::default()), Vec::new());
        for &(b, bytes, _) in sizes.iter().filter(|s| s.2) {
            enc.clear_buffer(r.of(b), 0, Some(bytes as u64));
        }
        {
            let p = &mut enc.begin_compute_pass(&Default::default());
            if how.snap.is_some() {
                r.run(p, "snap", each(tris), &[]);
            }
            if build.is_some() {
                r.run(p, "turn", each(tris), &[]);
            }
            r.run(p, "count", each(tris), &[]);
            r.sum(p, HEADS, bricks + 1);
            r.run(p, "place", each(tris), &[]);
            r.run(p, "name", each(bricks), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, if how.thin > 0.0 { "thin" } else { "raster" }, Groups::At(BRICKED), &[]);
        }
        if let Some(w) = build {
            let entry = wgpu::BlasBuildEntry {
                blas: &w.blas,
                geometry: wgpu::BlasGeometries::TriangleGeometries(vec![wgpu::BlasTriangleGeometry {
                    size: &w.size,
                    vertex_buffer: vertices,
                    first_vertex: 0,
                    vertex_stride: 12,
                    index_buffer: Some(r.of(TURNED)),
                    first_index: Some(0),
                    transform_buffer: None,
                    transform_buffer_offset: None,
                }]),
            };
            // what building takes besides is allocated as it is recorded
            let walls = self.try_make(|| {
                let mut enc = self.device.create_command_encoder(&Default::default());
                self.timed_as(&mut enc, "build walls", |enc| enc.build_acceleration_structures([&entry], [&w.tlas]));
                enc.finish()
            })?;
            before = vec![std::mem::replace(&mut enc, self.device.create_command_encoder(&Default::default())).finish(), walls];
        }
        if gaps.is_some() {
            let p = &mut enc.begin_compute_pass(&Default::default());
            r.run(p, "between", each(words), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, "probe", Groups::At(SOLIDS), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, "gather", Groups::At(OPENS), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, "wall", Groups::At(FRESHES), &[]);
            r.run(p, "unlock", Groups::At(OPENS), &[]);
            r.run(p, "clear", Groups::At(FRESHES), &[]);
        }
        if let Some(f) = fill {
            let p = &mut enc.begin_compute_pass(&Default::default());
            if f.depth > 0 && !f.below.is_empty() {
                r.run(p, "bury", each(nx * ny), &[]);
            }
            r.run(p, "tell", each(rows), &[]);
            r.sum(p, FIRST, rows + 1);
            r.run(p, "runs", each(rows), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, "hook", Groups::At(FREES), &[]);
            for _ in 0..8 {
                r.run(p, "jump", Groups::At(FREES), &[]);
            }
            r.run(p, "join", Groups::At(FREES), &[]);
            r.run(p, "settle", Groups::At(FREES), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            if sealed.is_some_and(|s| s.under > 0.0) {
                r.run(p, "sound", Groups::At(FREES), &[]);
            }
            r.run(p, "judge", Groups::At(FREES), &[]);
            if let Some(s) = sealed {
                r.run(p, "choose", Groups::At(FREES), &[]);
                r.sum(p, PICK, room.free + 1);
                r.sum(p, ORDER, room.free + 1);
                r.run(p, "pack", Groups::At(FREES), &[]);
                r.run(p, "plan", Groups::For(1), &[]);
                for d in 0..DIGITS {
                    let shift = self.storage(bytemuck::cast_slice(&[4 * d as u32, 0, 0, 0]));
                    let [from, to] = [[KEYS, VALS], [KEYS2, VALS2]].map(|b| b.map(|b| r.of(b)));
                    let ([k, v], [k2, v2]) = if d % 2 == 0 { (from, to) } else { (to, from) };
                    r.run(p, "tick", Groups::For(blocks), &[(KEYS, k), (LEVEL, &shift)]);
                    r.sum(p, HIST, 16 * blocks);
                    r.run(p, "scatter", Groups::For(blocks), &[(KEYS, k), (VALS, v), (KEYS2, k2), (VALS2, v2), (LEVEL, &shift)]);
                }
                r.run(p, "measure", Groups::At(SORTED), &[]);
                r.sum(p, BEFORE, room.sorted);
                r.run(p, "part", Groups::At(SPACES), &[]);
                r.run(p, "part_run", Groups::At(SORTED), &[]);
                let asked = self.storage(bytemuck::cast_slice(&[ox, oy, oz, grid.size.to_bits(), ny as u32, s.far.to_bits(), s.need, s.lines]));
                let bound = [r.walls.expect("walls are made").as_binding(), s.drawn.tlas.as_binding()].into_iter().chain([r.of(PARTS), r.of(COUNTS), r.of(PART_RUNS), &asked].map(|b| b.as_entire_binding()));
                let entries: Vec<_> = bound.enumerate().map(|(i, resource)| wgpu::BindGroupEntry { binding: i as u32, resource }).collect();
                let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.sealed.get_bind_group_layout(0), entries: &entries });
                p.set_pipeline(&self.sealed);
                p.set_bind_group(0, &bind, &[]);
                self.timed(p, &self.sealed, |p| p.dispatch_workgroups_indirect(args, 12 * SPACES));
                r.run(p, "decide", Groups::At(SPACES), &[]);
            }
            r.run(p, "fill", Groups::At(FREES), &[]);
        }
        if how.pieces {
            let p = &mut enc.begin_compute_pass(&Default::default());
            r.run(p, "sort", each(cubes), &[]);
            r.run(p, "plan", Groups::For(1), &[]);
            r.run(p, "cut", Groups::At(MIXES), &[]);
            r.sum(p, PIECES, cubes + 1);
            r.run(p, "number", each(cubes + 1), &[]);
            r.run(p, "meet", each(cubes), &[]);
            r.sum(p, TOUCHES, cubes + 1);
            r.run(p, "list_meets", each(cubes), &[]);
        }
        enc.copy_buffer_to_buffer(r.of(TALLY), 0, read, 0, 64);
        enc.copy_buffer_to_buffer(r.of(BITS), 0, read, 64, 4 * words as u64);
        if how.pieces {
            let mut at = 64 + 4 * words;
            for (b, bytes) in parts {
                enc.copy_buffer_to_buffer(r.of(b), 0, read, at as u64, bytes as u64);
                at += bytes;
            }
        }
        before.push(enc.finish());
        let done = self.queue.submit(before);
        let space = how.pieces.then(|| {
            // these are the caller's from here, the next run makes its own
            let mut take = |b: usize| work.buffers[b].take().expect("made");
            Space { bits: take(BITS), cubes: take(CUBES), labels: take(LABELS) }
        });
        drop(own);
        read.slice(..bytes as u64).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        self.device.poll(wgpu::PollType::Wait { submission_index: done, timeout: None }).expect("GPU device lost");
        let mapped = read.slice(..bytes as u64).get_mapped_range().expect("mapped");
        let all: &[u32] = bytemuck::cast_slice(&mapped);
        let (tally, rest) = all.split_at(16);
        let (bits, rest) = rest.split_at(words);
        let t: [u32; 16] = std::array::from_fn(|i| tally[i]);
        let ok = t[FAIL] == 0 && t[SETTLED] == 0 && t[12] as usize <= room.contacts;
        if ok {
            grid.or_words(bits);
        }
        let made = (ok && how.pieces).then(|| {
            let (own, rest) = rest.split_at(parts[0].1 / 4);
            let (labels, contacts) = rest.split_at(parts[1].1 / 4);
            let own = Cubes { cubes: bytemuck::cast_slice(own).to_vec(), labels: bytemuck::cast_slice(&labels[..256 * t[11] as usize]).to_vec() };
            (own, bytemuck::cast_slice(&contacts[..6 * t[12] as usize]).to_vec())
        });
        drop(mapped);
        read.unmap();
        self.work().read.get_or_insert_with(|| read.clone());
        if ok {
            let made = made.zip(space).map(|((cubes, contacts), space)| Parts { cubes, contacts, space });
            return Some(Ok((Found { solid: t[2], maybe: t[10], open: t[3], free: t[5], spaces: t[7] }, made)));
        }
        if t[SETTLED] != 0 || t[7] as usize > SPACES_MOST {
            return Some(Err(None));
        }
        let grown = |had: usize, asked: u32| if asked as usize > had { (asked as usize + asked as usize / 4).next_multiple_of(BLOCK) } else { had };
        Some(Err(Some(Room {
            list: grown(room.list, t[0]),
            solid: grown(room.solid, t[2]),
            open: grown(room.open, t[3]),
            fresh: grown(room.fresh, t[4]),
            free: grown(room.free, t[5]),
            sorted: grown(room.sorted, t[6]),
            mixed: grown(room.mixed, t[11]),
            // not counted right after something else had no room
            contacts: if t[FAIL] == 0 { grown(room.contacts, t[12]) } else { room.contacts },
        })))
    }
}
