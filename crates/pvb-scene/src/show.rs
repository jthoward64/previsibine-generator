// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! A scene as a shaded picture, each target coloured by its state, for a person to look at.

use crate::render::{Camera, Renderer, SHADER, read_back, texture};
use crate::scene::{NONE, Vertex};

/// Bits of a target's state over the index of its colour.
pub const HIDDEN: u32 = 1 << 8;
pub const PICKED: u32 = 1 << 9;

/// Pixels along a side of the shadow map, and how far from the eye it reaches to the sides and along the light.
const MAP: u32 = 4096;
const REACH: f32 = 8192.0;
const DEPTH: f32 = 30_000.0;

const SHOW: &str = r"
struct Look { colours: array<vec4<f32>, 8>, size: vec4<f32>, sun: Camera };
@group(1) @binding(0) var<uniform> look: Look;
@group(1) @binding(1) var<storage, read> states: array<u32>;
@group(1) @binding(2) var shadows: texture_depth_2d;

struct Shown { @location(0) colour: vec4<f32>, @location(1) id: u32 };

fn world(p: vec4<f32>) -> vec3<f32> {
    let w = 1.0 / p.w;
    let ndc = vec2<f32>(p.x / look.size.x * 2.0 - 1.0, 1.0 - p.y / look.size.y * 2.0);
    return cam.eye.xyz + w * (cam.forward.xyz + cam.right.xyz * ndc.x / cam.k.x + cam.up.xyz * ndc.y / cam.k.y);
}

fn state(id: u32) -> u32 {
    if id < arrayLength(&states) { return states[id]; }
    return u32(look.size.z);
}

// the part of the sun's light that gets to a point on a surface facing `n`
fn sunlit(at: vec3<f32>, n: vec3<f32>) -> f32 {
    let size = f32(textureDimensions(shadows).x);
    // half a pixel of the map is that wide
    let half = 1.0 / (look.sun.k.x * size);
    let d = at + n * (2.0 + 3.0 * half) - look.sun.eye.xyz;
    let to = vec2<f32>(dot(d, look.sun.right.xyz) * look.sun.k.x, -dot(d, look.sun.up.xyz) * look.sun.k.y);
    let nearness = 1.0 - dot(d, look.sun.forward.xyz) * look.sun.tie.z;
    let px = vec2<i32>(floor((to * 0.5 + 0.5) * size));
    if any(px < vec2<i32>(1)) || any(px >= vec2<i32>(i32(size) - 1)) { return 1.0; }
    var open = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            if textureLoad(shadows, px + vec2<i32>(x, y), 0) <= nearness { open += 1.0 / 9.0; }
        }
    }
    return open;
}

fn shade(v: VOut) -> vec4<f32> {
    let at = world(v.pos);
    let to_eye = normalize(cam.eye.xyz - at);
    var n = normalize(cross(dpdx(at), dpdy(at)));
    if dot(n, to_eye) < 0.0 { n = -n; }
    let sun = 0.5 + 0.5 * dot(n, normalize(vec3<f32>(-0.35, -0.55, 0.76)));
    var light = 0.12 + 0.68 * sun + 0.24 * dot(n, to_eye);
    if look.sun.k.x != 0.0 {
        light = 0.16 + 0.16 * n.z + 0.1 * dot(n, to_eye) + 0.62 * max(-dot(n, look.sun.forward.xyz), 0.0) * sunlit(at, n);
    }
    let s = state(v.id);
    var c = look.colours[s & 7u].rgb;
    if (s & 512u) != 0u { c = mix(c, look.colours[7].rgb, 0.7); }
    return vec4<f32>(c * light, 1.0);
}

@fragment
fn fs_show(v: VOut, @builtin(front_facing) front: bool) -> Shown {
    let c = shade(v);
    if !keep(v, front) || (state(v.id) & 256u) != 0u { discard; }
    return Shown(c, v.id);
}

@fragment
fn fs_glass(v: VOut, @builtin(front_facing) front: bool) -> Shown {
    let c = shade(v);
    if !keep(v, front) || (state(v.id) & 256u) != 0u { discard; }
    return Shown(vec4<f32>(c.rgb, 0.35), v.id);
}

