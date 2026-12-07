//! GPU resources and passes for the Tesseract port.
//!
//! Three upstream render passes become eight here: the half-resolution room,
//! the full-resolution neon sculpture, the transparent dust, a depth-aware
//! composite, Unreal bloom, the ACES/grade display pass and FXAA. The LTC
//! tables are three's `RectAreaLightTexturesLib` data, uploaded as 64x64
//! RGBA32F and sampled manually (no float-filtering feature needed).

#![allow(clippy::too_many_arguments)]

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use super::data::{concrete_texture, grain_texture, linear_color};
use super::mesh::{Material, SculptureInstances, TubeLight};
use crate::point10::scenes::cube_mesh::{Mat4, Mesh, mat4_mul};

/// Near plane (`PerspectiveCamera(56, 1, 0.1, 70)`).
pub const NEAR: f32 = 0.1;
/// Far plane.
pub const FAR: f32 = 70.0;
/// HDR intermediate format.
const HDR: wgpu::TextureFormat = crate::point10::HDR_FORMAT;
/// Depth format.
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Per-material uniform stride (`min_uniform_buffer_offset_alignment` is 256).
const MATERIAL_STRIDE: u64 = 256;
/// Maximum tube emitters (`EDGES.length`).
pub const MAX_TUBES: usize = 32;

/// The LTC table data from three's `RectAreaLightTexturesLib`: two 64x64
/// RGBA32F tables, concatenated.
const LTC_DATA: &[u8] = include_bytes!("ltc.bin");

// ---------------------------------------------------------------------------
// Uniforms
// ---------------------------------------------------------------------------

/// The global scene uniform block (1968 bytes), mirrored by `SceneUniforms`
/// in `common.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SceneUniforms {
    /// Projection * view.
    pub view_proj: Mat4,
    /// World -> view.
    pub view: Mat4,
    /// View -> clip.
    pub projection: Mat4,
    /// Camera position.
    pub camera_position: [f32; 4],
    /// Width, height, 1/width, 1/height.
    pub resolution: [f32; 4],
    /// Clock, blink seconds, exposure, aspect.
    pub time: [f32; 4],
    /// Floor roughness, max, texture low, texture high.
    pub floor: [f32; 4],
    /// Ambient, column strength, column softness, reserved.
    pub lighting: [f32; 4],
    /// Three spot positions.
    pub spot_positions: [[f32; 4]; 3],
    /// Three spot directions.
    pub spot_directions: [[f32; 4]; 3],
    /// Three spot colours (rgb * intensity).
    pub spot_colors: [[f32; 4]; 3],
    /// Active tube count.
    pub tube_count: [u32; 4],
    /// Tube start/end/colour, three vec4s each.
    pub tubes: [[f32; 4]; MAX_TUBES * 3],
}

/// One material's uniform slot (48 bytes padded to [`MATERIAL_STRIDE`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct MaterialUniform {
    /// Linear rgb, w roughness.
    pub base_color: [f32; 4],
    /// x metalness, y texture mode, z ceiling flag, w emissive.
    pub params: [f32; 4],
    /// Floor roughness max, texture low, texture high, reserved.
    pub extra: [f32; 4],
}

/// Post uniform block shared by composite/final/FXAA.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PostUniforms {
    /// Width, height, 1/width, 1/height.
    pub resolution: [f32; 4],
    /// Near, far, exposure, aspect.
    pub camera: [f32; 4],
    /// Contrast, saturation, vignette, bloom strength.
    pub grade: [f32; 4],
    /// Time, reserved.
    pub params: [f32; 4],
}

/// Everything the scene uploads for one frame.
#[derive(Clone, Debug)]
pub struct SceneFrame {
    /// Camera matrices.
    pub view: Mat4,
    /// View -> clip.
    pub projection: Mat4,
    /// Eye.
    pub camera_position: [f32; 3],
    /// Clock.
    pub time: f32,
    /// Blink accumulator, in "seconds".
    pub blink_seconds: f32,
    /// Exposure (`settings.exposure`).
    pub exposure: f32,
    /// Floor roughness, max, texture low, high.
    pub floor: [f32; 4],
    /// Three ceiling spots.
    pub spots: [[f32; 4]; 9],
    /// Tube emitters.
    pub tubes: Vec<TubeLight>,
    /// Sculpture instance transforms.
    pub sculpture: SculptureInstances,
    /// Contrast.
    pub contrast: f32,
    /// Saturation.
    pub saturation: f32,
    /// Bloom strength.
    pub bloom: f32,
    /// Bloom radius.
    pub glow_radius: f32,
    /// Real frame delta (seconds).
    pub delta: f32,
    /// Whether the dust and airflow run.
    pub particles: bool,
    /// Air advection speed.
    pub air_speed: f32,
    /// Air turbulence.
    pub air_turbulence: f32,
    /// Dust brightness.
    pub particle_brightness: f32,
    /// Dust grain size.
    pub particle_size: f32,
}

