// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Ray casting on the GPU's ray tracing hardware.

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
    walk: wgpu::ComputePipeline,
}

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

const WALK: &str = "
struct Eye { at: vec4<f32>, x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
struct Door { lo: vec2<f32>, hi: vec2<f32>, to: u32, portal: u32 }
@group(0) @binding(0) var<storage, read> eyes: array<Eye>;
@group(0) @binding(1) var<storage, read> starts: array<u32>;
@group(0) @binding(2) var<storage, read> ends: array<f32>;
@group(0) @binding(3) var<storage, read> dirs: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> boxes: array<f32>;
@group(0) @binding(5) var<storage, read> sides: array<u32>;
@group(0) @binding(6) var<storage, read> doors: array<Door>;
// per door slot: aimed, through, then low and high x and y as ordered bits
@group(0) @binding(7) var<storage, read_write> uses: array<atomic<u32>>;

const NONE = 0xffffffffu;
const MAX_HOPS = 1000000u;

fn ordered(f: f32) -> u32 {
    let b = bitcast<u32>(f);
    return select(b | 0x80000000u, ~b, (b & 0x80000000u) != 0u);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let n = arrayLength(&dirs);
    if (id.x >= n || id.y >= arrayLength(&starts)) { return; }
    var cell = starts[id.y];
    if (cell == NONE) { return; }
    let e = eyes[id.y];
    let d4 = dirs[id.x];
    var dir = vec3(dot(e.x.xyz, d4.xyz), dot(e.y.xyz, d4.xyz), dot(e.z.xyz, d4.xyz));
    var at = e.at.xyz;
    let end = ends[id.y * n + id.x];
    for (var hop = 0u; hop < MAX_HOPS; hop++) {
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
        let x = vec2(at[u] + dir[u] * t, at[v] + dir[v] * t);
        let up = select(0u, 1u, dir[k] > 0.0);
        let side = 6u * cell + 2u * k + up;
        var q = NONE;
        for (var i = sides[side]; i < sides[side + 1u]; i++) {
            if (all(doors[i].lo <= x) && all(x <= doors[i].hi)) { q = i; break; }
        }
        if (q == NONE) { return; }
        let slot = 6u * (2u * doors[q].portal + up);
        atomicAdd(&uses[slot], 1u);
        if (t >= end) { return; }
        atomicAdd(&uses[slot + 1u], 1u);
        atomicMin(&uses[slot + 2u], ordered(x.x));
        atomicMin(&uses[slot + 3u], ordered(x.y));
        atomicMax(&uses[slot + 4u], ordered(x.x));
        atomicMax(&uses[slot + 5u], ordered(x.y));
        cell = doors[q].to;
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
        let pipeline = |body: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(format!("{COMMON}const FAR: f32 = {FAR:?};\n{body}").into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let (cast, look) = (pipeline(CAST), pipeline(LOOK));
        let walk = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(WALK.into()) }),
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        Ok(Self { device, queue, cast, look, walk })
    }

