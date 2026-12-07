//! GPU resources for the dust and the airflow solver.
//!
//! The airflow runs on a 32x16x32 MAC grid (six `vec4` storage buffers), the
//! tube irradiance on a 48x24x48 grid, and 120 000 dust billboards read the
//! simulated state. Ports `08/airflow.js`, `08/tube-field.js` and the compute
//! half of `08/particles.js`.

#![allow(clippy::too_many_arguments)]

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

/// Upstream particle count (`PARTICLE_COUNT`).
pub const PARTICLE_COUNT: u32 = 120_000;
/// Air grid dimensions.
pub const AIR_GRID: [u32; 3] = [32, 16, 32];
/// Air cell count.
pub const AIR_CELLS: u64 = 32 * 16 * 32;
/// Tube irradiance grid dimensions.
pub const LIGHT_GRID: [u32; 3] = [48, 24, 48];
/// Tube irradiance voxel count.
pub const LIGHT_VOXELS: u64 = 48 * 24 * 48;
/// Pressure iterations.
pub const PRESSURE_ITERATIONS: usize = 20;

/// Air uniforms (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AirUniforms {
    /// Simulation step in seconds.
    pub step: f32,
    /// Scene clock.
    pub clock: f32,
    /// Turbulence amount.
    pub turbulence: f32,
    /// Active particle count.
    pub particle_count: f32,
}

/// Dust display uniforms (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct DustUniforms {
    /// Particle brightness.
    pub brightness: f32,
    /// Grain size.
    pub size: f32,
    /// Near plane.
    pub near: f32,
    /// Far plane.
    pub far: f32,
}

/// One quad corner.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct QuadVertex {
    corner: [f32; 2],
    uv: [f32; 2],
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn storage_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    read_only: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

/// Deterministic seed table (the upstream LCG, `randomState = 8157`).
pub fn seed_data(count: u32) -> Vec<[f32; 4]> {
    let mut state: u32 = 8157;
    let mut random = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state as f32 / 4_294_967_296.0
    };
    (0..count)
        .map(|_| [random(), random(), random(), random()])
        .collect()
}

struct AirKernels {
    reset: wgpu::ComputePipeline,
    vorticity: wgpu::ComputePipeline,
    advect: wgpu::ComputePipeline,
    divergence: wgpu::ComputePipeline,
    relax_a: wgpu::ComputePipeline,
    relax_b: wgpu::ComputePipeline,
    clear: wgpu::ComputePipeline,
    project: wgpu::ComputePipeline,
}

/// The dust and airflow GPU state.
pub struct DustGpu {
    queue: wgpu::Queue,
    air_uniforms: wgpu::Buffer,
    dust_uniforms: wgpu::Buffer,
    seeds: wgpu::Buffer,
    state: wgpu::Buffer,
    _velocity: wgpu::Buffer,
    air_velocity: wgpu::Buffer,
    _air_advected: wgpu::Buffer,
    _pressure_a: wgpu::Buffer,
    _pressure_b: wgpu::Buffer,
    _air_divergence: wgpu::Buffer,
    _air_curl: wgpu::Buffer,
    light_field: wgpu::Buffer,

    sim_bind_group: wgpu::BindGroup,
    air_bind_group: wgpu::BindGroup,
    render_bind_group: wgpu::BindGroup,
    render_layout: wgpu::BindGroupLayout,

    tube_pipeline: wgpu::ComputePipeline,
    dust_reset: wgpu::ComputePipeline,
    dust_advect: wgpu::ComputePipeline,
    air: AirKernels,
    render_pipeline: wgpu::RenderPipeline,
    quad_vertices: wgpu::Buffer,
    quad_indices: wgpu::Buffer,

    _particle_texture: wgpu::Texture,
    particle_view: wgpu::TextureView,

    count: u32,
    step: f32,
    last_time: Option<f32>,
    air_initialized: bool,
    dust_initialized: bool,
}

