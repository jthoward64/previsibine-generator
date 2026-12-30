// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-pixel visibility: a scene rendered into an ID buffer, without culling.

use crate::previs::query::View;
use crate::scene::{NONE, Scene, Vertex};

/// Clip depth scale for decals, drawn over coplanar surfaces.
const DECAL_BIAS: f32 = 1.001;

/// The nearest target of each pixel, fragments of see-through shapes per target, and tie fragments per target.
pub type Frame = (Vec<u32>, Vec<u32>, Vec<u32>);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Camera {
    pub eye: [f32; 4],
    pub forward: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
    /// 1 / tan of the half angles, near plane, decal depth scale.
    pub k: [f32; 4],
    /// Eye distance within which a fragment behind the nearest surface still ties with it; not 0: doors are open; 1 / how far
    /// a [`Camera::sun`] sees.
    pub tie: [f32; 4],
}

impl Camera {
    /// What `v` sees in a picture of `w` x `h`, with its horizontal field of view; surfaces within `tie` units of the
    /// nearest, from the eye, tie with it.
    pub fn new(v: &View, w: u32, h: u32, tie: f32) -> Self {
        let ty = v.tx * h as f32 / w as f32;
        let w4 = |a: [f32; 3]| [a[0], a[1], a[2], 0.0];
        Self {
            eye: w4(v.eye),
            forward: w4(v.fwd),
            right: w4(v.right),
            up: w4(v.up),
            k: [1.0 / v.tx, 1.0 / ty, v.near, DECAL_BIAS],
            tie: [tie, 0.0, 0.0, 0.0],
        }
    }

    /// What light falling along `along`, of length 1, meets first within `half` units of the line through `centre` to the sides and
    /// `far` units of it along the light. The nearness [`Renderer::nearest`] gives falls evenly from 1 to 0 over that depth.
    pub fn sun(along: [f32; 3], centre: [f32; 3], half: [f32; 2], far: f32) -> Self {
        let [x, y, z] = along;
        let flat = x.hypot(y);
        let right = if flat > 1e-4 { [y / flat, -x / flat, 0.0] } else { [1.0, 0.0, 0.0] };
        let up = [right[1] * z - right[2] * y, right[2] * x - right[0] * z, right[0] * y - right[1] * x];
        let w4 = |a: [f32; 3]| [a[0], a[1], a[2], 0.0];
        Self {
            eye: w4(std::array::from_fn(|k| centre[k] - far * along[k])),
            forward: w4(along),
            right: w4(right),
            up: w4(up),
            k: [1.0 / half[0], 1.0 / half[1], 0.0, 1.0],
            tie: [0.0, 0.0, 0.5 / far, 0.0],
        }
    }

    /// Leaves [`crate::scene::DOOR`]s out.
    pub fn with_open_doors(mut self, open: bool) -> Self {
        self.tie[1] = f32::from(u8::from(open));
        self
    }
}

/// What a [`Renderer`] needs of a device.
pub fn device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let al = adapter.limits();
    wgpu::DeviceDescriptor {
        label: None,
        required_features: wgpu::Features::SHADER_EARLY_DEPTH_TEST | (adapter.features() & wgpu::Features::POLYGON_MODE_LINE),
        required_limits: wgpu::Limits {
            max_buffer_size: al.max_buffer_size,
            max_storage_buffer_binding_size: al.max_storage_buffer_binding_size,
            ..wgpu::Limits::default()
        },
        ..Default::default()
    }
}

/// A device without a window, and its GPU's name.
pub fn open_device() -> Result<(wgpu::Device, wgpu::Queue, String), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .map_err(|e| format!("no GPU adapter: {e}"))?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&device_descriptor(&adapter))).map_err(|e| format!("no GPU device: {e}"))?;
    Ok((device, queue, adapter.get_info().name))
}

