use anyhow::Result;
use glam::{Mat4, Vec3};
use std::mem;
use std::num::NonZeroU64;
use std::sync::Arc;
use wgpu::StoreOp;
use wgpu::util::DeviceExt;
use wgpu::util::RenderEncoder;
use winit::window::Window;

use gpu::GpuContext;

use crate::asset_manager::AssetManager;
use crate::asset_manager::MeshId;
use crate::asset_manager::light::ShadowMatrix;
use crate::asset_manager::light::{Light, LightParams, LightUniform, MAX_LIGHTS};
use crate::asset_manager::material::MAX_MAT;
use crate::asset_manager::material::MatId;
use crate::asset_manager::mesh::{Mesh, Vertex};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

pub mod gpu;

pub struct IndexBufferLayout;

impl IndexBufferLayout {
    pub fn buffer_layout<'a>() -> wgpu::VertexBufferLayout<'a> {
        wgpu::VertexBufferLayout {
            array_stride: mem::size_of::<u32>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[wgpu::VertexAttribute {
                offset: 0,
                shader_location: 4,
                format: wgpu::VertexFormat::Uint32,
            }],
        }
    }
}

//pub struct RenderResource(wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroupLayout);

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable, Debug)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4], // 64 bytes
    pub camera_pos: [f32; 3],     // 12 bytes
    pub _pad0: f32,               // 4 bytes padding -> align to 16
}

impl CameraUniform {
    pub fn identity() -> Self {
        Self {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 0.0],
            _pad0: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub fov_y_radians: f32,
    pub z_near: f32,
    pub z_far: f32,
    pub aspect: f32,
}

impl Camera {
    pub fn view_proj(&self) -> Mat4 {
        let view = Mat4::look_at_rh(self.eye, self.target, self.up);
        let proj = Mat4::perspective_rh(self.fov_y_radians, self.aspect, self.z_near, self.z_far);
        proj * view
    }
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 5.0, 10.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            fov_y_radians: std::f32::consts::FRAC_PI_4, // 45 degrees
            z_near: 0.1,
            z_far: 1000.0,
            aspect: 16.0 / 9.0,
        }
    }
}

pub struct RenderCommand {
    pub mesh_id: MeshId,
}

pub struct Command {
    pub mesh_ids: Vec<MeshId>,
    pub transforms: Vec<[[f32; 4]; 4]>,
}

pub struct ForwardRenderer {
    pub context: gpu::GpuContext,
    pub asset: AssetManager,

    // Forward pass
    pub pipeline: wgpu::RenderPipeline,
    pub camera_buffer: wgpu::Buffer,
    pub camera: Camera,
    pub light_ssbo: wgpu::Buffer,
    pub light_params: wgpu::Buffer,
    pub scene_bgl: wgpu::BindGroupLayout,
    pub scene_bg: wgpu::BindGroup,
    pub depth_tex: wgpu::Texture,
    pub depth_view: wgpu::TextureView,

    // Materials
    pub mat_bg: wgpu::BindGroup,
    pub mat_bgl: wgpu::BindGroupLayout,
    pub tex_bgl: wgpu::BindGroupLayout,

    // --- New: Shadow pass ---
    pub shadow_texture: wgpu::Texture,  // The array texture
    pub shadow_view: wgpu::TextureView, // Array view for sampling
    pub shadow_sampler: wgpu::Sampler,  // Comparison sampler
    pub shadow_layer_views: Vec<wgpu::TextureView>, // Per-light slice views for rendering
    pub shadow_pipeline: wgpu::RenderPipeline, // Depth-only pipeline
    pub shadow_buffer: wgpu::Buffer,
    pub shadow_bgl: wgpu::BindGroupLayout,
    pub shadow_bg: wgpu::BindGroup,

    pub index_buffer: wgpu::Buffer,
}

