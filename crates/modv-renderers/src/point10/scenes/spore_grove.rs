//! Spore Grove — a faithful port of mrdoob's MIT-licensed Codevember 2026 / 16
//! "Spore".
//!
//! The upstream experiment is a Three.js WebGPU study: 25 procedurally built
//! mushrooms above a mossy floor, GPU-simulated spores and a diffusion /
//! depth-of-field / bloom / ACES display chain. Everything is generated in
//! JavaScript; there are no model or texture assets. This scene carries the
//! same generators in [`super::spore_grove_data`] and
//! [`super::spore_grove_mesh`], the material graph and post chain in
//! `spore_grove.wgsl`, and the particle simulation in
//! `spore_grove_particles.wgsl` / `spore_grove_sprites.wgsl`.
//!
//! Infrastructure differences from the TSL original (all documented in the
//! module docs): meshlet LOD extraction becomes three explicit tuft detail
//! levels with the same screen-door crossfade, particle draw compaction
//! becomes a per-quad collapse, the compute raster becomes additive
//! one-pixel quads, TRAA/HDR presentation is dropped, and `hash(uint)` is a
//! PCG-style hash with the same distribution.
//!
//! Audio drives the bioluminescent glow and the shared wind field every spore
//! samples: bass radiates a pressure wave from the grove centre, mid rolls a
//! vertical wave, treble adds swirl and the kick brightens the spore light.

#![forbid(unsafe_code)]

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::spore_grove_data::{
    CANOPY_SIZE, ENV_HEIGHT, ENV_MIPS, ENV_WIDTH, GROVE_DEPTH, GROVE_HEIGHT, GROVE_WIDTH,
    TISSUE_NOISE_SIZE, canopy_surface, cap_grid, emitter_table, grove_light, mushrooms,
    reflection_environment, tissue_noise,
};
use super::spore_grove_mesh::{
    Detail, Forest, Mat4, PlantMesh, TissueMesh, forest, mushroom_meshes, tuft_geometry,
};
use crate::point10::audio_bridge::AudioBridge;
use crate::point10::postfx::UnrealBloomPass;
use crate::point10::scenes::cube_mesh::{look_at, mat4_mul, perspective};
use crate::point10::{
    HDR_FORMAT, Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt, read_scene_props,
    scene_props_with_levers,
};

/// Registry name.
pub const NAME: &str = "Spore Grove";

/// The grove's own controls, after the six responsiveness levers.
pub const SPORE_PROPS: &[SceneProp] = &[
    SceneProp::float("speed", "Speed", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("orbitSpeed", "Orbit Speed", 1.0, 0.0, 4.0, 0.01),
    SceneProp::boolean("orbit", "Camera Orbit", true),
    SceneProp::boolean("pause", "Pause", false),
    SceneProp::float("wind", "Air Current", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("brightness", "Spore Light", 4.0, 0.1, 6.0, 0.01),
    SceneProp::float("sss", "Subsurface", 2.5, 0.0, 4.0, 0.01),
    SceneProp::float("glow", "Glow", 1.0, 0.0, 1.0, 0.01),
    SceneProp::float("exposure", "Exposure", 0.5, 0.2, 2.0, 0.01),
    SceneProp::float("saturation", "Saturation", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("contrast", "Contrast", 1.15, 0.5, 1.5, 0.01),
    SceneProp::float("warmth", "Warmth", 1.0, -1.0, 1.0, 0.01),
    SceneProp::float("tint", "Tint", 0.43, -1.0, 1.0, 0.01),
    SceneProp::boolean("adaptive", "Auto Density", true),
    SceneProp::float("particles", "Particles", 1.0, 0.0, 1.0, 0.01),
];

/// Resolved scene controls.
#[derive(Clone, Copy, Debug)]
pub struct SporeParams {
    /// Animation speed.
    pub speed: f32,
    /// Orbit multiplier.
    pub orbit_speed: f32,
    /// Whether the camera auto-orbits (`settings.orbit`).
    pub orbit: bool,
    /// Whether the animation clock is paused (`settings.paused`).
    pub paused: bool,
    /// Whether the particle count adapts to the measured frame time.
    pub adaptive: bool,
    /// Air current multiplier.
    pub wind: f32,
    /// Spore light brightness.
    pub brightness: f32,
    /// Subsurface scattering strength.
    pub sss: f32,
    /// Bioluminescent glow.
    pub glow: f32,
    /// Display exposure.
    pub exposure: f32,
    /// Display saturation.
    pub saturation: f32,
    /// Display contrast.
    pub contrast: f32,
    /// Display warmth.
    pub warmth: f32,
    /// Display tint.
    pub tint: f32,
    /// Particle density.
    pub particles: f32,
}

impl Default for SporeParams {
    fn default() -> Self {
        Self {
            speed: 1.0,
            orbit_speed: 1.0,
            orbit: true,
            paused: false,
            adaptive: true,
            wind: 1.0,
            brightness: 4.0,
            sss: 2.5,
            glow: 1.0,
            exposure: 0.5,
            saturation: 1.0,
            contrast: 1.15,
            warmth: 1.0,
            tint: 0.43,
            particles: 1.0,
        }
    }
}

/// Maximum simulated spores (`createSpores(4194304)`).
pub const MAX_PARTICLES: u32 = 4_194_304;
/// Minimum simulated spores.
pub const MIN_PARTICLES: u32 = 32_768;

const NEAR: f32 = 0.025;
const FAR: f32 = 35.0;
const FOV_Y: f32 = 36.0 * std::f32::consts::PI / 180.0;
const AIR_CELLS: u64 = 96 * 56 * 96;

// WorldData vec4 section offsets (see `spore_grove_particles.wgsl`).
const COUNTS_OFFSET: usize = 0;
const INDICES_OFFSET: usize = 36;
const OBSTACLES_OFFSET: usize = 612;
const STIPES_OFFSET: usize = 637;
const SOURCES_OFFSET: usize = 662;
const SEEDS_OFFSET: usize = 918;
const EMITTERS_OFFSET: usize = 982;
const WORLD_VEC4S: usize = 1046;

/// Mirror of `SceneUniforms` in `spore_grove.wgsl` (384 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SceneUniforms {
    /// Projection * view.
    pub view_proj: [[f32; 4]; 4],
    /// World -> view.
    pub view: [[f32; 4]; 4],
    /// View -> clip.
    pub projection: [[f32; 4]; 4],
    /// Camera position.
    pub camera_position: [f32; 4],
    /// Key spot position.
    pub key_position: [f32; 4],
    /// Key spot direction.
    pub key_direction: [f32; 4],
    /// Key colour (rgb) and power (w).
    pub key_color: [f32; 4],
    /// Blue point position (xyz) and power (w).
    pub blue_position: [f32; 4],
    /// Blue point colour.
    pub blue_color: [f32; 4],
    /// Time, SSS, glow, exposure.
    pub time: [f32; 4],
    /// Saturation, contrast, warmth, tint.
    pub grade: [f32; 4],
    /// Wind, brightness, bass, mid.
    pub params: [f32; 4],
    /// Treble, kick, focus, aperture.
    pub params2: [f32; 4],
    /// Width, height, pixel ratio, near.
    pub resolution: [f32; 4],
    /// Far, reserved, headroom, sRGB encode flag.
    pub misc: [f32; 4],
}

/// Mirror of `SporeUniforms` in the particle/sprite shaders (256 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SporeUniforms {
    /// Time in seconds.
    pub clock: f32,
    /// Frame delta.
    pub delta: f32,
    /// Air current.
    pub wind: f32,
    /// Diffusion salt.
    pub diffusion_step: u32,
    /// Active particles.
    pub count: u32,
    /// Cap-grid stride.
    pub stride: u32,
    /// Bass band.
    pub bass: f32,
    /// Mid band.
    pub mid: f32,
    /// Treble band.
    pub treble: f32,
    /// Kick envelope.
    pub kick: f32,
    /// Camera focus distance.
    pub focus: f32,
    /// Aperture.
    pub aperture: f32,
    /// World size of one pixel at distance 4.7.
    pub pixel_world: f32,
    /// Spore light brightness.
    pub brightness: f32,
    /// Reserved.
    pub pad0: f32,
    /// Reserved.
    pub pad1: f32,
    /// Key spot position.
    pub key_position: [f32; 4],
    /// Blue point position.
    pub blue_position: [f32; 4],
    /// Key colour (rgb) and power (w).
    pub key_color: [f32; 4],
    /// Blue colour.
    pub blue_color: [f32; 4],
    /// Key spot direction.
    pub key_direction: [f32; 4],
    /// Camera position.
    pub camera_position: [f32; 4],
    /// Projection * view.
    pub view_proj: [[f32; 4]; 4],
    /// Width, height, 0, 0.
    pub resolution: [f32; 4],
    /// Near, far, 0, 0.
    pub near_far: [f32; 4],
}

/// One tissue vertex uploaded to the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct TissueVertex {
    position: [f32; 3],
    normal: [f32; 3],
    tissue: [f32; 3],
    anatomy: [f32; 3],
    optical: [f32; 4],
    axis: [f32; 3],
    soil_contact: f32,
}

