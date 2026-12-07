//! GPU resources and every render pass of the Bumpy Metaballs chain.
//!
//! The reference's `Pipeline.js` is the map: an opaque G-buffer pass, the glass
//! shell's far and near walls against blurred backdrop copies, ambient
//! occlusion and its resolve/composite, a five-level bloom, the grade pass and
//! FXAA. The field, histopyramid and marching-cubes passes come before all of
//! that (see `field.wgsl`, `pyramid.wgsl`, `march.wgsl`).

#![forbid(unsafe_code)]

use std::path::Path;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::blobs::{MAX_BLOBS, blob_positions, surface_offset};
use super::hdr::{self, HdrImage};
use super::light::{EnvironmentLight, environment_light};
use super::look::{ENVIRONMENTS, Look, NORMAL_MAPS};
use super::shapes::{self, ShapeParams};
use super::tri_table::tri_table_with_counts;
use crate::point10::FULLSCREEN_TRIANGLE_WGSL;
use crate::point10::scenes::cube_mesh::{
    Mat4, look_at, mat4_mul, perspective, scale as mat4_scale,
};
use crate::point10::shared::assets::{AssetLoader, ColourSpace, LoadedTexture, Wrap, load_texture};
use crate::point10::shared::water_wave::f32_to_f16_bits;

const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FIELD: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const BLUE_NOISE_SIZE: u32 = 64;
const MAX_PYRAMID_LEVELS: u32 = 11;
const ENV_SIZE: u32 = 128;
const ENV_MIPS: u32 = 8;
const VERTICES_PER_INSTANCE: u32 = 96;
const BLOOM_LEVELS: usize = 5;
const BLOOM_TAPS: [u32; 5] = [3, 5, 7, 9, 11];

// ---------------------------------------------------------------------------
// Camera
// ---------------------------------------------------------------------------

/// A perspective camera and the values every pass needs.
pub struct Camera {
    /// Eye in world space.
    pub eye: [f32; 3],
    /// View matrix (`matrixWorldInverse`).
    pub view: Mat4,
    /// Projection matrix (wgpu clip space).
    pub projection: Mat4,
    /// Inverse view (camera to world).
    pub world: Mat4,
    /// Right, up and forward in world space.
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    /// `tan(fov / 2)`.
    pub tan_half: f32,
    /// Width / height.
    pub aspect: f32,
}

impl Camera {
    /// `PerspectiveCamera(90, aspect, 0.01, 100)` looking at `target`.
    pub fn new(eye: [f32; 3], target: [f32; 3], aspect: f32) -> Self {
        let view = look_at(eye, target, [0.0, 1.0, 0.0]);
        let projection = perspective(
            super::CAMERA_FOV_DEGREES.to_radians(),
            aspect,
            super::CAMERA_NEAR,
            super::CAMERA_FAR,
        );
        let right = [view[0][0], view[1][0], view[2][0]];
        let up = [view[0][1], view[1][1], view[2][1]];
        let back = [view[0][2], view[1][2], view[2][2]];
        let forward = [-back[0], -back[1], -back[2]];
        let world = [
            [right[0], up[0], back[0], eye[0]],
            [right[1], up[1], back[1], eye[1]],
            [right[2], up[2], back[2], eye[2]],
            [0.0, 0.0, 0.0, 1.0],
        ];
        Self {
            eye,
            view,
            projection,
            world,
            right,
            up,
            forward,
            tan_half: (super::CAMERA_FOV_DEGREES.to_radians() * 0.5).tan(),
            aspect,
        }
    }
}