impl ForwardRenderer {
    pub async fn new(window: &Arc<Window>) -> Result<Self> {
        let ctx = GpuContext::new(window).await?;

        let asset = AssetManager::new(ctx.device.clone(), ctx.queue.clone());

        let mat_bgl = ctx
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Material BGL"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });

        let mat_bg = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material BG"),
            layout: &mat_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: asset.mat_buffer.as_entire_binding(),
            }],
        });

        let (shadow_texture, shadow_view, shadow_sampler, shadow_layer_views) =
            Self::create_shadow_resources(&ctx.device, MAX_LIGHTS as u32, 4096);

        let (shadow_pipeline, shadow_bgl, shadow_buffer, shadow_bg) =
            Self::create_shadow_pipeline(&ctx.device, MAX_LIGHTS, ctx.config.format);

        let (camera_buffer, light_ssbo, light_params, scene_bgl, scene_bg) =
            Self::create_scene_bindings(
                &ctx.device,
                MAX_LIGHTS,
                &shadow_view,
                &shadow_sampler,
                &shadow_buffer,
            );

        let tex_bgl = Self::create_tex(&ctx.device);

        let depth_tex = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Depth"),
            size: wgpu::Extent3d {
                width: ctx.config.width,
                height: ctx.config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        //let vertex_layout = Vertex::buffer_layout();

        let bind_group_layouts = &[&scene_bgl, &tex_bgl, &mat_bgl];

        let pipeline = Self::create_forward_pipeline(
            &ctx.device,
            ctx.config.format,
            bind_group_layouts,
            DEPTH_FORMAT,
        );

        let vertex_indices: Vec<u32> = (0..MAX_LIGHTS as _).collect();
        let index_buffer = ctx
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Index Vertex Buffer"),
                contents: bytemuck::cast_slice(&vertex_indices),
                usage: wgpu::BufferUsages::VERTEX,
            });

        Ok(Self {
            index_buffer,
            context: ctx,
            asset,
            pipeline,
            camera_buffer,
            camera: Camera {
                eye: Vec3::new(0.0, 0.0, 5.0),
                target: Vec3::ZERO,
                up: Vec3::Y,
                fov_y_radians: 60.0f32.to_radians(),
                z_near: 0.1,
                z_far: 100.0,
                aspect: 1.0,
            },
            light_ssbo,
            light_params,
            scene_bgl,
            scene_bg,
            depth_tex,
            depth_view,
            mat_bg,
            mat_bgl,

            tex_bgl,

            // shadow map
            shadow_texture,
            shadow_view,
            shadow_sampler,
            shadow_layer_views,
            shadow_pipeline,
            shadow_buffer,
            shadow_bgl,
            shadow_bg,
        })
    }

    pub fn create_forward_pipeline(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        bind_group_layouts: &[&wgpu::BindGroupLayout],
        depth_format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        // Load the shader module
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Forward Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "../shaders/forward.wgsl"
            ))),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Forward Pipeline Layout"),
            bind_group_layouts,
            push_constant_ranges: &[],
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Forward Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Vertex::buffer_layout(), IndexBufferLayout::buffer_layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }

        let ctx = &mut self.context;
        ctx.config.width = width;
        ctx.config.height = height;
        ctx.surface.configure(&ctx.device, &ctx.config);

        self.depth_tex = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.depth_view = self
            .depth_tex
            .create_view(&wgpu::TextureViewDescriptor::default());

        self.camera.aspect = width as f32 / height as f32;
        self.update_camera_buffer();
    }

    pub fn update_camera_buffer(&mut self) {
        let vp = self.camera.view_proj();
        let cu = CameraUniform {
            view_proj: vp.to_cols_array_2d(),
            camera_pos: self.camera.eye.to_array(), // assuming glam::Vec3
            _pad0: 0.0,
        };
        self.context
            .queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cu));
    }

    pub fn create_scene_bindings(
        device: &wgpu::Device,
        max_lights: usize,
        shadow_view: &wgpu::TextureView,
        shadow_sampler: &wgpu::Sampler,
        shadow_buffer: &wgpu::Buffer,
    ) -> (
        wgpu::Buffer, // Camera UBO
        wgpu::Buffer, // Lights SSBO
        wgpu::Buffer, // Light Params UBO
        wgpu::BindGroupLayout,
        wgpu::BindGroup,
    ) {
        // --- Create Buffers ---

        // 1. Camera Buffer
        let cam = CameraUniform::identity();
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera Buffer"),
            contents: bytemuck::bytes_of(&cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // 2. Lights Storage Buffer
        let light_stride = std::mem::size_of::<LightUniform>() as u64;
        let lights_size = (max_lights as u64).saturating_mul(light_stride);
        let lights_ssbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lights SSBO"),
            size: lights_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // 3. Light Params Buffer
        let params_ubo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Light Params UBO"),
            size: std::mem::size_of::<LightParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // --- Create Combined Layout and Bind Group ---

        let scene_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Scene BGL"),
                entries: &[
                    // binding 0: Camera Uniform
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 1: Lights Storage Buffer
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT, // Only needed in fragment shader
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    // binding 2: Light Count Uniform
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT, // Only needed in fragment shader
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<LightParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Shadow map array
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Depth,
                            view_dimension: wgpu::TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // Shadow sampler
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: wgpu::BufferSize::new(
                                mem::size_of::<ShadowMatrix>() as _
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let scene_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scene BG"),
            layout: &scene_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lights_ssbo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_ubo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: shadow_buffer.as_entire_binding(),
                },
            ],
        });

        (camera_buffer, lights_ssbo, params_ubo, scene_bgl, scene_bg)
    }

    pub fn create_shadow_resources(
        device: &wgpu::Device,
        max_lights: u32,
        size: u32,
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Sampler,
        Vec<wgpu::TextureView>,
    ) {
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Shadow Map Array"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: max_lights,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[wgpu::TextureFormat::Depth32Float],
        });

        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("Shadow Map Array View"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Shadow Sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });

        let shadow_layer_views = (0..max_lights)
            .map(|i| {
                shadow_texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some(&format!("Shadow Layer View {}", i)),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: i,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();

        (
            shadow_texture,
            shadow_view,
            shadow_sampler,
            shadow_layer_views,
        )
    }

    pub fn create_shadow_pipeline(
        device: &wgpu::Device,
        max_lights: usize,
        surface_format: wgpu::TextureFormat,
    ) -> (
        wgpu::RenderPipeline,
        wgpu::BindGroupLayout,
        wgpu::Buffer,
        wgpu::BindGroup,
    ) {
        let shadow_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Shadow Bind Group Layout (Storage)"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(mem::size_of::<ShadowMatrix>() as _),
                },
                count: None,
            }],
        });

        let shadow_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Shadow (Light Matrix) Storage Buffer"),
            size: (mem::size_of::<ShadowMatrix>() * max_lights) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let shadow_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Shadow Bind Group (Storage)"),
            layout: &shadow_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_buffer.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Shadow Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(include_str!(
                "../shaders/shadow.wgsl"
            ))),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Shadow Pipeline Layout"),
            bind_group_layouts: &[&shadow_bgl],
            push_constant_ranges: &[],
        });

        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Shadow Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Vertex::buffer_layout(), IndexBufferLayout::buffer_layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            //fragment: None,
            fragment: Some(wgpu::FragmentState {
                module: &shader,              // Your shadow shader module
                entry_point: Some("fs_main"), // The fragment entry point we added
                targets: &[Some(wgpu::ColorTargetState {
                    // Use the same format as your main pipeline
                    format: surface_format,
                    // No blending is needed for a simple debug view
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Front),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        (shadow_pipeline, shadow_bgl, shadow_buffer, shadow_bg)
    }

    pub fn create_light(
        device: &wgpu::Device,
        max_lights: usize,
    ) -> (
        wgpu::Buffer,
        wgpu::Buffer,
        wgpu::BindGroupLayout,
        wgpu::BindGroup,
    ) {
        let light_bgl =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Light BGL"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<LightParams>() as u64
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let limits = device.limits();
        let light_stride = std::mem::size_of::<LightUniform>() as u64;
        let mut lights_size = (max_lights as u64).saturating_mul(light_stride);

        let max_storage_bytes =
            (limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size);

        lights_size = lights_size.min(max_storage_bytes);

        let lights_ssbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lights SSBO"),
            size: lights_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params_ubo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Light Params UBO"),
            size: std::mem::size_of::<LightParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let light_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Light BG"),
            layout: &light_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: lights_ssbo.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params_ubo.as_entire_binding(),
                },
            ],
        });

        (lights_ssbo, params_ubo, light_bgl, light_bg)
    }

    pub fn create_camera(
        device: &wgpu::Device,
    ) -> (wgpu::Buffer, wgpu::BindGroupLayout, wgpu::BindGroup) {
        let cam = CameraUniform::identity();
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera Buffer"),
            contents: bytemuck::bytes_of(&cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Camera BGL"),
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

        let camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Camera Bind Group"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });
        (camera_buffer, camera_bgl, camera_bg)
    }

    pub fn create_tex(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        let texture_group_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("TextureGroup BGL"),
            entries: &[
                // base_color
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
                // metallic_roughness
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // normal
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // emissive
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        texture_group_bgl
    }
    pub fn create_texture_group_bind_group(
        &self,
        device: &wgpu::Device,
        material_index: usize,
    ) -> wgpu::BindGroup {
        let texture_group = &self.asset.tex_by_mat[material_index];

        let base_color = &self.asset.textures[texture_group.base_color];
        let metallic_roughness = &self.asset.textures[texture_group.metallic_roughness];
        let normal = &self.asset.textures[texture_group.normal];
        let emissive = &self.asset.textures[texture_group.emissive];

        let base_color_sampler = &self.asset.samplers[base_color.sampler];
        let metallic_roughness_sampler = &self.asset.samplers[metallic_roughness.sampler];
        let normal_sampler = &self.asset.samplers[normal.sampler];
        let emissive_sampler = &self.asset.samplers[emissive.sampler];

        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("TextureGroup BindGroup"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&base_color.tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(base_color_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&metallic_roughness.tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(metallic_roughness_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&normal.tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(normal_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&emissive.tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(emissive_sampler),
                },
            ],
        })
    }

    pub fn render(&mut self, lights: &[Light], cam: &Camera, action: &[RenderCommand]) {
        self.camera = cam.clone();
        self.update_camera_buffer();

        let ctx = &self.context;
        let device = &ctx.device;
        let queue = &ctx.queue;

        //let vp = cam.view_proj();
        //let cu = CameraUniform {
        //    view_proj: vp.to_cols_array_2d(),
        //};
        //queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cu));

        let frame = match ctx.surface.get_current_texture() {
            Ok(f) => f,
            Err(err) => {
                match err {
                    wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated => {
                        ctx.surface.configure(&ctx.device, &ctx.config);
                    }
                    wgpu::SurfaceError::OutOfMemory => {
                        eprintln!("wgpu: OutOfMemory on surface get_current_texture");
                        std::process::exit(1);
                    }
                    wgpu::SurfaceError::Timeout => {
                        eprintln!("wgpu: surface acquire timeout; skipping frame");
                    }
                    _ => {
                        eprintln!("wgpu: surface acquire error; skipping frame");
                    }
                }
                return;
            }
        };

        let color_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let depth_view = &self.depth_view;

        // upload lights
        {
            let light_buf = &self.light_ssbo;
            let params_buf = &self.light_params;

            let count = lights.len().min(MAX_LIGHTS);
            let mut tmp: Vec<LightUniform> = Vec::with_capacity(count);
            let mut shadow_matrices: Vec<ShadowMatrix> = Vec::with_capacity(count);
            for l in lights.iter().take(count) {
                let mut uniform: LightUniform = l.into();
                uniform.shadow_indices = [0, 1];

                tmp.push(uniform);

                shadow_matrices.push(ShadowMatrix {
                    view_proj: l.calc_view_proj(),
                });
            }

            if count > 0 {
                queue.write_buffer(light_buf, 0, bytemuck::cast_slice(&tmp));

                queue.write_buffer(
                    &self.shadow_buffer,
                    0,
                    bytemuck::cast_slice(&shadow_matrices),
                );
            }

            let params = LightParams {
                count: count as u32,
                _pad: [0; 3],
            };
            queue.write_buffer(params_buf, 0, bytemuck::bytes_of(&params));
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Forward Encoder"),
        });

        {
            let count = lights.len().min(MAX_LIGHTS);
            for i in 0..count {
                let stride: u64 = mem::size_of::<u32>() as u64;

                let current_offset = i as u64 * stride;
                let next_offset = (i as u64 + 1) * stride;

                let mut shadow_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Shadow Pass"),
                    //color_attachments: &[],
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    //depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    //    view: &self.shadow_layer_views[i],
                    //    depth_ops: Some(wgpu::Operations {
                    //        load: wgpu::LoadOp::Clear(1.0),
                    //        store: StoreOp::Store,
                    //    }),
                    //    stencil_ops: None,
                    //}),
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });

                shadow_pass.set_pipeline(&self.shadow_pipeline);
                shadow_pass.set_bind_group(0, &self.shadow_bg, &[]);

                for cmd in action {
                    let mesh: &Mesh = self.asset.mesh(cmd.mesh_id).expect("mesh not found");
                    shadow_pass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));

                    shadow_pass
                        .set_vertex_buffer(1, self.index_buffer.slice(current_offset..next_offset));

                    if let (Some(index_buf), Some(index_fmt)) =
                        (mesh.index_buf.as_ref(), mesh.index_format)
                    {
                        shadow_pass.set_index_buffer(index_buf.slice(..), index_fmt);

                        for p in &mesh.primitives {
                            let first = p.first_index;
                            let count = p.index_count;
                            shadow_pass.draw_indexed(first..first + count, p.base_vertex, 0..1);
                        }
                    }
                }
            }
        }

        //{
        //    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        //        label: Some("Forward Pass"),
        //        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
        //            view: &color_view,
        //            resolve_target: None,
        //            ops: wgpu::Operations {
        //                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        //                store: StoreOp::Store,
        //            },
        //            depth_slice: None,
        //        })],
        //        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
        //            view: depth_view,
        //            depth_ops: Some(wgpu::Operations {
        //                load: wgpu::LoadOp::Clear(1.0),
        //                store: StoreOp::Store,
        //            }),
        //            stencil_ops: None,
        //        }),
        //        timestamp_writes: None,
        //        occlusion_query_set: None,
        //    });
        //
        //    rpass.set_pipeline(&self.pipeline);
        //    rpass.set_bind_group(0, &self.scene_bg, &[]);
        //    rpass.set_bind_group(2, &self.mat_bg, &[]);
        //
        //    for cmd in action {
        //        let mesh: &Mesh = self.asset.mesh(cmd.mesh_id).expect("mesh not found");
        //
        //        rpass.set_vertex_buffer(0, mesh.vertex_buf.slice(..));
        //
        //        if let (Some(index_buf), Some(index_fmt)) =
        //            (mesh.index_buf.as_ref(), mesh.index_format)
        //        {
        //            rpass.set_index_buffer(index_buf.slice(..), index_fmt);
        //
        //            for p in &mesh.primitives {
        //                let offset = p.material.0 as u64;
        //                let stride: u64 = mem::size_of::<u32>() as u64;
        //
        //                let current_offset = offset as u64 * stride;
        //                let next_offset = (offset as u64 + 1) * stride;
        //
        //                rpass.set_vertex_buffer(
        //                    1,
        //                    self.index_buffer.slice(current_offset..next_offset),
        //                );
        //
        //                let tex_bg = self.create_texture_group_bind_group(device, p.material.0);
        //                rpass.set_bind_group(1, &tex_bg, &[]);
        //
        //                let first = p.first_index;
        //                let count = p.index_count;
        //                rpass.draw_indexed(first..first + count, p.base_vertex, 0..1);
        //            }
        //        }
        //    }
        //}

        queue.submit(Some(encoder.finish()));
        frame.present();
    }
}
