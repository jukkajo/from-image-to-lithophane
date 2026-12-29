use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::egui_wgpu;
use glam::{Mat4, Vec3};
use litho_core::IndexedMesh;
use wgpu::util::DeviceExt;

use crate::state::{AppState, PreviewMode};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const BLIT_WGSL: &str = r#"
struct BlitOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blit(@builtin(vertex_index) idx: u32) -> BlitOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: BlitOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

@group(0) @binding(0)
var viewport_tex: texture_2d<f32>;
@group(0) @binding(1)
var viewport_sampler: sampler;

@fragment
fn fs_blit(in: BlitOut) -> @location(0) vec4<f32> {
    return textureSample(viewport_tex, viewport_sampler, in.uv);
}
"#;

/// Compact 28-byte vertex record uploaded directly to `wgpu` buffers.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct GpuVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub thickness: f32,
}

const _: () = assert!(std::mem::size_of::<GpuVertex>() == 28);

/// 16-byte-aligned uniform block bound at `@group(0) @binding(0)` in `shader.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct ViewportUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub light_dir: [f32; 4],
    pub light_color: [f32; 4],
    pub thickness_bounds: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ViewportUniforms>() == 128);

/// Arcball orbit, pan, and zoom camera for the 3D lithophane viewport.
#[derive(Debug, Clone)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.35,
            pitch: 0.15,
            distance: 220.0,
            target: Vec3::new(60.0, 45.0, 0.0),
        }
    }
}

impl OrbitCamera {
    /// Resets the camera to frame `mesh` comfortably in view.
    pub fn frame_mesh(&mut self, mesh: &IndexedMesh) {
        if mesh.positions.is_empty() {
            *self = Self::default();
            return;
        }
        let mut min_p = Vec3::splat(f32::INFINITY);
        let mut max_p = Vec3::splat(f32::NEG_INFINITY);
        for &p in &mesh.positions {
            let v = Vec3::from_array(p);
            min_p = min_p.min(v);
            max_p = max_p.max(v);
        }
        self.target = (min_p + max_p) * 0.5;
        let radius = ((max_p - min_p).length() * 0.5).max(10.0);
        self.distance = (radius * 2.4).clamp(25.0, 1500.0);
        self.yaw = 0.35;
        self.pitch = 0.15;
    }

    /// Applies clamped spherical orbit angles (radians).
    pub fn orbit(&mut self, delta_yaw: f32, delta_pitch: f32) {
        self.yaw += delta_yaw;
        self.pitch = (self.pitch + delta_pitch).clamp(-1.45, 1.45);
    }

    /// Applies clamped radial zoom factor (`> 0`).
    pub fn zoom(&mut self, zoom_factor: f32) {
        if zoom_factor.is_finite() && zoom_factor > 0.0 {
            self.distance = (self.distance * zoom_factor).clamp(15.0, 2000.0);
        }
    }

    /// Pans camera target parallel to the view plane.
    pub fn pan(&mut self, delta_x: f32, delta_y: f32) {
        let (_, eye) = self.view_proj_and_eye(1.0);
        let forward = (self.target - eye).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward).normalize_or_zero();
        let scale = self.distance * 0.0015;
        self.target += (-right * delta_x + up * delta_y) * scale;
    }

    /// Returns `(view_proj, camera_world_pos)` using `wgpu`'s right-handed `[0, 1]` NDC projection.
    pub fn view_proj_and_eye(&self, aspect: f32) -> (Mat4, Vec3) {
        let cos_p = self.pitch.cos();
        let offset = Vec3::new(
            self.distance * cos_p * self.yaw.sin(),
            self.distance * self.pitch.sin(),
            self.distance * cos_p * self.yaw.cos(),
        );
        let eye = self.target + offset;
        let view = Mat4::look_at_rh(eye, self.target, Vec3::Y);
        let proj = Mat4::perspective_rh(40.0_f32.to_radians(), aspect.max(0.05), 0.5, 5000.0);
        (proj * view, eye)
    }
}

/// Computes area-weighted smooth vertex normals and packs `GpuVertex` records.
pub fn build_gpu_vertices(mesh: &IndexedMesh) -> Vec<GpuVertex> {
    let mut accum = vec![Vec3::ZERO; mesh.positions.len()];

    for &[i0, i1, i2] in &mesh.indices {
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            mesh.positions.get(i0 as usize),
            mesh.positions.get(i1 as usize),
            mesh.positions.get(i2 as usize),
        ) else {
            continue;
        };
        let v0 = Vec3::from_array(p0);
        let v1 = Vec3::from_array(p1);
        let v2 = Vec3::from_array(p2);
        let face_normal = (v1 - v0).cross(v2 - v0);
        if face_normal.is_finite() {
            accum[i0 as usize] += face_normal;
            accum[i1 as usize] += face_normal;
            accum[i2 as usize] += face_normal;
        }
    }

    mesh.positions
        .iter()
        .enumerate()
        .map(|(idx, &pos)| {
            let n = accum[idx];
            let len_sq = n.length_squared();
            let normal = if len_sq.is_finite() && len_sq > 1e-24 {
                (n / len_sq.sqrt()).to_array()
            } else {
                [0.0, 0.0, 1.0]
            };
            let thickness = mesh.vertex_thickness.get(idx).copied().unwrap_or(1.5);
            GpuVertex {
                position: pos,
                normal,
                thickness,
            }
        })
        .collect()
}