// ---------------------------------------------------------------------------
// Uniform blocks (mirrored by the WGSL structs)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct FieldUniforms {
    size: f32,
    isolation: f32,
    num_blobs: f32,
    blobs_on: f32,
    shape: u32,
    shape_size: f32,
    shape_thickness: f32,
    shape_rounding: f32,
    shape_height: f32,
    shape_width: f32,
    shape_angle: f32,
    model_ready: f32,
    model_margin: f32,
    twist_strength: f32,
    twist_radius: f32,
    smoothing: f32,
    twist_center: [f32; 4],
    twist_axis: [f32; 4],
    axis_twist: [f32; 4],
    spin: [[f32; 4]; 3],
    blobs: [[f32; 4]; MAX_BLOBS],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct PyramidUniforms {
    grid: u32,
    width: u32,
    isolation: f32,
    pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct ReduceUniforms {
    source_offset: u32,
    target_offset: u32,
    source_width: u32,
    target_width: u32,
    from_base: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct MarchUniforms {
    model: Mat4,
    model_view: Mat4,
    projection: Mat4,
    normal_matrix: [[f32; 4]; 3],
    grid_size: f32,
    isolation: f32,
    pyramid_levels: u32,
    pyramid_width: u32,
    level_offsets: [[u32; 4]; MAX_PYRAMID_LEVELS as usize + 1],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct SurfaceUniforms {
    normal_scale: f32,
    tex_scale: f32,
    tint: f32,
    specular: f32,
    use_sss: f32,
    use_screen: f32,
    term_view: u32,
    transmission: f32,
    roughness: f32,
    metalness: f32,
    resolution_x: f32,
    resolution_y: f32,
    thickness: f32,
    refraction: f32,
    dispersion: f32,
    blur_strength: f32,
    scatter: f32,
    density: f32,
    fresnel: f32,
    gloss: f32,
    backdrop_mix: f32,
    env_intensity: f32,
    camera_near: f32,
    camera_far: f32,
    max_mip: f32,
    blue_noise_size: f32,
    pad0: f32,
    pad1: f32,
    color: [f32; 4],
    absorption: [f32; 4],
    sky: [f32; 4],
    ground: [f32; 4],
    camera_position: [f32; 4],
    normal_matrix: [[f32; 4]; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct BackgroundUniforms {
    sky: [f32; 4],
    ground: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    tan_half: f32,
    aspect: f32,
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct AoUniforms {
    attenuation: [f32; 2],
    bias: f32,
    radius: f32,
    resolution: [f32; 2],
    isolation: f32,
    field_texel: f32,
    light_dir: [f32; 4],
    shadow_distance: f32,
    shadow_bias: f32,
    shadow_softness: f32,
    field_scale: f32,
    view_to_world: Mat4,
    blue_noise_size: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct ResolveUniforms {
    strength: f32,
    depth_sharpness: f32,
    directionality: f32,
    pad: f32,
    light_dir: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct CompositeUniforms {
    ao_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct BloomUniforms {
    direction: [f32; 2],
    texel_size: [f32; 2],
    taps: u32,
    prefilter: f32,
    threshold: f32,
    pad: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct FinalUniforms {
    resolution_x: f32,
    resolution_y: f32,
    aberration: f32,
    bloom_strength: f32,
    bloom_radius: f32,
    vignette: f32,
    grain: f32,
    dither: f32,
    grain_frame: f32,
    tone_mapping: f32,
    exposure: f32,
    srgb_encode: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct FxaaUniforms {
    fxaa: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct EnvUniforms {
    face: u32,
    roughness: f32,
    size: f32,
    samples: u32,
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn normal_matrix(m: &Mat4) -> [[f32; 4]; 3] {
    // Inverse transpose of the upper 3x3 (the cofactor matrix over the
    // determinant).
    let a = m[0][0];
    let b = m[1][0];
    let c = m[2][0];
    let d = m[0][1];
    let e = m[1][1];
    let f = m[2][1];
    let g = m[0][2];
    let h = m[1][2];
    let i = m[2][2];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let inv_det = if det.abs() < 1e-20 { 0.0 } else { 1.0 / det };
    [
        [
            (e * i - f * h) * inv_det,
            (f * g - d * i) * inv_det,
            (d * h - e * g) * inv_det,
            0.0,
        ],
        [
            (c * h - b * i) * inv_det,
            (a * i - c * g) * inv_det,
            (b * g - a * h) * inv_det,
            0.0,
        ],
        [
            (b * f - c * e) * inv_det,
            (c * d - a * f) * inv_det,
            (a * e - b * d) * inv_det,
            0.0,
        ],
    ]
}

#[allow(clippy::too_many_arguments)]
fn create_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    depth: u32,
    format: wgpu::TextureFormat,
    mips: u32,
    usage: wgpu::TextureUsages,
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
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn default_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn uniform_buffer<T: Pod + Zeroable>(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: std::mem::size_of::<T>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn write_uniform<T: Pod>(queue: &wgpu::Queue, buffer: &wgpu::Buffer, value: &T) {
    queue.write_buffer(buffer, 0, bytemuck::bytes_of(value));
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

fn dynamic_uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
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

fn sampled_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dimension: wgpu::TextureViewDimension,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: FIELD,
            view_dimension: wgpu::TextureViewDimension::D3,
        },
        count: None,
    }
}

fn sampler_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    filtering: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(if filtering {
            wgpu::SamplerBindingType::Filtering
        } else {
            wgpu::SamplerBindingType::NonFiltering
        }),
        count: None,
    }
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn shader(device: &wgpu::Device, label: &str, source: String) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

fn fullscreen_shader(device: &wgpu::Device, label: &str, body: &str) -> wgpu::ShaderModule {
    shader(device, label, format!("{FULLSCREEN_TRIANGLE_WGSL}\n{body}"))
}

fn pipeline_layout(
    device: &wgpu::Device,
    label: &str,
    layouts: &[&wgpu::BindGroupLayout],
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &layouts
            .iter()
            .map(|layout| Some(*layout))
            .collect::<Vec<_>>(),
        immediate_size: 0,
    })
}

fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    fragment_entry: &str,
    pipeline_layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment_entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn compute_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    entry: &str,
    pipeline_layout: &wgpu::PipelineLayout,
) -> wgpu::ComputePipeline {
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// Draw a fullscreen triangle into one colour target with a clear.
fn draw_fullscreen(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    target: &wgpu::TextureView,
    bind_group: &wgpu::BindGroup,
) {
    draw_fullscreen_offset(encoder, label, pipeline, target, bind_group, 0, false);
}

/// [`draw_fullscreen`] with an optional dynamic uniform offset on group 0.
fn draw_fullscreen_offset(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    target: &wgpu::TextureView,
    bind_group: &wgpu::BindGroup,
    offset: u32,
    dynamic: bool,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    if dynamic {
        pass.set_bind_group(0, bind_group, &[offset]);
    } else {
        pass.set_bind_group(0, bind_group, &[]);
    }
    pass.draw(0..3, 0..1);
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

struct Target {
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        label: &str,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        mips: u32,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = create_texture(device, label, width, height, 1, format, mips, usage);
        let view = default_view(&texture);
        Self { texture, view }
    }
}

/// A 3D texture plus its view (the field volume).
struct Target3 {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target3 {
    fn new(device: &wgpu::Device, label: &str, size: u32, format: wgpu::TextureFormat) -> Self {
        let size = size.max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: size,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = default_view(&texture);
        Self { texture, view }
    }
}

const RENDER_SAMPLE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC);

// ---------------------------------------------------------------------------
// Pipelines and layouts
// ---------------------------------------------------------------------------

struct Pipelines {
    field: wgpu::ComputePipeline,
    blur: wgpu::ComputePipeline,
    base: wgpu::ComputePipeline,
    reduce: wgpu::ComputePipeline,
    budget: wgpu::ComputePipeline,
    shell_front: wgpu::RenderPipeline,
    shell_back: wgpu::RenderPipeline,
    core: wgpu::RenderPipeline,
    background: wgpu::RenderPipeline,
    ao: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    composite: wgpu::RenderPipeline,
    copy: wgpu::RenderPipeline,
    bloom: wgpu::RenderPipeline,
    final_pass: wgpu::RenderPipeline,
    fxaa: wgpu::RenderPipeline,
    env: wgpu::RenderPipeline,
}

struct Layouts {
    field: wgpu::BindGroupLayout,
    pyramid: wgpu::BindGroupLayout,
    pyramid_budget: wgpu::BindGroupLayout,
    march: wgpu::BindGroupLayout,
    surface: wgpu::BindGroupLayout,
    background: wgpu::BindGroupLayout,
    ao: wgpu::BindGroupLayout,
    resolve: wgpu::BindGroupLayout,
    composite: wgpu::BindGroupLayout,
    copy: wgpu::BindGroupLayout,
    bloom: wgpu::BindGroupLayout,
    final_pass: wgpu::BindGroupLayout,
    fxaa: wgpu::BindGroupLayout,
    env: wgpu::BindGroupLayout,
}

struct Samplers {
    linear_clamp: wgpu::Sampler,
    mip_linear_clamp: wgpu::Sampler,
    mip_linear_repeat: wgpu::Sampler,
}

impl Samplers {
    fn new(device: &wgpu::Device) -> Self {
        let make = |label: &str, address: wgpu::AddressMode, mip: wgpu::MipmapFilterMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: address,
                address_mode_v: address,
                address_mode_w: address,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: mip,
                ..Default::default()
            })
        };
        Self {
            linear_clamp: make(
                "bumpy-linear-clamp",
                wgpu::AddressMode::ClampToEdge,
                wgpu::MipmapFilterMode::Nearest,
            ),
            mip_linear_clamp: make(
                "bumpy-mip-clamp",
                wgpu::AddressMode::ClampToEdge,
                wgpu::MipmapFilterMode::Linear,
            ),
            mip_linear_repeat: make(
                "bumpy-mip-repeat",
                wgpu::AddressMode::Repeat,
                wgpu::MipmapFilterMode::Linear,
            ),
        }
    }
}

/// The environment cube and its light; one environment is resident at a time.
struct Environment {
    cube: wgpu::Texture,
    cube_view: wgpu::TextureView,
    #[allow(dead_code)]
    equirect: Option<Target>,
    bind: Option<wgpu::BindGroup>,
    light: EnvironmentLight,
    index: usize,
}

struct Assets {
    pipelines: Pipelines,
    layouts: Layouts,
    samplers: Samplers,
    normal_maps: Vec<LoadedTexture>,
    blue_noise: wgpu::TextureView,
    tri_table: wgpu::Buffer,
    environment: Environment,
    /// One `EnvUniforms` slot per (mip, face) env pass, dynamic-offset strided.
    env_uniforms: wgpu::Buffer,
    assets_dir: Option<std::path::PathBuf>,
    target_format: wgpu::TextureFormat,
    uniform_stride: u32,
}

// ---------------------------------------------------------------------------
// The per-size frame
// ---------------------------------------------------------------------------

struct Pyramid {
    #[allow(dead_code)]
    levels: wgpu::Buffer,
    width: u32,
    level_count: u32,
    offsets: [u32; MAX_PYRAMID_LEVELS as usize + 1],
    args: wgpu::Buffer,
    compute_bind: wgpu::BindGroup,
    budget_bind: wgpu::BindGroup,
    march_bind: wgpu::BindGroup,
    /// `PyramidUniforms` for the base pass of this pyramid.
    uniforms: wgpu::Buffer,
    /// One `ReduceUniforms` slot per level, read through dynamic offsets.
    reduce_uniforms: wgpu::Buffer,
}

struct BloomLevel {
    a: Target,
    b: Target,
    horizontal: wgpu::BindGroup,
    vertical: wgpu::BindGroup,
    horizontal_uniform: wgpu::Buffer,
    vertical_uniform: wgpu::Buffer,
}

struct Frame {
    size: (u32, u32),
    grid: u32,
    core_grid: u32,
    // G-buffer + depth
    color: Target,
    position: Target,
    normal: Target,
    diffuse: Target,
    depth: Target,
    // half-res AO, its resolve, full-res composite
    ao: Target,
    ao_resolve: Target,
    composite: Target,
    // half-res blurred backdrop with a full mip chain
    copy: Target,
    copy_render_view: wgpu::TextureView,
    copy_mip_targets: Vec<wgpu::TextureView>,
    copy_mip_binds: Vec<wgpu::BindGroup>,
    // bloom levels
    bloom: Vec<BloomLevel>,
    // the grade output (FXAA writes to the caller's target)
    grade: Target,
    // field volume and its smoothed copy (kept alive; the bind groups hold views)
    #[allow(dead_code)]
    field: Target3,
    #[allow(dead_code)]
    blurred: Target3,
    #[allow(dead_code)]
    model: Target3,
    #[allow(dead_code)]
    dummy_storage: wgpu::TextureView,
    // pyramids
    shell: Pyramid,
    core: Pyramid,
    // uniforms
    field_uniforms: wgpu::Buffer,
    march_shell: wgpu::Buffer,
    march_core: wgpu::Buffer,
    surface_shell: wgpu::Buffer,
    surface_core: wgpu::Buffer,
    background_uniforms: wgpu::Buffer,
    ao_uniforms: wgpu::Buffer,
    resolve_uniforms: wgpu::Buffer,
    composite_uniforms: wgpu::Buffer,
    final_uniforms: wgpu::Buffer,
    fxaa_uniforms: wgpu::Buffer,
    // bind groups
    field_bind: wgpu::BindGroup,
    blur_bind: wgpu::BindGroup,
    background_bind: wgpu::BindGroup,
    ao_bind: wgpu::BindGroup,
    resolve_bind: wgpu::BindGroup,
    composite_bind: wgpu::BindGroup,
    copy_binds: [wgpu::BindGroup; 2],
    final_bind: wgpu::BindGroup,
    fxaa_bind: wgpu::BindGroup,
    surface_shell_bind: wgpu::BindGroup,
    surface_core_bind: wgpu::BindGroup,
    surface_maps: (usize, usize),
}

/// The field WGSL with the polyhedron generator and the shape-index constants
/// spliced in (the reference builds it the same way in JS template strings).
fn field_shader_source() -> String {
    let mut source = include_str!("field.wgsl").to_string();
    source = source.replace("//@POLYHEDRA@", &super::polyhedra::wgsl());
    for shape in shapes::SHAPES {
        let token = format!("@{0}@", shape.name.to_uppercase().replace(' ', "_"));
        source = source.replace(&token, &shapes::shape_index(shape.name).to_string());
    }
    source
}

fn mip_count(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

fn shape_name(index: u32) -> &'static str {
    if index == 0 {
        return "none";
    }
    shapes::SHAPES
        .get(index as usize - 1)
        .map(|shape| shape.name)
        .unwrap_or("none")
}

fn shape_params(look: &Look) -> ShapeParams {
    ShapeParams {
        size: look.shape_size,
        thickness: look.shape_thickness,
        height: look.shape_height,
        rounding: look.shape_rounding,
        width: look.shape_width,
        angle: look.shape_angle,
        offset: 0.0,
    }
}

fn core_grid(look: &Look) -> u32 {
    let resolution = look.resolution as u32;
    let core = look.core_resolution as u32;
    if core >= resolution {
        return resolution;
    }
    // A coarser grid is a second meshing of the same field and deviates by up
    // to half a coarse cell, which is fatal where the core pokes through.
    if look.core_isolation < look.isolation * 1.25 {
        return resolution;
    }
    core
}

impl Pyramid {
    #[allow(clippy::too_many_arguments)]
    fn new(
        device: &wgpu::Device,
        assets: &Assets,
        grid: u32,
        isolation: f32,
        field_view: &wgpu::TextureView,
        march_uniforms: &wgpu::Buffer,
        stride: u32,
    ) -> Self {
        let width = 1u32
            << ((grid as f32 * grid as f32 * grid as f32)
                .sqrt()
                .log2()
                .ceil() as u32);
        let level_count = width.trailing_zeros();
        assert!(
            level_count <= MAX_PYRAMID_LEVELS,
            "grid {grid} needs more than {MAX_PYRAMID_LEVELS} pyramid levels"
        );
        let mut offsets = [0u32; MAX_PYRAMID_LEVELS as usize + 1];
        let mut total = 0u32;
        for level in 0..=level_count {
            offsets[level as usize] = total;
            let side = width >> level;
            total += side * side * 4;
            // Storage-buffer binding offsets must meet the device's alignment
            // (256 bytes), and the top level is bound as a slice for the
            // budget pass.
            total = total.div_ceil(64) * 64;
        }
        let levels = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bumpy-pyramid-levels"),
            size: total as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let args = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bumpy-pyramid-args"),
            contents: bytemuck::cast_slice(&[VERTICES_PER_INSTANCE, 0, 0, 0]),
            usage: wgpu::BufferUsages::INDIRECT
                | wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        });
        let pyramid_uniforms = uniform_buffer::<PyramidUniforms>(device, "bumpy-pyramid-uniforms");
        let reduce_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bumpy-reduce-uniforms"),
            size: (stride * MAX_PYRAMID_LEVELS) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let compute_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-pyramid-bind"),
            layout: &assets.layouts.pyramid,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: pyramid_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(field_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: assets.tri_table.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: levels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    // A dynamic binding needs the single struct's size, or the
                    // whole buffer counts as the binding and any offset
                    // overruns it.
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &reduce_uniforms,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<ReduceUniforms>() as u64
                        ),
                    }),
                },
            ],
        });
        let budget_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-pyramid-budget-bind"),
            layout: &assets.layouts.pyramid_budget,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &levels,
                        offset: offsets[level_count as usize] as u64 * 4,
                        size: std::num::NonZeroU64::new(16),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: args.as_entire_binding(),
                },
            ],
        });
        let march_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-march-bind"),
            layout: &assets.layouts.march,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: march_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: levels.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: assets.tri_table.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(field_view),
                },
            ],
        });

        let _ = isolation;
        Self {
            levels,
            width,
            level_count,
            offsets,
            args,
            compute_bind,
            budget_bind,
            march_bind,
            uniforms: pyramid_uniforms,
            reduce_uniforms,
        }
    }
}