// drawn from the sun, with its camera in place of the view's
@fragment
fn fs_cast(v: VOut, @builtin(front_facing) front: bool) {
    if !keep(v, front) { discard; }
}

@vertex
fn vs_edges(
    @location(0) p: vec3<f32>, @location(1) uv: vec2<f32>, @location(2) id: u32, @location(3) mat: u32,
    @location(4) alpha: f32,
) -> VOut {
    var o = placed(p, uv, id, mat, alpha);
    o.pos.z *= 1.0008;
    return o;
}

@fragment
fn fs_edges(v: VOut, @builtin(front_facing) front: bool) -> Shown {
    if !keep(v, front) || (state(v.id) & 256u) != 0u { discard; }
    return Shown(vec4<f32>(0.0, 0.0, 0.0, 0.45), v.id);
}

struct LineOut { @builtin(position) pos: vec4<f32>, @location(0) colour: vec4<f32> };

@vertex
fn vs_line(@location(0) p: vec3<f32>, @location(1) colour: vec4<f32>) -> LineOut {
    let d = p - cam.eye.xyz;
    let at = vec4<f32>(dot(d, cam.right.xyz) * cam.k.x, dot(d, cam.up.xyz) * cam.k.y, cam.k.z * 1.002, dot(d, cam.forward.xyz));
    return LineOut(at, colour);
}

@fragment
fn fs_line(v: LineOut) -> Shown { return Shown(v.colour, 0u); }
";

/// Where a colour in [`Look::colours`] is for what is no target.
pub const REST: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Look {
    /// By state, the last for what is picked.
    pub colours: [[f32; 4]; 8],
    size: [f32; 4],
    /// All zeros for none.
    sun: Camera,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct End {
    pub at: [f32; 3],
    pub colour: [u8; 4],
}

/// What is drawn over a scene: lines of two ends each and panes of triangles, and those of both that nothing hides.
#[derive(Clone, Default)]
pub struct Marks {
    pub lines: Vec<End>,
    pub panes: Vec<End>,
    pub lines_over: Vec<End>,
    pub panes_over: Vec<End>,
}

struct Ends {
    ends: wgpu::Buffer,
    count: u32,
}

impl Ends {
    fn new(device: &wgpu::Device, ends: &[End]) -> Self {
        use wgpu::util::DeviceExt;
        let contents = if ends.is_empty() { &[0; size_of::<End>()][..] } else { bytemuck::cast_slice(ends) };
        let ends_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage: wgpu::BufferUsages::VERTEX });
        Self { ends: ends_buffer, count: ends.len() as u32 }
    }
}

/// What a picture has besides the scene's solid geometry.
#[derive(Clone, Copy, Default)]
pub struct With<'a> {
    pub edges: bool,
    /// Fog, beams and glows
    pub effects: bool,
    /// The way sunlight falls, of length 1.
    pub sun: Option<[f32; 3]>,
    /// The scene that casts shadows. None for everything drawn, what is hidden too.
    pub casters: Option<&'a Renderer>,
}

/// Where the sun's shadows are drawn, by its own camera.
struct Shadows {
    pipeline: wgpu::RenderPipeline,
    camera: wgpu::Buffer,
    bind: wgpu::BindGroup,
    map: wgpu::TextureView,
}

/// Draws the scene of a [`Renderer`] again, into a picture of its own.
pub struct Show {
    solid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    /// None where the GPU cannot draw triangles as lines.
    edges: Option<wgpu::RenderPipeline>,
    /// Each kind of mark, in the order drawn.
    marks: [(wgpu::RenderPipeline, Ends); 4],
    camera: wgpu::Buffer,
    look: wgpu::Buffer,
    states: wgpu::Buffer,
    bind: wgpu::BindGroup,
    look_layout: wgpu::BindGroupLayout,
    look_bind: wgpu::BindGroup,
    /// Those of the last sun, and whether of [`With::casters`].
    shadows: Option<(bool, Shadows)>,
    /// The ids and depths of the picture, to be read.
    pixels: [wgpu::Buffer; 2],
    picture: wgpu::Texture,
    ids: wgpu::Texture,
    depth: wgpu::Texture,
    size: (u32, u32),
}