impl SceneFrame {
    /// The view-projection matrix.
    pub fn view_proj(&self) -> Mat4 {
        mat4_mul(&self.projection, &self.view)
    }

    /// The uniform block for this frame.
    pub fn uniforms(&self, width: u32, height: u32) -> SceneUniforms {
        let mut uniforms = SceneUniforms {
            view_proj: self.view_proj(),
            view: self.view,
            projection: self.projection,
            camera_position: [
                self.camera_position[0],
                self.camera_position[1],
                self.camera_position[2],
                1.0,
            ],
            resolution: [
                width as f32,
                height as f32,
                1.0 / width.max(1) as f32,
                1.0 / height.max(1) as f32,
            ],
            time: [
                self.time,
                self.blink_seconds,
                self.exposure,
                width as f32 / height.max(1) as f32,
            ],
            floor: self.floor,
            lighting: [0.055, 0.0, 0.0, self.air_speed],
            spot_positions: [[0.0; 4]; 3],
            spot_directions: [[0.0; 4]; 3],
            spot_colors: [[0.0; 4]; 3],
            tube_count: [self.tubes.len().min(MAX_TUBES) as u32, 0, 0, 0],
            tubes: [[0.0; 4]; MAX_TUBES * 3],
        };
        for i in 0..3 {
            uniforms.spot_positions[i] = self.spots[i * 3];
            uniforms.spot_directions[i] = self.spots[i * 3 + 1];
            uniforms.spot_colors[i] = self.spots[i * 3 + 2];
        }
        for (i, light) in self.tubes.iter().take(MAX_TUBES).enumerate() {
            uniforms.tubes[i * 3] = [light.start[0], light.start[1], light.start[2], light.radius];
            uniforms.tubes[i * 3 + 1] = [light.end[0], light.end[1], light.end[2], 0.0];
            uniforms.tubes[i * 3 + 2] = [
                light.color[0] * light.intensity,
                light.color[1] * light.intensity,
                light.color[2] * light.intensity,
                0.0,
            ];
        }
        uniforms
    }
}

/// The material table: linear base colour, roughness, metalness, texture mode
/// and ceiling flag for every [`Material`].
pub fn material_table() -> [MaterialUniform; 12] {
    let mut out = [MaterialUniform::zeroed(); 12];
    for (slot, material) in Material::ALL.iter().enumerate() {
        let color = linear_color(material.base_hex());
        out[slot] = MaterialUniform {
            base_color: [color[0], color[1], color[2], material.roughness()],
            params: [
                material.metalness(),
                material.texture_mode(),
                if material.is_ceiling() { 1.0 } else { 0.0 },
                0.0,
            ],
            extra: [0.0; 4],
        };
    }
    out
}

// ---------------------------------------------------------------------------
// Small GPU helpers
// ---------------------------------------------------------------------------

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

impl GpuMesh {
    fn new(device: &wgpu::Device, label: &str, mesh: &Mesh) -> Option<Self> {
        if mesh.vertices.is_empty() || mesh.indices.is_empty() {
            return None;
        }
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{label}-vertices")),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("{label}-indices")),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        Some(Self {
            vertices,
            indices,
            index_count: mesh.indices.len() as u32,
        })
    }

    fn draw<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>, instances: u32) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..instances);
    }
}

struct MaterialDraw {
    material: Material,
    mesh: GpuMesh,
}

/// A texture and its view, kept alive together.
struct OwnedTexture {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl OwnedTexture {
    fn new(texture: wgpu::Texture) -> Self {
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            _texture: texture,
            view,
        }
    }
}

fn texture_entry(
    binding: u32,
    dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    texture_entry_with(binding, dimension, true)
}

fn texture_entry_with(
    binding: u32,
    dimension: wgpu::TextureViewDimension,
    filterable: bool,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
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
            min_binding_size: std::num::NonZeroU64::new(
                std::mem::size_of::<MaterialUniform>() as u64
            ),
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, filtering: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(if filtering {
            wgpu::SamplerBindingType::Filtering
        } else {
            wgpu::SamplerBindingType::NonFiltering
        }),
        count: None,
    }
}