impl DustGpu {
    /// Build every resource. `scene_uniforms` is the shared scene uniform
    /// buffer (the tube table lives there); the depth views are the opaque
    /// passes' targets.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_uniforms: &wgpu::Buffer,
        room_depth: &wgpu::TextureView,
        neon_depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Self {
        let count = PARTICLE_COUNT;
        let air_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tesseract-air-uniforms"),
            size: std::mem::size_of::<AirUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dust_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tesseract-dust-uniforms"),
            size: std::mem::size_of::<DustUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let seeds = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tesseract-dust-seeds"),
            contents: bytemuck::cast_slice(&seed_data(count)),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let particle_bytes = count as u64 * 16;
        let state = storage_buffer(device, "tesseract-dust-state", particle_bytes);
        let velocity = storage_buffer(device, "tesseract-dust-velocity", particle_bytes);
        let air_bytes = AIR_CELLS * 16;
        let air_velocity = storage_buffer(device, "tesseract-air-velocity", air_bytes);
        let air_advected = storage_buffer(device, "tesseract-air-advected", air_bytes);
        let pressure_a = storage_buffer(device, "tesseract-air-pressure-a", air_bytes);
        let pressure_b = storage_buffer(device, "tesseract-air-pressure-b", air_bytes);
        let air_divergence = storage_buffer(device, "tesseract-air-divergence", air_bytes);
        let air_curl = storage_buffer(device, "tesseract-air-curl", air_bytes);
        let light_field = storage_buffer(device, "tesseract-tube-field", LIGHT_VOXELS * 12);

        // The shared simulation layout: scene + air uniforms, then every
        // storage buffer the dust and airflow kernels touch.
        let sim_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-dust-sim-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                uniform_entry(1, wgpu::ShaderStages::COMPUTE),
                storage_entry(2, wgpu::ShaderStages::COMPUTE, true),
                storage_entry(3, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(4, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(5, wgpu::ShaderStages::COMPUTE, true),
                storage_entry(6, wgpu::ShaderStages::COMPUTE, false),
            ],
        });
        let sim_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-dust-sim-bind-group"),
            layout: &sim_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: air_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: seeds.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: air_velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: light_field.as_entire_binding(),
                },
            ],
        });
        let air_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-air-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::COMPUTE),
                storage_entry(1, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(2, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(3, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(4, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(5, wgpu::ShaderStages::COMPUTE, false),
                storage_entry(6, wgpu::ShaderStages::COMPUTE, false),
            ],
        });
        let air_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-air-bind-group"),
            layout: &air_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: air_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: air_velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: air_advected.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: pressure_a.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: pressure_b.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: air_divergence.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: air_curl.as_entire_binding(),
                },
            ],
        });

        // Shaders.
        let air_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-air-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("airflow.wgsl").into()),
        });
        let dust_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-dust-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("dust.wgsl").into()),
        });
        let render_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-dust-render-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("dust_render.wgsl").into()),
        });

        let sim_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tesseract-dust-sim-pipeline-layout"),
            bind_group_layouts: &[Some(&sim_layout)],
            immediate_size: 0,
        });
        let air_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tesseract-air-pipeline-layout"),
            bind_group_layouts: &[Some(&air_layout)],
            immediate_size: 0,
        });
        let compute = |label: &str,
                       module: &wgpu::ShaderModule,
                       entry: &str,
                       layout: &wgpu::PipelineLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let tube_pipeline = compute(
            "tesseract-tube-field",
            &dust_shader,
            "tube_irradiance",
            &sim_pipeline_layout,
        );
        let dust_reset = compute(
            "tesseract-dust-reset",
            &dust_shader,
            "dust_reset",
            &sim_pipeline_layout,
        );
        let dust_advect = compute(
            "tesseract-dust-advect",
            &dust_shader,
            "dust_advect",
            &sim_pipeline_layout,
        );
        let air = AirKernels {
            reset: compute(
                "tesseract-air-reset",
                &air_shader,
                "air_reset",
                &air_pipeline_layout,
            ),
            vorticity: compute(
                "tesseract-air-vorticity",
                &air_shader,
                "air_vorticity",
                &air_pipeline_layout,
            ),
            advect: compute(
                "tesseract-air-advect",
                &air_shader,
                "air_advect",
                &air_pipeline_layout,
            ),
            divergence: compute(
                "tesseract-air-divergence",
                &air_shader,
                "air_divergence",
                &air_pipeline_layout,
            ),
            relax_a: compute(
                "tesseract-air-relax-a",
                &air_shader,
                "air_relax_a",
                &air_pipeline_layout,
            ),
            relax_b: compute(
                "tesseract-air-relax-b",
                &air_shader,
                "air_relax_b",
                &air_pipeline_layout,
            ),
            clear: compute(
                "tesseract-air-clear",
                &air_shader,
                "air_pressure_clear",
                &air_pipeline_layout,
            ),
            project: compute(
                "tesseract-air-project",
                &air_shader,
                "air_project",
                &air_pipeline_layout,
            ),
        };

        // Dust render pipeline.
        let quad = [
            QuadVertex {
                corner: [-0.5, -0.5],
                uv: [0.0, 1.0],
            },
            QuadVertex {
                corner: [0.5, -0.5],
                uv: [1.0, 1.0],
            },
            QuadVertex {
                corner: [0.5, 0.5],
                uv: [1.0, 0.0],
            },
            QuadVertex {
                corner: [-0.5, 0.5],
                uv: [0.0, 0.0],
            },
        ];
        let quad_vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tesseract-dust-quad"),
            contents: bytemuck::cast_slice(&quad),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let quad_indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tesseract-dust-quad-indices"),
            contents: bytemuck::cast_slice(&[0u16, 1, 2, 0, 2, 3]),
            usage: wgpu::BufferUsages::INDEX,
        });
        let render_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-dust-render-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                uniform_entry(1, wgpu::ShaderStages::VERTEX_FRAGMENT),
                storage_entry(2, wgpu::ShaderStages::VERTEX, true),
                storage_entry(3, wgpu::ShaderStages::VERTEX, true),
                storage_entry(4, wgpu::ShaderStages::VERTEX, true),
                depth_entry(5),
                depth_entry(6),
            ],
        });
        let render_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-dust-render-bind-group"),
            layout: &render_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: dust_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: light_field.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: air_velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(room_depth),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(neon_depth),
                },
            ],
        });
        let render_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tesseract-dust-render-pipeline-layout"),
                bind_group_layouts: &[Some(&render_layout)],
                immediate_size: 0,
            });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-dust-render-pipeline"),
            layout: Some(&render_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &render_shader,
                entry_point: Some("vs_dust"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &render_shader,
                entry_point: Some("fs_dust"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: crate::point10::HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let particle_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tesseract-dust-target"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::point10::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let particle_view = particle_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            queue: queue.clone(),
            air_uniforms,
            dust_uniforms,
            seeds,
            state,
            _velocity: velocity,
            air_velocity,
            _air_advected: air_advected,
            _pressure_a: pressure_a,
            _pressure_b: pressure_b,
            _air_divergence: air_divergence,
            _air_curl: air_curl,
            light_field,
            sim_bind_group,
            air_bind_group,
            render_bind_group,
            render_layout,
            tube_pipeline,
            dust_reset,
            dust_advect,
            air,
            render_pipeline,
            quad_vertices,
            quad_indices,
            _particle_texture: particle_texture,
            particle_view,
            count,
            step: 0.0,
            last_time: None,
            air_initialized: false,
            dust_initialized: false,
        }
    }

    /// The rendered dust target.
    pub fn particle_view(&self) -> &wgpu::TextureView {
        &self.particle_view
    }

    /// Recreate the size-dependent resources (the dust target and its render
    /// bind group).
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        scene_uniforms: &wgpu::Buffer,
        room_depth: &wgpu::TextureView,
        neon_depth: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        self._particle_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tesseract-dust-target"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: crate::point10::HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        self.particle_view = self
            ._particle_texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.render_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-dust-render-bind-group"),
            layout: &self.render_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.dust_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.light_field.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: self.air_velocity.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(room_depth),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(neon_depth),
                },
            ],
        });
    }

    /// Upload this frame's uniforms and advance the simulation clocks.
    ///
    /// `time` is the absolute scene clock, `dt` the real frame delta,
    /// `turbulence` the flow turbulence, `brightness`/`size` the dust look.
    /// The air speed enters the dust advection through the scene uniform's
    /// `lighting.w`, which the scene writes.
    pub fn update(&mut self, time: f32, turbulence: f32, brightness: f32, size: f32) {
        let elapsed = self.last_time.map_or(0.0, |last| time - last);
        self.last_time = Some(time);
        let step = elapsed.clamp(0.0, 0.1);
        self.queue.write_buffer(
            &self.air_uniforms,
            0,
            bytemuck::bytes_of(&AirUniforms {
                step,
                clock: time,
                turbulence,
                particle_count: self.count as f32,
            }),
        );
        self.queue.write_buffer(
            &self.dust_uniforms,
            0,
            bytemuck::bytes_of(&DustUniforms {
                brightness,
                size,
                near: super::gpu::NEAR,
                far: super::gpu::FAR,
            }),
        );
        self.step = step;
        if elapsed < 0.0 || elapsed > 0.2 {
            self.air_initialized = false;
            self.dust_initialized = false;
        }
    }

    /// Record the tube field, the air solve and the dust simulation.
    pub fn encode_compute(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let step = self.step;
        let reset_air = !self.air_initialized;
        let reset_dust = !self.dust_initialized;
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("tesseract-dust-compute"),
            timestamp_writes: None,
        });
        // Tube irradiance cache.
        pass.set_pipeline(&self.tube_pipeline);
        pass.set_bind_group(0, &self.sim_bind_group, &[]);
        pass.dispatch_workgroups((LIGHT_VOXELS as u32).div_ceil(64), 1, 1);
        // Airflow.
        pass.set_bind_group(0, &self.air_bind_group, &[]);
        let groups = (AIR_CELLS as u32).div_ceil(64);
        if reset_air {
            pass.set_pipeline(&self.air.reset);
            pass.dispatch_workgroups(groups, 1, 1);
        } else if step > 0.0 {
            pass.set_pipeline(&self.air.vorticity);
            pass.dispatch_workgroups(groups, 1, 1);
            pass.set_pipeline(&self.air.advect);
            pass.dispatch_workgroups(groups, 1, 1);
        }
        pass.set_pipeline(&self.air.divergence);
        pass.dispatch_workgroups(groups, 1, 1);
        pass.set_pipeline(&self.air.clear);
        pass.dispatch_workgroups(groups, 1, 1);
        for iteration in 0..PRESSURE_ITERATIONS {
            pass.set_pipeline(if iteration % 2 == 0 {
                &self.air.relax_a
            } else {
                &self.air.relax_b
            });
            pass.dispatch_workgroups(groups, 1, 1);
        }
        pass.set_pipeline(&self.air.project);
        pass.dispatch_workgroups(groups, 1, 1);
        // Dust.
        if reset_dust {
            pass.set_pipeline(&self.dust_reset);
        } else {
            pass.set_pipeline(&self.dust_advect);
        }
        pass.set_bind_group(0, &self.sim_bind_group, &[]);
        pass.dispatch_workgroups(self.count.div_ceil(64), 1, 1);
        drop(pass);
        self.air_initialized = true;
        self.dust_initialized = true;
    }

    /// Record the dust billboards.
    pub fn encode_render(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tesseract-dust-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.particle_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.render_pipeline);
        pass.set_bind_group(0, &self.render_bind_group, &[]);
        pass.set_vertex_buffer(0, self.quad_vertices.slice(..));
        pass.set_index_buffer(self.quad_indices.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..6, 0, 0..self.count);
    }

    /// Seeds buffer (tests).
    pub fn seeds(&self) -> &wgpu::Buffer {
        &self.seeds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_match_the_upstream_lcg_prefix() {
        // randomState = 8157, then the LCG from particles.js.
        let seeds = seed_data(4);
        let mut state: u32 = 8157;
        let mut expected = Vec::new();
        for _ in 0..16 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            expected.push(state as f32 / 4_294_967_296.0);
        }
        let flat: Vec<f32> = seeds.iter().flatten().copied().collect();
        assert_eq!(flat.len(), 16);
        for (a, b) in flat.iter().zip(expected) {
            assert!((a - b).abs() < 1e-9);
        }
        // Deterministic and in [0, 1).
        assert_eq!(seeds, seed_data(4));
        assert!(flat.iter().all(|v| (0.0..1.0).contains(v)));
    }

    #[test]
    fn uniform_blocks_are_sixteen_bytes() {
        assert_eq!(std::mem::size_of::<AirUniforms>(), 16);
        assert_eq!(std::mem::size_of::<DustUniforms>(), 16);
    }
}