/// Adds up the pixels of each target.
const COUNT: &str = r"
@group(0) @binding(0) var owner: texture_2d<u32>;
@group(0) @binding(1) var<storage, read_write> pixels: array<atomic<u32>>;
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) at: vec3<u32>) {
    if any(at.xy >= textureDimensions(owner)) { return; }
    let id = textureLoad(owner, vec2<i32>(at.xy), 0).x;
    if id < arrayLength(&pixels) { atomicAdd(&pixels[id], 1u); }
}
";

/// Zeros in place of nothing, as wgpu binds no empty buffer
fn filled(contents: &[u8]) -> &[u8] {
    if contents.is_empty() { &[0; size_of::<Vertex>()] } else { contents }
}

/// A scene on the GPU and what it is drawn to.
pub struct Renderer {
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) mats: wgpu::Buffer,
    pub(crate) texels: wgpu::Buffer,
    pub(crate) front: Option<wgpu::FrontFace>,
    pub(crate) targets: usize,
    pipeline: wgpu::RenderPipeline,
    through_pipeline: wgpu::RenderPipeline,
    pub(crate) through: wgpu::Buffer,
    pub(crate) through_count: u32,
    /// As [`Scene::effects`].
    pub(crate) effects: u32,
    pub(crate) hits: wgpu::Buffer,
    hits_readback: wgpu::Buffer,
    bind: wgpu::BindGroup,
    tie_pipeline: wgpu::RenderPipeline,
    tie_layout: wgpu::BindGroupLayout,
    ties: wgpu::Buffer,
    ties_readback: wgpu::Buffer,
    counter: wgpu::ComputePipeline,
    pixels: wgpu::Buffer,
    pixels_readback: wgpu::Buffer,
    camera: wgpu::Buffer,
    pub(crate) vertices: wgpu::Buffer,
    pub(crate) indices: wgpu::Buffer,
    pub(crate) count: u32,
    canvas: Canvas,
}

/// What depends on the size of the picture.
struct Canvas {
    color: wgpu::Texture,
    depth: wgpu::TextureView,
    depth_texture: wgpu::Texture,
    /// Never written: the tie pass needs an attachment.
    tie_target: wgpu::TextureView,
    tie_bind: wgpu::BindGroup,
    count_bind: wgpu::BindGroup,
    readback: wgpu::Buffer,
    size: (u32, u32),
    row: u32,
}

/// Per target: the pixels where it is the nearest, and the fragments of its see-through shapes.
#[derive(Clone, Default)]
pub struct Counts {
    pub pixels: Vec<u32>,
    pub through: Vec<u32>,
}

/// [`Counts`], and the fragments of each target that tie with the nearest one's.
pub struct Tally {
    pub counts: Counts,
    pub ties: Vec<u32>,
}

pub(crate) fn texture(device: &wgpu::Device, (width, height): (u32, u32), format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// The bytes of `buffers`, each made to be mapped, once the GPU has written them.
pub(crate) fn read_back(device: &wgpu::Device, buffers: &[&wgpu::Buffer]) -> Result<Vec<Vec<u8>>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    for b in buffers {
        let tx = tx.clone();
        b.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
    }
    device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
    for _ in buffers {
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    }
    buffers
        .iter()
        .map(|b| {
            let bytes = b.slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec();
            b.unmap();
            Ok(bytes)
        })
        .collect()
}

pub(crate) const SHADER: &str = r"
struct Camera { eye: vec4<f32>, forward: vec4<f32>, right: vec4<f32>, up: vec4<f32>, k: vec4<f32>, tie: vec4<f32> };
struct Mat {
    uv: vec4<f32>, offset: u32, width: u32, height: u32, levels: u32, reference: f32, flags: u32, pad0: u32, pad1: u32,
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var<storage, read> mats: array<Mat>;
@group(0) @binding(2) var<storage, read> texels: array<u32>;
@group(0) @binding(3) var<storage, read_write> hits: array<atomic<u32>>;
@group(1) @binding(0) var owner: texture_2d<u32>;
@group(1) @binding(1) var nearest: texture_depth_2d;
@group(1) @binding(2) var<storage, read_write> ties: array<atomic<u32>>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) id: u32,
    @location(2) @interpolate(flat) mat: u32,
    @location(3) alpha: f32,
};