/// Upload RGBA8 rows, padding each row to the 256-byte copy alignment.
fn upload_rgba8(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    data: &[u8],
    mip: u32,
) {
    let unpadded = width * 4;
    let padded =
        unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let mut packed = Vec::with_capacity((padded * height) as usize);
    for row in 0..height {
        let start = (row * unpadded) as usize;
        packed.extend_from_slice(&data[start..start + unpadded as usize]);
        packed.resize(packed.len() + (padded - unpadded) as usize, 0);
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
            depth_or_array_layers: 1,
        },
    );
}

/// Box-filter an RGBA8 image down by two.
fn downsample_rgba8(data: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let (w, h) = (width / 2, height / 2);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            for channel in 0..4 {
                let mut sum = 0u32;
                for dy in 0..2 {
                    for dx in 0..2 {
                        let index = (((y * 2 + dy) * width + x * 2 + dx) * 4 + channel) as usize;
                        sum += data[index] as u32;
                    }
                }
                let index = ((y * w + x) * 4 + channel) as usize;
                out[index] = (sum / 4) as u8;
            }
        }
    }
    (w, h, out)
}

fn create_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    size: u32,
    data: &[u8],
) -> wgpu::Texture {
    let mips = size.ilog2() + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut level = data.to_vec();
    let mut width = size;
    for mip in 0..mips {
        upload_rgba8(queue, &texture, width, width, &level, mip);
        if width > 1 {
            let (next_width, _, next) = downsample_rgba8(&level, width, width);
            level = next;
            width = next_width;
        }
    }
    texture
}

fn create_ltc_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    offset: usize,
) -> wgpu::Texture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let table_bytes = 64 * 64 * 4 * 4;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &LTC_DATA[offset..offset + table_bytes],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(64 * 16),
            rows_per_image: Some(64),
        },
        wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
    );
    texture
}

// ---------------------------------------------------------------------------
// Vertex layouts
// ---------------------------------------------------------------------------

const ROOM_ATTRS: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
const INSTANCE_OFFSET_ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![3 => Float32x3];
const INSTANCE_MATRIX_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
    3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4
];

fn room_vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<crate::point10::scenes::cube_mesh::Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ROOM_ATTRS,
    }
}

fn instance_offset_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 12,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_OFFSET_ATTRS,
    }
}

fn instance_matrix_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &INSTANCE_MATRIX_ATTRS,
    }
}

fn tube_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 80,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 64,
                shader_location: 7,
            },
        ],
    }
}

/// One tube instance in the vertex buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct TubeInstance {
    matrix: Mat4,
    radiance: [f32; 3],
    _pad: f32,
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

struct Targets {
    room_color: OwnedTexture,
    room_depth: OwnedTexture,
    neon_color: OwnedTexture,
    neon_depth: OwnedTexture,
    beauty: OwnedTexture,
    display: OwnedTexture,
}

impl Targets {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let half = (width / 2).max(1);
        let half_height = (height / 2).max(1);
        let color = |label: &str, w: u32, h: u32| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: HDR,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            OwnedTexture::new(texture)
        };
        let room_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tesseract-room-depth"),
            size: wgpu::Extent3d {
                width: half,
                height: half_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let neon_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tesseract-neon-depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let display = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tesseract-display"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            room_color: color("tesseract-room-color", half, half_height),
            room_depth: OwnedTexture::new(room_depth_texture),
            neon_color: color("tesseract-neon-color", width, height),
            neon_depth: OwnedTexture::new(neon_depth_texture),
            beauty: color("tesseract-beauty", width, height),
            display: OwnedTexture::new(display),
        }
    }
}

// ---------------------------------------------------------------------------
// The GPU state
// ---------------------------------------------------------------------------