/// Persistent `wgpu` pipelines, reusable mesh buffers, and resizeable offscreen depth targets.
pub struct ViewportGpuResources {
    mesh_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    vertex_buffer: Option<wgpu::Buffer>,
    vertex_capacity: usize,
    index_buffer: Option<wgpu::Buffer>,
    index_capacity: usize,
    index_count: u32,
    uploaded_mesh_version: u64,
    blit_pipeline: wgpu::RenderPipeline,
    blit_sampler: wgpu::Sampler,
    blit_bind_group_layout: wgpu::BindGroupLayout,
    offscreen_size: [u32; 2],
    offscreen_color_view: Option<wgpu::TextureView>,
    offscreen_depth_view: Option<wgpu::TextureView>,
    blit_bind_group: Option<wgpu::BindGroup>,
    target_format: wgpu::TextureFormat,
    max_texture_dim: u32,
}

impl ViewportGpuResources {
    /// Creates `mesh_pipeline`, `blit_pipeline`, and uniform buffers matching the `eframe` target format.
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("litho_backlit_shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let uniform_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("litho_uniform_bgl"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let initial_uniforms = ViewportUniforms {
            view_proj: Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 200.0, 1.0],
            light_dir: [0.35, 0.55, 0.75, 1.5],
            light_color: [1.0, 0.80, 0.56, 0.0],
            thickness_bounds: [0.8, 3.0, 1.0, 0.0],
        };

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("litho_uniform_buffer"),
            contents: bytemuck::bytes_of(&initial_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("litho_uniform_bg"),
            layout: &uniform_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let mesh_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("litho_mesh_pipeline_layout"),
            bind_group_layouts: &[&uniform_bind_group_layout],
            push_constant_ranges: &[],
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GpuVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };

        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("litho_mesh_pipeline"),
            layout: Some(&mesh_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[vertex_layout],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("litho_blit_shader"),
            source: wgpu::ShaderSource::Wgsl(BLIT_WGSL.into()),
        });

        let blit_bind_group_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("litho_blit_bgl"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });

        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("litho_blit_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let blit_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("litho_blit_pipeline_layout"),
            bind_group_layouts: &[&blit_bind_group_layout],
            push_constant_ranges: &[],
        });

        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("litho_blit_pipeline"),
            layout: Some(&blit_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blit_shader,
                entry_point: "vs_blit",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blit_shader,
                entry_point: "fs_blit",
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let max_texture_dim = device.limits().max_texture_dimension_2d.max(1);

        Self {
            mesh_pipeline,
            uniform_buffer,
            uniform_bind_group,
            vertex_buffer: None,
            vertex_capacity: 0,
            index_buffer: None,
            index_capacity: 0,
            index_count: 0,
            uploaded_mesh_version: 0,
            blit_pipeline,
            blit_sampler,
            blit_bind_group_layout,
            offscreen_size: [0, 0],
            offscreen_color_view: None,
            offscreen_depth_view: None,
            blit_bind_group: None,
            target_format,
            max_texture_dim,
        }
    }

    fn upload_mesh_if_dirty(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh_version: u64,
        mesh: &IndexedMesh,
    ) {
        if self.uploaded_mesh_version == mesh_version {
            return;
        }

        let vertices = build_gpu_vertices(mesh);
        let vertex_bytes = bytemuck::cast_slice(&vertices);
        let index_bytes = bytemuck::cast_slice(&mesh.indices);

        if vertex_bytes.is_empty() || index_bytes.is_empty() {
            self.index_count = 0;
            self.uploaded_mesh_version = mesh_version;
            return;
        }

        if self.vertex_buffer.is_none() || vertex_bytes.len() > self.vertex_capacity {
            let new_cap = vertex_bytes.len().next_power_of_two().max(1024);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("litho_vertex_buffer"),
                size: new_cap as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.vertex_buffer = Some(buf);
            self.vertex_capacity = new_cap;
        }
        if let Some(buf) = &self.vertex_buffer {
            queue.write_buffer(buf, 0, vertex_bytes);
        }

        if self.index_buffer.is_none() || index_bytes.len() > self.index_capacity {
            let new_cap = index_bytes.len().next_power_of_two().max(1024);
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("litho_index_buffer"),
                size: new_cap as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.index_buffer = Some(buf);
            self.index_capacity = new_cap;
        }
        if let Some(buf) = &self.index_buffer {
            queue.write_buffer(buf, 0, index_bytes);
        }

        self.index_count = (mesh.indices.len() * 3) as u32;
        self.uploaded_mesh_version = mesh_version;
    }

    fn ensure_offscreen_targets(&mut self, device: &wgpu::Device, width_px: u32, height_px: u32) {
        let w = width_px.clamp(1, self.max_texture_dim);
        let h = height_px.clamp(1, self.max_texture_dim);
        if self.offscreen_size == [w, h] && self.offscreen_color_view.is_some() {
            return;
        }

        let extent = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("litho_offscreen_color"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("litho_offscreen_depth"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let blit_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("litho_blit_bg"),
            layout: &self.blit_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
            ],
        });

        self.offscreen_size = [w, h];
        self.offscreen_color_view = Some(color_view);
        self.offscreen_depth_view = Some(depth_view);
        self.blit_bind_group = Some(blit_bind_group);
    }
}

