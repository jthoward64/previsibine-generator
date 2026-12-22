// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ray casting on the GPU's ray tracing hardware.

use std::sync::{Arc, Condvar, Mutex};

use wgpu::util::DeviceExt;

use crate::repair::Door;
use crate::scene::Tri;
use crate::sight::{Eye, FAR, Geometry, Hit, Ray, Seen, Sight, Surfaces};

/// A device that can trace rays, shared by every scene.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    cast: wgpu::ComputePipeline,
    look: wgpu::ComputePipeline,
    count: wgpu::ComputePipeline,
    walk: wgpu::ComputePipeline,
    check: wgpu::ComputePipeline,
    held: Arc<(Mutex<Held>, Condvar)>,
}

/// Scenes and resident sights alive, and how many have been dropped.
#[derive(Default)]
struct Held {
    live: usize,
    gone: u64,
}

/// A claim on GPU memory, given back when dropped.
struct Hold(Arc<(Mutex<Held>, Condvar)>);

impl Drop for Hold {
    fn drop(&mut self) {
        let (held, freed) = &*self.0;
        let mut h = held.lock().expect("held");
        h.live -= 1;
        h.gone += 1;
        freed.notify_all();
    }
}

/// Room a scene or sight leaves for what else the GPU is given meanwhile.
const SPARE: usize = 1 << 28;

const COMMON: &str = "
enable wgpu_ray_query;
@group(0) @binding(0) var scene: acceleration_structure;

// instance masks: one sided, two sided, see-through
const SOLID = 3u;
const CULL_BACK = 0x11u;
const CULL_FRONT = 0x21u;
const LAYERS = 4u;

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
    if (h.kind == 0u) { hits[id.x] = Hit(r.far, 0xffffffffu); } else { hits[id.x] = Hit(h.t, h.instance_custom_data + h.primitive_index); }
}
";

const LOOK: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(1) var<storage, read> eyes: array<Eye>;
@group(0) @binding(2) var<storage, read_write> seen: array<Seen>;
@group(0) @binding(3) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> targets: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = arrayLength(&dirs);
    if (id.x >= n || id.y >= arrayLength(&eyes)) { return; }
    let e = eyes[id.y];
    let d = dirs[id.x].xyz;
    let dir = vec3(dot(e.x.xyz, d), dot(e.y.xyz, d), dot(e.z.xyz, d));
    var s = Seen(FAR, 0xffffffffu, FAR, 0xffffffffu);
    let a = nearest(e.at.xyz, dir, CULL_BACK, SOLID, 0.0, FAR);
    if (a.kind != 0u) {
        s.t = a.t;
        s.tgt = targets[a.instance_custom_data + a.primitive_index];
    }
    // each ray keeps one see-through layer, neighbouring rays different ones
    var near = 0.0;
    for (var layer = 0u; layer <= id.x % LAYERS; layer++) {
        let b = nearest(e.at.xyz, dir, CULL_BACK, 4u, near, s.t);
        if (b.kind == 0u) { break; }
        s.soft_t = b.t;
        s.soft = targets[b.instance_custom_data + b.primitive_index];
        near = b.t + max(0.01, b.t * 1e-5);
        if (near >= s.t) { break; }
    }
    if (nearest(e.at.xyz, dir, CULL_FRONT, 1u, 0.0, s.t).kind != 0u) { s.t = -s.t; }
    seen[id.y * n + id.x] = s;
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

const NONE = 0xffffffffu;
const MAX_HOPS = 1000000u;

