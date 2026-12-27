// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The cells solid voxels near free ones are named with, in one submission.

use super::listing::{Cubes, Space};
use super::{Gpu, MAX_GROUPS, pipeline};

const HEAD: &str = "
struct Params { dx: u32, dy: u32, dz: u32, slots: u32, round: u32 }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> cubes: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> cell_of: array<u32>;
// per cube its tile and its place in `names`, or NONE
@group(0) @binding(3) var<storage, read> places: array<vec2<u32>>;
// first cell and how many
@group(0) @binding(4) var<storage, read> tiles: array<vec2<u32>>;
@group(0) @binding(5) var<storage, read> which: array<u32>;
// a cell of the voxel's tile or BARE, and from bit 16 the round that named it
@group(0) @binding(6) var<storage, read_write> names: array<atomic<u32>>;
const B = 8u;
const ROW = 65535u;
const NONE = 0xffffffffu;
const BARE = 0xffffu;
const ONE = 0xffffffffu;
const DEAD = 0xfffffffdu;

fn dims() -> vec3<u32> { return vec3(p.dx, p.dy, p.dz); }

fn cube_of(v: vec3<u32>) -> u32 {
    let c = v / B;
    return c.x + p.dx / B * (c.y + p.dy / B * c.z);
}

fn first_of(id: u32) -> vec3<u32> {
    let nx = p.dx / B;
    let ny = p.dy / B;
    return vec3(id % nx, id / nx % ny, id / (nx * ny)) * B;
}

fn local(v: vec3<u32>) -> u32 {
    let l = v % B;
    return l.x + B * (l.y + B * l.z);
}
";

/// Names a voxel of each cube with its cell, a solid one with that of its tile most about it, by how near and how often;
/// and marks the solid ones between cells that nothing joins there.
const NAME: &str = "
@group(0) @binding(7) var<storage, read> labels: array<u32>;
@group(0) @binding(8) var<storage, read> bits: array<u32>;
@group(0) @binding(9) var<storage, read_write> out: array<atomic<u32>>;

fn cell_at(v: vec3<u32>) -> u32 {
    if any(v >= dims()) { return NONE; }
    let c = cubes[cube_of(v)];
    if c.y == ONE { return cell_of[c.x]; }
    if c.y >= DEAD { return NONE; }
    let at = v.x + p.dx * (v.y + p.dy * v.z);
    if ((bits[at / 32u] >> (at % 32u)) & 1u) != 0u { return NONE; }
    let i = local(v);
    return cell_of[c.x + ((labels[c.y + i / 2u] >> (16u * (i % 2u))) & 0xffffu)];
}

// of 3 x 3 x 3 voxels as bits, those beside `m`
fn beside(m: u32) -> u32 {
    let x = ((m & 0x36db6dbu) << 1u) | ((m & 0x6db6db6u) >> 1u);
    let y = (m & 0xfc7e3fu) << 3u;
    return x | y | ((m & 0x7e3f1f8u) >> 3u) | ((m & 0x3ffffu) << 9u) | (m >> 9u);
}

fn covers(a: u32, b: u32, c: ptr<function, array<u32, 27>>) -> bool {
    for (var i = 0u; i < 27u; i++) {
        if ((a >> i) & 1u) == 0u { continue; }
        var has = false;
        for (var j = 0u; j < 27u; j++) { has = has || (((b >> j) & 1u) != 0u && (*c)[i] == (*c)[j]); }
        if !has { return false; }
    }
    return true;
}