struct LithoPaintCallback {
    mesh: Option<Arc<IndexedMesh>>,
    mesh_version: u64,
    uniforms: ViewportUniforms,
    width_px: u32,
    height_px: u32,
}

impl egui_wgpu::CallbackTrait for LithoPaintCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(gpu) = callback_resources.get_mut::<ViewportGpuResources>() else {
            return Vec::new();
        };

        gpu.ensure_offscreen_targets(device, self.width_px, self.height_px);

        let mut uniforms = self.uniforms;
        uniforms.thickness_bounds[3] = if gpu.target_format.is_srgb() {
            1.0
        } else {
            0.0
        };
        queue.write_buffer(&gpu.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        if let Some(mesh) = &self.mesh {
            gpu.upload_mesh_if_dirty(device, queue, self.mesh_version, mesh);
        } else {
            gpu.index_count = 0;
        }

        let (Some(color_view), Some(depth_view)) =
            (&gpu.offscreen_color_view, &gpu.offscreen_depth_view)
        else {
            return Vec::new();
        };

        let mut pass = egui_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("litho_3d_offscreen_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.025,
                        g: 0.028,
                        b: 0.036,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        if gpu.index_count > 0 {
            if let (Some(vb), Some(ib)) = (&gpu.vertex_buffer, &gpu.index_buffer) {
                pass.set_pipeline(&gpu.mesh_pipeline);
                pass.set_bind_group(0, &gpu.uniform_bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..gpu.index_count, 0, 0..1);
            }
        }

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(gpu) = callback_resources.get::<ViewportGpuResources>() else {
            return;
        };
        let Some(blit_bg) = &gpu.blit_bind_group else {
            return;
        };
        render_pass.set_pipeline(&gpu.blit_pipeline);
        render_pass.set_bind_group(0, blit_bg, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

/// Renders the interactive 3D backlit viewport header, `wgpu` canvas, empty prompt, and status pill.
pub fn render_viewport(ui: &mut egui::Ui, state: &mut AppState, camera: &mut OrbitCamera) {
    if state.camera_needs_reset {
        if let Some(mesh) = &state.latest_mesh {
            camera.frame_mesh(mesh);
            state.camera_needs_reset = false;
        }
    }

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Preview").strong());
        for mode in [
            PreviewMode::BacklitWarm3000K,
            PreviewMode::BacklitDaylight6000K,
            PreviewMode::WhitePlastic,
        ] {
            if ui
                .selectable_label(state.preview_mode == mode, mode.label())
                .clicked()
            {
                state.preview_mode = mode;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Reset View").clicked() {
                if let Some(mesh) = &state.latest_mesh {
                    camera.frame_mesh(mesh);
                } else {
                    *camera = OrbitCamera::default();
                }
            }
            if state.is_computing {
                ui.spinner();
                ui.label(egui::RichText::new("Meshing...").small());
            } else if state.is_exporting {
                ui.spinner();
                ui.label(egui::RichText::new("Exporting STL...").small());
            }
        });
    });

    ui.separator();

    let status_bar_height = 28.0;
    let available = ui.available_size();
    let canvas_size = egui::vec2(
        available.x.max(64.0),
        (available.y - status_bar_height - 8.0).max(120.0),
    );

    let (rect, response) = ui.allocate_exact_size(canvas_size, egui::Sense::click_and_drag());

    if response.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
        let delta = response.drag_delta();
        camera.orbit(-delta.x * 0.008, delta.y * 0.008);
    } else if response.dragged_by(egui::PointerButton::Secondary)
        || response.dragged_by(egui::PointerButton::Middle)
        || (response.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.shift))
    {
        let delta = response.drag_delta();
        camera.pan(delta.x, delta.y);
    }

    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            let factor = (1.0 - scroll * 0.002).clamp(0.7, 1.3);
            camera.zoom(factor);
        }
    }

    if response.double_clicked() {
        if let Some(mesh) = &state.latest_mesh {
            camera.frame_mesh(mesh);
        } else {
            *camera = OrbitCamera::default();
        }
    }

    let ppp = ui.ctx().pixels_per_point();
    let width_px = ((rect.width() * ppp).round() as u32).max(1);
    let height_px = ((rect.height() * ppp).round() as u32).max(1);
    let aspect = rect.width() / rect.height().max(1.0);
    let (view_proj, eye) = camera.view_proj_and_eye(aspect);

    let mu = state.params.optical.attenuation_mu.max(0.0);
    let t_min = state.params.optical.t_min_mm;
    let t_max = state.params.optical.t_max_mm;
    let lamp_gain = (mu * t_min).exp().min(64.0);
    let tint = state.preview_mode.light_color();

    let key = Vec3::new(0.45, 0.65, 0.85).normalize();
    let uniforms = ViewportUniforms {
        view_proj: view_proj.to_cols_array_2d(),
        camera_pos: [eye.x, eye.y, eye.z, 1.0],
        light_dir: [key.x, key.y, key.z, mu],
        light_color: [tint[0], tint[1], tint[2], state.preview_mode.mode_id()],
        thickness_bounds: [t_min, t_max, lamp_gain, 0.0],
    };

    let callback = egui_wgpu::Callback::new_paint_callback(
        rect,
        LithoPaintCallback {
            mesh: state.latest_mesh.as_ref().map(Arc::clone),
            mesh_version: state.mesh_version,
            uniforms,
            width_px,
            height_px,
        },
    );
    ui.painter().add(callback);

    if state.loaded_image.is_none() {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Open or drop a PNG / JPG / WebP photo to preview your backlit lithophane",
            egui::FontId::proportional(15.0),
            egui::Color32::from_gray(200),
        );
    }

    ui.add_space(4.0);
    render_status_pill(ui, state);
}