/// One plant/ground vertex uploaded to the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PlantVertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 4],
    plant: [f32; 3],
    uv: [f32; 2],
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

struct MossVariant {
    levels: Vec<GpuMesh>,
    instances: wgpu::Buffer,
    instance_count: u32,
}

struct Targets {
    // The views keep their textures alive; only the views are read.
    color_view: wgpu::TextureView,
    scatter_view: wgpu::TextureView,
    tissue_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    diffused_view: wgpu::TextureView,
    lit_view: wgpu::TextureView,
    blurred_view: wgpu::TextureView,
    resolved_view: wgpu::TextureView,
}

struct SporeGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,

    scene_uniforms: wgpu::Buffer,
    spore_uniforms: wgpu::Buffer,
    scene_bind_group: wgpu::BindGroup,
    spore_bind_group: wgpu::BindGroup,
    sprite_layout: wgpu::BindGroupLayout,
    sprite_bind_group: wgpu::BindGroup,

    tissue_pipeline: wgpu::RenderPipeline,
    plant_pipeline: wgpu::RenderPipeline,
    moss_pipeline: wgpu::RenderPipeline,
    diffusion_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    dof_gather_pipeline: wgpu::RenderPipeline,
    dof_resolve_pipeline: wgpu::RenderPipeline,
    bokeh_pipeline: wgpu::RenderPipeline,
    point_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    air_pipeline: wgpu::ComputePipeline,
    spore_pipeline: wgpu::ComputePipeline,

    post_layout: wgpu::BindGroupLayout,
    diffusion_bind_group: Option<wgpu::BindGroup>,
    composite_bind_group: Option<wgpu::BindGroup>,
    dof_gather_bind_group: Option<wgpu::BindGroup>,
    dof_resolve_bind_group: Option<wgpu::BindGroup>,
    final_bind_group: Option<wgpu::BindGroup>,

    caps: GpuMesh,
    gills: GpuMesh,
    stems: GpuMesh,
    static_plants: Vec<GpuMesh>,
    moss: Vec<MossVariant>,

    positions: wgpu::Buffer,
    velocities: wgpu::Buffer,
    instances: wgpu::Buffer,
    grove_energy_view: wgpu::TextureView,

    linear_sampler: wgpu::Sampler,
    targets: Targets,
    bloom: UnrealBloomPass,
}

impl SporeGpu {
    fn rebuild_post_bind_groups(&mut self) {
        let device = &self.device;
        let targets = &self.targets;
        let sampler = &self.linear_sampler;
        let uniforms = self.scene_uniforms.as_entire_binding();
        let make = |label: &str,
                    a: &wgpu::TextureView,
                    b: &wgpu::TextureView,
                    c: &wgpu::TextureView,
                    d: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.post_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(a),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(b),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(c),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(d),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&targets.depth_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: uniforms.clone(),
                    },
                ],
            })
        };
        let diffusion = make(
            "spore-grove-diffusion-bind-group",
            &targets.color_view,
            &targets.scatter_view,
            &targets.tissue_view,
            &targets.color_view,
        );
        let composite = make(
            "spore-grove-composite-bind-group",
            &targets.color_view,
            &targets.diffused_view,
            &targets.tissue_view,
            &targets.scatter_view,
        );
        let gather = make(
            "spore-grove-dof-gather-bind-group",
            &targets.lit_view,
            &targets.lit_view,
            &targets.lit_view,
            &targets.lit_view,
        );
        let resolve = make(
            "spore-grove-dof-resolve-bind-group",
            &targets.blurred_view,
            &targets.blurred_view,
            &targets.blurred_view,
            &targets.lit_view,
        );
        self.sprite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("spore-grove-sprite-bind-group"),
            layout: &self.sprite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.spore_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.grove_energy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.targets.depth_view),
                },
            ],
        });
        self.bloom.set_input(&targets.resolved_view);
        let final_group = self.bloom.composite_view().map(|composite_view| {
            make(
                "spore-grove-final-bind-group",
                &targets.resolved_view,
                composite_view,
                &targets.resolved_view,
                &targets.resolved_view,
            )
        });
        self.diffusion_bind_group = Some(diffusion);
        self.composite_bind_group = Some(composite);
        self.dof_gather_bind_group = Some(gather);
        self.dof_resolve_bind_group = Some(resolve);
        self.final_bind_group = final_group;
    }
}

#[allow(clippy::too_many_arguments)] // mirrors TextureDescriptor fields
fn create_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    depth: u32,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureDimension,
    mips: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: depth.max(1),
        },
        mip_level_count: mips.max(1),
        sample_count: 1,
        dimension,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn create_attachment(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn make_targets(device: &wgpu::Device, width: u32, height: u32) -> Targets {
    let width = width.max(1);
    let height = height.max(1);
    let half_width = ((width as f32) / 2.0).round().max(1.0) as u32;
    let half_height = ((height as f32) / 2.0).round().max(1.0) as u32;
    let (color, color_view) =
        create_attachment(device, "spore-grove-color", width, height, HDR_FORMAT);
    let (scatter, scatter_view) =
        create_attachment(device, "spore-grove-scatter", width, height, HDR_FORMAT);
    let (tissue, tissue_view) = create_attachment(
        device,
        "spore-grove-tissue",
        width,
        height,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("spore-grove-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let (diffused, diffused_view) = create_attachment(
        device,
        "spore-grove-diffused",
        half_width,
        half_height,
        HDR_FORMAT,
    );
    let (lit, lit_view) = create_attachment(device, "spore-grove-lit", width, height, HDR_FORMAT);
    let (blurred, blurred_view) = create_attachment(
        device,
        "spore-grove-blurred",
        half_width,
        half_height,
        HDR_FORMAT,
    );
    let (resolved, resolved_view) =
        create_attachment(device, "spore-grove-resolved", width, height, HDR_FORMAT);
    let _ = (
        color, scatter, tissue, depth, diffused, lit, blurred, resolved,
    );
    Targets {
        color_view,
        scatter_view,
        tissue_view,
        depth_view,
        diffused_view,
        lit_view,
        blurred_view,
        resolved_view,
    }
}

#[allow(clippy::too_many_arguments)] // mirrors TexelCopyBufferLayout fields
fn upload_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    layers: u32,
    bytes_per_pixel: u32,
    data: &[u8],
    mip: u32,
) {
    let unpadded = width * bytes_per_pixel;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let mut packed = Vec::with_capacity((padded * height * layers) as usize);
    for layer in 0..layers {
        for row in 0..height {
            let start = ((layer * height + row) * unpadded) as usize;
            packed.extend_from_slice(&data[start..start + unpadded as usize]);
            packed.resize(packed.len() + (padded - unpadded) as usize, 0);
        }
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: mip,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &packed,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(padded),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layers,
        },
    );
}

fn gpu_mesh_from_tissue(device: &wgpu::Device, label: &str, mesh: &TissueMesh) -> GpuMesh {
    let vertices: Vec<TissueVertex> = mesh
        .vertices
        .iter()
        .map(|vertex| TissueVertex {
            position: vertex.position,
            normal: vertex.normal,
            tissue: vertex.tissue,
            anatomy: vertex.anatomy,
            optical: vertex.optical,
            axis: vertex.axis,
            soil_contact: vertex.soil_contact,
        })
        .collect();
    gpu_mesh(device, label, &vertices, &mesh.indices)
}