// ---------------------------------------------------------------------------
// Frame construction
// ---------------------------------------------------------------------------

impl Frame {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        assets: &Assets,
        size: (u32, u32),
        look: &Look,
    ) -> Self {
        let (width, height) = (size.0.max(1), size.1.max(1));
        let half_width = (width / 2).max(1);
        let half_height = (height / 2).max(1);
        let grid = (look.resolution as u32).clamp(8, 128);
        let core_grid_size = core_grid(look).clamp(8, grid);

        let color = Target::new(
            device,
            "bumpy-gbuffer-color",
            width,
            height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let position = Target::new(
            device,
            "bumpy-gbuffer-position",
            width,
            height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let normal = Target::new(
            device,
            "bumpy-gbuffer-normal",
            width,
            height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let diffuse = Target::new(
            device,
            "bumpy-gbuffer-diffuse",
            width,
            height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let depth = Target::new(
            device,
            "bumpy-depth",
            width,
            height,
            DEPTH,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let ao = Target::new(
            device,
            "bumpy-ao",
            half_width,
            half_height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let ao_resolve = Target::new(
            device,
            "bumpy-ao-resolve",
            half_width,
            half_height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let composite = Target::new(
            device,
            "bumpy-composite",
            width,
            height,
            HDR,
            1,
            RENDER_SAMPLE,
        );
        let copy_levels = mip_count(half_width, half_height);
        let copy = Target::new(
            device,
            "bumpy-copy",
            half_width,
            half_height,
            HDR,
            copy_levels,
            RENDER_SAMPLE,
        );
        // The full-chain view samples every mip; attachments need one level.
        let copy_render_view = copy.texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: 0,
            mip_level_count: Some(1),
            ..Default::default()
        });

        // One mip view per level and a bind group per source level, so the mip
        // chain is a chain of linear downsamples.
        let mut copy_mip_targets = Vec::new();
        for level in 1..copy_levels {
            copy_mip_targets.push(copy.texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            }));
        }
        let mut copy_mip_binds = Vec::new();
        for level in 0..copy_levels - 1 {
            let source = if level == 0 {
                copy_render_view.clone()
            } else {
                copy_mip_targets[(level - 1) as usize].clone()
            };
            copy_mip_binds.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bumpy-copy-mip-bind"),
                layout: &assets.layouts.copy,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                    },
                ],
            }));
        }

        let grade = Target::new(device, "bumpy-grade", width, height, HDR, 1, RENDER_SAMPLE);

        let field = Target3::new(device, "bumpy-field-3d", grid, FIELD);
        let blurred = Target3::new(device, "bumpy-field-blurred-3d", grid, FIELD);
        let model = Target3::new(device, "bumpy-model-3d", 1, FIELD);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &model.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&[0.0_f32]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let dummy = Target3::new(device, "bumpy-dummy-storage", 1, FIELD);
        let dummy_storage = dummy.view;

        let field_uniforms = uniform_buffer::<FieldUniforms>(device, "bumpy-field-uniforms");
        let march_shell = uniform_buffer::<MarchUniforms>(device, "bumpy-march-shell");
        let march_core = uniform_buffer::<MarchUniforms>(device, "bumpy-march-core");
        let surface_shell = uniform_buffer::<SurfaceUniforms>(device, "bumpy-surface-shell");
        let surface_core = uniform_buffer::<SurfaceUniforms>(device, "bumpy-surface-core");
        let background_uniforms = uniform_buffer::<BackgroundUniforms>(device, "bumpy-background");
        let ao_uniforms = uniform_buffer::<AoUniforms>(device, "bumpy-ao-uniforms");
        let resolve_uniforms = uniform_buffer::<ResolveUniforms>(device, "bumpy-resolve-uniforms");
        let composite_uniforms =
            uniform_buffer::<CompositeUniforms>(device, "bumpy-composite-uniforms");
        let final_uniforms = uniform_buffer::<FinalUniforms>(device, "bumpy-final-uniforms");
        let fxaa_uniforms = uniform_buffer::<FxaaUniforms>(device, "bumpy-fxaa-uniforms");

        let shell = Pyramid::new(
            device,
            assets,
            grid,
            look.isolation,
            &field.view,
            &march_shell,
            assets.uniform_stride,
        );
        let core = Pyramid::new(
            device,
            assets,
            core_grid_size,
            look.core_isolation,
            &field.view,
            &march_core,
            assets.uniform_stride,
        );

        let field_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-field-bind"),
            layout: &assets.layouts.field,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: field_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&field.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&model.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&model.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&dummy_storage),
                },
            ],
        });
        let blur_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-blur-bind"),
            layout: &assets.layouts.field,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: field_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dummy_storage),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&model.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&field.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&blurred.view),
                },
            ],
        });

        let background_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-background-bind"),
            layout: &assets.layouts.background,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: background_uniforms.as_entire_binding(),
            }],
        });

        let ao_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-ao-bind"),
            layout: &assets.layouts.ao,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ao_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&position.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&assets.blue_noise),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&field.view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                },
            ],
        });
        let resolve_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-resolve-bind"),
            layout: &assets.layouts.resolve,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: resolve_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&normal.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ao.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                },
            ],
        });
        let composite_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-composite-bind"),
            layout: &assets.layouts.composite,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: composite_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&diffuse.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&ao_resolve.view),
                },
            ],
        });

        let make_copy_bind = |source: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("bumpy-copy-bind"),
                layout: &assets.layouts.copy,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                    },
                ],
            })
        };
        let copy_binds = [make_copy_bind(&composite.view), make_copy_bind(&color.view)];

        // Bloom: five half-res levels, ping-ponged per level.
        let mut bloom: Vec<BloomLevel> = Vec::with_capacity(BLOOM_LEVELS);
        let mut bloom_width = width;
        let mut bloom_height = height;
        for level in 0..BLOOM_LEVELS {
            bloom_width = (bloom_width / 2).max(1);
            bloom_height = (bloom_height / 2).max(1);
            let a = Target::new(
                device,
                "bumpy-bloom-a",
                bloom_width,
                bloom_height,
                HDR,
                1,
                RENDER_SAMPLE,
            );
            let b = Target::new(
                device,
                "bumpy-bloom-b",
                bloom_width,
                bloom_height,
                HDR,
                1,
                RENDER_SAMPLE,
            );
            let horizontal_uniform = uniform_buffer::<BloomUniforms>(device, "bumpy-bloom-h");
            let vertical_uniform = uniform_buffer::<BloomUniforms>(device, "bumpy-bloom-v");
            let source = if level == 0 {
                &composite.view
            } else {
                &bloom[level - 1].a.view
            };
            let make_bind = |input: &wgpu::TextureView, uniform: &wgpu::Buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("bumpy-bloom-bind"),
                    layout: &assets.layouts.bloom,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: uniform.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(input),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                        },
                    ],
                })
            };
            let horizontal = make_bind(source, &horizontal_uniform);
            let vertical = make_bind(&b.view, &vertical_uniform);
            bloom.push(BloomLevel {
                a,
                b,
                horizontal,
                vertical,
                horizontal_uniform,
                vertical_uniform,
            });
        }

        let final_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-final-bind"),
            layout: &assets.layouts.final_pass,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: final_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&composite.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&bloom[0].a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&bloom[1].a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&bloom[2].a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&bloom[3].a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&bloom[4].a.view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                },
            ],
        });
        let fxaa_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-fxaa-bind"),
            layout: &assets.layouts.fxaa,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: fxaa_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&grade.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&assets.samplers.linear_clamp),
                },
            ],
        });

        let surface_shell_bind = surface_bind(
            device,
            assets,
            &surface_shell,
            look.outer.normal_map,
            &copy.view,
        );
        let surface_core_bind = surface_bind(
            device,
            assets,
            &surface_core,
            look.core.normal_map,
            &copy.view,
        );

        Self {
            size: (width, height),
            grid,
            core_grid: core_grid_size,
            color,
            position,
            normal,
            diffuse,
            depth,
            ao,
            ao_resolve,
            composite,
            copy,
            copy_render_view,
            copy_mip_targets,
            copy_mip_binds,
            bloom,
            grade,
            field,
            blurred,
            model,
            dummy_storage,
            shell,
            core,
            field_uniforms,
            march_shell,
            march_core,
            surface_shell,
            surface_core,
            background_uniforms,
            ao_uniforms,
            resolve_uniforms,
            composite_uniforms,
            final_uniforms,
            fxaa_uniforms,
            field_bind,
            blur_bind,
            background_bind,
            ao_bind,
            resolve_bind,
            composite_bind,
            copy_binds,
            final_bind,
            fxaa_bind,
            surface_shell_bind,
            surface_core_bind,
            surface_maps: (look.outer.normal_map, look.core.normal_map),
        }
    }
}