// whether what is about a voxel with more than one cell beside it falls into groups of unlike cells
fn parted(c: ptr<function, array<u32, 27>>) -> bool {
    var sides = array(12u, 14u, 10u, 16u, 4u, 22u);
    var least = NONE;
    var most = 0u;
    for (var s = 0u; s < 6u; s++) {
        least = min(least, (*c)[sides[s]]);
        most = max(most, (*c)[sides[s]] + 1u);
    }
    if most == 0u || most == least + 1u { return false; }
    var free = 0u;
    for (var i = 0u; i < 27u; i++) { if i != 13u && (*c)[i] != NONE { free |= 1u << i; } }
    var reached = 0u;
    var one = 0u;
    for (var s = 0u; s < 6u; s++) {
        let start = 1u << sides[s];
        if (free & start) == 0u || (reached & start) != 0u { continue; }
        var m = start;
        for (var i = 0u; i < 27u; i++) {
            let more = m | (beside(m) & free);
            if more == m { break; }
            m = more;
        }
        reached |= m;
        if one == 0u { one = m; } else if !covers(one, m, c) || !covers(m, one, c) { return true; }
    }
    return false;
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let slot = wg.x + wg.y * ROW;
    if slot >= p.slots { return; }
    let id = which[slot];
    let o = first_of(id);
    let tile = tiles[places[id].x];
    for (var l = li; l < 512u; l += 64u) {
        let v = o + vec3(l % B, l / B % B, l / (B * B));
        let own = cell_at(v);
        if own != NONE {
            atomicStore(&names[512u * slot + l], own - tile.x);
            continue;
        }
        var c: array<u32, 27>;
        var least = NONE;
        var most = 0u;
        for (var i = 0u; i < 27u; i++) {
            // under the lowest wraps past the highest
            c[i] = cell_at(v + vec3(i % 3u, i / 3u % 3u, i / 9u) - 1u);
            least = min(least, c[i]);
            most = max(most, c[i] + 1u);
        }
        var name = BARE;
        if most != 0u && most == least + 1u {
            if least - tile.x < tile.y { name = least - tile.x; }
        } else if most != 0u {
            var best = 0u;
            for (var i = 0u; i < 27u; i++) {
                if c[i] - tile.x >= tile.y || c[i] == NONE { continue; }
                var sum = 0u;
                for (var j = 0u; j < 27u; j++) {
                    if c[j] != c[i] { continue; }
                    let off = u32(j % 3u != 1u) + u32(j / 3u % 3u != 1u) + u32(j / 9u != 1u);
                    sum += select(select(1u, 4u, off == 2u), 16u, off == 1u);
                }
                if sum > best || (sum == best && c[i] - tile.x > name) {
                    best = sum;
                    name = c[i] - tile.x;
                }
            }
            if parted(&c) { atomicOr(&out[256u * p.slots + 16u * slot + l / 32u], 1u << (l % 32u)); }
        }
        atomicStore(&names[512u * slot + l], name);
    }
}
";

/// Names what is bare still with the first voxel beside it in its tile that a round before named.
const FILL: &str = "
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let slot = wg.x + wg.y * ROW;
    if slot >= p.slots { return; }
    let id = which[slot];
    let o = first_of(id);
    let tile = places[id].x;
    for (var l = li; l < 512u; l += 64u) {
        if (atomicLoad(&names[512u * slot + l]) & BARE) != BARE { continue; }
        let v = o + vec3(l % B, l / B % B, l / (B * B));
        for (var s = 0u; s < 6u; s++) {
            var u = v;
            if s % 2u == 0u { u[s / 2u] -= 1u; } else { u[s / 2u] += 1u; }
            if any(u >= dims()) { continue; }
            let there = cube_of(u);
            let at = places[there];
            if at.x != tile { continue; }
            var name = BARE;
            if at.y != NONE {
                let w = atomicLoad(&names[512u * at.y + local(u)]);
                if (w >> 16u) < p.round { name = w & BARE; }
            } else if cubes[there].y == ONE {
                name = cell_of[cubes[there].x] - tiles[tile].x;
            }
            if name != BARE {
                atomicStore(&names[512u * slot + l], name | (p.round << 16u));
                break;
            }
        }
    }
}
";

const PACK: &str = "
struct Params { dx: u32, dy: u32, dz: u32, slots: u32, round: u32 }
@group(0) @binding(0) var<storage, read> p: Params;
@group(0) @binding(1) var<storage, read> names: array<u32>;
@group(0) @binding(2) var<storage, read_write> out: array<u32>;
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let slot = wg.x + wg.y * 65535u;
    if slot >= p.slots { return; }
    for (var l = li; l < 256u; l += 64u) {
        let i = 512u * slot + 2u * l;
        out[256u * slot + l] = (names[i] & 0xffffu) | (names[i + 1u] << 16u);
    }
}
";

/// Every pipeline's shader, in the order of [`Passes`]'s fields.
pub(super) fn sources() -> [String; 3] {
    [format!("{HEAD}{NAME}"), format!("{HEAD}{FILL}"), PACK.to_string()]
}

pub(super) struct Passes {
    name: wgpu::ComputePipeline,
    fill: wgpu::ComputePipeline,
    pack: wgpu::ComputePipeline,
}

impl Passes {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let [name, fill, pack] = sources().map(|s| pipeline(device, s));
        Self { name, fill, pack }
    }

    pub(super) fn names(&self) -> [(&wgpu::ComputePipeline, &'static str); 3] {
        [(&self.name, "naming name"), (&self.fill, "naming fill"), (&self.pack, "naming pack")]
    }
}

const NONE: u32 = u32::MAX;

/// A tile to name the voxels of: its box in cubes, its first cell and how many it has.
pub(crate) type Tile = ([[usize; 3]; 2], u32, u32);