    fn storage(&self, contents: &[u8]) -> wgpu::Buffer {
        self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage: wgpu::BufferUsages::STORAGE,
        })
    }

    /// Each ray of `sight` from its eye's start cell (None: not walked) through the cells `boxes` (low then high
    /// corner) across `doors`, `sides` giving where each cell's six sides start in them, up to where it ends: per door
    /// slot (two per portal, down then up) the rays aimed at it, those through it and the bounds of where they cross.
    pub(crate) fn walk(
        &self,
        boxes: &[[[f32; 3]; 2]],
        sides: &[u32],
        doors: &[Door],
        sight: &Sight,
        starts: &[Option<u32>],
        slots: usize,
    ) -> Vec<(u32, u32, [f32; 2], [f32; 2])> {
        let d = &self.device;
        let per = sight.dirs.len();
        // a binding may not be empty
        let (lo, hi) = (ordered(f32::INFINITY), ordered(f32::NEG_INFINITY));
        let init = vec![[0, 0, lo, lo, hi, hi]; slots.max(1)];
        let bytes = (init.len() * 24) as u64;
        let uses = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&init),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        });
        let pad = |v: &[u8], n: usize| if v.is_empty() { vec![0u8; n] } else { v.to_vec() };
        let shared = [
            self.storage(bytemuck::cast_slice(&sight.dirs)),
            self.storage(&pad(bytemuck::cast_slice(boxes), 24)),
            self.storage(bytemuck::cast_slice(sides)),
            self.storage(&pad(bytemuck::cast_slice(doors), 24)),
        ];
        let layout = self.walk.get_bind_group_layout(0);
        let batch = (MOST / per.max(1)).max(1);
        for (b, eyes) in sight.eyes.chunks(batch).enumerate() {
            let first = b * batch;
            let starts: Vec<u32> = starts[first..first + eyes.len()].iter().map(|s| s.unwrap_or(u32::MAX)).collect();
            let ends: Vec<f32> = sight.seen[first * per..(first + eyes.len()) * per].iter().map(|s| s.t.abs()).collect();
            let inputs = [
                self.storage(bytemuck::cast_slice(eyes)),
                self.storage(bytemuck::cast_slice(&starts)),
                self.storage(bytemuck::cast_slice(&ends)),
            ];
            let entries: Vec<_> = inputs
                .iter()
                .chain(&shared)
                .chain([&uses])
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() })
                .collect();
            let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });
            let mut enc = d.create_command_encoder(&Default::default());
            {
                let mut p = enc.begin_compute_pass(&Default::default());
                p.set_pipeline(&self.walk);
                p.set_bind_group(0, &bind, &[]);
                p.dispatch_workgroups((per as u32).div_ceil(GROUP), eyes.len() as u32, 1);
            }
            self.queue.submit([enc.finish()]);
        }
        let read = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&uses, 0, &read, 0, bytes);
        self.queue.submit([enc.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("mapping a read buffer"));
        d.poll(wgpu::PollType::wait_indefinitely()).expect("GPU device lost");
        let raw: Vec<[u32; 6]> = bytemuck::cast_slice(&read.slice(..).get_mapped_range().expect("mapped")).to_vec();
        raw.into_iter()
            .take(slots)
            .map(|u| (u[0], u[1], [unordered(u[2]), unordered(u[3])], [unordered(u[4]), unordered(u[5])]))
            .collect()
    }

    /// `g`, ready to cast rays against.
    pub fn scene(&self, g: &Geometry) -> Scene<'_> {
        let far_off: [Tri; 1] = [[[1e9, 1e9, 1e9], [1e9 + 1e3, 1e9, 1e9], [1e9, 1e9 + 1e3, 1e9]]];
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut tlas = self.device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: None,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_TRACE,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
            max_instances: 3,
        });
        let mut built = Vec::new();
        let mut targets: Vec<u32> = Vec::new();
        for (i, Surfaces { tris, target }) in g.surfaces().into_iter().enumerate() {
            let first = targets.len() as u32;
            targets.extend(target);
            let tris = if tris.is_empty() { &far_off[..] } else { &tris[..] };
            let vertices = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::cast_slice(tris),
                usage: wgpu::BufferUsages::BLAS_INPUT,
            });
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
            built.push((blas, vertices, size));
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
        enc.build_acceleration_structures(entries.iter(), std::iter::once(&tlas));
        self.queue.submit([enc.finish()]);
        // a binding may not be empty
        targets.push(crate::sight::NONE);
        let targets = self.storage(bytemuck::cast_slice(&targets));
        Scene { gpu: self, tlas, targets }
    }
}

pub struct Scene<'a> {
    gpu: &'a Gpu,
    tlas: wgpu::Tlas,
    /// Target of each triangle, instance after instance.
    targets: wgpu::Buffer,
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

    /// What each of `eyes` sees along each of `dirs`.
    pub fn look(&self, eyes: &[Eye], dirs: &[[f32; 4]]) -> Vec<Seen> {
        let shared = [self.gpu.storage(bytemuck::cast_slice(dirs)), self.targets.clone()];
        let batches = eyes.chunks((MOST / dirs.len()).max(1)).map(|e| {
            let input = self.gpu.storage(bytemuck::cast_slice(e));
            (vec![input], e.len() * dirs.len(), [(dirs.len() as u32).div_ceil(GROUP), e.len() as u32])
        });
        self.run(&self.gpu.look, batches, &shared)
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