fn surface_bind(
    device: &wgpu::Device,
    assets: &Assets,
    uniform: &wgpu::Buffer,
    map: usize,
    backdrop: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("bumpy-surface-bind"),
        layout: &assets.layouts.surface,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(
                    &assets.normal_maps[map.min(assets.normal_maps.len() - 1)].view,
                ),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&assets.samplers.mip_linear_repeat),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&assets.environment.cube_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(&assets.samplers.mip_linear_clamp),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(backdrop),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(&assets.samplers.mip_linear_clamp),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&assets.blue_noise),
            },
        ],
    })
}

// ---------------------------------------------------------------------------
// Gpu
// ---------------------------------------------------------------------------

/// The scene's GPU state.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    assets: Assets,
    frame: Frame,
    size: (u32, u32),
    pending_environment: bool,
}

impl Gpu {
    /// Build every pipeline, asset and target for `size`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        size: (u32, u32),
        look: &Look,
        assets_dir: Option<&Path>,
    ) -> Self {
        let samplers = Samplers::new(device);
        let layouts = create_layouts(device);
        let pipelines = create_pipelines(device, &layouts, target_format);

        let loader = AssetLoader::for_assets_dir(assets_dir);
        let normal_maps = NORMAL_MAPS
            .iter()
            .map(|(_, file)| {
                load_texture(
                    device,
                    queue,
                    &loader,
                    file,
                    ColourSpace::Linear,
                    Wrap::Repeat,
                )
            })
            .collect();

        let angle = super::blue_noise::generate(BLUE_NOISE_SIZE, 0x9e37_79b1);
        let jitter = super::blue_noise::generate(BLUE_NOISE_SIZE, 0x85eb_ca6b);
        let mut noise = vec![0u8; (BLUE_NOISE_SIZE * BLUE_NOISE_SIZE * 2) as usize];
        for i in 0..(BLUE_NOISE_SIZE * BLUE_NOISE_SIZE) as usize {
            noise[i * 2] = angle[i];
            noise[i * 2 + 1] = jitter[i];
        }
        let blue_noise_texture = create_texture(
            device,
            "bumpy-blue-noise",
            BLUE_NOISE_SIZE,
            BLUE_NOISE_SIZE,
            1,
            wgpu::TextureFormat::Rg8Unorm,
            1,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &blue_noise_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &noise,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(BLUE_NOISE_SIZE * 2),
                rows_per_image: Some(BLUE_NOISE_SIZE),
            },
            wgpu::Extent3d {
                width: BLUE_NOISE_SIZE,
                height: BLUE_NOISE_SIZE,
                depth_or_array_layers: 1,
            },
        );
        let blue_noise = default_view(&blue_noise_texture);

        let tri_table_data = tri_table_with_counts();
        let tri_table = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("bumpy-tri-table"),
            contents: bytemuck::cast_slice(&tri_table_data),
            usage: wgpu::BufferUsages::STORAGE,
        });

        let cube = create_texture(
            device,
            "bumpy-environment",
            ENV_SIZE,
            ENV_SIZE,
            6,
            HDR,
            ENV_MIPS,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let cube_view = cube.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });

        let uniform_stride = device
            .limits()
            .min_uniform_buffer_offset_alignment
            .max(std::mem::size_of::<EnvUniforms>() as u32)
            .max(256);
        let env_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bumpy-env-uniforms"),
            size: (uniform_stride * ENV_MIPS * 6) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut assets = Assets {
            pipelines,
            layouts,
            samplers,
            normal_maps,
            blue_noise,
            tri_table,
            environment: Environment {
                cube,
                cube_view,
                equirect: None,
                bind: None,
                light: EnvironmentLight::default(),
                index: usize::MAX,
            },
            env_uniforms,
            assets_dir: assets_dir.map(|path| path.to_path_buf()),
            target_format,
            uniform_stride,
        };
        assets.set_environment(device, queue, look.environment);

        let size = (size.0.max(1), size.1.max(1));
        let frame = Frame::new(device, queue, &assets, size, look);
        Self {
            device: device.clone(),
            queue: queue.clone(),
            assets,
            frame,
            size,
            pending_environment: true,
        }
    }

    /// Rebuild the size-dependent targets and bind groups.
    pub fn resize(&mut self, look: &Look, size: (u32, u32)) {
        self.size = (size.0.max(1), size.1.max(1));
        self.frame = Frame::new(&self.device, &self.queue, &self.assets, self.size, look);
    }

    /// Record every pass for one frame.
    pub fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        look: &Look,
        camera: &Camera,
        time: f32,
        grain_frame: f32,
    ) {
        let grid = (look.resolution as u32).clamp(8, 128);
        let core = core_grid(look).clamp(8, grid);
        if self.frame.size != self.size || self.frame.grid != grid || self.frame.core_grid != core {
            self.frame = Frame::new(&self.device, &self.queue, &self.assets, self.size, look);
        }

        let wanted_env = look.environment.min(ENVIRONMENTS.len() - 1);
        if self.assets.environment.index != wanted_env {
            self.assets
                .set_environment(&self.device, &self.queue, wanted_env);
            self.pending_environment = true;
        }

        if self.pending_environment {
            record_environment(&self.assets, encoder);
            self.pending_environment = false;
        }

        // The normal-map choice is a bind-group input, so a change rebuilds
        // the two surface bindings.
        let maps = (look.outer.normal_map, look.core.normal_map);
        if maps != self.frame.surface_maps {
            self.frame.surface_shell_bind = surface_bind(
                &self.device,
                &self.assets,
                &self.frame.surface_shell,
                maps.0,
                &self.frame.copy.view,
            );
            self.frame.surface_core_bind = surface_bind(
                &self.device,
                &self.assets,
                &self.frame.surface_core,
                maps.1,
                &self.frame.copy.view,
            );
            self.frame.surface_maps = maps;
        }

        sync_uniforms(
            &self.queue,
            &self.assets,
            &self.frame,
            look,
            camera,
            time,
            grain_frame,
        );

        record_passes(&self.assets, &self.frame, encoder, target, look);
    }
}