@vertex
fn vs(
    @location(0) p: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) id: u32, @location(3) mat: u32,
    @location(4) alpha: f32,
) -> VOut {
    return placed(p, uv, id, mat, alpha);
}

fn placed(p: vec3<f32>, uv: vec2<f32>, id: u32, mat: u32, alpha: f32) -> VOut {
    let d = p - cam.eye.xyz;
    var o: VOut;
    // depth near / w: reversed, compared greater
    var z = cam.k.z;
    if (mats[mat].flags & 16u) != 0u { z *= cam.k.w; }
    o.pos = vec4<f32>(dot(d, cam.right.xyz) * cam.k.x, dot(d, cam.up.xyz) * cam.k.y, z, dot(d, cam.forward.xyz));
    if cam.tie.z != 0.0 { o.pos = vec4<f32>(o.pos.xy, 1.0 - o.pos.w * cam.tie.z, 1.0); }
    o.uv = uv;
    o.id = id;
    o.mat = mat;
    o.alpha = alpha;
    return o;
}

fn texel(off: u32, w: u32, h: u32, flags: u32, x: i32, y: i32) -> f32 {
    let wi = i32(w);
    let hi = i32(h);
    var xi = clamp(x, 0, wi - 1);
    var yi = clamp(y, 0, hi - 1);
    if (flags & 4u) != 0u { xi = ((x % wi) + wi) % wi; }
    if (flags & 8u) != 0u { yi = ((y % hi) + hi) % hi; }
    let i = off + u32(yi) * w + u32(xi);
    return f32((texels[i >> 2u] >> ((i & 3u) * 8u)) & 255u) / 255.0;
}

// whether the fragment survives back face culling and the alpha test
fn keep(v: VOut, front: bool) -> bool {
    let m = mats[v.mat];
    if (m.flags & 32u) != 0u && cam.tie.y != 0.0 { return false; }
    let uv = v.uv * m.uv.zw + m.uv.xy;
    let size = vec2<f32>(f32(max(m.width, 1u)), f32(max(m.height, 1u)));
    let rho = max(length(dpdx(uv * size)), length(dpdy(uv * size)));
    if (m.flags & 2u) == 0u && !front { return false; }
    if (m.flags & 1u) != 0u {
        let lod = u32(clamp(round(log2(max(rho, 1e-6))), 0.0, f32(m.levels - 1u)));
        var off = m.offset;
        var w = m.width;
        var h = m.height;
        for (var l = 0u; l < lod; l++) {
            off += w * h;
            w = max(w / 2u, 1u);
            h = max(h / 2u, 1u);
        }
        let t = uv * vec2<f32>(f32(w), f32(h)) - 0.5;
        let f = fract(t);
        let x = i32(floor(t.x));
        let y = i32(floor(t.y));
        let a = mix(
            mix(texel(off, w, h, m.flags, x, y), texel(off, w, h, m.flags, x + 1, y), f.x),
            mix(texel(off, w, h, m.flags, x, y + 1), texel(off, w, h, m.flags, x + 1, y + 1), f.x),
            f.y,
        );
        // rounding must not cut what is exactly at the reference
        if a * v.alpha < m.reference - 1e-5 { return false; }
    }
    return true;
}

// storage writes would otherwise happen for fragments the depth test then rejects
@fragment @early_depth_test(force)
fn fs_through(v: VOut, @builtin(front_facing) front: bool) {
    if !keep(v, front) { discard; }
    atomicAdd(&hits[v.id], 1u);
}

@fragment
fn fs(v: VOut, @builtin(front_facing) front: bool) -> @location(0) u32 {
    if !keep(v, front) { discard; }
    return v.id;
}