/// The Tesseract renderer.
pub struct TesseractGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    size: (u32, u32),
    target_format: wgpu::TextureFormat,

    scene_uniforms: wgpu::Buffer,
    material_uniforms: wgpu::Buffer,
    post_uniforms: wgpu::Buffer,
    scene_bind_group: wgpu::BindGroup,

    room_static: Vec<MaterialDraw>,
    room_ceiling: Vec<MaterialDraw>,
    ceiling_instances: wgpu::Buffer,
    ceiling_instance_count: u32,

    tube_mesh: GpuMesh,
    collar_mesh: GpuMesh,
    joint_mesh: GpuMesh,
    socket_mesh: GpuMesh,
    ring_mesh: GpuMesh,
    tube_instances: wgpu::Buffer,
    collar_instances: wgpu::Buffer,
    joint_instances: wgpu::Buffer,
    socket_instances: wgpu::Buffer,
    ring_instances: wgpu::Buffer,

    room_static_pipeline: wgpu::RenderPipeline,
    room_instanced_pipeline: wgpu::RenderPipeline,
    tube_pipeline: wgpu::RenderPipeline,
    fitting_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    final_pipeline: wgpu::RenderPipeline,
    fxaa_pipeline: wgpu::RenderPipeline,

    post_layout: wgpu::BindGroupLayout,
    composite_layout: wgpu::BindGroupLayout,
    fxaa_layout: wgpu::BindGroupLayout,

    composite_bind_group: wgpu::BindGroup,
    final_bind_group: wgpu::BindGroup,
    fxaa_bind_group: wgpu::BindGroup,

    targets: Targets,
    dust: super::dust::DustGpu,
    particles_enabled: bool,
    bloom: crate::point10::postfx::UnrealBloomPass,
    /// Debug: skip the room pass (tests only).
    #[cfg(test)]
    pub skip_room: bool,
    /// Debug: skip the neon pass (tests only).
    #[cfg(test)]
    pub skip_neon: bool,
    /// Debug: drop the tube lights from the shading uniform (tests only).
    #[cfg(test)]
    pub skip_tube_lights: bool,
    /// Debug: drop the ceiling spot lights (tests only).
    #[cfg(test)]
    pub skip_spots: bool,
    /// Debug: show the neon pass directly, without the composite depth test
    /// (tests only).
    #[cfg(test)]
    pub debug_neon_only: bool,
}

impl TesseractGpu {
    /// Build every resource.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let room = super::room::build_room();

        // Uniform buffers.
        let scene_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tesseract-scene-uniforms"),
            size: std::mem::size_of::<SceneUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let material_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tesseract-material-uniforms"),
            size: MATERIAL_STRIDE * 12,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let post_uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tesseract-post-uniforms"),
            size: std::mem::size_of::<PostUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let table = material_table();
        for (i, material) in table.iter().enumerate() {
            queue.write_buffer(
                &material_uniforms,
                i as u64 * MATERIAL_STRIDE,
                bytemuck::bytes_of(material),
            );
        }