// ---------------------------------------------------------------------------
// Environment prefilter
// ---------------------------------------------------------------------------

impl Assets {
    /// Load environment `index`, fit its light and rebuild the prefilter bind
    /// group.
    fn set_environment(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, index: usize) {
        let index = index.min(ENVIRONMENTS.len() - 1);
        let name = ENVIRONMENTS[index];
        let image = self.load_hdr(name);
        self.environment.light = environment_light(&image);

        // Equirectangular source, rows flipped so v = 0 is the bottom row
        // (three uploads textures flipped).
        let width = image.width;
        let height = image.height;
        // The texture is Rgba16Float (filterable), so encode the halfs.
        let mut data = vec![0u16; (width * height * 4) as usize];
        let one = f32_to_f16_bits(1.0);
        for y in 0..height {
            for x in 0..width {
                let source = image.pixel(x, height - 1 - y);
                let at = ((y * width + x) * 4) as usize;
                data[at] = f32_to_f16_bits(source[0]);
                data[at + 1] = f32_to_f16_bits(source[1]);
                data[at + 2] = f32_to_f16_bits(source[2]);
                data[at + 3] = one;
            }
        }
        let texture = create_texture(
            device,
            "bumpy-equirect",
            width,
            height,
            1,
            wgpu::TextureFormat::Rgba16Float,
            1,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = default_view(&texture);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bumpy-env-bind"),
            layout: &self.layouts.env,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.env_uniforms,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<EnvUniforms>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.samplers.mip_linear_repeat),
                },
            ],
        });

        // Every pass's uniform in its own dynamic-offset slot.
        for mip in 0..ENV_MIPS {
            for face in 0..6 {
                let size = (ENV_SIZE >> mip).max(1) as f32;
                let roughness = mip as f32 / (ENV_MIPS - 1) as f32;
                let samples = if mip == 0 {
                    1
                } else if mip <= 2 {
                    256
                } else if mip <= 4 {
                    128
                } else {
                    64
                };
                let slot = mip * 6 + face;
                queue.write_buffer(
                    &self.env_uniforms,
                    (slot * self.uniform_stride) as u64,
                    bytemuck::bytes_of(&EnvUniforms {
                        face,
                        roughness,
                        size,
                        samples,
                    }),
                );
            }
        }

        self.environment.equirect = Some(Target { texture, view });
        self.environment.bind = Some(bind);
        self.environment.index = index;
    }

    /// Decode an environment, or build a soft gradient when the asset is
    /// missing (the wasm shell has no filesystem).
    fn load_hdr(&self, name: &str) -> HdrImage {
        let file = format!("bumpy/{name}.hdr");
        let loader = AssetLoader::for_assets_dir(self.assets_dir.as_deref());
        if let Some(path) = loader.resolve(&file)
            && let Ok(bytes) = std::fs::read(&path)
            && let Some(image) = hdr::decode(&bytes)
        {
            return image;
        }
        eprintln!("point10 assets: environment \"{file}\" unavailable; using a gradient");
        let (width, height) = (64u32, 32u32);
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            let t = y as f32 / (height - 1) as f32;
            for _ in 0..width {
                pixels.push([0.1 + 0.5 * t, 0.12 + 0.5 * t, 0.18 + 0.6 * t]);
            }
        }
        HdrImage {
            width,
            height,
            pixels,
        }
    }
}