fn gpu_mesh_from_plant(device: &wgpu::Device, label: &str, mesh: &PlantMesh) -> GpuMesh {
    let vertices: Vec<PlantVertex> = mesh
        .vertices
        .iter()
        .map(|vertex| PlantVertex {
            position: vertex.position,
            normal: vertex.normal,
            color: vertex.color,
            plant: vertex.plant,
            uv: vertex.uv,
        })
        .collect();
    gpu_mesh(device, label, &vertices, &mesh.indices)
}

fn gpu_mesh<T: Pod>(
    device: &wgpu::Device,
    label: &str,
    vertices: &[T],
    indices: &[u32],
) -> GpuMesh {
    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&format!("{label}-vertices")),
        contents: bytemuck::cast_slice(vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_count = indices.len() as u32;
    let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(&format!("{label}-indices")),
        contents: bytemuck::cast_slice(indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    GpuMesh {
        vertices,
        indices,
        index_count,
    }
}

/// Pack the static grove tables into the `WorldData` storage layout.
fn world_data() -> Vec<[u32; 4]> {
    let grid = cap_grid();
    let table = emitter_table();
    let layouts = mushrooms();
    let mut data = vec![[0u32; 4]; WORLD_VEC4S];
    for (cell, count) in grid.counts.iter().enumerate() {
        data[COUNTS_OFFSET + cell / 4][cell % 4] = *count;
    }
    for (i, index) in grid.indices.iter().enumerate() {
        data[INDICES_OFFSET + i / 4][i % 4] = *index;
    }
    for (i, m) in layouts.iter().enumerate() {
        data[OBSTACLES_OFFSET + i] = [m.x + m.bend, m.h, m.z, m.r].map(f32::to_bits);
        data[STIPES_OFFSET + i] = [m.seed.to_bits(), m.bend.to_bits(), 0, 0];
    }
    for (i, slot) in table.iter().enumerate() {
        let m = &layouts[*slot as usize];
        data[SOURCES_OFFSET + i] = [m.x + m.bend, m.h, m.z, m.r].map(f32::to_bits);
    }
    for (i, m) in layouts.iter().enumerate() {
        data[SEEDS_OFFSET + i / 4][i % 4] = m.seed.to_bits();
    }
    for (i, slot) in table.iter().enumerate() {
        data[EMITTERS_OFFSET + i / 4][i % 4] = *slot;
    }
    data
}

fn rotate_y(point: [f32; 3], angle: f32) -> [f32; 3] {
    let (sin, cos) = angle.sin_cos();
    [
        point[0] * cos + point[2] * sin,
        point[1],
        -point[0] * sin + point[2] * cos,
    ]
}

/// The Spore Grove scene.
pub struct SporeGrove {
    time: f32,
    orbit: f32,
    diffusion_step: u32,
    /// Whether the particle field has been stepped at least once.
    stepped_once: bool,
    /// Frame-time samples (ms) for the auto-density window.
    frame_window: Vec<f32>,
    /// Seconds accumulated in the current density window.
    window_time: f32,
    /// Upper bound auto density may restore up to.
    adaptive_ceiling: u32,
    /// Seconds before auto density may adjust again.
    adaptive_settle: f32,
    /// Seconds before the ceiling is allowed to reset.
    adaptive_hold: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    /// Resolved controls.
    pub params: SporeParams,
    /// Current simulated particle count.
    pub spore_count: u32,
    size: (u32, u32),
    detail: Detail,
    moss_full: bool,
    gpu: Option<SporeGpu>,
}

impl Default for SporeGrove {
    fn default() -> Self {
        Self::new()
    }
}

impl SporeGrove {
    /// Create the scene. GPU resources are built in [`Point10Scene::init`].
    pub fn new() -> Self {
        Self {
            time: 0.0,
            orbit: 0.0,
            diffusion_step: 0,
            stepped_once: false,
            frame_window: Vec::new(),
            window_time: 0.0,
            adaptive_ceiling: MAX_PARTICLES,
            adaptive_settle: 7.0,
            adaptive_hold: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            kick: 0.0,
            params: SporeParams::default(),
            spore_count: MIN_PARTICLES,
            size: (1, 1),
            detail: Detail(1),
            moss_full: true,
            gpu: None,
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        for (key, value) in read_scene_props(SPORE_PROPS, props) {
            match key {
                "speed" => self.params.speed = value,
                "orbitSpeed" => self.params.orbit_speed = value,
                "orbit" => self.params.orbit = value > 0.5,
                "pause" => self.params.paused = value > 0.5,
                "wind" => self.params.wind = value,
                "brightness" => self.params.brightness = value,
                "sss" => self.params.sss = value,
                "glow" => self.params.glow = value,
                "exposure" => self.params.exposure = value,
                "saturation" => self.params.saturation = value,
                "contrast" => self.params.contrast = value,
                "warmth" => self.params.warmth = value,
                "tint" => self.params.tint = value,
                "adaptive" => self.params.adaptive = value > 0.5,
                "particles" => {
                    self.params.particles = value;
                    // main.js: a manual count resets the adaptive ceiling.
                    self.adaptive_ceiling = MAX_PARTICLES;
                    self.adaptive_settle = 4.0;
                    self.frame_window.clear();
                    self.window_time = 0.0;
                }
                _ => {}
            }
        }
        self.spore_count = self.desired_count();
    }

    /// Active particles for the current density and target.
    pub fn desired_count(&self) -> u32 {
        let scaled =
            MIN_PARTICLES as f32 + (MAX_PARTICLES - MIN_PARTICLES) as f32 * self.params.particles;
        let small = self.size.0 * self.size.1 < 512 * 512;
        let count = if small { scaled * 0.125 } else { scaled };
        ((count as u32).clamp(MIN_PARTICLES / 4, MAX_PARTICLES) / 128) * 128
    }

    /// Align a particle count to the simulation's 128-wide workgroups.
    fn align_count(count: u32) -> u32 {
        (count.clamp(MIN_PARTICLES, MAX_PARTICLES) / 128) * 128
    }

    /// `main.js` adaptive density: a trimmed mean over a two-second window
    /// backs off above 32.5 ms per frame and restores below 29.8 ms.
    fn adapt_density(&mut self, dt: f32) {
        self.adaptive_settle = (self.adaptive_settle - dt).max(0.0);
        self.adaptive_hold = (self.adaptive_hold - dt).max(0.0);
        self.frame_window.push(dt * 1000.0);
        self.window_time += dt;
        if self.window_time < 2.0 {
            return;
        }
        let samples = std::mem::take(&mut self.frame_window);
        self.window_time = 0.0;
        if samples.len() < 20 || self.adaptive_settle > 0.0 {
            return;
        }
        let mut sorted = samples;
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let trim = (sorted.len() as f32 * 0.08) as usize;
        let measured = &sorted[trim..sorted.len() - trim];
        let mean = measured.iter().sum::<f32>() / measured.len() as f32;
        if self.adaptive_hold <= 0.0 {
            self.adaptive_ceiling = MAX_PARTICLES;
        }
        let mut next = self.spore_count;
        if mean > 32.5 {
            self.adaptive_ceiling = self
                .adaptive_ceiling
                .min((self.spore_count as f32 * 0.92) as u32);
            self.adaptive_hold = 30.0;
            next = (self.spore_count as f32 * 0.82) as u32;
        } else if mean < 29.8 && self.spore_count < self.adaptive_ceiling {
            next = ((self.spore_count as f32 * 1.25) as u32).min(self.adaptive_ceiling);
        }
        if next != self.spore_count {
            self.spore_count = Self::align_count(next);
            self.adaptive_settle = 5.0;
        }
    }

    fn sanitize(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// The camera and light rig for the current orbit.
    #[allow(clippy::type_complexity)] // (eye, target, view, projection, view_projection)
    fn camera(
        &self,
    ) -> (
        [f32; 3],
        [f32; 3],
        [[f32; 4]; 4],
        [[f32; 4]; 4],
        [[f32; 4]; 4],
    ) {
        let target = [0.0, 0.90, 0.0];
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        let fit = (0.95 / aspect).max(1.0);
        let base = [0.12, 1.15, 5.3];
        let direction = [
            (base[0] - target[0]) * fit,
            (base[1] - target[1]) * fit,
            (base[2] - target[2]) * fit,
        ];
        let (sin, cos) = self.orbit.sin_cos();
        let rotated = [
            direction[0] * cos + direction[2] * sin,
            direction[1],
            -direction[0] * sin + direction[2] * cos,
        ];
        let eye = [
            target[0] + rotated[0],
            target[1] + rotated[1],
            target[2] + rotated[2],
        ];
        let view = look_at(eye, target, [0.0, 1.0, 0.0]);
        let projection = perspective(FOV_Y, aspect, NEAR, FAR);
        let view_proj = mat4_mul(&projection, &view);
        (eye, target, view, projection, view_proj)
    }

    /// The orbiting key spot and blue fill in world space.
    fn lights(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let key = rotate_y([-0.4, 1.6, -2.4], self.orbit);
        let key_target = rotate_y([0.0, 1.15, 0.0], self.orbit);
        let blue = rotate_y([2.0, 2.4, -1.6], self.orbit);
        let delta = [
            key_target[0] - key[0],
            key_target[1] - key[1],
            key_target[2] - key[2],
        ];
        let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2])
            .sqrt()
            .max(1e-6);
        (
            key,
            blue,
            [delta[0] / length, delta[1] / length, delta[2] / length],
        )
    }

    fn focus(&self) -> f32 {
        let (eye, target, ..) = self.camera();
        ((eye[0] - target[0]).powi(2) + (eye[1] - target[1]).powi(2) + (eye[2] - target[2]).powi(2))
            .sqrt()
    }

    fn pixel_world(&self) -> f32 {
        2.0 * (FOV_Y * 0.5).tan() * 4.7 / self.size.1.max(1) as f32
    }

    fn scene_uniforms(&self) -> SceneUniforms {
        let (eye, _target, view, projection, view_proj) = self.camera();
        let (key, blue, key_direction) = self.lights();
        let glow = self.params.glow * (1.0 + self.bass * 1.6 + self.kick * 0.5);
        let (width, height) = self.size;
        SceneUniforms {
            view_proj,
            view,
            projection,
            camera_position: [eye[0], eye[1], eye[2], 1.0],
            key_position: [key[0], key[1], key[2], 1.0],
            key_direction: [key_direction[0], key_direction[1], key_direction[2], 0.0],
            key_color: {
                let c = super::spore_grove_mesh::linear_color(0xffbd99);
                [c[0], c[1], c[2], 20.0]
            },
            blue_position: [blue[0], blue[1], blue[2], 10.0],
            blue_color: {
                let c = super::spore_grove_mesh::linear_color(0x83d5ff);
                [c[0], c[1], c[2], 1.0]
            },
            time: [self.time, self.params.sss, glow, self.params.exposure],
            grade: [
                self.params.saturation,
                self.params.contrast,
                self.params.warmth,
                self.params.tint,
            ],
            params: [
                self.params.wind,
                self.params.brightness,
                self.bass,
                self.mid,
            ],
            params2: [self.treble, self.kick, self.focus(), 5.0],
            resolution: [width as f32, height as f32, 1.0, NEAR],
            misc: [FAR, 0.0, 1.0, 0.0],
        }
    }

    fn spore_uniforms(&self, delta: f32) -> SporeUniforms {
        let (eye, _target, _view, _projection, view_proj) = self.camera();
        let (key, blue, key_direction) = self.lights();
        let key_color = super::spore_grove_mesh::linear_color(0xffbd99);
        let blue_color = super::spore_grove_mesh::linear_color(0x83d5ff);
        let (width, height) = self.size;
        SporeUniforms {
            clock: self.time,
            delta,
            wind: self.params.wind * (1.0 + self.mid * 0.8),
            diffusion_step: self.diffusion_step,
            count: self.spore_count,
            stride: cap_grid().stride as u32,
            bass: self.bass,
            mid: self.mid,
            treble: self.treble,
            kick: self.kick,
            focus: self.focus(),
            // spores.js: aperture is the spore-optics defocus scale (.010),
            // not the post-processing DoF aperture (5 * pixel ratio).
            aperture: 0.010,
            pixel_world: self.pixel_world(),
            brightness: self.params.brightness * (1.0 + self.kick * 0.6),
            pad0: self.params.glow * (1.0 + self.bass * 1.6 + self.kick * 0.5),
            pad1: 0.0,
            key_position: [key[0], key[1], key[2], 1.0],
            blue_position: [blue[0], blue[1], blue[2], 1.0],
            key_color: [key_color[0], key_color[1], key_color[2], 20.0],
            blue_color: [blue_color[0], blue_color[1], blue_color[2], 10.0],
            key_direction: [key_direction[0], key_direction[1], key_direction[2], 0.0],
            camera_position: [eye[0], eye[1], eye[2], 1.0],
            view_proj,
            resolution: [width as f32, height as f32, 0.0, 0.0],
            near_far: [NEAR, FAR, 0.0, 0.0],
        }
    }

    fn upload(&self, delta: f32) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        gpu.queue.write_buffer(
            &gpu.scene_uniforms,
            0,
            bytemuck::bytes_of(&self.scene_uniforms()),
        );
        gpu.queue.write_buffer(
            &gpu.spore_uniforms,
            0,
            bytemuck::bytes_of(&self.spore_uniforms(delta)),
        );
    }
}