fn turned(e: u32, d: u32) -> vec3<f32> {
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
@group(0) @binding(8) var<storage, read> starts: array<u32>;
// per door slot: aimed, through, then low and high x and y as ordered bits
@group(0) @binding(9) var<storage, read_write> uses: array<atomic<u32>>;

fn ordered(f: f32) -> u32 {
    let b = bitcast<u32>(f);
    return select(b | 0x80000000u, ~b, (b & 0x80000000u) != 0u);
}

// params: first eye, eyes
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = arrayLength(&dirs);
    if (id.x >= n || id.y >= params[1]) { return; }
    let e = params[0] + id.y;
    var cell = starts[e];
    if (cell == NONE) { return; }
    var dir = turned(e, id.x);
    let at = eyes[e].at.xyz;
    let end = abs(seen[index[e] * n + id.x].t);
    for (var hop = 0u; hop < MAX_HOPS; hop++) {
        let o = exit(cell, at, dir);
        let up = select(0u, 1u, dir[o.k] > 0.0);
        let q = door(cell, o.k, up, o.x);
        if (q == NONE) { return; }
        let slot = 6u * (2u * doors[q].portal + up);
        atomicAdd(&uses[slot], 1u);
        if (o.t >= end) { return; }
        atomicAdd(&uses[slot + 1u], 1u);
        atomicMin(&uses[slot + 2u], ordered(o.x.x));
        atomicMin(&uses[slot + 3u], ordered(o.x.y));
        atomicMax(&uses[slot + 4u], ordered(o.x.x));
        atomicMax(&uses[slot + 5u], ordered(o.x.y));
        cell = doors[q].to;
    }
}
";

const CHECK: &str = "
// eye, start cell, then the range of its targets in filters, or NONE for every target it sees
@group(0) @binding(8) var<storage, read> checks: array<vec4<u32>>;
@group(0) @binding(9) var<storage, read> filters: array<u32>;
// per cell, words of target bits
@group(0) @binding(10) var<storage, read> lists: array<u32>;
// per cell, voxel low then high corner
@group(0) @binding(11) var<storage, read> vboxes: array<u32>;
// per node: axis (3 for a leaf), plane or cell, first child
@group(0) @binding(12) var<storage, read> tree: array<u32>;
// origin, voxel size, reach in voxels
@group(0) @binding(13) var<storage, read> grid: array<f32>;
// targets each check's eye sees
@group(0) @binding(14) var<storage, read_write> ns: array<u32>;
// per pair not reached: check, target, key, distance bits
@group(0) @binding(15) var<storage, read_write> lost: array<vec4<u32>>;
@group(0) @binding(16) var<storage, read_write> lost_n: array<atomic<u32>>;

const TABLE = 2048u;
var<workgroup> table_tgt: array<atomic<u32>, TABLE>;
var<workgroup> table_key: array<atomic<u32>, TABLE>;
var<workgroup> found: atomic<u32>;

fn listed(cell: u32, tg: u32) -> bool {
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

// what repair::Graph::follow would find in the way, as faces * 2 + (ends in a cell not listing it)
fn follow(start: u32, at: vec3<f32>, dir0: vec3<f32>, end: f32, tg: u32) -> u32 {
    var dir = dir0;
    var cell = start;
    var faces = 0u;
    let origin = vec3(grid[0], grid[1], grid[2]);
    let size = grid[3];
    let dims = vec3(params[3], params[4], params[5]);
    for (var hop = 0u; hop < MAX_HOPS; hop++) {
        if (listed(cell, tg)) { return 2u * faces; }
        let o = exit(cell, at, dir);
        if (o.t >= end) { return 2u * faces + 1u; }
        let up = dir[o.k] > 0.0;
        var lo = vec3(vboxes[6u * cell], vboxes[6u * cell + 1u], vboxes[6u * cell + 2u]);
        var hi = vec3(vboxes[6u * cell + 3u], vboxes[6u * cell + 4u], vboxes[6u * cell + 5u]);
        if ((up && hi[o.k] >= dims[o.k]) || (!up && lo[o.k] == 0u)) { return 2u * faces; }
        let q = door(cell, o.k, select(0u, 1u, up), o.x);
        if (q != NONE) { cell = doors[q].to; continue; }
        if (faces == 0u && end - o.t <= grid[4] * size) { return 1u; }
        let u = (o.k + 1u) % 3u;
        let v = (o.k + 2u) % 3u;
        var w = vec3(0u);
        w[u] = clamp(u32(max(floor((o.x.x - origin[u]) / size), 0.0)), lo[u], hi[u] - 1u);
        w[v] = clamp(u32(max(floor((o.x.y - origin[v]) / size), 0.0)), lo[v], hi[v] - 1u);
        w[o.k] = select(lo[o.k] - 1u, hi[o.k], up);
        cell = cell_at(w);
        faces += 1u;
    }
    return 2u * faces;
}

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
    let n = arrayLength(&dirs);
    let at = eyes[e].at.xyz;
    for (var d = lid; d < n; d += 256u) {
        let s = seen[index[e] * n + d];
        let dir = turned(e, d);
        for (var slot = 0u; slot < 2u; slot++) {
            let tg = select(s.tgt, s.soft, slot == 1u);
            if (tg == NONE || !wanted(ch, tg)) { continue; }
            let h = slot_of(tg);
            // nothing beats reaching it, and which ray did then does not matter
            if ((atomicLoad(&table_key[h]) >> 11u) == 0u) { continue; }
            let cost = follow(ch.y, at, dir, select(abs(s.t), s.soft_t, slot == 1u), tg);
            atomicMin(&table_key[h], (cost << 11u) | (2u * d + slot));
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
        let s = seen[index[e] * n + ((key & 2047u) >> 1u)];
        let t = select(abs(s.t), s.soft_t, (key & 1u) == 1u);
        let o = atomicAdd(&lost_n[0], 1u);
        if (o < params[6]) { lost[o] = vec4(c, tg, key, bitcast<u32>(t)); }
    }
    atomicAdd(&found, mine);
    workgroupBarrier();
    if (lid == 0u) { ns[c] = atomicLoad(&found); }
}
";

const COUNT: &str = "
struct Seen { t: f32, tgt: u32, soft_t: f32, soft: u32 }
@group(0) @binding(0) var<storage, read> seen: array<Seen>;
@group(0) @binding(1) var<storage, read_write> counts: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> params: array<u32>;

// per eye: rays that meet a back first, rays that meet nothing; params: rays per eye, eyes
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params[1]) { return; }
    let n = params[0];
    var back = 0u;
    var empty = 0u;
    for (var d = 0u; d < n; d++) {
        let t = seen[id.x * n + d].t;
        if (t < 0.0) { back++; }
        if (abs(t) >= FAR) { empty++; }
    }
    counts[id.x] = vec2(back, empty);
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