fn record_environment(assets: &Assets, encoder: &mut wgpu::CommandEncoder) {
    let Some(bind) = assets.environment.bind.as_ref() else {
        return;
    };
    for mip in 0..ENV_MIPS {
        for face in 0..6 {
            let view = assets
                .environment
                .cube
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    base_array_layer: face,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
            let offset = (mip * 6 + face) * assets.uniform_stride;
            draw_fullscreen_offset(
                encoder,
                "bumpy-env-prefilter",
                &assets.pipelines.env,
                &view,
                bind,
                offset,
                true,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Per-frame uniform upload
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn sync_uniforms(
    queue: &wgpu::Queue,
    assets: &Assets,
    frame: &Frame,
    look: &Look,
    camera: &Camera,
    time: f32,
    grain_frame: f32,
) {
    let resolution = frame.grid as f32;
    let isolation = look.isolation;

    let mut blobs = [[0.0_f32; 4]; MAX_BLOBS];
    blob_positions(look.motion, look.num_blobs as usize, time, &mut blobs);

    let offset = surface_offset(look.num_blobs, isolation);
    let fitted = shapes::fit_shape(
        shape_name(look.shape),
        shape_params(look),
        offset,
        1.0 / resolution,
    );

    write_uniform(
        queue,
        &frame.field_uniforms,
        &FieldUniforms {
            size: resolution,
            isolation,
            num_blobs: look.num_blobs,
            blobs_on: if look.blobs_on { 1.0 } else { 0.0 },
            shape: look.shape,
            shape_size: fitted.size,
            shape_thickness: fitted.thickness,
            shape_rounding: fitted.rounding,
            shape_height: fitted.height,
            shape_width: fitted.width,
            shape_angle: fitted.angle,
            model_ready: 0.0,
            model_margin: 1.15,
            twist_strength: look.twist_strength,
            twist_radius: look.twist_radius,
            smoothing: look.smoothing,
            twist_center: [0.5, 0.5, 0.5, 0.0],
            twist_axis: [0.0, 0.0, 1.0, 0.0],
            axis_twist: [
                look.axis_twist[0].to_radians(),
                look.axis_twist[1].to_radians(),
                look.axis_twist[2].to_radians(),
                0.0,
            ],
            spin: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            blobs,
        },
    );

    let model = mat4_scale(1.0, 1.0, 1.0);
    let model_view = mat4_mul(&camera.view, &model);
    let normal = normal_matrix(&model_view);

    let light = assets.environment.light;
    let view_light = {
        let l = light.direction;
        let v = camera.view;
        let x = v[0][0] * l[0] + v[1][0] * l[1] + v[2][0] * l[2];
        let y = v[0][1] * l[0] + v[1][1] * l[1] + v[2][1] * l[2];
        let z = v[0][2] * l[0] + v[1][2] * l[1] + v[2][2] * l[2];
        let len = (x * x + y * y + z * z).sqrt().max(1e-6);
        [x / len, y / len, z / len, 0.0]
    };

    // Background.
    write_uniform(
        queue,
        &frame.background_uniforms,
        &BackgroundUniforms {
            sky: [
                look.background.sky[0],
                look.background.sky[1],
                look.background.sky[2],
                1.0,
            ],
            ground: [
                look.background.ground[0],
                look.background.ground[1],
                look.background.ground[2],
                1.0,
            ],
            right: [camera.right[0], camera.right[1], camera.right[2], 0.0],
            up: [camera.up[0], camera.up[1], camera.up[2], 0.0],
            forward: [camera.forward[0], camera.forward[1], camera.forward[2], 0.0],
            tan_half: camera.tan_half,
            aspect: camera.aspect,
            width: frame.size.0 as f32,
            height: frame.size.1 as f32,
        },
    );

    // Surface materials.
    let background = look.background;
    write_uniform(
        queue,
        &frame.surface_shell,
        &surface_uniforms(
            &look.outer,
            look.outer.transmission,
            &background,
            camera,
            frame.size,
            look,
        ),
    );
    write_uniform(
        queue,
        &frame.surface_core,
        &surface_uniforms(&look.core, 0.0, &background, camera, frame.size, look),
    );

    // Marching.
    for (is_core, pyramid, buffer, grid, iso) in [
        (
            false,
            &frame.shell,
            &frame.march_shell,
            frame.grid,
            isolation,
        ),
        (
            true,
            &frame.core,
            &frame.march_core,
            frame.core_grid,
            look.core_isolation,
        ),
    ] {
        let _ = is_core;
        let mut level_offsets = [[0u32; 4]; MAX_PYRAMID_LEVELS as usize + 1];
        for level in 0..=pyramid.level_count as usize {
            level_offsets[level] = [pyramid.offsets[level], 0, 0, 0];
        }
        write_uniform(
            queue,
            buffer,
            &MarchUniforms {
                model,
                model_view,
                projection: camera.projection,
                normal_matrix: normal,
                grid_size: grid as f32,
                isolation: iso,
                pyramid_levels: pyramid.level_count,
                pyramid_width: pyramid.width,
                level_offsets,
            },
        );
    }

    // Pyramid uniforms and the per-level reduce slots.
    for (pyramid, grid, iso) in [
        (&frame.shell, frame.grid, isolation),
        (&frame.core, frame.core_grid, look.core_isolation),
    ] {
        write_uniform(
            queue,
            &pyramid.uniforms,
            &PyramidUniforms {
                grid,
                width: pyramid.width,
                isolation: iso,
                pad: 0.0,
            },
        );
        for level in 1..=pyramid.level_count {
            write_buffer_offset(
                queue,
                &pyramid.reduce_uniforms,
                ((level - 1) * assets.uniform_stride) as u64,
                &ReduceUniforms {
                    source_offset: pyramid.offsets[(level - 1) as usize],
                    target_offset: pyramid.offsets[level as usize],
                    source_width: pyramid.width >> (level - 1),
                    target_width: pyramid.width >> level,
                    from_base: u32::from(level == 1),
                    pad0: 0,
                    pad1: 0,
                    pad2: 0,
                },
            );
        }
    }

    // AO.
    write_uniform(
        queue,
        &frame.ao_uniforms,
        &AoUniforms {
            attenuation: look.ao.attenuation,
            bias: look.ao.bias,
            radius: look.ao.radius,
            resolution: [
                (frame.size.0 / 2).max(1) as f32,
                (frame.size.1 / 2).max(1) as f32,
            ],
            isolation,
            field_texel: 1.0 / resolution,
            light_dir: [
                light.direction[0],
                light.direction[1],
                light.direction[2],
                0.0,
            ],
            shadow_distance: look.ao.shadow_distance,
            shadow_bias: look.ao.shadow_bias,
            shadow_softness: look.ao.shadow_softness,
            field_scale: 1.0,
            view_to_world: camera.world,
            blue_noise_size: BLUE_NOISE_SIZE as f32,
            pad0: 0.0,
            pad1: 0.0,
            pad2: 0.0,
        },
    );
    write_uniform(
        queue,
        &frame.resolve_uniforms,
        &ResolveUniforms {
            strength: look.ao.strength,
            depth_sharpness: 300.0,
            directionality: light.directionality,
            pad: 0.0,
            light_dir: view_light,
        },
    );
    write_uniform(
        queue,
        &frame.composite_uniforms,
        &CompositeUniforms {
            ao_color: [look.ao.color[0], look.ao.color[1], look.ao.color[2], 1.0],
        },
    );

    // Bloom.
    for (level, bloom) in frame.bloom.iter().enumerate() {
        let size = [
            bloom.a.texture.width() as f32,
            bloom.a.texture.height() as f32,
        ];
        let common = |direction: [f32; 2], prefilter: f32| BloomUniforms {
            direction,
            texel_size: [1.0 / size[0], 1.0 / size[1]],
            taps: BLOOM_TAPS[level.min(BLOOM_TAPS.len() - 1)],
            prefilter,
            threshold: look.post.bloom_threshold,
            pad: 0.0,
        };
        write_uniform(
            queue,
            &bloom.horizontal_uniform,
            &common([1.0, 0.0], if level == 0 { 1.0 } else { 0.0 }),
        );
        write_uniform(queue, &bloom.vertical_uniform, &common([0.0, 1.0], 0.0));
    }

    // Grade.
    write_uniform(
        queue,
        &frame.final_uniforms,
        &FinalUniforms {
            resolution_x: frame.size.0 as f32,
            resolution_y: frame.size.1 as f32,
            aberration: look.post.aberration,
            bloom_strength: look.post.bloom,
            bloom_radius: look.post.bloom_radius,
            vignette: look.post.vignette,
            grain: look.post.grain,
            dither: look.post.dither,
            grain_frame,
            tone_mapping: if look.post.tone_mapping { 1.0 } else { 0.0 },
            exposure: look.post.exposure,
            srgb_encode: u32::from(!assets.target_format.is_srgb()),
        },
    );
    write_uniform(
        queue,
        &frame.fxaa_uniforms,
        &FxaaUniforms {
            fxaa: if look.post.fxaa { 1.0 } else { 0.0 },
            pad0: 0.0,
            pad1: 0.0,
            pad2: 0.0,
        },
    );
}

fn write_buffer_offset<T: Pod>(queue: &wgpu::Queue, buffer: &wgpu::Buffer, offset: u64, value: &T) {
    queue.write_buffer(buffer, offset, bytemuck::bytes_of(value));
}

fn surface_uniforms(
    material: &super::look::Surface,
    transmission: f32,
    background: &super::look::Background,
    camera: &Camera,
    size: (u32, u32),
    look: &Look,
) -> SurfaceUniforms {
    SurfaceUniforms {
        normal_scale: material.normal_scale,
        tex_scale: material.tex_scale,
        tint: material.tint,
        specular: material.specular,
        use_sss: material.use_sss,
        use_screen: material.use_screen,
        term_view: 0,
        transmission,
        roughness: material.roughness,
        metalness: material.metalness,
        resolution_x: size.0 as f32,
        resolution_y: size.1 as f32,
        thickness: material.thickness,
        refraction: material.refraction,
        dispersion: material.dispersion,
        blur_strength: material.blur_strength,
        scatter: material.scatter,
        density: material.density,
        fresnel: material.fresnel,
        gloss: material.gloss,
        backdrop_mix: material.backdrop_mix,
        env_intensity: look.env_intensity,
        camera_near: super::CAMERA_NEAR,
        camera_far: super::CAMERA_FAR,
        max_mip: (ENV_MIPS - 1) as f32,
        blue_noise_size: BLUE_NOISE_SIZE as f32,
        pad0: 0.0,
        pad1: 0.0,
        color: [material.color[0], material.color[1], material.color[2], 1.0],
        absorption: [
            material.absorption[0],
            material.absorption[1],
            material.absorption[2],
            1.0,
        ],
        sky: [background.sky[0], background.sky[1], background.sky[2], 1.0],
        ground: [
            background.ground[0],
            background.ground[1],
            background.ground[2],
            1.0,
        ],
        camera_position: [camera.eye[0], camera.eye[1], camera.eye[2], 1.0],
        normal_matrix: normal_matrix(&camera.view),
    }
}

// ---------------------------------------------------------------------------
// Pass recording
// ---------------------------------------------------------------------------

fn record_passes(
    assets: &Assets,
    frame: &Frame,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    look: &Look,
) {
    let transmission = look.outer.transmission > 0.0;

    // Field, blur.
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bumpy-field"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&assets.pipelines.field);
        pass.set_bind_group(0, &frame.field_bind, &[]);
        let groups = frame.grid.div_ceil(4);
        pass.dispatch_workgroups(groups, groups, groups);
    }
    if look.smoothing > 0.0 {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bumpy-blur"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&assets.pipelines.blur);
        pass.set_bind_group(0, &frame.blur_bind, &[]);
        let groups = frame.grid.div_ceil(4);
        pass.dispatch_workgroups(groups, groups, groups);
    }

    record_pyramid(assets, encoder, &frame.shell, assets.uniform_stride);
    if transmission {
        record_pyramid(assets, encoder, &frame.core, assets.uniform_stride);
    }

    // Opaque: backdrop sphere, then the core.
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bumpy-opaque"),
            color_attachments: &[
                Some(clear(&frame.color.view)),
                Some(clear(&frame.position.view)),
                Some(clear(&frame.normal.view)),
                Some(clear(&frame.diffuse.view)),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &frame.depth.view,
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
        pass.set_pipeline(&assets.pipelines.background);
        pass.set_bind_group(0, &frame.background_bind, &[]);
        pass.draw(0..3, 0..1);

        if transmission {
            pass.set_pipeline(&assets.pipelines.core);
            pass.set_bind_group(0, &frame.core.march_bind, &[]);
            pass.set_bind_group(1, &frame.surface_core_bind, &[]);
            pass.draw_indirect(&frame.core.args, 0);
        } else {
            // Not glassy: the shell is an ordinary opaque surface in this pass.
            pass.set_pipeline(&assets.pipelines.shell_front);
            pass.set_bind_group(0, &frame.shell.march_bind, &[]);
            pass.set_bind_group(1, &frame.surface_shell_bind, &[]);
            pass.draw_indirect(&frame.shell.args, 0);
        }
    }

    if transmission {
        let occlude_core = look.core_occlusion && look.ao.strength > 0.0;

        if occlude_core {
            record_ao(assets, frame, encoder);
        }
        record_copy(assets, frame, encoder, occlude_core);

        if look.far_wall {
            record_shell(assets, frame, encoder, true);
            if occlude_core {
                record_ao(assets, frame, encoder);
            }
            record_copy(assets, frame, encoder, true);
        }

        record_shell(assets, frame, encoder, false);
    }

    record_ao(assets, frame, encoder);

    if look.post.bloom > 0.0 {
        for bloom in &frame.bloom {
            draw_fullscreen(
                encoder,
                "bumpy-bloom-h",
                &assets.pipelines.bloom,
                &bloom.b.view,
                &bloom.horizontal,
            );
            draw_fullscreen(
                encoder,
                "bumpy-bloom-v",
                &assets.pipelines.bloom,
                &bloom.a.view,
                &bloom.vertical,
            );
        }
    }

    draw_fullscreen(
        encoder,
        "bumpy-final",
        &assets.pipelines.final_pass,
        &frame.grade.view,
        &frame.final_bind,
    );

    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bumpy-fxaa"),
            color_attachments: &[Some(clear(target))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&assets.pipelines.fxaa);
        pass.set_bind_group(0, &frame.fxaa_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn clear(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        },
    }
}

fn load(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Load,
            store: wgpu::StoreOp::Store,
        },
    }
}

fn record_pyramid(
    assets: &Assets,
    encoder: &mut wgpu::CommandEncoder,
    pyramid: &Pyramid,
    stride: u32,
) {
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bumpy-pyramid-base"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&assets.pipelines.base);
        pass.set_bind_group(0, &pyramid.compute_bind, &[0]);
        let groups = pyramid.width.div_ceil(8);
        pass.dispatch_workgroups(groups, groups, 1);
    }
    for level in 1..=pyramid.level_count {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bumpy-pyramid-reduce"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&assets.pipelines.reduce);
        // Slot `level - 1`: the reduce uniforms are written per level above 0.
        pass.set_bind_group(0, &pyramid.compute_bind, &[(level - 1) * stride]);
        let width = (pyramid.width >> level).max(1);
        let groups = width.div_ceil(8);
        pass.dispatch_workgroups(groups, groups, 1);
    }
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bumpy-pyramid-budget"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&assets.pipelines.budget);
        pass.set_bind_group(0, &pyramid.budget_bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
}

fn record_ao(assets: &Assets, frame: &Frame, encoder: &mut wgpu::CommandEncoder) {
    draw_fullscreen(
        encoder,
        "bumpy-ao",
        &assets.pipelines.ao,
        &frame.ao.view,
        &frame.ao_bind,
    );
    draw_fullscreen(
        encoder,
        "bumpy-ao-resolve",
        &assets.pipelines.resolve,
        &frame.ao_resolve.view,
        &frame.resolve_bind,
    );
    draw_fullscreen(
        encoder,
        "bumpy-ao-composite",
        &assets.pipelines.composite,
        &frame.composite.view,
        &frame.composite_bind,
    );
}

fn record_copy(
    assets: &Assets,
    frame: &Frame,
    encoder: &mut wgpu::CommandEncoder,
    from_composite: bool,
) {
    draw_fullscreen(
        encoder,
        "bumpy-copy",
        &assets.pipelines.copy,
        &frame.copy_render_view,
        &frame.copy_binds[if from_composite { 0 } else { 1 }],
    );
    for (index, target) in frame.copy_mip_targets.iter().enumerate() {
        draw_fullscreen(
            encoder,
            "bumpy-copy-mip",
            &assets.pipelines.copy,
            target,
            &frame.copy_mip_binds[index],
        );
    }
}

fn record_shell(
    assets: &Assets,
    frame: &Frame,
    encoder: &mut wgpu::CommandEncoder,
    far_wall: bool,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(if far_wall {
            "bumpy-shell-far"
        } else {
            "bumpy-shell-near"
        }),
        color_attachments: &[
            Some(load(&frame.color.view)),
            Some(load(&frame.position.view)),
            Some(load(&frame.normal.view)),
            Some(load(&frame.diffuse.view)),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &frame.depth.view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(if far_wall {
        &assets.pipelines.shell_back
    } else {
        &assets.pipelines.shell_front
    });
    pass.set_bind_group(0, &frame.shell.march_bind, &[]);
    pass.set_bind_group(1, &frame.surface_shell_bind, &[]);
    pass.draw_indirect(&frame.shell.args, 0);
}

// ---------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------

fn create_layouts(device: &wgpu::Device) -> Layouts {
    let compute = wgpu::ShaderStages::COMPUTE;
    let fragment = wgpu::ShaderStages::FRAGMENT;
    let vertex = wgpu::ShaderStages::VERTEX;

    Layouts {
        field: layout(
            device,
            "bumpy-field-layout",
            &[
                uniform_entry(0, compute),
                storage_texture_entry(1),
                sampled_entry(2, compute, wgpu::TextureViewDimension::D3, false),
                sampled_entry(3, compute, wgpu::TextureViewDimension::D3, false),
                storage_texture_entry(4),
            ],
        ),
        pyramid: layout(
            device,
            "bumpy-pyramid-layout",
            &[
                uniform_entry(0, compute),
                sampled_entry(1, compute, wgpu::TextureViewDimension::D3, false),
                storage_entry(2, compute, true),
                storage_entry(3, compute, false),
                dynamic_uniform_entry(4, compute),
            ],
        ),
        // The budget pass reads the top level and writes the indirect args; it
        // must not see the read-write levels binding in the same dispatch.
        pyramid_budget: layout(
            device,
            "bumpy-pyramid-budget-layout",
            &[
                storage_entry(5, compute, true),
                storage_entry(6, compute, false),
            ],
        ),
        march: layout(
            device,
            "bumpy-march-layout",
            &[
                uniform_entry(0, vertex),
                storage_entry(1, vertex, true),
                storage_entry(2, vertex, true),
                sampled_entry(3, vertex, wgpu::TextureViewDimension::D3, false),
            ],
        ),
        surface: layout(
            device,
            "bumpy-surface-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(2, fragment, true),
                sampled_entry(3, fragment, wgpu::TextureViewDimension::Cube, true),
                sampler_entry(4, fragment, true),
                sampled_entry(5, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(6, fragment, true),
                sampled_entry(7, fragment, wgpu::TextureViewDimension::D2, false),
            ],
        ),
        background: layout(
            device,
            "bumpy-background-layout",
            &[uniform_entry(0, fragment)],
        ),
        ao: layout(
            device,
            "bumpy-ao-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(2, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(3, fragment, wgpu::TextureViewDimension::D2, false),
                sampled_entry(4, fragment, wgpu::TextureViewDimension::D3, false),
                sampler_entry(5, fragment, true),
            ],
        ),
        resolve: layout(
            device,
            "bumpy-resolve-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(2, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(3, fragment, true),
            ],
        ),
        composite: layout(
            device,
            "bumpy-composite-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(2, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(3, fragment, wgpu::TextureViewDimension::D2, true),
            ],
        ),
        copy: layout(
            device,
            "bumpy-copy-layout",
            &[
                sampled_entry(0, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(1, fragment, true),
            ],
        ),
        bloom: layout(
            device,
            "bumpy-bloom-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(2, fragment, true),
            ],
        ),
        final_pass: layout(
            device,
            "bumpy-final-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(2, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(3, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(4, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(5, fragment, wgpu::TextureViewDimension::D2, true),
                sampled_entry(6, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(7, fragment, true),
            ],
        ),
        fxaa: layout(
            device,
            "bumpy-fxaa-layout",
            &[
                uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(2, fragment, true),
            ],
        ),
        env: layout(
            device,
            "bumpy-env-layout",
            &[
                dynamic_uniform_entry(0, fragment),
                sampled_entry(1, fragment, wgpu::TextureViewDimension::D2, true),
                sampler_entry(2, fragment, true),
            ],
        ),
    }
}