/// The names under way of the voxels of some tiles.
pub(crate) struct Names<'a> {
    gpu: &'a Gpu,
    read: Option<wgpu::Buffer>,
    done: Option<wgpu::SubmissionIndex>,
    /// Per cube its place in what is read, or [`NONE`].
    slots: Vec<u32>,
    named: usize,
}

impl Gpu {
    /// Asks for the names of the voxels of `tiles`, given each piece's cell.
    pub(crate) fn name(&self, free: &Cubes, space: &Space, dims: [usize; 3], tiles: &[Tile], cell_of: &[u32]) -> Names<'_> {
        let nb = dims.map(|d| d / 8);
        let mut places = vec![[NONE; 2]; free.cubes.len()];
        let mut which = Vec::new();
        for (t, ([lo, hi], ..)) in tiles.iter().enumerate() {
            for z in lo[2]..hi[2] {
                for y in lo[1]..hi[1] {
                    for id in (lo[0]..hi[0]).map(|x| x + nb[0] * (y + nb[1] * z)) {
                        let mixed = !matches!(free.cubes[id][1], Cubes::ONE | Cubes::DEAD);
                        places[id] = [t as u32, if mixed { which.len() as u32 } else { NONE }];
                        which.extend(mixed.then_some(id as u32));
                    }
                }
            }
        }
        let slots: Vec<u32> = places.iter().map(|p| p[1]).collect();
        let named = which.len();
        if named == 0 {
            return Names { gpu: self, read: None, done: None, slots, named };
        }
        use wgpu::BufferUsages as U;
        let [dx, dy, dz] = dims.map(|d| d as u32);
        let params = [0, 1, 2].map(|round: u32| self.storage(bytemuck::cast_slice(&[dx, dy, dz, named as u32, round])));
        let table: Vec<[u32; 2]> = tiles.iter().map(|t| [t.1, t.2]).collect();
        let [cell_of, places, table, which] = [cell_of, bytemuck::cast_slice(&places), bytemuck::cast_slice(&table), &which].map(|b: &[u32]| self.storage(bytemuck::cast_slice(b)));
        let bytes = named * Names::WORDS * 4;
        let names = self.buffer(named * 2048, U::STORAGE);
        let out = self.buffer(bytes, U::STORAGE | U::COPY_SRC);
        let read = self.buffer(bytes, U::MAP_READ | U::COPY_DST);
        let bind = |p: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<_> = buffers.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect();
            self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &p.get_bind_group_layout(0), entries: &entries })
        };
        let n = &self.naming;
        let passes = [
            (&n.name, bind(&n.name, &[&params[0], &space.cubes, &cell_of, &places, &table, &which, &names, &space.labels, &space.bits, &out])),
            (&n.fill, bind(&n.fill, &[&params[1], &space.cubes, &cell_of, &places, &table, &which, &names])),
            (&n.fill, bind(&n.fill, &[&params[2], &space.cubes, &cell_of, &places, &table, &which, &names])),
            (&n.pack, bind(&n.pack, &[&params[0], &names, &out])),
        ];
        let mut enc = self.device.create_command_encoder(&Default::default());
        for (pipeline, group) in &passes {
            let mut p = enc.begin_compute_pass(&Default::default());
            p.set_pipeline(pipeline);
            p.set_bind_group(0, group, &[]);
            self.timed(&mut p, pipeline, |p| p.dispatch_workgroups(named.min(MAX_GROUPS) as u32, named.div_ceil(MAX_GROUPS) as u32, 1));
        }
        enc.copy_buffer_to_buffer(&out, 0, &read, 0, bytes as u64);
        let done = self.queue.submit([enc.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        Names { gpu: self, read: Some(read), done, slots, named }
    }
}

impl Names<'_> {
    /// Words per cube: its voxels' names two to a word, then a bit each for those between cells.
    const WORDS: usize = 256 + 16;

    /// Calls `f` once they are there, with what gives a cube's: the names, [`u16::MAX`] for none, and which are between cells.
    pub(crate) fn with<T>(self, f: impl for<'r> FnOnce(&'r (dyn Fn(usize) -> Option<(&'r [u16], &'r [u32])> + Sync)) -> T) -> T {
        let Some(read) = &self.read else { return f(&|_| None) };
        self.gpu.device.poll(wgpu::PollType::Wait { submission_index: self.done.clone(), timeout: None }).expect("GPU device lost");
        let mapped = read.slice(..).get_mapped_range().expect("mapped");
        let words: &[u32] = bytemuck::cast_slice(&mapped);
        f(&|cube| {
            let slot = (self.slots[cube] != NONE).then_some(self.slots[cube] as usize)?;
            Some((bytemuck::cast_slice(&words[256 * slot..][..256]), &words[256 * self.named + 16 * slot..][..16]))
        })
    }
}