// fragments within the tie distance of the nearest surface at a pixel the ID buffer gave to another id, as the game's
// depth prepass and LESS_EQUAL colour pass let coplanar surfaces through
@fragment
fn fs_tie(v: VOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let kept = keep(v, front);
    if v.id >= arrayLength(&ties) || !kept { discard; }
    let px = vec2<i32>(v.pos.xy);
    if textureLoad(owner, px, 0).x == v.id { discard; }
    if cam.k.z / v.pos.z > cam.k.z / textureLoad(nearest, px, 0) + cam.tie.x { discard; }
    atomicAdd(&ties[v.id], 1u);
    return vec4<f32>(0.0);
}
";

impl Renderer {
    /// `device` as [`device_descriptor`] asks for it.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, sc: &Scene, w: u32, h: u32) -> Result<Self, String> {
        use wgpu::util::DeviceExt;
        let front = sc.front;
        let limits = device.limits();
        let need = (sc.vertices.len() * size_of::<Vertex>()).max(sc.indices.len() * 4).max(sc.texels.len()) as u64;
        if need > limits.max_buffer_size || sc.texels.len() as u64 > limits.max_storage_buffer_binding_size {
            return Err(format!("scene needs {need} byte buffers, adapter allows {}", limits.max_buffer_size));
        }
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let init = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
        };
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Camera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut texels = sc.texels.clone();
        texels.resize(texels.len().next_multiple_of(4).max(4), 0);
        let mats = init(bytemuck::cast_slice(&sc.mats), wgpu::BufferUsages::STORAGE);
        let texels = init(&texels, wgpu::BufferUsages::STORAGE);
        let vertices = init(filled(bytemuck::cast_slice(&sc.vertices)), wgpu::BufferUsages::VERTEX);
        let indices = init(filled(bytemuck::cast_slice(&sc.indices)), wgpu::BufferUsages::INDEX);
        let mut through = sc.through.clone();
        through.resize(through.len().max(3), 0);
        let through = init(bytemuck::cast_slice(&through), wgpu::BufferUsages::INDEX);
        let hits_size = (sc.targets.max(1) * 4) as u64;
        let hits_desc = wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let readback_desc = wgpu::BufferDescriptor {
            label: None,
            size: hits_size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        };
        let hits = device.create_buffer(&hits_desc);
        let hits_readback = device.create_buffer(&readback_desc);
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ..entry(3, wgpu::BufferBindingType::Storage { read_only: false })
                },
            ],
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: camera.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: mats.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: texels.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: hits.as_entire_binding() },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Uint32, 4 => Float32];
        let vertex = wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attrs,
            })],
        };
        let through_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_through"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pl),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R32Uint,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let ties = device.create_buffer(&hits_desc);
        let ties_readback = device.create_buffer(&readback_desc);
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let tie_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                texture(0, wgpu::TextureSampleType::Uint),
                texture(1, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ..entry(2, wgpu::BufferBindingType::Storage { read_only: false })
                },
            ],
        });
        let tie_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout), Some(&tie_layout)],
                immediate_size: 0,
            })),
            vertex: vertex.clone(),
            primitive: wgpu::PrimitiveState { front_face: front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_tie"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let pixels = device.create_buffer(&hits_desc);
        let pixels_readback = device.create_buffer(&readback_desc);
        let count_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(COUNT.into()) });
        let counter = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &count_module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let canvas = Canvas::new(&device, &tie_layout, &ties, &counter, &pixels, (w, h));
        Ok(Self {
            device,
            queue,
            layout,
            mats,
            texels,
            front,
            targets: sc.targets,
            pipeline,
            through_pipeline,
            through,
            through_count: sc.through.len() as u32,
            effects: sc.effects as u32,
            hits,
            hits_readback,
            bind,
            tie_pipeline,
            tie_layout,
            ties,
            ties_readback,
            counter,
            pixels,
            pixels_readback,
            camera,
            vertices,
            indices,
            count: sc.indices.len() as u32,
            canvas,
        })
    }

    /// Makes the next pictures `w` x `h`.
    pub fn resize(&mut self, w: u32, h: u32) {
        if self.canvas.size != (w, h) {
            self.canvas = Canvas::new(&self.device, &self.tie_layout, &self.ties, &self.counter, &self.pixels, (w, h));
        }
    }

    /// The ID buffer, fragments of see-through shapes per target, and tie fragments per target.
    pub fn render(&self, cam: &Camera) -> Result<Frame, String> {
        self.render_some(cam, std::slice::from_ref(&(0..self.count)))
    }

    /// [`Renderer::render`] of only the opaque and tested geometry in `ranges` of the indices.
    pub fn render_some(&self, cam: &Camera, ranges: &[std::ops::Range<u32>]) -> Result<Frame, String> {
        let (w, h) = self.canvas.size;
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
        enc.clear_buffer(&self.ties, 0, None);
        self.nearest_pass(&mut enc, ranges);
        self.tie_pass(&mut enc, ranges);
        if self.through_count > 0 {
            self.count_pass(&mut enc, &self.through, self.through_count, wgpu::LoadOp::Load);
        }
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
        enc.copy_buffer_to_buffer(&self.ties, 0, &self.ties_readback, 0, None);
        enc.copy_texture_to_buffer(
            self.canvas.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.canvas.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.canvas.row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let read = read_back(&self.device, &[&self.canvas.readback, &self.hits_readback, &self.ties_readback])?;
        let row = self.canvas.row as usize;
        let numbers = |b: &[u8]| -> Vec<u32> { b.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect() };
        let ids = (0..h as usize).flat_map(|y| numbers(&read[0][y * row..y * row + w as usize * 4])).collect();
        let (hits, ties) = (numbers(&read[1]), numbers(&read[2]));
        Ok((ids, hits, ties))
    }

    /// The ID buffer, and how near each pixel is as the depth test has it: by [`Camera::new`] the near plane over the depth, 0 for
    /// nothing.
    pub fn nearest(&self, cam: &Camera) -> Result<(Vec<u32>, Vec<f32>), String> {
        let (w, h) = self.canvas.size;
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let depths = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(self.canvas.row) * u64::from(h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.nearest_pass(&mut enc, std::slice::from_ref(&(0..self.count)));
        for (from, buffer) in [(&self.canvas.color, &self.canvas.readback), (&self.canvas.depth_texture, &depths)] {
            let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.canvas.row), rows_per_image: Some(h) };
            enc.copy_texture_to_buffer(from.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer, layout }, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        }
        self.queue.submit([enc.finish()]);
        let read = read_back(&self.device, &[&self.canvas.readback, &depths])?;
        let (row, wide) = (self.canvas.row as usize, w as usize * 4);
        let words = |b: &[u8]| -> Vec<u32> { b.chunks_exact(row).flat_map(|r| r[..wide].as_chunks::<4>().0).map(|b| u32::from_le_bytes(*b)).collect() };
        Ok((words(&read[0]), words(&read[1]).into_iter().map(f32::from_bits).collect()))
    }

    /// Counts the fragments that tie with the nearest ones [`Self::nearest_pass`] left.
    fn tie_pass(&self, enc: &mut wgpu::CommandEncoder, ranges: &[std::ops::Range<u32>]) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.canvas.tie_target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.tie_pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_bind_group(1, &self.canvas.tie_bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for r in ranges {
            pass.draw_indexed(r.clone(), 0, 0..1);
        }
    }

    /// Draws the nearest target of each pixel.
    fn nearest_pass(&self, enc: &mut wgpu::CommandEncoder, ranges: &[std::ops::Range<u32>]) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.canvas.color.create_view(&Default::default()),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: f64::from(NONE), g: 0.0, b: 0.0, a: 0.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.canvas.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for r in ranges {
            pass.draw_indexed(r.clone(), 0, 0..1);
        }
    }

    /// What each target covers in each view, with its tie fragments, all of it on the GPU.
    pub fn tally(&self, cams: &[Camera]) -> Result<Vec<Tally>, String> {
        use wgpu::util::DeviceExt;
        const AT_ONCE: usize = 32;
        let n = self.targets.max(1) as u64 * 4;
        let (w, h) = self.canvas.size;
        let mut out = Vec::with_capacity(cams.len());
        for cams in cams.chunks(AT_ONCE) {
            let views = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(cams), usage: wgpu::BufferUsages::COPY_SRC });
            let sums = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 3 * n * cams.len() as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            for i in 0..cams.len() as u64 {
                let mut enc = self.device.create_command_encoder(&Default::default());
                enc.copy_buffer_to_buffer(&views, i * size_of::<Camera>() as u64, &self.camera, 0, Some(size_of::<Camera>() as u64));
                [&self.pixels, &self.hits, &self.ties].into_iter().for_each(|b| enc.clear_buffer(b, 0, None));
                let whole = 0..self.count;
                let all = std::slice::from_ref(&whole);
                self.nearest_pass(&mut enc, all);
                self.tie_pass(&mut enc, all);
                if self.through_count > 0 {
                    self.count_pass(&mut enc, &self.through, self.through_count, wgpu::LoadOp::Load);
                }
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&self.counter);
                    pass.set_bind_group(0, &self.canvas.count_bind, &[]);
                    pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
                }
                for (k, b) in (0..).zip([&self.pixels, &self.hits, &self.ties]) {
                    enc.copy_buffer_to_buffer(b, 0, &sums, (3 * i + k) * n, Some(n));
                }
                self.queue.submit([enc.finish()]);
            }
            let read = read_back(&self.device, &[&sums])?.remove(0);
            out.extend(read.chunks_exact(3 * n as usize).map(|view| {
                let mut of = view.chunks_exact(n as usize).map(|b| b.as_chunks::<4>().0.iter().take(self.targets).map(|b| u32::from_le_bytes(*b)).collect());
                let mut next = || of.next().expect("three a view");
                Tally { counts: Counts { pixels: next(), through: next() }, ties: next() }
            }));
        }
        Ok(out)
    }

    /// What each target covers, all of it on the GPU but for the sums.
    pub fn counts(&self, cam: &Camera) -> Result<Counts, String> {
        let (w, h) = self.canvas.size;
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
        enc.clear_buffer(&self.pixels, 0, None);
        self.nearest_pass(&mut enc, std::slice::from_ref(&(0..self.count)));
        if self.through_count > 0 {
            self.count_pass(&mut enc, &self.through, self.through_count, wgpu::LoadOp::Load);
        }
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.counter);
            pass.set_bind_group(0, &self.canvas.count_bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(8), h.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&self.pixels, 0, &self.pixels_readback, 0, None);
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
        self.queue.submit([enc.finish()]);
        let mut read = read_back(&self.device, &[&self.pixels_readback, &self.hits_readback])?.into_iter().map(|b| {
            let mut n: Vec<u32> = b.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
            n.truncate(self.targets);
            n
        });
        Ok(Counts { pixels: read.next().unwrap_or_default(), through: read.next().unwrap_or_default() })
    }

    /// Fragments per ID of `indices` passing the depth test against the depth buffer, which is kept, or cleared to far.
    fn count_pass(&self, enc: &mut wgpu::CommandEncoder, indices: &wgpu::Buffer, count: u32, load: wgpu::LoadOp<f32>) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.canvas.depth,
                depth_ops: Some(wgpu::Operations { load, store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.through_pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, 0..1);
    }

    /// Fragments per ID of the opaque and tested geometry, none occluding another.
    pub fn area(&self, cam: &Camera) -> Result<Vec<u32>, String> {
        self.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.clear_buffer(&self.hits, 0, None);
        self.count_pass(&mut enc, &self.indices, self.count, wgpu::LoadOp::Clear(0.0));
        enc.copy_buffer_to_buffer(&self.hits, 0, &self.hits_readback, 0, None);
        self.queue.submit([enc.finish()]);
        let hits = read_back(&self.device, &[&self.hits_readback])?.remove(0).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        Ok(hits)
    }
}