fn create_pipelines(
    device: &wgpu::Device,
    layouts: &Layouts,
    target_format: wgpu::TextureFormat,
) -> Pipelines {
    let field_module = shader(device, "bumpy-field", field_shader_source());
    let pyramid_module = shader(
        device,
        "bumpy-pyramid",
        include_str!("pyramid.wgsl").to_string(),
    );
    let march_module = shader(
        device,
        "bumpy-march",
        include_str!("march.wgsl").to_string(),
    );
    let surface_module = shader(
        device,
        "bumpy-surface",
        include_str!("surface.wgsl").to_string(),
    );
    let background_module = shader(
        device,
        "bumpy-background",
        include_str!("background.wgsl").to_string(),
    );
    let ao_module = fullscreen_shader(device, "bumpy-ao", include_str!("ao.wgsl"));
    let resolve_module =
        fullscreen_shader(device, "bumpy-ao-resolve", include_str!("ao_resolve.wgsl"));
    let composite_module = fullscreen_shader(
        device,
        "bumpy-ao-composite",
        include_str!("ao_composite.wgsl"),
    );
    // copy.wgsl carries its own vertex stage (the uv varying), so it is not
    // prepended with the shared fullscreen triangle.
    let copy_module = shader(device, "bumpy-copy", include_str!("copy.wgsl").to_string());
    let bloom_module = fullscreen_shader(device, "bumpy-bloom", include_str!("bloom.wgsl"));
    let final_module = fullscreen_shader(device, "bumpy-final", include_str!("final.wgsl"));
    let fxaa_module = fullscreen_shader(device, "bumpy-fxaa", include_str!("fxaa.wgsl"));
    let env_module = fullscreen_shader(device, "bumpy-env", include_str!("env.wgsl"));

    let field_layout = pipeline_layout(device, "bumpy-field-pl", &[&layouts.field]);
    let pyramid_layout = pipeline_layout(device, "bumpy-pyramid-pl", &[&layouts.pyramid]);
    let pyramid_budget_layout = pipeline_layout(
        device,
        "bumpy-pyramid-budget-pl",
        &[&layouts.pyramid_budget],
    );
    let surface_layout = pipeline_layout(
        device,
        "bumpy-surface-pl",
        &[&layouts.march, &layouts.surface],
    );
    let background_layout = pipeline_layout(device, "bumpy-background-pl", &[&layouts.background]);
    let ao_layout = pipeline_layout(device, "bumpy-ao-pl", &[&layouts.ao]);
    let resolve_layout = pipeline_layout(device, "bumpy-resolve-pl", &[&layouts.resolve]);
    let composite_layout = pipeline_layout(device, "bumpy-composite-pl", &[&layouts.composite]);
    let copy_layout = pipeline_layout(device, "bumpy-copy-pl", &[&layouts.copy]);
    let bloom_layout = pipeline_layout(device, "bumpy-bloom-pl", &[&layouts.bloom]);
    let final_layout = pipeline_layout(device, "bumpy-final-pl", &[&layouts.final_pass]);
    let fxaa_layout = pipeline_layout(device, "bumpy-fxaa-pl", &[&layouts.fxaa]);
    let env_layout = pipeline_layout(device, "bumpy-env-pl", &[&layouts.env]);

    Pipelines {
        field: compute_pipeline(
            device,
            "bumpy-field",
            &field_module,
            "field_main",
            &field_layout,
        ),
        blur: compute_pipeline(
            device,
            "bumpy-blur",
            &field_module,
            "blur_main",
            &field_layout,
        ),
        base: compute_pipeline(
            device,
            "bumpy-base",
            &pyramid_module,
            "base_main",
            &pyramid_layout,
        ),
        reduce: compute_pipeline(
            device,
            "bumpy-reduce",
            &pyramid_module,
            "reduce_main",
            &pyramid_layout,
        ),
        budget: compute_pipeline(
            device,
            "bumpy-budget",
            &pyramid_module,
            "budget_main",
            &pyramid_budget_layout,
        ),
        shell_front: surface_pipeline(
            device,
            "bumpy-shell-front",
            &march_module,
            &surface_module,
            &surface_layout,
            Some(wgpu::Face::Back),
        ),
        shell_back: surface_pipeline(
            device,
            "bumpy-shell-back",
            &march_module,
            &surface_module,
            &surface_layout,
            Some(wgpu::Face::Front),
        ),
        core: surface_pipeline(
            device,
            "bumpy-core",
            &march_module,
            &surface_module,
            &surface_layout,
            Some(wgpu::Face::Back),
        ),
        background: background_pipeline(device, &background_module, &background_layout),
        ao: fullscreen_pipeline(device, "bumpy-ao", &ao_module, "ao_main", &ao_layout, HDR),
        resolve: fullscreen_pipeline(
            device,
            "bumpy-ao-resolve",
            &resolve_module,
            "resolve_main",
            &resolve_layout,
            HDR,
        ),
        composite: fullscreen_pipeline(
            device,
            "bumpy-ao-composite",
            &composite_module,
            "composite_main",
            &composite_layout,
            HDR,
        ),
        copy: fullscreen_pipeline(
            device,
            "bumpy-copy",
            &copy_module,
            "copy_main",
            &copy_layout,
            HDR,
        ),
        bloom: fullscreen_pipeline(
            device,
            "bumpy-bloom",
            &bloom_module,
            "bloom_main",
            &bloom_layout,
            HDR,
        ),
        final_pass: fullscreen_pipeline(
            device,
            "bumpy-final",
            &final_module,
            "final_main",
            &final_layout,
            HDR,
        ),
        fxaa: fullscreen_pipeline(
            device,
            "bumpy-fxaa",
            &fxaa_module,
            "fxaa_main",
            &fxaa_layout,
            target_format,
        ),
        env: fullscreen_pipeline(
            device,
            "bumpy-env",
            &env_module,
            "prefilter_main",
            &env_layout,
            HDR,
        ),
    }
}