/// What rays from eyes saw, kept on the GPU: per eye looked from and direction.
pub struct Looked {
    seen: wgpu::Buffer,
    eyes: usize,
    per: usize,
    _hold: Hold,
}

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
    /// Origin, voxel size, and the reach past a closed face in voxels.
    pub grid: [f32; 5],
}

/// Workgroups per dispatch along an axis.
const MAX_GROUPS: usize = 65_535;

fn pipeline(device: &wgpu::Device, source: String) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

impl Gpu {
    /// Fails without an adapter that has ray queries.
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        if !adapter.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY) {
            return Err(format!("{} has no ray queries", adapter.get_info().name));
        }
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
            required_features: wgpu::Features::EXPERIMENTAL_RAY_QUERY,
            required_limits: limits,
            // SAFETY: ray queries are only used through wgpu's validated API
            experimental_features: unsafe { wgpu::ExperimentalFeatures::enabled() },
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;
        let far = format!("const FAR: f32 = {FAR:?};\n");
        Ok(Self {
            cast: pipeline(&device, format!("{COMMON}{far}{CAST}")),
            look: pipeline(&device, format!("{COMMON}{far}{LOOK}")),
            count: pipeline(&device, format!("{far}{COUNT}")),
            walk: pipeline(&device, format!("{GRAPH}{WALK}")),
            check: pipeline(&device, format!("{GRAPH}{CHECK}")),
            device,
            queue,
            held: Default::default(),
        })
    }

    /// A binding may not be empty, so nothing is a zero word.
    fn storage(&self, contents: &[u8]) -> wgpu::Buffer {
        self.storage_as(contents, wgpu::BufferUsages::STORAGE)
    }

    fn storage_as(&self, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let contents = if contents.is_empty() { &[0; 16][..] } else { contents };
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
    }

    fn buffer(&self, bytes: usize, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes.max(16) as u64, usage, mapped_at_creation: false })
    }

    /// What `make` allocates, once there is room for it and [`SPARE`] beside it, waiting for scenes and sights to go
    /// until there is.
    fn room<T>(&self, make: impl Fn() -> T) -> (T, Hold) {
        let (held, freed) = &*self.held;
        // one at a time, so tries do not crowd each other out
        let mut h = held.lock().expect("held");
        let mut idle = 0;
        loop {
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let made = make();
            let spare = self.buffer(SPARE, wgpu::BufferUsages::STORAGE);
            let full = pollster::block_on(scope.pop()).is_some();
            spare.destroy();
            if !full {
                h.live += 1;
                return (made, Hold(self.held.clone()));
            }
            drop(made);
            self.device.poll(wgpu::PollType::Poll).expect("GPU device lost");
            let gone = h.gone;
            let (next, wait) = freed.wait_timeout_while(h, std::time::Duration::from_millis(50), |h| h.gone == gone).expect("held");
            h = next;
            // with nothing held to wait for, only what is being made elsewhere for a while
            idle = if wait.timed_out() && h.live == 0 { idle + 1 } else { 0 };
            if idle == 100 {
                drop(h);
                panic!("out of GPU memory");
            }
        }
    }

    /// Runs `pipeline` with `buffers` bound in order from 0.
    fn dispatch(&self, pipeline: &wgpu::ComputePipeline, buffers: &[&wgpu::Buffer], groups: [usize; 2]) {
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
            p.dispatch_workgroups(groups[0] as u32, groups[1] as u32, 1);
        }
        self.queue.submit([enc.finish()]);
    }

    /// The first `n` values of `buffer`, once everything submitted is done.
    fn read<T: bytemuck::Pod>(&self, buffer: &wgpu::Buffer, n: usize) -> Vec<T> {
        if n == 0 {
            return Vec::new();
        }
        let bytes = (n * size_of::<T>()) as u64;
        let read = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(buffer, 0, &read, 0, bytes);
        let done = self.queue.submit([enc.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        self.device.poll(wgpu::PollType::Wait { submission_index: done, timeout: None }).expect("GPU device lost");
        bytemuck::cast_slice(&read.slice(..).get_mapped_range().expect("mapped")).to_vec()
    }

    /// Every eye's rays of `looked`, in order.
    pub fn read_seen(&self, looked: &Looked) -> Vec<Seen> {
        self.read(&looked.seen, looked.eyes * looked.per)
    }

    /// What every pass over `sight` binds first, as the shaders' GRAPH has it.
    fn graph(&self, walls: &Walls, sight: &Sight, params: &wgpu::Buffer, f: impl FnOnce(&[&wgpu::Buffer])) {
        let own = [
            self.storage(bytemuck::cast_slice(&sight.eyes)),
            self.storage(bytemuck::cast_slice(&sight.rows)),
            self.storage(bytemuck::cast_slice(&sight.dirs)),
            self.storage(bytemuck::cast_slice(walls.boxes)),
            self.storage(bytemuck::cast_slice(walls.sides)),
            self.storage(bytemuck::cast_slice(walls.doors)),
        ];
        f(&[&own[0], &own[1], &sight.seen.seen, &own[2], &own[3], &own[4], &own[5], params]);
    }

    /// Each ray of `sight` from its eye's start cell (None: not walked) through `walls` up to what it sees: per door
    /// slot (two per portal, down then up) the rays aimed at it, those through it and the bounds of where they cross.
    pub(crate) fn walk(&self, walls: &Walls, sight: &Sight, starts: &[Option<u32>], slots: usize) -> Vec<(u32, u32, [f32; 2], [f32; 2])> {
        let per = sight.dirs.len();
        let (lo, hi) = (ordered(f32::INFINITY), ordered(f32::NEG_INFINITY));
        let init = vec![[0, 0, lo, lo, hi, hi]; slots];
        let uses = self.storage_as(bytemuck::cast_slice(&init), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let starts: Vec<u32> = starts.iter().map(|s| s.unwrap_or(u32::MAX)).collect();
        let starts = self.storage(bytemuck::cast_slice(&starts));
        let batch = (MOST / per.max(1)).clamp(1, MAX_GROUPS);
        for first in (0..sight.eyes.len()).step_by(batch) {
            let n = batch.min(sight.eyes.len() - first);
            let params = self.storage(bytemuck::cast_slice(&[first as u32, n as u32]));
            self.graph(walls, sight, &params, |g| {
                self.dispatch(&self.walk, &[g, &[&starts, &uses]].concat(), [per.div_ceil(GROUP as usize), n]);
            });
        }
        let raw: Vec<[u32; 6]> = self.read(&uses, slots);
        raw.into_iter()
            .map(|u| (u[0], u[1], [unordered(u[2]), unordered(u[3])], [unordered(u[4]), unordered(u[5])]))
            .collect()
    }

    /// For each of `checks` (eye, start cell, and the range of `filters` holding the targets it asks after, or NONE
    /// for all its eye sees), the rays of `sight` that need the fewest faces opened to reach each target, following
    /// them through `walls` and `follow`: how many targets each sees, and the pairs not reached as (check, target,
    /// faces * 2 + whether it ends in a cell not listing it, then direction * 2 + whether see-through, in 11 bits,
    /// distance bits), sorted.
    pub(crate) fn check(
        &self,
        walls: &Walls,
        follow: &Follow,
        sight: &Sight,
        checks: &[[u32; 4]],
        filters: &[u32],
    ) -> (Vec<u32>, Vec<[u32; 4]>) {
        assert!(sight.dirs.len() <= 1024, "a ray's index has 10 bits");
        let rw = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let own = [
            self.storage(bytemuck::cast_slice(checks)),
            self.storage(bytemuck::cast_slice(filters)),
            self.storage(bytemuck::cast_slice(follow.lists)),
            self.storage(bytemuck::cast_slice(follow.cells)),
            self.storage(bytemuck::cast_slice(follow.tree)),
            self.storage(bytemuck::cast_slice(&follow.grid)),
        ];
        let ns = self.buffer(4 * checks.len(), rw);
        let mut room = (4 * checks.len()).max(1 << 16);
        loop {
            let lost = self.buffer(16 * room, rw);
            let lost_n = self.storage_as(&[0; 4], rw);
            for first in (0..checks.len()).step_by(MAX_GROUPS) {
                let n = MAX_GROUPS.min(checks.len() - first);
                let [x, y, z] = follow.dims;
                let p = [first as u32, n as u32, 2 * follow.words as u32, x, y, z, room as u32];
                let params = self.storage(bytemuck::cast_slice(&p));
                self.graph(walls, sight, &params, |g| {
                    let rest = [&own[0], &own[1], &own[2], &own[3], &own[4], &own[5], &ns, &lost, &lost_n];
                    self.dispatch(&self.check, &[g, &rest].concat(), [n, 1]);
                });
            }
            let found = self.read::<u32>(&lost_n, 1)[0] as usize;
            if found <= room {
                let mut lost: Vec<[u32; 4]> = self.read(&lost, found);
                lost.sort_unstable();
                return (self.read(&ns, checks.len()), lost);
            }
            room = found;
        }
    }

    /// `g`, ready to cast rays against.
    pub fn scene(&self, g: &Geometry) -> Scene<'_> {
        let far_off: [Tri; 1] = [[[1e9, 1e9, 1e9], [1e9 + 1e3, 1e9, 1e9], [1e9, 1e9 + 1e3, 1e9]]];
        let ((tlas, built), hold) = self.room(|| {
            let mut tlas = self.device.create_tlas(&wgpu::CreateTlasDescriptor {
                label: None,
                flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
                update_mode: wgpu::AccelerationStructureUpdateMode::Build,
                max_instances: 3,
            });
            let mut built = Vec::new();
            let mut first = 0;
            for (i, Surfaces { tris, target }) in g.surfaces().into_iter().enumerate() {
                let tris = if tris.is_empty() { &far_off[..] } else { &tris[..] };
                let vertices = self.buffer(size_of_val(tris), wgpu::BufferUsages::BLAS_INPUT | wgpu::BufferUsages::COPY_DST);
                let size = wgpu::BlasTriangleGeometrySizeDescriptor {
                    vertex_format: wgpu::VertexFormat::Float32x3,
                    vertex_count: 3 * tris.len() as u32,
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
                tlas[i] = Some(wgpu::TlasInstance::new(&blas, place, first, 1 << i, 0, wgpu::AccelerationStructureInstanceFlags::empty()));
                first += target.len() as u32;
                built.push((blas, vertices, size));
            }
            (tlas, built)
        });
        for ((_, vertices, _), s) in built.iter().zip(g.surfaces()) {
            let tris = if s.tris.is_empty() { &far_off[..] } else { &s.tris[..] };
            self.queue.write_buffer(vertices, 0, bytemuck::cast_slice(tris));
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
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
        enc.build_acceleration_structures(entries.iter(), std::iter::once(&tlas));
        self.queue.submit([enc.finish()]);
        // a binding may not be empty
        let mut targets: Vec<u32> = g.surfaces().iter().flat_map(|s| s.target.iter().copied()).collect();
        targets.push(crate::sight::NONE);
        let targets = self.storage(bytemuck::cast_slice(&targets));
        Scene { gpu: self, tlas, targets, _hold: hold }
    }
}

pub struct Scene<'a> {
    gpu: &'a Gpu,
    tlas: wgpu::Tlas,
    /// Target of each triangle, instance after instance.
    targets: wgpu::Buffer,
    _hold: Hold,
}

/// Rays per workgroup, as in the shaders.
const GROUP: u32 = 64;

/// Results per dispatch.
const MOST: usize = 1 << 21;

impl Scene<'_> {
    pub fn cast(&self, rays: &[Ray]) -> Vec<Hit> {
        let batches = rays.chunks(MOST).map(|r| {
            let input = self.gpu.storage(bytemuck::cast_slice(r));
            (vec![input], r.len(), [(r.len() as u32).div_ceil(GROUP), 1])
        });
        self.run(&self.gpu.cast, batches, &[])
    }

    /// What each of `eyes` sees along each of `dirs`, and per eye the rays that meet the back of a surface first and
    /// those that meet nothing.
    pub fn look(&self, eyes: &[Eye], dirs: &[[f32; 4]]) -> (Looked, Vec<[u32; 2]>) {
        let g = self.gpu;
        let per = dirs.len();
        let row = per * size_of::<Seen>();
        let (seen, hold) = g.room(|| g.buffer(eyes.len() * row, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC));
        let dirs = g.storage(bytemuck::cast_slice(dirs));
        let layout = g.look.get_bind_group_layout(0);
        // whole multiples of 16 eyes start where a binding may
        let batch = (MOST / per.max(1)).clamp(16, MAX_GROUPS) / 16 * 16;
        for (b, e) in eyes.chunks(batch).enumerate() {
            let input = g.storage(bytemuck::cast_slice(e));
            let out = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &seen,
                offset: (b * batch * row) as u64,
                size: std::num::NonZeroU64::new((e.len() * row) as u64),
            });
            let entries: Vec<_> = [self.tlas.as_binding(), input.as_entire_binding(), out, dirs.as_entire_binding(), self.targets.as_entire_binding()]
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
                p.dispatch_workgroups((per as u32).div_ceil(GROUP), e.len() as u32, 1);
            }
            g.queue.submit([enc.finish()]);
        }
        let counts = g.buffer(8 * eyes.len(), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        if !eyes.is_empty() {
            let params = g.storage(bytemuck::cast_slice(&[per as u32, eyes.len() as u32]));
            g.dispatch(&g.count, &[&seen, &counts, &params], [eyes.len().div_ceil(GROUP as usize), 1]);
        }
        let counts = g.read(&counts, eyes.len());
        (Looked { seen, eyes: eyes.len(), per, _hold: hold }, counts)
    }

    /// Runs `pipeline` over batches of (inputs, result count, workgroups), each bound as scene, input, results, then
    /// `shared`.
    fn run<T: bytemuck::Pod>(
        &self,
        pipeline: &wgpu::ComputePipeline,
        batches: impl Iterator<Item = (Vec<wgpu::Buffer>, usize, [u32; 2])>,
        shared: &[wgpu::Buffer],
    ) -> Vec<T> {
        let d = &self.gpu.device;
        let mut pending = Vec::new();
        for (inputs, n, [x, y]) in batches {
            let bytes = (n * size_of::<T>()) as u64;
            let buffer = |usage| d.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes, usage, mapped_at_creation: false });
            let results = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
            let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
            let buffers = inputs.iter().chain([&results]).chain(shared);
            let entries: Vec<_> = std::iter::once(self.tlas.as_binding())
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
                p.dispatch_workgroups(x, y, 1);
            }
            enc.copy_buffer_to_buffer(&results, 0, &read, 0, bytes);
            self.gpu.queue.submit([enc.finish()]);
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
            pending.push((read, n));
        }
        let mut out = Vec::with_capacity(pending.iter().map(|p| p.1).sum());
        d.poll(wgpu::PollType::wait_indefinitely()).expect("GPU device lost");
        for (read, _) in pending {
            out.extend_from_slice(bytemuck::cast_slice(&read.slice(..).get_mapped_range().expect("mapped")));
        }
        out
    }
}