        // Procedural textures.
        let concrete = create_rgba_texture(
            device,
            queue,
            "tesseract-concrete",
            512,
            &concrete_texture(512),
        );
        let grain = create_rgba_texture(device, queue, "tesseract-grain", 256, &grain_texture(256));
        let ltc1 = create_ltc_texture(device, queue, "tesseract-ltc1", 0);
        let ltc2 = create_ltc_texture(device, queue, "tesseract-ltc2", 64 * 64 * 4 * 4);
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tesseract-linear-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tesseract-clamp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        // The shared scene/material bind group layout.
        let scene_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-scene-layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                dynamic_uniform_entry(1, wgpu::ShaderStages::FRAGMENT),
                texture_entry(2, wgpu::TextureViewDimension::D2),
                texture_entry(3, wgpu::TextureViewDimension::D2),
                texture_entry_with(4, wgpu::TextureViewDimension::D2, false),
                texture_entry_with(5, wgpu::TextureViewDimension::D2, false),
                sampler_entry(6, true),
                sampler_entry(7, true),
            ],
        });
        let concrete_view = concrete.create_view(&wgpu::TextureViewDescriptor::default());
        let grain_view = grain.create_view(&wgpu::TextureViewDescriptor::default());
        let ltc1_view = ltc1.create_view(&wgpu::TextureViewDescriptor::default());
        let ltc2_view = ltc2.create_view(&wgpu::TextureViewDescriptor::default());
        let scene_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-scene-bind-group"),
            layout: &scene_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: scene_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &material_uniforms,
                        offset: 0,
                        size: std::num::NonZeroU64::new(
                            std::mem::size_of::<MaterialUniform>() as u64
                        ),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&concrete_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&grain_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&ltc1_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&ltc2_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
            ],
        });
        let scene_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tesseract-scene-pipeline-layout"),
                bind_group_layouts: &[Some(&scene_layout)],
                immediate_size: 0,
            });

        // Scene shaders.
        let room_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-room-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    include_str!("color.wgsl"),
                    include_str!("common.wgsl"),
                    include_str!("room.wgsl")
                )
                .into(),
            ),
        });
        let tube_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-tube-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    include_str!("color.wgsl"),
                    include_str!("common.wgsl"),
                    include_str!("tube.wgsl")
                )
                .into(),
            ),
        });

        let depth_state = wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };
        let color_target = [Some(wgpu::ColorTargetState {
            format: HDR,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let room_static_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-room-static-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &room_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(room_vertex_layout())],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &room_shader,
                entry_point: Some("fs_room"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &color_target,
            }),
            multiview_mask: None,
            cache: None,
        });
        let room_instanced_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tesseract-room-instanced-pipeline"),
                layout: Some(&scene_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &room_shader,
                    entry_point: Some("vs_instanced"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(room_vertex_layout()), Some(instance_offset_layout())],
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth_state.clone()),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &room_shader,
                    entry_point: Some("fs_room"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &color_target,
                }),
                multiview_mask: None,
                cache: None,
            });
        let tube_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-tube-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &tube_shader,
                entry_point: Some("vs_tube"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(room_vertex_layout()), Some(tube_instance_layout())],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &tube_shader,
                entry_point: Some("fs_sculpture"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &color_target,
            }),
            multiview_mask: None,
            cache: None,
        });
        let fitting_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-fitting-pipeline"),
            layout: Some(&scene_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &tube_shader,
                entry_point: Some("vs_fitting"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(room_vertex_layout()), Some(instance_matrix_layout())],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_state.clone()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &tube_shader,
                entry_point: Some("fs_sculpture"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &color_target,
            }),
            multiview_mask: None,
            cache: None,
        });

        // Scene targets, then the dust and airflow (which share the scene
        // uniform buffer and both opaque depth targets).
        let targets = Targets::new(device, width, height);
        let dust = super::dust::DustGpu::new(
            device,
            queue,
            &scene_uniforms,
            &targets.room_depth.view,
            &targets.neon_depth.view,
            width,
            height,
        );
        let dust_view = dust.particle_view().clone();

        // Post bindings.
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-post-layout"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2),
                texture_entry(1, wgpu::TextureViewDimension::D2),
                sampler_entry(2, true),
                uniform_entry(3, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let composite_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-composite-layout"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2),
                depth_entry(1),
                texture_entry(2, wgpu::TextureViewDimension::D2),
                depth_entry(3),
                texture_entry(4, wgpu::TextureViewDimension::D2),
                sampler_entry(5, true),
                uniform_entry(6, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let fxaa_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tesseract-fxaa-layout"),
            entries: &[
                texture_entry(0, wgpu::TextureViewDimension::D2),
                sampler_entry(1, true),
                uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tesseract-post-pipeline-layout"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tesseract-composite-pipeline-layout"),
                bind_group_layouts: &[Some(&composite_layout)],
                immediate_size: 0,
            });
        let fxaa_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tesseract-fxaa-pipeline-layout"),
            bind_group_layouts: &[Some(&fxaa_layout)],
            immediate_size: 0,
        });

        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-composite-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}",
                    crate::point10::FULLSCREEN_TRIANGLE_WGSL,
                    include_str!("composite.wgsl")
                )
                .into(),
            ),
        });
        let final_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-final-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}\n{}",
                    crate::point10::FULLSCREEN_TRIANGLE_WGSL,
                    include_str!("color.wgsl"),
                    include_str!("final.wgsl")
                )
                .into(),
            ),
        });
        let fxaa_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tesseract-fxaa-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{}\n{}",
                    crate::point10::FULLSCREEN_TRIANGLE_WGSL,
                    include_str!("fxaa.wgsl")
                )
                .into(),
            ),
        });
        let post_pipeline = |label: &str,
                             shader: &wgpu::ShaderModule,
                             layout: &wgpu::PipelineLayout,
                             format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs_composite"),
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
        let composite_pipeline = post_pipeline(
            "tesseract-composite-pipeline",
            &composite_shader,
            &composite_pipeline_layout,
            HDR,
        );
        // The final and FXAA passes use their own fragment entry points.
        let final_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-final-pipeline"),
            layout: Some(&post_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &final_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &final_shader,
                entry_point: Some("fs_final"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let fxaa_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tesseract-fxaa-pipeline"),
            layout: Some(&fxaa_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &fxaa_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &fxaa_shader,
                entry_point: Some("fs_fxaa"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // Upload the room batches.
        let room_static = room
            .main
            .batches
            .iter()
            .filter_map(|(material, mesh)| {
                GpuMesh::new(device, "tesseract-room-static", mesh).map(|mesh| MaterialDraw {
                    material: *material,
                    mesh,
                })
            })
            .collect();
        let room_ceiling = room
            .ceiling
            .batches
            .iter()
            .filter_map(|(material, mesh)| {
                GpuMesh::new(device, "tesseract-ceiling", mesh).map(|mesh| MaterialDraw {
                    material: *material,
                    mesh,
                })
            })
            .collect();
        let ceiling_instances = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tesseract-ceiling-instances"),
            contents: bytemuck::cast_slice(&room.bay_offsets),
            usage: wgpu::BufferUsages::VERTEX,
        });

        // Sculpture geometry and instance buffers.
        let fittings = super::mesh::fitting_meshes();
        let tube_mesh = GpuMesh::new(device, "tesseract-tubes", &fittings.tube)
            .expect("tube geometry is non-empty");
        let collar_mesh = GpuMesh::new(device, "tesseract-collars", &fittings.collar)
            .expect("collar geometry is non-empty");
        let joint_mesh = GpuMesh::new(device, "tesseract-joints", &fittings.joint)
            .expect("joint geometry is non-empty");
        let socket_mesh = GpuMesh::new(device, "tesseract-sockets", &fittings.socket)
            .expect("socket geometry is non-empty");
        let ring_mesh = GpuMesh::new(device, "tesseract-rings", &fittings.ring)
            .expect("ring geometry is non-empty");
        let instance_buffer = |label: &str, count: usize, stride: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: count as u64 * stride,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let tube_instances = instance_buffer("tesseract-tube-instances", 32, 80);
        let collar_instances = instance_buffer("tesseract-collar-instances", 64, 64);
        let joint_instances = instance_buffer("tesseract-joint-instances", 16, 64);
        let socket_instances = instance_buffer("tesseract-socket-instances", 64, 64);
        let ring_instances = instance_buffer("tesseract-ring-instances", 128, 64);

        // Post uniforms/bind groups.
        let mut bloom = crate::point10::postfx::UnrealBloomPass::new(device, queue, width, height);
        bloom.set_strength(0.05);
        bloom.set_radius(0.5);
        bloom.set_threshold(1.0);
        bloom.set_input(&targets.beauty.view);
        let composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-composite-bind-group"),
            layout: &composite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&targets.room_color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&targets.room_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&targets.neon_color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&targets.neon_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&dust_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: post_uniforms.as_entire_binding(),
                },
            ],
        });
        let final_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-final-bind-group"),
            layout: &post_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&targets.beauty.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        bloom.composite_view().expect("bloom targets exist"),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: post_uniforms.as_entire_binding(),
                },
            ],
        });
        let fxaa_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-fxaa-bind-group"),
            layout: &fxaa_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&targets.display.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: post_uniforms.as_entire_binding(),
                },
            ],
        });

        let mut bloom = crate::point10::postfx::UnrealBloomPass::new(device, queue, width, height);
        bloom.set_strength(0.05);
        bloom.set_radius(0.5);
        bloom.set_threshold(1.0);
        bloom.set_input(&targets.beauty.view);

        Self {
            device: device.clone(),
            queue: queue.clone(),
            size: (width, height),
            target_format,
            scene_uniforms,
            material_uniforms,
            post_uniforms,
            scene_bind_group,
            room_static,
            room_ceiling,
            ceiling_instances,
            ceiling_instance_count: room.bay_offsets.len() as u32,
            tube_mesh,
            collar_mesh,
            joint_mesh,
            socket_mesh,
            ring_mesh,
            tube_instances,
            collar_instances,
            joint_instances,
            socket_instances,
            ring_instances,
            room_static_pipeline,
            room_instanced_pipeline,
            tube_pipeline,
            fitting_pipeline,
            composite_pipeline,
            final_pipeline,
            fxaa_pipeline,
            post_layout,
            composite_layout,
            fxaa_layout,
            composite_bind_group,
            final_bind_group,
            fxaa_bind_group,
            targets,
            dust,
            particles_enabled: true,
            bloom,
            #[cfg(test)]
            skip_room: false,
            #[cfg(test)]
            skip_neon: false,
            #[cfg(test)]
            skip_tube_lights: false,
            #[cfg(test)]
            skip_spots: false,
            #[cfg(test)]
            debug_neon_only: false,
        }
    }

    /// Width and height.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Upload one frame's uniforms and instance transforms.
    pub fn update(&mut self, frame: &SceneFrame) {
        let (width, height) = self.size;
        #[cfg(test)]
        let (drop_tubes, drop_spots) = (self.skip_tube_lights, self.skip_spots);
        #[cfg(not(test))]
        let (drop_tubes, drop_spots) = (false, false);
        let mut uniforms = frame.uniforms(width, height);
        if drop_tubes {
            uniforms.tube_count = [0; 4];
        }
        if drop_spots {
            uniforms.spot_colors.fill([0.0; 4]);
        }
        self.queue
            .write_buffer(&self.scene_uniforms, 0, bytemuck::bytes_of(&uniforms));
        let sculpture = &frame.sculpture;
        let mut tube_instances = Vec::with_capacity(sculpture.tubes.len());
        for (matrix, radiance) in sculpture.tubes.iter().zip(&sculpture.radiance) {
            tube_instances.push(TubeInstance {
                matrix: *matrix,
                radiance: *radiance,
                _pad: 0.0,
            });
        }
        if !tube_instances.is_empty() {
            self.queue.write_buffer(
                &self.tube_instances,
                0,
                bytemuck::cast_slice(&tube_instances),
            );
        }
        for (buffer, matrices) in [
            (&self.collar_instances, &sculpture.collars),
            (&self.joint_instances, &sculpture.joints),
            (&self.socket_instances, &sculpture.sockets),
            (&self.ring_instances, &sculpture.rings),
        ] {
            if !matrices.is_empty() {
                self.queue
                    .write_buffer(buffer, 0, bytemuck::cast_slice(matrices));
            }
        }
        // Floor material follows the roughness props.
        let floor_index = Material::Floor.index() as u64;
        let mut floor = material_table()[Material::Floor.index()];
        floor.extra = frame.floor;
        self.queue.write_buffer(
            &self.material_uniforms,
            floor_index * MATERIAL_STRIDE,
            bytemuck::bytes_of(&floor),
        );
        let post = PostUniforms {
            resolution: [
                width as f32,
                height as f32,
                1.0 / width as f32,
                1.0 / height as f32,
            ],
            camera: [NEAR, FAR, frame.exposure, width as f32 / height as f32],
            grade: [frame.contrast, frame.saturation, 0.9, frame.bloom],
            params: [
                frame.time,
                {
                    #[cfg(test)]
                    {
                        if self.debug_neon_only { 1.0 } else { 0.0 }
                    }
                    #[cfg(not(test))]
                    {
                        0.0
                    }
                },
                0.0,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.post_uniforms, 0, bytemuck::bytes_of(&post));
        self.bloom.set_strength(frame.bloom);
        self.bloom.set_radius(frame.glow_radius);
        self.particles_enabled = frame.particles;
        if frame.particles {
            self.dust.update(
                frame.time,
                frame.air_turbulence,
                frame.particle_brightness,
                frame.particle_size,
            );
        }
    }

    /// Recreate size-dependent targets and bind groups.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.size == (width, height) {
            return;
        }
        self.size = (width, height);
        self.targets = Targets::new(&self.device, width, height);
        self.dust.resize(
            &self.device,
            &self.scene_uniforms,
            &self.targets.room_depth.view,
            &self.targets.neon_depth.view,
            width,
            height,
        );
        self.bloom.resize(width, height);
        self.bloom.set_input(&self.targets.beauty.view);
        self.rebuild_post_bind_groups();
    }

    fn rebuild_post_bind_groups(&mut self) {
        let device = &self.device;
        // Bind groups are rebuilt against the stored layouts.
        let composite_layout = self.composite_layout.clone();
        let final_layout = self.post_layout.clone();
        let fxaa_layout = self.fxaa_layout.clone();
        let bloom_view = self
            .bloom
            .composite_view()
            .expect("bloom targets exist")
            .clone();
        let dust_view = self.dust.particle_view().clone();
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tesseract-post-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        self.composite_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-composite-bind-group"),
            layout: &composite_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.targets.room_color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.targets.room_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.targets.neon_color.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.targets.neon_depth.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&dust_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: self.post_uniforms.as_entire_binding(),
                },
            ],
        });
        self.final_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-final-bind-group"),
            layout: &final_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.targets.beauty.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&bloom_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.post_uniforms.as_entire_binding(),
                },
            ],
        });
        self.fxaa_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tesseract-fxaa-bind-group"),
            layout: &fxaa_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.targets.display.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.post_uniforms.as_entire_binding(),
                },
            ],
        });
    }

    /// The target format this renderer was built for.
    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Record the whole frame.
    pub fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        // Room pass (half resolution).
        #[cfg(test)]
        let skip_room = self.skip_room;
        #[cfg(not(test))]
        let skip_room = false;
        #[cfg(test)]
        let skip_neon = self.skip_neon;
        #[cfg(not(test))]
        let skip_neon = false;
        if !skip_room {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tesseract-room-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.room_color.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.room_depth.view,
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
            pass.set_pipeline(&self.room_static_pipeline);
            for draw in &self.room_static {
                pass.set_bind_group(
                    0,
                    &self.scene_bind_group,
                    &[(draw.material.index() as u64 * MATERIAL_STRIDE) as u32],
                );
                draw.mesh.draw(&mut pass, 1);
            }
            pass.set_pipeline(&self.room_instanced_pipeline);
            pass.set_vertex_buffer(1, self.ceiling_instances.slice(..));
            for draw in &self.room_ceiling {
                pass.set_bind_group(
                    0,
                    &self.scene_bind_group,
                    &[(draw.material.index() as u64 * MATERIAL_STRIDE) as u32],
                );
                pass.set_vertex_buffer(0, draw.mesh.vertices.slice(..));
                pass.set_index_buffer(draw.mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..draw.mesh.index_count, 0, 0..self.ceiling_instance_count);
            }
        }

        // Neon sculpture pass (full resolution).
        if !skip_neon {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tesseract-neon-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.neon_color.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.neon_depth.view,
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
            pass.set_pipeline(&self.tube_pipeline);
            pass.set_bind_group(
                0,
                &self.scene_bind_group,
                &[(Material::TubeGlass.index() as u64 * MATERIAL_STRIDE) as u32],
            );
            pass.set_vertex_buffer(1, self.tube_instances.slice(..));
            self.tube_mesh.draw(&mut pass, 32);
            pass.set_pipeline(&self.fitting_pipeline);
            for (material, mesh, instances) in [
                (
                    Material::Hardware,
                    &self.collar_mesh,
                    &self.collar_instances,
                ),
                (Material::Hardware, &self.joint_mesh, &self.joint_instances),
                (Material::Ceramic, &self.socket_mesh, &self.socket_instances),
                (Material::Nickel, &self.ring_mesh, &self.ring_instances),
            ] {
                pass.set_bind_group(
                    0,
                    &self.scene_bind_group,
                    &[(material.index() as u64 * MATERIAL_STRIDE) as u32],
                );
                pass.set_vertex_buffer(1, instances.slice(..));
                let count = match material {
                    Material::Hardware if std::ptr::eq(mesh, &self.collar_mesh) => 64,
                    Material::Hardware => 16,
                    Material::Ceramic => 64,
                    _ => 128,
                };
                mesh.draw(&mut pass, count);
            }
        }

        // Dust simulation and billboards.
        if self.particles_enabled {
            self.dust.encode_compute(encoder);
            self.dust.encode_render(encoder);
        }

        // Composite.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tesseract-composite-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.beauty.view,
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
            pass.set_pipeline(&self.composite_pipeline);
            pass.set_bind_group(0, &self.composite_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        // Bloom.
        self.bloom.encode(encoder);

        // Display grade.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tesseract-final-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.display.view,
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
            pass.set_pipeline(&self.final_pipeline);
            pass.set_bind_group(0, &self.final_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        // FXAA to the engine target.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tesseract-fxaa-pass"),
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
            pass.set_pipeline(&self.fxaa_pipeline);
            pass.set_bind_group(0, &self.fxaa_bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_blocks_match_the_wgsl_layout() {
        assert_eq!(std::mem::size_of::<SceneUniforms>(), 1968);
        assert_eq!(std::mem::size_of::<MaterialUniform>(), 48);
        assert_eq!(std::mem::size_of::<PostUniforms>(), 64);
        assert_eq!(std::mem::size_of::<TubeInstance>(), 80);
        assert!(MATERIAL_STRIDE as usize >= std::mem::size_of::<MaterialUniform>());
    }

    #[test]
    fn material_table_covers_every_material() {
        let table = material_table();
        assert_eq!(table.len(), Material::ALL.len());
        for (slot, material) in Material::ALL.iter().enumerate() {
            assert_eq!(table[slot].params[1], material.texture_mode());
            assert_eq!(
                table[slot].params[2],
                if material.is_ceiling() { 1.0 } else { 0.0 }
            );
        }
        // The floor is the only room surface with a dynamic roughness range.
        assert_eq!(Material::Floor.texture_mode(), 1.0);
        assert_eq!(Material::Column.texture_mode(), 2.0);
    }

    #[test]
    fn ltc_data_holds_two_complete_tables() {
        assert_eq!(LTC_DATA.len(), 2 * 64 * 64 * 4 * 4);
    }
}