fn whole(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }
}

const MESH: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Uint32, 3 => Uint32, 4 => Float32];
const PICTURE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn canvas(device: &wgpu::Device, size: (u32, u32)) -> [wgpu::Texture; 3] {
    use wgpu::TextureUsages as U;
    [
        texture(device, size, PICTURE, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC),
        texture(device, size, wgpu::TextureFormat::R32Uint, U::RENDER_ATTACHMENT | U::COPY_SRC),
        texture(device, size, wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::COPY_SRC),
    ]
}

fn shadow_map(device: &wgpu::Device, side: u32) -> wgpu::TextureView {
    use wgpu::TextureUsages as U;
    texture(device, (side, side), wgpu::TextureFormat::Depth32Float, U::RENDER_ATTACHMENT | U::TEXTURE_BINDING).create_view(&Default::default())
}

fn look_with(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, look: &wgpu::Buffer, states: &wgpu::Buffer, map: &wgpu::TextureView) -> wgpu::BindGroup {
    let map = wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(map) };
    device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &[whole(0, look), whole(1, states), map] })
}

impl Shadows {
    fn new(r: &Renderer) -> Self {
        let device = &r.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(format!("{SHADER}{SHOW}").into()) });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&r.layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: size_of::<Vertex>() as u64, step_mode: wgpu::VertexStepMode::Vertex, attributes: &MESH })],
            },
            primitive: wgpu::PrimitiveState { front_face: r.front.unwrap_or(wgpu::FrontFace::Ccw), ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_cast"), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Camera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entries = [whole(0, &camera), whole(1, &r.mats), whole(2, &r.texels), whole(3, &r.hits)];
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &r.layout, entries: &entries });
        Self { pipeline, camera, bind, map: shadow_map(device, MAP) }
    }

    fn draw(&self, r: &Renderer, enc: &mut wgpu::CommandEncoder) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.map,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, r.vertices.slice(..));
        pass.set_index_buffer(r.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.set_pipeline(&self.pipeline);
        pass.draw_indexed(0..r.count, 0, 0..1);
    }
}