fn surface_pipeline(
    device: &wgpu::Device,
    label: &str,
    march_module: &wgpu::ShaderModule,
    surface_module: &wgpu::ShaderModule,
    pipeline_layout: &wgpu::PipelineLayout,
    cull: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    let targets = [
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: march_module,
            entry_point: Some("march_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: cull,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: surface_module,
            entry_point: Some("surface_main"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn background_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    pipeline_layout: &wgpu::PipelineLayout,
) -> wgpu::RenderPipeline {
    let targets = [
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: HDR,
            blend: Some(wgpu::BlendState::REPLACE),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("bumpy-background"),
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("background_vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            unclipped_depth: false,
            polygon_mode: wgpu::PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("background_fs"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_blocks_match_their_wgsl_layouts() {
        // Sizes pinned by the WGSL structs (see the comments in each shader).
        assert_eq!(std::mem::size_of::<PyramidUniforms>(), 16);
        assert_eq!(std::mem::size_of::<ReduceUniforms>(), 32);
        assert_eq!(std::mem::size_of::<MarchUniforms>(), 448);
        assert_eq!(std::mem::size_of::<SurfaceUniforms>(), 240);
        assert_eq!(std::mem::size_of::<BackgroundUniforms>(), 96);
        assert_eq!(std::mem::size_of::<AoUniforms>(), 144);
        assert_eq!(std::mem::size_of::<ResolveUniforms>(), 32);
        assert_eq!(std::mem::size_of::<CompositeUniforms>(), 16);
        assert_eq!(std::mem::size_of::<BloomUniforms>(), 32);
        assert_eq!(std::mem::size_of::<FinalUniforms>(), 48);
        assert_eq!(std::mem::size_of::<FxaaUniforms>(), 16);
        assert_eq!(std::mem::size_of::<EnvUniforms>(), 16);
        assert_eq!(std::mem::size_of::<FieldUniforms>(), 160 + 16 * MAX_BLOBS);
    }

    #[test]
    fn the_assembled_field_shader_is_valid_wgsl() {
        let source = field_shader_source();
        // A leftover placeholder is `@UPPER_CASE@`; `@group`/`@builtin` are
        // real WGSL attributes.
        let chars: Vec<char> = source.chars().collect();
        let mut leftover = Vec::new();
        for (i, c) in chars.iter().enumerate() {
            if *c != '@' {
                continue;
            }
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_uppercase() || chars[j] == '_') {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j] == '@' {
                leftover.push(chars[i..=j].iter().collect::<String>());
            }
        }
        assert!(
            leftover.is_empty(),
            "unsubstituted placeholder: {leftover:?}"
        );
        let module = match naga::front::wgsl::parse_str(&source) {
            Ok(module) => module,
            Err(error) => panic!("field WGSL parses: {error}"),
        };
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator.validate(&module).expect("field WGSL validates");
    }

    #[test]
    fn normal_matrix_inverts_a_scaled_view() {
        let m = mat4_scale(2.0, 2.0, 2.0);
        let n = normal_matrix(&m);
        assert!((n[0][0] - 0.5).abs() < 1e-6);
        assert!((n[1][1] - 0.5).abs() < 1e-6);
        assert!((n[2][2] - 0.5).abs() < 1e-6);
    }
}