impl Point10Scene for SporeGrove {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        let device = &ctx.device;
        let queue = &ctx.queue;
        self.size = (ctx.width.max(1), ctx.height.max(1));
        let (width, height) = self.size;
        let area = width * height;
        // Small targets render the coarse tuft LOD; full sizes the fine one.
        let detail_divisor = if area < 160 * 160 {
            8
        } else if area < 320 * 320 {
            4
        } else {
            1
        };
        self.detail = Detail(detail_divisor);
        self.moss_full = area >= 512 * 512;
        self.spore_count = self.desired_count();

        let scene_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-grove-scene-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}",
                    crate::point10::FULLSCREEN_TRIANGLE_WGSL,
                    include_str!("spore_grove.wgsl")
                )
                .into(),
            ),
        });
        let compute_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-grove-compute-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("spore_grove_particles.wgsl").into()),
        });
        let sprite_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-grove-sprite-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("spore_grove_sprites.wgsl").into()),
        });

        // Procedural volumes.
        let grove = grove_light();
        let grove_energy = create_texture(
            device,
            "spore-grove-energy",
            GROVE_WIDTH as u32,
            GROVE_HEIGHT as u32,
            GROVE_DEPTH as u32,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureDimension::D3,
            1,
        );
        upload_texture(
            queue,
            &grove_energy,
            GROVE_WIDTH as u32,
            GROVE_HEIGHT as u32,
            GROVE_DEPTH as u32,
            8,
            bytemuck::cast_slice(&grove.energy),
            0,
        );
        let grove_direction = create_texture(
            device,
            "spore-grove-direction",
            GROVE_WIDTH as u32,
            GROVE_HEIGHT as u32,
            GROVE_DEPTH as u32,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureDimension::D3,
            1,
        );
        upload_texture(
            queue,
            &grove_direction,
            GROVE_WIDTH as u32,
            GROVE_HEIGHT as u32,
            GROVE_DEPTH as u32,
            8,
            bytemuck::cast_slice(&grove.direction),
            0,
        );
        let canopy = create_texture(
            device,
            "spore-grove-canopy",
            CANOPY_SIZE as u32,
            CANOPY_SIZE as u32,
            mushrooms().len() as u32,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureDimension::D2,
            1,
        );
        upload_texture(
            queue,
            &canopy,
            CANOPY_SIZE as u32,
            CANOPY_SIZE as u32,
            mushrooms().len() as u32,
            8,
            bytemuck::cast_slice(&canopy_surface()),
            0,
        );
        let env_levels = reflection_environment();
        let env = create_texture(
            device,
            "spore-grove-environment",
            ENV_WIDTH as u32,
            ENV_HEIGHT as u32,
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureDimension::D2,
            ENV_MIPS,
        );
        for (mip, level) in env_levels.iter().enumerate() {
            let width = ((ENV_WIDTH as u32) >> mip).max(1);
            let height = ((ENV_HEIGHT as u32) >> mip).max(1);
            upload_texture(
                queue,
                &env,
                width,
                height,
                1,
                8,
                bytemuck::cast_slice(level),
                mip as u32,
            );
        }
        let tissue_noise_texture = create_texture(
            device,
            "spore-grove-tissue-noise",
            TISSUE_NOISE_SIZE as u32,
            TISSUE_NOISE_SIZE as u32,
            TISSUE_NOISE_SIZE as u32,
            wgpu::TextureFormat::R8Unorm,
            wgpu::TextureDimension::D3,
            1,
        );
        upload_texture(
            queue,
            &tissue_noise_texture,
            TISSUE_NOISE_SIZE as u32,
            TISSUE_NOISE_SIZE as u32,
            TISSUE_NOISE_SIZE as u32,
            1,
            &tissue_noise(),
            0,
        );

        let scene_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-scene-uniforms"),
            size: std::mem::size_of::<SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let spore_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-spore-uniforms"),
            size: std::mem::size_of::<SporeUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-grove-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-grove-clamp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-grove-scene-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture_entry(
                    1,
                    wgpu::TextureViewDimension::D3,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    2,
                    wgpu::TextureViewDimension::D3,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    3,
                    wgpu::TextureViewDimension::D3,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    4,
                    wgpu::TextureViewDimension::D2,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                sampler_entry(5),
                sampler_entry(6),
            ],
        });
        let scene_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("spore-grove-scene-bind-group"),
            layout: &scene_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &tissue_noise_texture.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(
                        &grove_energy.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &grove_direction.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        &env.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
            ],
        });
        let scene_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("spore-grove-scene-pipeline-layout"),
                bind_group_layouts: &[Some(&scene_layout)],
                immediate_size: 0,
            });

        let tissue_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<TissueVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3,
                4 => Float32x4, 5 => Float32x3, 6 => Float32
            ],
        };
        let plant_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<PlantVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x3, 4 => Float32x2
            ],
        };
        let instance_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Mat4>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4
            ],
        };

        let depth_state = wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };
        let mrt_targets = [
            Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
            Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            }),
        ];
        let tissue_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spore-grove-tissue-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &scene_module,
                entry_point: Some("tissue_vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(tissue_layout)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &scene_module,
                entry_point: Some("tissue_fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &mrt_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let plant_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spore-grove-plant-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &scene_module,
                entry_point: Some("plant_static_vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(plant_layout.clone())],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &scene_module,
                entry_point: Some("plant_fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &mrt_targets,
            }),
            multiview_mask: None,
            cache: None,
        });
        let moss_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("spore-grove-moss-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &scene_module,
                entry_point: Some("plant_vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(plant_layout.clone()), Some(instance_layout)],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &scene_module,
                entry_point: Some("plant_fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &mrt_targets,
            }),
            multiview_mask: None,
            cache: None,
        });

        // One post layout for every full-screen pass: four colour textures
        // (the pass decides their meaning), depth, sampler, uniforms.
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-grove-post-layout"),
            entries: &[
                texture_entry(
                    0,
                    wgpu::TextureViewDimension::D2,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    1,
                    wgpu::TextureViewDimension::D2,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    2,
                    wgpu::TextureViewDimension::D2,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                texture_entry(
                    3,
                    wgpu::TextureViewDimension::D2,
                    wgpu::ShaderStages::FRAGMENT,
                ),
                depth_entry(4),
                sampler_entry(5),
                uniform_entry(6, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spore-grove-post-pipeline-layout"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        let post_pipeline = |label: &str, entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&post_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &scene_module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &scene_module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let diffusion_pipeline =
            post_pipeline("spore-grove-diffusion-pipeline", "diffusion_fs", HDR_FORMAT);
        let composite_pipeline =
            post_pipeline("spore-grove-composite-pipeline", "composite_fs", HDR_FORMAT);
        let dof_gather_pipeline = post_pipeline(
            "spore-grove-dof-gather-pipeline",
            "dof_gather_fs",
            HDR_FORMAT,
        );
        let dof_resolve_pipeline = post_pipeline(
            "spore-grove-dof-resolve-pipeline",
            "dof_resolve_fs",
            HDR_FORMAT,
        );
        let final_pipeline =
            post_pipeline("spore-grove-final-pipeline", "final_fs", ctx.target_format);

        // Particle resources.
        let spore_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-grove-spore-layout"),
            entries: &[
                uniform_entry(
                    0,
                    wgpu::ShaderStages::COMPUTE
                        | wgpu::ShaderStages::VERTEX
                        | wgpu::ShaderStages::FRAGMENT,
                ),
                storage_entry(1, true),
                storage_entry(2, false),
                texture_entry(
                    3,
                    wgpu::TextureViewDimension::D2Array,
                    wgpu::ShaderStages::COMPUTE,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                storage_entry(5, false),
                storage_entry(6, false),
                storage_entry(7, false),
            ],
        });
        let sprite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-grove-sprite-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
                texture_entry(
                    1,
                    wgpu::TextureViewDimension::D3,
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                ),
                sampler_entry(2),
                depth_entry(3),
            ],
        });

        let compute_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spore-grove-compute-pipeline-layout"),
            bind_group_layouts: &[Some(&spore_layout)],
            immediate_size: 0,
        });
        let air_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("spore-grove-air-pipeline"),
            layout: Some(&compute_layout),
            module: &compute_module,
            entry_point: Some("air_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let spore_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("spore-grove-spore-pipeline"),
            layout: Some(&compute_layout),
            module: &compute_module,
            entry_point: Some("spore_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });

        // Geometry.
        let meshes = mushroom_meshes(self.detail);
        let caps = gpu_mesh_from_tissue(device, "spore-grove-caps", &meshes.caps);
        let gills = gpu_mesh_from_tissue(device, "spore-grove-gills", &meshes.gills);
        let stems = gpu_mesh_from_tissue(device, "spore-grove-stems", &meshes.stems);
        let forest: Forest = forest(if self.moss_full { 1 } else { 8 });
        let static_plants = [
            ("spore-grove-ground", &forest.ground),
            ("spore-grove-accents", &forest.accents),
            ("spore-grove-bark", &forest.bark),
            ("spore-grove-litter", &forest.litter),
            ("spore-grove-mycelium", &forest.mycelium),
            ("spore-grove-substrate", &forest.substrate),
        ]
        .into_iter()
        .map(|(label, mesh)| gpu_mesh_from_plant(device, label, mesh))
        .collect();
        let levels = if self.moss_full { 3 } else { 1 };
        let mut moss = Vec::new();
        for (variant, matrices) in forest.moss_instances.iter().enumerate() {
            let mut meshes = Vec::new();
            for level in 0..levels {
                let segments = if levels == 1 { 2 } else { [6, 3, 2][level] };
                let mesh = tuft_geometry(170 + variant as u32 * 17, 7, segments);
                meshes.push(gpu_mesh_from_plant(
                    device,
                    &format!("spore-grove-moss-{variant}-{level}"),
                    &mesh,
                ));
            }
            let instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("spore-grove-moss-instances"),
                contents: bytemuck::cast_slice(matrices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            moss.push(MossVariant {
                levels: meshes,
                instances,
                instance_count: matrices.len() as u32,
            });
        }

        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let positions = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-positions"),
            size: MAX_PARTICLES as u64 * 16,
            usage: storage,
            mapped_at_creation: false,
        });
        let velocities = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-velocities"),
            size: MAX_PARTICLES as u64 * 16,
            usage: storage,
            mapped_at_creation: false,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-instances"),
            size: MAX_PARTICLES as u64 * 32,
            usage: storage | wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let air = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-grove-air"),
            size: AIR_CELLS * 16,
            usage: storage,
            mapped_at_creation: false,
        });
        let world = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("spore-grove-world"),
            contents: bytemuck::cast_slice(&world_data()),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let spore_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("spore-grove-spore-bind-group"),
            layout: &spore_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: spore_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: world.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: air.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        &canopy.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: positions.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: velocities.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: instances.as_entire_binding(),
                },
            ],
        });

        let targets = make_targets(device, width, height);
        let sprite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("spore-grove-sprite-pipeline-layout"),
                bind_group_layouts: &[Some(&sprite_layout)],
                immediate_size: 0,
            });
        let sprite_instance_layout = wgpu::VertexBufferLayout {
            array_stride: 32,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
        };
        let additive = wgpu::BlendState {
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
        };
        let sprite_pipeline = |label: &str, vertex: &str, fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&sprite_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &sprite_module,
                    entry_point: Some(vertex),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(sprite_instance_layout.clone())],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &sprite_module,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(additive),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let bokeh_pipeline = sprite_pipeline("spore-grove-bokeh-pipeline", "bokeh_vs", "bokeh_fs");
        let point_pipeline = sprite_pipeline("spore-grove-point-pipeline", "point_vs", "point_fs");

        let grove_energy_view = grove_energy.create_view(&wgpu::TextureViewDescriptor::default());
        let sprite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("spore-grove-sprite-bind-group"),
            layout: &sprite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: spore_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&grove_energy_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&targets.depth_view),
                },
            ],
        });
        let mut bloom = UnrealBloomPass::new(device, queue, width, height);
        bloom.set_strength(0.30);
        bloom.set_radius(0.45);
        bloom.set_threshold(0.65);

        let mut gpu = SporeGpu {
            device: device.clone(),
            queue: queue.clone(),
            scene_uniforms,
            spore_uniforms,
            scene_bind_group,
            spore_bind_group,
            sprite_layout,
            sprite_bind_group,
            tissue_pipeline,
            plant_pipeline,
            moss_pipeline,
            diffusion_pipeline,
            composite_pipeline,
            dof_gather_pipeline,
            dof_resolve_pipeline,
            bokeh_pipeline,
            point_pipeline,
            final_pipeline,
            air_pipeline,
            spore_pipeline,
            post_layout,
            diffusion_bind_group: None,
            composite_bind_group: None,
            dof_gather_bind_group: None,
            dof_resolve_bind_group: None,
            final_bind_group: None,
            caps,
            gills,
            stems,
            static_plants,
            moss,
            positions,
            velocities,
            instances,
            grove_energy_view,
            linear_sampler,
            targets,
            bloom,
        };
        gpu.rebuild_post_bind_groups();
        self.gpu = Some(gpu);
        self.upload(1.0 / 60.0);
        if let Some(gpu) = self.gpu.as_ref() {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spore-grove-prime"),
            });
            encoder.clear_buffer(&gpu.positions, 0, None);
            encoder.clear_buffer(&gpu.velocities, 0, None);
            queue.submit(Some(encoder.finish()));
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        self.spore_count = self.desired_count();
        let (width, height) = self.size;
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        gpu.targets = make_targets(&gpu.device, width, height);
        gpu.bloom.resize(width, height);
        gpu.rebuild_post_bind_groups();
        self.upload(1.0 / 60.0);
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        let dt = frame_dt(dt);
        if !self.params.paused {
            self.time += dt * self.params.speed;
            if self.params.orbit {
                self.orbit += dt * 0.0335 * self.params.orbit_speed;
            }
            self.diffusion_step = self.diffusion_step.wrapping_add(1);
            if self.params.adaptive {
                self.adapt_density(dt);
            }
        }
        self.bass = Self::sanitize(audio.bands[0]).clamp(0.0, 2.0);
        self.mid = Self::sanitize(audio.bands[1]).clamp(0.0, 2.0);
        self.treble = Self::sanitize(audio.bands[2]).clamp(0.0, 2.0);
        self.kick = Self::sanitize(audio.beat_env).clamp(0.0, 1.5);
        self.upload(dt);
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        // Pause holds the field: the first frame still steps it so the cloud
        // is populated before the clock stops (main.js steps once at startup).
        let step = !self.params.paused || !self.stepped_once;
        self.stepped_once |= step;
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let targets = &gpu.targets;

        // 1. The shared air field, then the spores.
        if step {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("spore-grove-air"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&gpu.air_pipeline);
            pass.set_bind_group(0, &gpu.spore_bind_group, &[]);
            pass.dispatch_workgroups((AIR_CELLS as u32).div_ceil(64), 1, 1);
        }
        if step {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("spore-grove-spores"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&gpu.spore_pipeline);
            pass.set_bind_group(0, &gpu.spore_bind_group, &[]);
            pass.dispatch_workgroups(self.spore_count.div_ceil(128), 1, 1);
        }

        // 2. The opaque grove into the MRT targets.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spore-grove-scene"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.0005,
                                g: 0.0009,
                                b: 0.0012,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.scatter_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &targets.tissue_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &gpu.scene_bind_group, &[]);
            pass.set_pipeline(&gpu.tissue_pipeline);
            for mesh in [&gpu.caps, &gpu.gills, &gpu.stems] {
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
            pass.set_pipeline(&gpu.plant_pipeline);
            for mesh in &gpu.static_plants {
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..mesh.index_count, 0, 0..1);
            }
            pass.set_pipeline(&gpu.moss_pipeline);
            for variant in &gpu.moss {
                pass.set_vertex_buffer(1, variant.instances.slice(..));
                for level in &variant.levels {
                    pass.set_vertex_buffer(0, level.vertices.slice(..));
                    pass.set_index_buffer(level.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..level.index_count, 0, 0..variant.instance_count);
                }
            }
        }

        // 3. Diffusion, composite, depth of field.
        let fullscreen = |encoder: &mut wgpu::CommandEncoder,
                          label: &str,
                          pipeline: &wgpu::RenderPipeline,
                          bind_group: &wgpu::BindGroup,
                          view: &wgpu::TextureView| {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        };
        if let Some(bind_group) = &gpu.diffusion_bind_group {
            fullscreen(
                encoder,
                "spore-grove-diffusion",
                &gpu.diffusion_pipeline,
                bind_group,
                &targets.diffused_view,
            );
        }
        if let Some(bind_group) = &gpu.composite_bind_group {
            fullscreen(
                encoder,
                "spore-grove-composite",
                &gpu.composite_pipeline,
                bind_group,
                &targets.lit_view,
            );
        }
        if let Some(bind_group) = &gpu.dof_gather_bind_group {
            fullscreen(
                encoder,
                "spore-grove-dof-gather",
                &gpu.dof_gather_pipeline,
                bind_group,
                &targets.blurred_view,
            );
        }
        if let Some(bind_group) = &gpu.dof_resolve_bind_group {
            fullscreen(
                encoder,
                "spore-grove-dof-resolve",
                &gpu.dof_resolve_pipeline,
                bind_group,
                &targets.resolved_view,
            );
        }

        // 4. Spore sprites over the resolved grove.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spore-grove-sprites"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.resolved_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &gpu.sprite_bind_group, &[]);
            pass.set_pipeline(&gpu.point_pipeline);
            pass.set_vertex_buffer(0, gpu.instances.slice(..));
            pass.draw(0..6, 0..self.spore_count);
            pass.set_pipeline(&gpu.bokeh_pipeline);
            pass.draw(0..6, 0..self.spore_count);
        }

        // 5. Bloom, then the tone-mapped grade.
        gpu.bloom.encode(encoder);
        if let Some(bind_group) = &gpu.final_bind_group {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spore-grove-final"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
            pass.set_pipeline(&gpu.final_pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(SPORE_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, "mrdoob", "3d-scenes")
    }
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

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(
    binding: u32,
    dimension: wgpu::TextureViewDimension,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: dimension,
            multisampled: false,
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

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT
            | wgpu::ShaderStages::VERTEX
            | wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::scenes::spore_grove_data::{
        canopy_sample, cap_point, emitter_table, ground_height, mushrooms, stem_radius,
    };

    #[test]
    fn props_declare_the_upstream_settings() {
        let scene = SporeGrove::new();
        let names: Vec<&str> = scene.props().iter().map(|prop| prop.name).collect();
        for name in [
            "gain",
            "smoothing",
            "bassGain",
            "midGain",
            "trebleGain",
            "useAgc",
            "speed",
            "orbitSpeed",
            "orbit",
            "pause",
            "wind",
            "brightness",
            "sss",
            "glow",
            "exposure",
            "saturation",
            "contrast",
            "warmth",
            "tint",
            "adaptive",
            "particles",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(scene.props().len(), 21);
        // Quality is the registry's synthetic enum (default `global`), not a
        // scene float that would shadow it with a numeric default.
        assert!(!names.contains(&"quality"));
    }

    /// The music perturbs the shared wind field all spores sample, rather
    /// than steering one particle's path after sampling it.
    #[test]
    fn the_spore_wind_carries_the_audio_perturbation() {
        let shader = include_str!("spore_grove_particles.wgsl");
        let air = shader
            .split("fn ambient_air")
            .nth(1)
            .and_then(|rest| rest.split("fn air_main").next())
            .expect("ambient_air is defined");
        for term in ["sp.bass", "sp.mid", "sp.treble"] {
            assert!(air.contains(term), "the wind field applies {term}");
        }
        let spore = shader
            .split("fn spore_main")
            .nth(1)
            .expect("spore_main is defined");
        assert!(
            !spore.contains("sp.bass"),
            "spore_main reads the already-perturbed field instead of adding audio twice"
        );
    }

    /// The depth test must keep spores in front of geometry (and against the
    /// empty background, whose depth is the far plane). `view_z` and the
    /// sampled surface are positive distances, so the difference is
    /// `surface - view_z`; the reversed sign culled the whole cloud.
    ///
    /// In a fragment stage `@builtin(position)` is the framebuffer position
    /// in pixels, so the depth lookup is `position.xy / resolution` (three.js
    /// `screenUV`) - not a clip-space NDC conversion, which is only valid in
    /// the vertex stage.
    #[test]
    fn the_sprite_depth_test_keeps_spores_in_front() {
        let shader = include_str!("spore_grove_sprites.wgsl");
        assert!(shader.contains("smoothstep(0.0, 0.012, surface - view_z)"));
        assert!(!shader.contains("view_z - surface"));
        let fragments = shader.split("@fragment").skip(1).collect::<Vec<_>>();
        assert_eq!(fragments.len(), 2);
        for fragment in fragments {
            assert!(fragment.contains("let uv = in.clip.xy / sp.resolution.xy;"));
            assert!(!fragment.contains("/ in.clip.w"));
        }
    }

    /// The bokeh disc peaks at the centre of the quad and is exactly zero at
    /// every corner. Evaluated per vertex it is therefore zero everywhere
    /// after interpolation, which killed the whole bokeh layer; it has to be
    /// evaluated in the fragment shader from the interpolated corner.
    #[test]
    fn the_bokeh_disc_is_evaluated_per_fragment() {
        let shader = include_str!("spore_grove_sprites.wgsl");
        let bokeh_vs = shader
            .split("fn bokeh_vs")
            .nth(1)
            .and_then(|rest| rest.split("@vertex").next())
            .expect("bokeh_vs is defined");
        assert!(
            !bokeh_vs.contains("let disc"),
            "the disc cannot be computed at the vertex corners"
        );
        let bokeh_fs = shader
            .split("fn bokeh_fs")
            .nth(1)
            .and_then(|rest| rest.split("@fragment").next())
            .expect("bokeh_fs is defined");
        assert!(bokeh_fs.contains("exp(-dot(in.corner, in.corner)"));
    }

    /// The point cores replace spore-raster.js's one-pixel compute raster,
    /// so the quad must cover exactly one pixel: NDC spans 2 across the
    /// framebuffer, making the clip-space half extent `clip.w / resolution`.
    #[test]
    fn the_point_core_covers_exactly_one_pixel() {
        let shader = include_str!("spore_grove_sprites.wgsl");
        let point_vs = shader
            .split("fn point_vs")
            .nth(1)
            .and_then(|rest| rest.split("@fragment").next())
            .expect("point_vs is defined");
        assert!(point_vs.contains("let pixel_size = 2.0 * clip.w / sp.resolution.xy;"));
    }

    #[test]
    fn apply_props_resolves_the_defaults_and_clamps() {
        let mut scene = SporeGrove::new();
        scene.apply_props(|key| match key {
            "wind" => Some(3.0),
            "sss" => Some(-1.0),
            "particles" => Some(1.0),
            _ => None,
        });
        assert_eq!(scene.params.wind, 2.0, "wind is clamped to its max");
        assert_eq!(scene.params.sss, 0.0, "sss is clamped to its min");
        assert_eq!(scene.params.glow, 1.0, "unset props keep the default");
        assert!(scene.spore_count > MIN_PARTICLES);
    }

    #[test]
    fn boolean_props_resolve() {
        let mut scene = SporeGrove::new();
        assert!(scene.params.orbit, "the camera orbits by default");
        assert!(!scene.params.paused);
        assert!(scene.params.adaptive);
        scene.apply_props(|key| match key {
            "orbit" => Some(0.0),
            "pause" => Some(1.0),
            "adaptive" => Some(0.0),
            _ => None,
        });
        assert!(!scene.params.orbit);
        assert!(scene.params.paused);
        assert!(!scene.params.adaptive);
    }

    /// `spores.js: createSpores(4194304)` - the original's particle menu tops
    /// out at the full simulation capacity.
    #[test]
    fn the_particle_budget_reaches_the_upstream_maximum() {
        assert_eq!(MAX_PARTICLES, 4_194_304);
    }

    #[test]
    fn pause_freezes_the_clock_the_orbit_and_the_diffusion() {
        let mut scene = SporeGrove::new();
        let audio = AudioBridge::new();
        scene.update(1.0 / 60.0, &audio);
        let time = scene.time;
        let orbit = scene.orbit;
        let step = scene.diffusion_step;
        scene.apply_props(|key| (key == "pause").then_some(1.0));
        scene.update(1.0 / 60.0, &audio);
        assert_eq!(scene.time, time, "pause stops the clock");
        assert_eq!(scene.orbit, orbit, "pause stops the orbit");
        assert_eq!(scene.diffusion_step, step, "pause stops the simulation");
        scene.apply_props(|key| (key == "pause").then_some(0.0));
        scene.update(1.0 / 60.0, &audio);
        assert!(scene.time > time);
        assert!(scene.orbit > orbit);
    }

    #[test]
    fn the_orbit_toggle_stops_the_camera_swing() {
        let mut scene = SporeGrove::new();
        let audio = AudioBridge::new();
        scene.apply_props(|key| match key {
            "orbit" => Some(0.0),
            "pause" | "adaptive" => Some(0.0),
            _ => None,
        });
        scene.update(1.0 / 60.0, &audio);
        assert_eq!(scene.orbit, 0.0);
        scene.apply_props(|key| match key {
            "orbit" => Some(1.0),
            "pause" | "adaptive" => Some(0.0),
            _ => None,
        });
        scene.update(1.0 / 60.0, &audio);
        assert!(scene.orbit > 0.0);
    }

    #[test]
    fn auto_density_backs_off_on_slow_frames_and_recovers() {
        let mut scene = SporeGrove::new();
        scene.size = (1920, 1080);
        scene.apply_props(|key| (key == "particles").then_some(1.0));
        scene.adaptive_settle = 0.0;
        let full = scene.spore_count;
        // A two-second window of 40 ms frames is above the 32.5 ms threshold.
        for _ in 0..60 {
            scene.adapt_density(1.0 / 25.0);
        }
        assert!(scene.spore_count < full, "slow frames shed particles");
        let reduced = scene.spore_count;
        scene.adaptive_settle = 0.0;
        // Fast frames restore toward the ceiling.
        for _ in 0..120 {
            scene.adapt_density(1.0 / 60.0);
        }
        assert!(scene.spore_count > reduced, "fast frames restore particles");
    }

    #[test]
    fn particle_count_is_clamped_and_aligned() {
        let mut scene = SporeGrove::new();
        scene.size = (1920, 1080);
        scene.apply_props(|key| (key == "particles").then_some(0.0));
        assert_eq!(scene.spore_count, MIN_PARTICLES);
        scene.apply_props(|key| (key == "particles").then_some(1.0));
        assert_eq!(scene.spore_count, MAX_PARTICLES);
        assert_eq!(scene.spore_count % 128, 0);
        // Tiny targets lower the budget for the GPU smoke tests.
        scene.size = (64, 64);
        scene.apply_props(|key| (key == "particles").then_some(0.0));
        assert_eq!(scene.desired_count(), MIN_PARTICLES / 4);
    }

    #[test]
    fn uniform_blocks_match_the_wgsl_layout() {
        assert_eq!(std::mem::size_of::<SceneUniforms>(), 384);
        assert_eq!(std::mem::size_of::<SporeUniforms>(), 256);
    }

    #[test]
    fn world_data_packs_the_static_tables() {
        let data = world_data();
        assert_eq!(data.len(), WORLD_VEC4S);
        let grid = cap_grid();
        let read = |offset: usize, i: usize| data[offset + i / 4][i % 4];
        for (cell, count) in grid.counts.iter().enumerate() {
            assert_eq!(read(COUNTS_OFFSET, cell), *count);
        }
        for i in [0, 1, 17, grid.indices.len() - 1] {
            assert_eq!(read(INDICES_OFFSET, i), grid.indices[i]);
        }
        let table = emitter_table();
        for i in [0, 255] {
            assert_eq!(read(EMITTERS_OFFSET, i), table[i]);
            // Sources, obstacles and stipes are one vec4 per entry.
            let source = data[SOURCES_OFFSET + i];
            assert_eq!(
                f32::from_bits(source[0]),
                mushrooms()[table[i] as usize].x + mushrooms()[table[i] as usize].bend
            );
            assert_eq!(f32::from_bits(source[1]), mushrooms()[table[i] as usize].h);
        }
        assert_eq!(
            f32::from_bits(data[OBSTACLES_OFFSET + 3][1]),
            mushrooms()[3].h
        );
        assert_eq!(
            f32::from_bits(data[STIPES_OFFSET + 3][0]),
            mushrooms()[3].seed
        );
    }

    #[test]
    fn the_camera_frames_the_grove_like_the_upstream_reset_view() {
        let mut scene = SporeGrove::new();
        scene.size = (1600, 900);
        let (eye, target, ..) = scene.camera();
        assert!((target[1] - 0.90).abs() < 1e-6);
        // The upstream base camera is (0.12, 1.15, 5.3) before the aspect fit;
        // a 16:9 viewport scales it by 0.95 / aspect.
        let fit = (0.95_f32 / (1600.0 / 900.0)).max(1.0);
        assert!((eye[2] - (0.90 + (5.3 - 0.90) * fit)).abs() < 1e-4);
        assert!((scene.focus() - (eye[1] - 0.90).hypot(eye[2]).hypot(eye[0])).abs() < 1e-4);
    }

    #[test]
    fn audio_drives_the_glow_and_the_particle_field() {
        use crate::point10::audio_bridge::BandPayload;

        let mut scene = SporeGrove::new();
        scene.size = (1920, 1080);
        let mut bridge = AudioBridge::new();
        let silent = scene.scene_uniforms();
        let mut payload = BandPayload::silent(44_100.0);
        payload.lanes[0] = 0.9;
        payload.lanes[1] = 0.5;
        payload.lanes[2] = 0.3;
        payload.beat = 1.0;
        bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
        scene.update(1.0 / 60.0, &bridge);
        let loud = scene.scene_uniforms();
        assert!(
            loud.time[2] > silent.time[2],
            "bass must raise the glow: {} vs {}",
            loud.time[2],
            silent.time[2]
        );
        assert!(scene.bass > 0.0 && scene.mid > 0.0 && scene.treble > 0.0 && scene.kick > 0.0);
        let spores = scene.spore_uniforms(1.0 / 60.0);
        assert!(spores.wind > 1.0, "mid must widen the air current");
        assert!(spores.brightness > 4.0, "kick must brighten the spores");
    }

    #[test]
    fn the_cap_surface_stays_above_the_fin_envelope() {
        for m in mushrooms() {
            let top = cap_point(m, 0.7, 1.3, false)[1];
            let bottom = cap_point(m, 0.7, 1.3, true)[1];
            let envelope = canopy_sample(m, 0.4, -0.2);
            assert!(top > bottom);
            assert!(envelope[0] >= envelope[1]);
            assert!(stem_radius(m, 0.0) > 0.0);
            assert!(ground_height(m.x, m.z).is_finite());
        }
    }

    /// Two frames through the real pipelines on the fallback adapter: the
    /// MRT grove pass, the diffusion/composite/DOF chain, spore compute and
    /// the sprite composite. Skipped when no adapter is available.
    #[test]
    fn spore_grove_renders() {
        use crate::point10::audio_bridge::BandPayload;
        use crate::point10::test_support::{TestTarget, any_lit, gpu};

        let Some((device, queue)) = gpu() else {
            return;
        };
        let size = 128;
        let mut scene = SporeGrove::new();
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(size, size);
        scene.init(&mut ctx);
        scene.resize(size, size);

        let mut bridge = AudioBridge::new();
        let mut payload = BandPayload::silent(44_100.0);
        payload.lanes = [0.5; 12];
        payload.beat = 0.7;
        let target = TestTarget::new(&device, size, size);
        for _ in 0..2 {
            bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
            scene.update(1.0 / 60.0, &bridge);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spore-grove-smoke"),
            });
            scene.render(&mut encoder, &target.view);
            queue.submit(Some(encoder.finish()));
        }
        let pixels = target.read(&device, &queue);
        assert!(any_lit(&pixels), "Spore Grove produced an empty frame");
        scene.dispose();
    }

    /// Render a reference frame for manual inspection.
    ///
    /// `MODV_SPORE_SIZE` is `WxH` (default `768x768`), `MODV_SPORE_DIR` the
    /// output directory (default `/app/crates/target`) and `MODV_SPORE_FRAMES`
    /// the number of simulated frames (default `90`, so the prefill has drifted).
    #[test]
    #[ignore = "renders a reference frame for manual inspection"]
    fn dump_spore_grove_frame() {
        use crate::point10::audio_bridge::BandPayload;
        use crate::point10::test_support::{TestTarget, gpu};

        let size_spec = std::env::var("MODV_SPORE_SIZE").unwrap_or_else(|_| "768x768".to_string());
        let (width, height) = size_spec
            .split_once('x')
            .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
            .unwrap_or_else(|| panic!("MODV_SPORE_SIZE must be WxH, got {size_spec:?}"));
        let directory =
            std::env::var("MODV_SPORE_DIR").unwrap_or_else(|_| "/app/crates/target".to_string());
        let frames: usize = std::env::var("MODV_SPORE_FRAMES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(90);
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping Spore Grove frame: no GPU adapter");
            return;
        };
        let start = std::time::Instant::now();
        let mut scene = SporeGrove::new();
        scene.apply_props(|key| {
            std::env::var(format!("MODV_SPORE_{}", key.to_uppercase()))
                .ok()
                .and_then(|value| value.parse().ok())
        });
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(width, height);
        scene.init(&mut ctx);
        eprintln!("dump: init {:?}", start.elapsed());
        scene.resize(width, height);
        let mut bridge = AudioBridge::new();
        let mut payload = BandPayload::silent(44_100.0);
        payload.lanes = [0.35; 12];
        payload.beat = 0.4;
        let target = TestTarget::new(&device, width, height);
        for _ in 0..frames {
            bridge.update(1.0 / 30.0, Some(&payload), &Default::default());
            scene.update(1.0 / 30.0, &bridge);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spore-grove-dump"),
            });
            scene.render(&mut encoder, &target.view);
            queue.submit(Some(encoder.finish()));
            eprintln!("dump: frame {:?}", start.elapsed());
        }
        let pixels = target.read(&device, &queue);
        let mean = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0] as f32 + pixel[1] as f32 + pixel[2] as f32)
            .sum::<f32>()
            / (pixels.len() as f32 / 4.0 * 3.0);
        eprintln!("dump: read {:?} mean {mean:.2}", start.elapsed());
        std::fs::create_dir_all(&directory).expect("the output directory is created");
        let path = format!("{directory}/point10-spore-grove-{width}x{height}.png");
        let image = image::RgbaImage::from_raw(width, height, pixels)
            .expect("the pixel count matches the frame size");
        image
            .save(&path)
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        eprintln!("wrote {path}");
    }

    /// Every shader in the port parses and validates with naga, so a WGSL
    /// mistake fails the unit suite before it reaches the GPU.
    #[test]
    fn the_scene_shaders_parse_and_validate() {
        let programs = [
            format!(
                "{}\n{}",
                crate::point10::FULLSCREEN_TRIANGLE_WGSL,
                include_str!("spore_grove.wgsl")
            ),
            include_str!("spore_grove_particles.wgsl").to_string(),
            include_str!("spore_grove_sprites.wgsl").to_string(),
        ];
        for (index, program) in programs.iter().enumerate() {
            match naga::front::wgsl::parse_str(program) {
                Ok(module) => {
                    if let Err(error) = naga::valid::Validator::new(
                        naga::valid::ValidationFlags::all(),
                        naga::valid::Capabilities::all(),
                    )
                    .validate(&module)
                    {
                        panic!("shader {index} failed validation: {error}");
                    }
                }
                Err(error) => panic!(
                    "shader {index} failed to parse: {}",
                    error.emit_to_string(program)
                ),
            }
        }
    }
}