fn render_status_pill(ui: &mut egui::Ui, state: &AppState) {
    let text = match (
        &state.latest_report,
        state.latest_dims_mm,
        state.latest_stl_bytes,
    ) {
        (Some(report), Some(dims), Some(bytes)) => {
            let badge = if report.open_edges == 0 && report.non_manifold_edges == 0 {
                "✓ Watertight"
            } else {
                "⚠ Non-Manifold"
            };
            let mb = bytes as f64 / (1024.0 * 1024.0);
            format!(
                "{badge} | {:.1}×{:.1}×{:.1} mm | {} tris | {:.1} MB",
                dims[0],
                dims[1],
                dims[2],
                format_thousands(report.triangle_count),
                mb
            )
        }
        _ => "No mesh generated yet".to_string(),
    };

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(text).monospace().small());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new("Drag: Orbit | Shift/Right-Drag: Pan | Scroll: Zoom")
                    .small()
                    .weak(),
            );
        });
    });
}

fn format_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_vertex_and_uniform_layouts_match_wgsl_sizes() {
        assert_eq!(std::mem::size_of::<GpuVertex>(), 28);
        assert_eq!(std::mem::size_of::<ViewportUniforms>(), 128);
        assert_eq!(format_thousands(778420), "778,420");
    }

    #[test]
    fn orbit_camera_clamps_pitch_and_distance() {
        let mut cam = OrbitCamera::default();
        cam.orbit(0.5, 50.0);
        assert!(cam.pitch <= 1.45 + 1e-6);
        cam.orbit(0.0, -100.0);
        assert!(cam.pitch >= -1.45 - 1e-6);

        cam.zoom(1000.0);
        assert!(cam.distance <= 2000.0 + 1e-6);
        cam.zoom(0.0001);
        assert!(cam.distance >= 15.0 - 1e-6);
    }

    #[test]
    fn build_gpu_vertices_produces_finite_unit_normals() {
        let mesh = IndexedMesh {
            positions: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]],
            indices: vec![[0, 1, 2]],
            vertex_thickness: vec![0.8, 1.5, 2.2],
        };

        let verts = build_gpu_vertices(&mesh);
        assert_eq!(verts.len(), 3);
        for v in verts {
            let n = Vec3::from_array(v.normal);
            assert!(n.is_finite());
            assert!((n.length() - 1.0).abs() < 1e-5);
            assert!((n.z - 1.0).abs() < 1e-5);
        }
    }
}