impl Canvas {
    fn new(
        device: &wgpu::Device,
        tie_layout: &wgpu::BindGroupLayout,
        ties: &wgpu::Buffer,
        counter: &wgpu::ComputePipeline,
        pixels: &wgpu::Buffer,
        size: (u32, u32),
    ) -> Self {
        use wgpu::TextureUsages as U;
        let color = texture(device, size, wgpu::TextureFormat::R32Uint, U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING);
        let ids = color.create_view(&Default::default());
        let depth_texture = texture(device, size, wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC);
        let depth = depth_texture.create_view(&Default::default());
        let tie_target = texture(device, size, wgpu::TextureFormat::R8Unorm, U::RENDER_ATTACHMENT).create_view(&Default::default());
        let tie_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: tie_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&ids) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&depth) },
                wgpu::BindGroupEntry { binding: 2, resource: ties.as_entire_binding() },
            ],
        });
        let count_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &counter.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&ids) },
                wgpu::BindGroupEntry { binding: 1, resource: pixels.as_entire_binding() },
            ],
        });
        let row = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row) * u64::from(size.1),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { color, depth, depth_texture, tie_target, tie_bind, count_bind, readback, size, row }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of `id` across y at `y`.
    fn square(sc: &mut Scene, id: u32, half: f32, y: f32) -> Vec<u32> {
        let base = sc.vertices.len() as u32;
        let corners = [[-half, y, -half], [half, y, -half], [half, y, half], [-half, y, half]];
        sc.vertices.extend(corners.map(|pos| Vertex { pos, uv: [0.0; 2], id, mat: 0, alpha: 1.0 }));
        [0, 1, 2, 0, 2, 3].map(|i| base + i).to_vec()
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn all_ways_to_draw_agree() {
        let mut sc = Scene { targets: 4, mats: vec![bytemuck::Zeroable::zeroed()], ..Default::default() };
        for (id, half, y) in [(0, 10.0, 100.0), (1, 40.0, 200.0), (2, 5.0, 300.0)] {
            let s = square(&mut sc, id, half, y);
            sc.indices.extend(s);
        }
        let glass = square(&mut sc, 3, 20.0, 90.0);
        sc.through.extend(glass);
        let (device, queue, _) = open_device().unwrap();
        let r = Renderer::new(device, queue, &sc, 256, 128).unwrap();
        let cams: Vec<Camera> = [0.0, 10.0, 180.0].map(|h| Camera::new(&View::new([0.0; 3], h, 0.0, 80.0, f32::MAX), 256, 128, 0.1)).into();
        for (cam, t) in cams.iter().zip(r.tally(&cams).unwrap()) {
            let (ids, through, ties) = r.render(cam).unwrap();
            let pixels: Vec<u32> = (0..4).map(|k| ids.iter().filter(|i| **i == k).count() as u32).collect();
            assert_eq!((&t.counts.pixels, &t.counts.through, &t.ties), (&pixels, &through, &ties));
            assert_eq!(r.nearest(cam).unwrap().0, ids);
        }
        let ahead = &r.tally(&cams).unwrap()[0].counts;
        assert!(ahead.pixels[0] > 0 && ahead.pixels[1] > 0 && ahead.pixels[2] == 0 && ahead.through[3] > 0);
        assert!(r.tally(&cams[2..]).unwrap()[0].counts.pixels.iter().all(|n| *n == 0));

        // light along y, 1 unit a pixel
        let sun = Camera::sun([0.0, 1.0, 0.0], [0.0, 150.0, 0.0], [128.0, 64.0], 200.0);
        let (ids, near) = r.nearest(&sun).unwrap();
        assert_eq!([0, 1].map(|k| ids.iter().filter(|i| **i == k).count()), [400, 80 * 80 - 400]);
        let middle = 64 * 256 + 128;
        assert_eq!(ids[middle], 0);
        assert!((near[middle] - (1.0 - 150.0 / 400.0)).abs() < 1e-4);
    }
}