impl Show {
    pub fn new(r: &Renderer, size: (u32, u32)) -> Self {
        let device = &r.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(format!("{SHADER}{SHOW}").into()),
        });
        let buffer = |size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
        };
        let camera = buffer(size_of::<Camera>(), wgpu::BufferUsages::UNIFORM);
        let look = buffer(size_of::<Look>(), wgpu::BufferUsages::UNIFORM);
        let states = buffer(4 * r.targets.max(1), wgpu::BufferUsages::STORAGE);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &r.layout,
            entries: &[whole(0, &camera), whole(1, &r.mats), whole(2, &r.texels), whole(3, &r.hits)],
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let look_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
            ],
        });
        let look_bind = look_with(device, &look_layout, &look, &states, &shadow_map(device, 1));
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&r.layout), Some(&look_layout)],
            immediate_size: 0,
        });
        let end = wgpu::vertex_attr_array![0 => Float32x3, 1 => Unorm8x4];
        struct Kind {
            vertex: &'static str,
            fragment: &'static str,
            /// Of [`End`]s
            mark: bool,
            pairs: bool,
            fill: bool,
            blend: bool,
            ids: bool,
            depth: Option<bool>,
        }
        let pipeline = |k: Kind| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(k.vertex),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: if k.mark { size_of::<End>() } else { size_of::<Vertex>() } as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: if k.mark { &end } else { &MESH },
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: if k.pairs { wgpu::PrimitiveTopology::LineList } else { wgpu::PrimitiveTopology::TriangleList },
                    front_face: r.front.unwrap_or(wgpu::FrontFace::Ccw),
                    polygon_mode: if k.fill { wgpu::PolygonMode::Fill } else { wgpu::PolygonMode::Line },
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(k.depth == Some(true)),
                    depth_compare: Some(if k.depth.is_some() { wgpu::CompareFunction::Greater } else { wgpu::CompareFunction::Always }),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(k.fragment),
                    compilation_options: Default::default(),
                    targets: &[
                        Some(wgpu::ColorTargetState {
                            format: PICTURE,
                            blend: k.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                            write_mask: wgpu::ColorWrites::ALL,
                        }),
                        Some(wgpu::ColorTargetState {
                            format: wgpu::TextureFormat::R32Uint,
                            blend: None,
                            write_mask: if k.ids { wgpu::ColorWrites::ALL } else { wgpu::ColorWrites::empty() },
                        }),
                    ],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let solid = Kind { vertex: "vs", fragment: "fs_show", mark: false, pairs: false, fill: true, blend: false, ids: true, depth: Some(true) };
        let mark = |pairs, depth| Kind { vertex: "vs_line", fragment: "fs_line", mark: true, pairs, fill: true, blend: true, ids: false, depth };
        let edges = Kind { vertex: "vs_edges", fragment: "fs_edges", fill: false, blend: true, ids: false, depth: Some(false), ..solid };
        let [picture, ids, depth] = canvas(device, size);
        Self {
            edges: device.features().contains(wgpu::Features::POLYGON_MODE_LINE).then(|| pipeline(edges)),
            glass: pipeline(Kind { fragment: "fs_glass", blend: true, depth: Some(false), ..solid }),
            solid: pipeline(solid),
            marks: [(false, Some(false)), (true, Some(false)), (false, None), (true, None)].map(|(pairs, depth)| (pipeline(mark(pairs, depth)), Ends::new(device, &[]))),
            camera,
            look,
            states,
            bind,
            look_layout,
            look_bind,
            shadows: None,
            pixels: Self::pixels(device, size),
            picture,
            ids,
            depth,
            size,
        }
    }

    fn pixels(device: &wgpu::Device, (w, h): (u32, u32)) -> [wgpu::Buffer; 2] {
        [(); 2].map(|()| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from((w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)) * u64::from(h),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }

    pub fn has_edges(&self) -> bool {
        self.edges.is_some()
    }

    /// Whether the picture was made anew.
    pub fn resize(&mut self, r: &Renderer, size: (u32, u32)) -> bool {
        if size == self.size {
            return false;
        }
        [self.picture, self.ids, self.depth] = canvas(&r.device, size);
        self.pixels = Self::pixels(&r.device, size);
        self.size = size;
        true
    }

    pub fn picture(&self) -> wgpu::TextureView {
        self.picture.create_view(&Default::default())
    }

    /// Each target's state: the index of its colour, [`HIDDEN`] and [`PICKED`].
    pub fn set_states(&self, r: &Renderer, states: &[u32]) {
        r.queue.write_buffer(&self.states, 0, bytemuck::cast_slice(states));
    }

    pub fn set_marks(&mut self, r: &Renderer, m: &Marks) {
        for (to, ends) in self.marks.iter_mut().zip([&m.panes, &m.lines, &m.panes_over, &m.lines_over]) {
            to.1 = Ends::new(&r.device, ends);
        }
    }

    pub fn draw(&mut self, r: &Renderer, cam: &Camera, colours: &[[f32; 4]; 8], sky: [f32; 3], with: With<'_>) {
        // in whole steps, or the edges of shadows would crawl as the eye moves
        let eye = std::array::from_fn(|k| (cam.eye[k] / 256.0).round() * 256.0);
        let sun = with.sun.map_or(bytemuck::Zeroable::zeroed(), |along| {
            let mut sun = Camera::sun(along, eye, [REACH; 2], DEPTH);
            sun.tie[1] = cam.tie[1];
            sun
        });
        let look = Look { colours: *colours, size: [self.size.0 as f32, self.size.1 as f32, REST as f32, 0.0], sun };
        r.queue.write_buffer(&self.camera, 0, bytemuck::bytes_of(cam));
        r.queue.write_buffer(&self.look, 0, bytemuck::bytes_of(&look));
        let casters = with.casters.unwrap_or(r);
        if with.sun.is_some() && self.shadows.as_ref().is_none_or(|s| s.0 != with.casters.is_some()) {
            let made = Shadows::new(casters);
            self.look_bind = look_with(&r.device, &self.look_layout, &self.look, &self.states, &made.map);
            self.shadows = Some((with.casters.is_some(), made));
        }
        let mut enc = r.device.create_command_encoder(&Default::default());
        if let Some((_, s)) = self.shadows.as_ref().filter(|_| with.sun.is_some()) {
            r.queue.write_buffer(&s.camera, 0, bytemuck::bytes_of(&sun));
            s.draw(casters, &mut enc);
        }
        {
            let [cr, cg, cb] = sky.map(f64::from);
            let clear = |view, c| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(c), store: wgpu::StoreOp::Store },
                })
            };
            let (picture, ids, depth) = (self.picture(), self.ids.create_view(&Default::default()), self.depth.create_view(&Default::default()));
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[
                    clear(&picture, wgpu::Color { r: cr, g: cg, b: cb, a: 1.0 }),
                    clear(&ids, wgpu::Color { r: f64::from(NONE), g: 0.0, b: 0.0, a: 0.0 }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_bind_group(1, &self.look_bind, &[]);
            pass.set_vertex_buffer(0, r.vertices.slice(..));
            pass.set_index_buffer(r.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_pipeline(&self.solid);
            pass.draw_indexed(0..r.count, 0, 0..1);
            if let Some(p) = self.edges.as_ref().filter(|_| with.edges) {
                pass.set_pipeline(p);
                pass.draw_indexed(0..r.count, 0, 0..1);
            }
            let through = r.through_count - if with.effects { 0 } else { r.effects };
            if through > 0 {
                pass.set_index_buffer(r.through.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_pipeline(&self.glass);
                pass.draw_indexed(0..through, 0, 0..1);
            }
            for (p, l) in &self.marks {
                if l.count > 0 {
                    pass.set_pipeline(p);
                    pass.set_vertex_buffer(0, l.ends.slice(..));
                    pass.draw(0..l.count, 0..1);
                }
            }
        }
        r.queue.submit([enc.finish()]);
    }

    /// What the last picture shows at a pixel, [`NONE`] for nothing.
    pub fn id_at(&self, r: &Renderer, x: u32, y: u32) -> Result<u32, String> {
        self.texel(r, &self.ids, x, y).map(u32::from_le_bytes)
    }

    fn texel(&self, r: &Renderer, of: &wgpu::Texture, x: u32, y: u32) -> Result<[u8; 4], String> {
        let buffer = r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let origin = wgpu::Origin3d { x: x.min(self.size.0 - 1), y: y.min(self.size.1 - 1), z: 0 };
        let mut enc = r.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { origin, ..of.as_image_copy() },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: Default::default() },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        r.queue.submit([enc.finish()]);
        Ok(bytemuck::pod_read_unaligned(&read_back(&r.device, &[&buffer])?[0]))
    }

    /// As [`Self::id_at`], and how deep along the view.
    pub fn pick(&self, r: &Renderer, x: u32, y: u32) -> Result<(u32, f32), String> {
        let (w, h) = self.size;
        Ok(self.seen(r)?[(y.min(h - 1) * w + x.min(w - 1)) as usize])
    }

    /// [`Self::pick`] of every pixel, by rows from the top.
    pub fn seen(&self, r: &Renderer) -> Result<Vec<(u32, f32)>, String> {
        let (w, h) = self.size;
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let mut enc = r.device.create_command_encoder(&Default::default());
        for (from, buffer) in [(&self.ids, &self.pixels[0]), (&self.depth, &self.pixels[1])] {
            let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
            enc.copy_texture_to_buffer(from.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer, layout }, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        }
        r.queue.submit([enc.finish()]);
        let read = read_back(&r.device, &[&self.pixels[0], &self.pixels[1]])?;
        let at = |b: &[u8], i: usize| <[u8; 4]>::try_from(&b[i..i + 4]).expect("four bytes");
        Ok((0..h)
            .flat_map(|y| (0..w).map(move |x| (y * row + x * 4) as usize))
            .map(|i| (u32::from_le_bytes(at(&read[0], i)), 1.0 / f32::from_le_bytes(at(&read[1], i)).max(1e-9)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use wgpu::naga::{front::wgsl, valid};

    #[test]
    fn the_shaders_are_valid() {
        let module = wgsl::parse_str(&format!("{}{}", super::SHADER, super::SHOW)).unwrap_or_else(|e| panic!("{e}"));
        valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all()).validate(&module).unwrap();
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_scene_of_nothing_is_drawn() {
        use super::{NONE, Show, With};
        use crate::render::{Camera, Renderer, open_device};
        let nothing = crate::scene::Scene { mats: vec![bytemuck::Zeroable::zeroed()], ..Default::default() };
        let (device, queue, _) = open_device().unwrap();
        let r = Renderer::new(device, queue, &nothing, 16, 16).unwrap();
        let mut show = Show::new(&r, (16, 16));
        let camera: Camera = bytemuck::Zeroable::zeroed();
        assert!(r.counts(&camera).unwrap().pixels.iter().all(|n| *n == 0));
        let with = With { edges: show.has_edges(), effects: true, sun: Some([0.0, 0.0, -1.0]), ..Default::default() };
        show.draw(&r, &camera, &[[0.0; 4]; 8], [0.0; 3], with);
        assert!(show.seen(&r).unwrap().iter().all(|(id, _)| *id == NONE));
        assert_eq!(show.id_at(&r, 20, 3), Ok(NONE));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn a_slab_shades_the_floor_where_the_sun_puts_its_shadow() {
        use super::{Show, With};
        use crate::previs::query::View;
        use crate::render::{Camera, Renderer, open_device};
        use crate::scene::{Scene, Vertex};
        let (device, queue, _) = open_device().unwrap();
        // how bright the middle of the floor is under a slab 50 units up
        let scene = |things: &[(u32, f32, f32, f32)]| {
            let mut sc = Scene { targets: 2, mats: vec![bytemuck::Zeroable::zeroed(); 2], ..Default::default() };
            for &(id, x, half, z) in things {
                let corners = [[x - half, -half, z], [x + half, -half, z], [x + half, half, z], [x - half, half, z]];
                sc.indices.extend([0, 1, 2, 0, 2, 3].map(|i| sc.vertices.len() as u32 + i));
                sc.vertices.extend(corners.map(|pos| Vertex { pos, uv: [0.0; 2], id, mat: id, alpha: 1.0 }));
            }
            Renderer::new(device.clone(), queue.clone(), &sc, 64, 64).unwrap()
        };
        let floor = (0, 0.0, 200.0, 0.0);
        let shade = |x: f32, along: [f32; 3], casters: Option<&Renderer>| {
            let r = scene(&[floor, (1, x, 20.0, 50.0)]);
            let mut show = Show::new(&r, (64, 64));
            show.set_states(&r, &[0; 2]);
            let camera = Camera::new(&View::new([0.0, -150.0, 150.0], 0.0, 45.0, 60.0, f32::MAX), 64, 64, 1.0);
            show.draw(&r, &camera, &[[1.0; 4]; 8], [0.0; 3], With { sun: Some(along), casters, ..Default::default() });
            assert_eq!(show.id_at(&r, 32, 32), Ok(0));
            show.texel(&r, &show.picture, 32, 32).unwrap()[0]
        };
        let (down, east) = ([0.0, 0.0, -1.0], [0.6, 0.0, -0.8]);
        let open = shade(100.0, down, None);
        assert!(shade(0.0, down, None) + 50 < open);
        assert!(shade(-37.5, east, None) + 50 < shade(37.5, east, None));
        assert_eq!(shade(0.0, east, None), shade(37.5, east, None));
        let (alone, stand_in) = (scene(&[floor]), scene(&[(1, 0.0, 20.0, 50.0)]));
        assert_eq!(shade(0.0, down, Some(&alone)), open);
        assert_eq!(shade(100.0, down, Some(&stand_in)), shade(0.0, down, None));
    }
}
