//! Glyph Rain — a Point10-style 3D effect whose splats come from the
//! inherited Group canvas.
//!
//! Port of the PlayCanvas engine example
//! `gaussian-splatting-fx/glyph-rain` (MIT, Copyright (c) 2011-2026
//! PlayCanvas Ltd.), specifically the WGSL hooks in
//! `scripts/esm/gsplat/shader-effect-glyph-rain.mjs`. See
//! `THIRD_PARTY_NOTICES.md`.
//!
//! The demo renders a captured apartment scan. This port does not bundle that
//! scan: the splat centres, sizes and colours are sampled from the Group canvas
//! the module inherits, one splat per grid cell, in the vertex stage. The
//! image is therefore re-scanned every frame on the GPU (no CPU readback), and
//! the glyph-rain animation itself is pure shader maths.
//!
//! The demo's katakana set comes from system fonts. This port rasterises a
//! deterministic 64-glyph Latin/digit/symbol set from the bundled OFL IBM Plex
//! Mono face, so the same atlas ships on every platform without a system-font
//! dependency.

#![forbid(unsafe_code)]

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::{
    Point10Scene, SceneContext, SceneMeta, SceneProp, read_scene_props, scene_props_with_levers,
};

/// Registry name.
pub const NAME: &str = "Point10 Glyph Rain";

/// The 64 glyphs packed into the 8×8 atlas, in atlas order.
pub const GLYPHS: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ.:-=*+<>/\\|_[]{}()#%&@!?;,'\"";

/// Atlas columns and rows (the demo's 8×8 glyph grid).
pub const ATLAS_COLS: u32 = 8;
/// One atlas cell's edge in pixels.
pub const ATLAS_CELL: u32 = 64;

/// The bundled OFL font the atlas is rasterised from (already credited in
/// `THIRD_PARTY_NOTICES.md` for the shell).
const GLYPH_FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../modv-ui/assets/fonts/IBMPlexMono-Regular.ttf"
));

/// Target cell size in output pixels when choosing the splat grid.
const TARGET_CELL_PX: f32 = 12.0;
/// Upper bound on splat instances so a 4K output stays cheap.
const MAX_INSTANCES: u32 = 24_576;
/// Minimum grid dimensions.
const MIN_COLS: u32 = 24;
const MIN_ROWS: u32 = 16;
const MAX_COLS: u32 = 192;
const MAX_ROWS: u32 = 128;

/// Perspective camera distance.
const CAMERA_Z: f32 = 4.0;
/// Camera field of view in degrees.
const CAMERA_FOV_DEGREES: f32 = 50.0;

const GLYPH_RAIN_PROPS: &[SceneProp] = &[
    SceneProp::texture("input", "Input"),
    SceneProp::float("glyphFraction", "Glyph Fraction", 0.25, 0.0, 1.0, 0.01),
    SceneProp::float("glyphSize", "Glyph Size", 0.04, 0.01, 0.2, 0.001),
    SceneProp::boolean("snapToGrid", "Snap To Grid", true),
    SceneProp::float("swapRate", "Glyph Swaps", 1.5, 0.0, 6.0, 0.01),
    SceneProp::float("glyphBrightness", "Glyph Brightness", 1.5, 0.0, 5.0, 0.01),
    SceneProp::float("restingGlow", "Resting Glow", 0.15, 0.0, 1.0, 0.01),
    SceneProp::float("sceneShading", "Scene Shading", 0.6, 0.0, 1.0, 0.01),
    SceneProp::float("glyphOpacity", "Glyph Opacity", 1.0, 0.0, 1.0, 0.01),
    SceneProp::float("glyphHue", "Glyph Hue", 0.08, 0.0, 1.0, 0.001),
    SceneProp::float("rainSpeed", "Rain Speed", 15.0, 0.0, 40.0, 0.01),
    SceneProp::float("trailLength", "Trail Length", 14.0, 0.0, 40.0, 0.01),
    SceneProp::float("dropSpacing", "Drop Spacing", 50.0, 5.0, 100.0, 0.01),
    SceneProp::float("headIntensity", "Head Intensity", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("fallDistance", "Fall Distance", 0.0, 0.0, 2.0, 0.001),
    SceneProp::float("fallSpeed", "Fall Speed", 0.3, -2.0, 2.0, 0.01),
    SceneProp::float("otherDensity", "Other Density", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("otherSize", "Other Size", 1.0, 0.1, 3.0, 0.01),
    SceneProp::float("otherOpacity", "Other Opacity", 0.6, 0.0, 1.0, 0.01),
    SceneProp::float("otherBrightness", "Other Brightness", 0.25, 0.0, 3.0, 0.01),
    SceneProp::float("otherTint", "Other Tint", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("otherRain", "Other Rain", 0.5, 0.0, 3.0, 0.01),
    SceneProp::float("depth", "Depth", 0.6, 0.0, 2.0, 0.01),
    SceneProp::float("turbulence", "Turbulence", 0.0, 0.0, 1.0, 0.01),
    SceneProp::float("turbulenceScale", "Turbulence Scale", 0.5, 0.05, 2.0, 0.01),
    SceneProp::float("turbulenceSpeed", "Turbulence Speed", 0.5, 0.0, 4.0, 0.01),
    SceneProp::float("turbulenceOthers", "Turbulence Others", 0.0, 0.0, 1.0, 0.01),
    SceneProp::boolean("mirror", "Mirror Glyphs", true),
];

/// Choose the splat grid for an output size.
///
/// The grid targets [`TARGET_CELL_PX`] cells, keeps the output aspect and never
/// exceeds [`MAX_INSTANCES`] splats.
pub fn grid_for_size(width: u32, height: u32) -> (u32, u32) {
    let width = width.max(1) as f32;
    let height = height.max(1) as f32;
    let aspect = width / height;

    let mut cols = (width / TARGET_CELL_PX)
        .round()
        .clamp(MIN_COLS as f32, MAX_COLS as f32);
    let mut rows = (cols / aspect)
        .round()
        .clamp(MIN_ROWS as f32, MAX_ROWS as f32);

    // If the row bound pulled the grid away from the output aspect, rebuild
    // the columns from the rows so the splat cloud still matches the image.
    if (cols / rows - aspect).abs() > 0.05 {
        cols = (rows * aspect)
            .round()
            .clamp(MIN_COLS as f32, MAX_COLS as f32);
    }

    while cols * rows > MAX_INSTANCES as f32 {
        if cols >= rows {
            cols -= 1.0;
        } else {
            rows -= 1.0;
        }
    }

    (cols.max(1.0) as u32, rows.max(1.0) as u32)
}

/// Animated phases accumulated on the CPU (the demo's `uPhases`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phases {
    /// Rain rows (`uPhases.x`).
    pub rain: f32,
    /// Fall cycles (`uPhases.y`).
    pub fall: f32,
    /// Glyph swaps (`uPhases.z`).
    pub swaps: f32,
    /// Turbulence phase (`uTurb.z`).
    pub turbulence: f32,
}

impl Phases {
    /// Advance every phase by `dt`. Rain/swaps/turbulence wrap at 65536 (over
    /// an hour at the default speeds) so a long-running VJ set keeps float
    /// precision without a visible reset every minute; the fall phase is
    /// already used through `fract`, so it wraps at 1.
    pub fn advance(
        &mut self,
        dt: f32,
        rain_speed: f32,
        fall_speed: f32,
        swap_rate: f32,
        turbulence_speed: f32,
    ) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let speed = |value: f32| if value.is_finite() { value } else { 0.0 };
        self.rain = wrap(self.rain + speed(rain_speed) * dt, 65_536.0);
        self.fall = wrap(self.fall + speed(fall_speed) * dt, 1.0);
        self.swaps = wrap(self.swaps + speed(swap_rate) * dt, 65_536.0);
        self.turbulence = wrap(self.turbulence + speed(turbulence_speed) * dt, 65_536.0);
    }
}

fn wrap(value: f32, period: f32) -> f32 {
    if value.is_finite() {
        value.rem_euclid(period)
    } else {
        0.0
    }
}

/// Build the 8×8 glyph atlas (RGBA8, coverage in R).
pub fn build_atlas() -> (u32, u32, Vec<u8>) {
    let size = ATLAS_COLS * ATLAS_CELL;
    let mut pixels = vec![0u8; (size * size * 4) as usize];
    if !rasterise_font_atlas(&mut pixels, size) {
        procedural_atlas(&mut pixels, size);
    }
    fill_empty_cells(&mut pixels, size);
    (size, size, pixels)
}

fn rasterise_font_atlas(pixels: &mut [u8], size: u32) -> bool {
    use cosmic_text::fontdb::Database;
    use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache};

    let mut database = Database::new();
    database.load_font_data(GLYPH_FONT.to_vec());
    let mut font_system = FontSystem::new_with_locale_and_db("en-US".to_string(), database);
    let mut swash = SwashCache::new();

    let mut any = false;
    for (index, ch) in GLYPHS
        .chars()
        .take((ATLAS_COLS * ATLAS_COLS) as usize)
        .enumerate()
    {
        let cell_x = (index as u32 % ATLAS_COLS) * ATLAS_CELL;
        let cell_y = (index as u32 / ATLAS_COLS) * ATLAS_CELL;
        let mut buffer = Buffer::new(&mut font_system, Metrics::new(56.0, 56.0));
        buffer.set_size(Some(ATLAS_CELL as f32), Some(ATLAS_CELL as f32));
        let mut utf8 = [0u8; 4];
        let text = ch.encode_utf8(&mut utf8);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::Name("IBM Plex Mono")),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut font_system, false);

        'runs: for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                let physical = glyph.physical((0.0, 0.0), 1.0);
                let Some(image) = swash
                    .get_image(&mut font_system, physical.cache_key)
                    .as_ref()
                else {
                    continue;
                };
                let width = image.placement.width as i32;
                let height = image.placement.height as i32;
                if width <= 0 || height <= 0 {
                    continue;
                }
                let x0 = cell_x as i32 + (ATLAS_CELL as i32 - width) / 2;
                let y0 = cell_y as i32 + (ATLAS_CELL as i32 - height) / 2;
                blit_atlas_glyph(pixels, size, x0, y0, width, height, image);
                any = true;
                break 'runs;
            }
        }
    }
    any
}

#[allow(clippy::too_many_arguments)]
fn blit_atlas_glyph(
    pixels: &mut [u8],
    atlas_size: u32,
    x0: i32,
    y0: i32,
    width: i32,
    height: i32,
    image: &cosmic_text::SwashImage,
) {
    let channels = match image.content {
        cosmic_text::SwashContent::Mask => 1,
        cosmic_text::SwashContent::Color => 4,
        cosmic_text::SwashContent::SubpixelMask => 3,
    };
    for row in 0..height {
        let y = y0 + row;
        if y < 0 || y >= atlas_size as i32 {
            continue;
        }
        for column in 0..width {
            let x = x0 + column;
            if x < 0 || x >= atlas_size as i32 {
                continue;
            }
            let source = ((row * width + column) * channels) as usize;
            if source >= image.data.len() {
                continue;
            }
            let coverage = match image.content {
                cosmic_text::SwashContent::Mask => image.data[source],
                cosmic_text::SwashContent::Color => image.data[source + 3],
                cosmic_text::SwashContent::SubpixelMask => {
                    let r = u16::from(image.data[source]);
                    let g = u16::from(image.data[source + 1]);
                    let b = u16::from(image.data[source + 2]);
                    ((r + g + b) / 3) as u8
                }
            };
            let target = ((y as u32 * atlas_size + x as u32) * 4) as usize;
            pixels[target] = pixels[target].max(coverage);
            pixels[target + 1] = pixels[target + 1].max(coverage);
            pixels[target + 2] = pixels[target + 2].max(coverage);
            pixels[target + 3] = 255;
        }
    }
}

/// Last-resort atlas when the bundled font cannot be rasterised: 64 distinct
/// 3×5 block patterns. It is not pretty, but the effect keeps running.
fn procedural_atlas(pixels: &mut [u8], size: u32) {
    for cell in 0..(ATLAS_COLS * ATLAS_COLS) {
        let cell_x = (cell % ATLAS_COLS) * ATLAS_CELL;
        let cell_y = (cell / ATLAS_COLS) * ATLAS_CELL;
        let bits = cell;
        for gy in 0..5 {
            for gx in 0..3 {
                let bit = (bits >> (gy * 3 + gx)) & 1;
                if bit == 0 {
                    continue;
                }
                let x0 = cell_x + 12 + gx * 14;
                let y0 = cell_y + 12 + gy * 10;
                for y in y0..(y0 + 7).min(size) {
                    for x in x0..(x0 + 9).min(size) {
                        let index = ((y * size + x) * 4) as usize;
                        pixels[index] = 255;
                        pixels[index + 1] = 255;
                        pixels[index + 2] = 255;
                        pixels[index + 3] = 255;
                    }
                }
            }
        }
    }
}

fn cell_has_coverage(pixels: &[u8], size: u32, cell: u32) -> bool {
    let cx = (cell % ATLAS_COLS) * ATLAS_CELL;
    let cy = (cell / ATLAS_COLS) * ATLAS_CELL;
    for y in cy..(cy + ATLAS_CELL).min(size) {
        for x in cx..(cx + ATLAS_CELL).min(size) {
            if pixels[((y * size + x) * 4) as usize] > 0 {
                return true;
            }
        }
    }
    false
}

fn fill_empty_cells(pixels: &mut [u8], size: u32) {
    for cell in 0..(ATLAS_COLS * ATLAS_COLS) {
        if !cell_has_coverage(pixels, size, cell) {
            // A single centred block guarantees every atlas index is visible.
            let cx = (cell % ATLAS_COLS) * ATLAS_CELL;
            let cy = (cell / ATLAS_COLS) * ATLAS_CELL;
            for y in (cy + 20)..(cy + 44).min(size) {
                for x in (cx + 20)..(cx + 44).min(size) {
                    let index = ((y * size + x) * 4) as usize;
                    pixels[index] = 255;
                    pixels[index + 1] = 255;
                    pixels[index + 2] = 255;
                    pixels[index + 3] = 255;
                }
            }
        }
    }
}

/// Hue (0..1) to RGB with full saturation/value.
fn hue_to_rgb(hue: f32) -> [f32; 3] {
    let h = hue.rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    match h as u32 {
        0 => [1.0, x, 0.0],
        1 => [x, 1.0, 0.0],
        2 => [0.0, 1.0, x],
        3 => [0.0, x, 1.0],
        4 => [x, 0.0, 1.0],
        _ => [1.0, 0.0, x],
    }
}

/// The uniform block, matching [`GLYPH_RAIN_WGSL`] exactly (13 × vec4).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct GlyphRainUniforms {
    resolution: [f32; 4],  // width, height, aspect, has_input
    glyph: [f32; 4],       // fraction, size, snap, unused
    glyph_look: [f32; 4],  // brightness, resting glow, scene shading, opacity
    rain: [f32; 4],        // unused, trail, spacing, head intensity
    fall: [f32; 4],        // distance, phase, columns, rows
    others: [f32; 4],      // density, size, opacity, brightness
    others_look: [f32; 4], // tint, rain response, depth, seed
    turb: [f32; 4],        // amount, scale, phase, other amount
    glyph_color: [f32; 4],
    head_color: [f32; 4],
    phases: [f32; 4], // rain, fall, swaps, audio bass
    world: [f32; 4],  // height, width, camera z, fov scale
    counts: [f32; 4], // instances, glyph count, atlas cols, mirror
}

impl GlyphRainUniforms {
    fn for_scene(
        width: u32,
        height: u32,
        grid: (u32, u32),
        props: &GlyphRainProps,
        phases: Phases,
        audio_bass: f32,
        has_input: bool,
    ) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let aspect = width as f32 / height as f32;
        let half_fov = CAMERA_FOV_DEGREES.to_radians() * 0.5;
        let fov_scale = 1.0 / half_fov.tan();
        // The image plane sits at z = 0, so it must match the camera's visible
        // height there (the old fixed 3.0 left an 80% border).
        let world_height = 2.0 * CAMERA_Z * half_fov.tan();
        let world_width = world_height * aspect;
        let glyph_color = hue_to_rgb(props.glyph_hue);
        let (cols, rows) = grid;
        Self {
            resolution: [
                width as f32,
                height as f32,
                aspect,
                if has_input { 1.0 } else { 0.0 },
            ],
            glyph: [
                props.glyph_fraction,
                props.glyph_size,
                if props.snap_to_grid { 1.0 } else { 0.0 },
                0.0,
            ],
            glyph_look: [
                props.glyph_brightness,
                props.resting_glow,
                props.scene_shading,
                props.glyph_opacity,
            ],
            rain: [
                0.0,
                props.trail_length,
                props.drop_spacing,
                props.head_intensity,
            ],
            fall: [props.fall_distance, phases.fall, cols as f32, rows as f32],
            others: [
                props.other_density,
                props.other_size,
                props.other_opacity,
                props.other_brightness,
            ],
            others_look: [props.other_tint, props.other_rain, props.depth, 1.0],
            turb: [
                props.turbulence,
                props.turbulence_scale,
                phases.turbulence,
                props.turbulence_others,
            ],
            glyph_color: [glyph_color[0], glyph_color[1], glyph_color[2], 1.0],
            // PlayCanvas' warm drop head, slightly tinted by the glyph hue.
            head_color: [
                1.0,
                0.85 + glyph_color[1] * 0.15,
                0.7 + glyph_color[2] * 0.3,
                1.0,
            ],
            phases: [phases.rain, phases.fall, phases.swaps, audio_bass],
            world: [world_height, world_width, CAMERA_Z, fov_scale],
            counts: [
                (cols * rows) as f32,
                (ATLAS_COLS * ATLAS_COLS) as f32,
                ATLAS_COLS as f32,
                if props.mirror { 1.0 } else { 0.0 },
            ],
        }
    }
}

/// GPU resources; rebuilt by `init` after a resize or dispose.
struct GlyphRainGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    input_sampler: wgpu::Sampler,
    atlas_view: wgpu::TextureView,
    atlas_sampler: wgpu::Sampler,
    dummy_input: wgpu::TextureView,
    uniforms: GlyphRainUniforms,
    grid: (u32, u32),
}

impl GlyphRainGpu {
    fn new(ctx: &SceneContext, size: (u32, u32), props: &GlyphRainProps, phases: Phases) -> Self {
        let device = ctx.device.clone();
        let queue = ctx.queue.clone();
        let grid = grid_for_size(size.0, size.1);
        let uniforms =
            GlyphRainUniforms::for_scene(size.0, size.1, grid, props, phases, 0.0, false);

        let (atlas_width, atlas_height, atlas_pixels) = build_atlas();
        let atlas_texture =
            create_rgba_texture(&device, "glyph-rain-atlas", atlas_width, atlas_height);
        upload_rgba(
            &queue,
            &atlas_texture,
            atlas_width,
            atlas_height,
            &atlas_pixels,
        );
        let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyph-rain-atlas-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let dummy = create_rgba_texture(&device, "glyph-rain-dummy-input", 1, 1);
        upload_rgba(&queue, &dummy, 1, 1, &[255, 255, 255, 255]);
        let dummy_input = dummy.create_view(&wgpu::TextureViewDescriptor::default());

        let input_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyph-rain-input-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glyph-rain-bind-group-layout"),
            entries: &[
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glyph-rain-uniforms"),
            size: std::mem::size_of::<GlyphRainUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glyph-rain-shader"),
            source: wgpu::ShaderSource::Wgsl(GLYPH_RAIN_WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("glyph-rain-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glyph-rain-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ctx.target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Self {
            device,
            queue,
            pipeline,
            bind_group_layout,
            uniform_buffer,
            input_sampler,
            atlas_view,
            atlas_sampler,
            dummy_input,
            uniforms,
            grid,
        }
    }

    fn bind_group(&self, input: Option<&wgpu::TextureView>) -> wgpu::BindGroup {
        let input_view = input.unwrap_or(&self.dummy_input);
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glyph-rain-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(input_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.input_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.atlas_sampler),
                },
            ],
        })
    }

    fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        input: Option<&wgpu::TextureView>,
    ) {
        self.uniforms.resolution[3] = if input.is_some() { 1.0 } else { 0.0 };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&self.uniforms));
        let bind_group = self.bind_group(input);
        let instances = (self.grid.0 * self.grid.1).min(MAX_INSTANCES);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("glyph-rain"),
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..6, 0..instances);
    }
}

fn create_rgba_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn upload_rgba(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    pixels: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// The scene's WGSL. Parsed by naga in the unit tests and compiled on `init`.
pub const GLYPH_RAIN_WGSL: &str = r#"
struct GlyphRainUniforms {
  resolution: vec4<f32>,   // width, height, aspect, has_input
  glyph: vec4<f32>,        // fraction, size, snap, unused
  glyph_look: vec4<f32>,   // brightness, resting glow, scene shading, opacity
  rain: vec4<f32>,         // unused, trail, spacing, head intensity
  fall: vec4<f32>,         // distance, phase, columns, rows
  others: vec4<f32>,       // density, size, opacity, brightness
  others_look: vec4<f32>,  // tint, rain response, depth, seed
  turb: vec4<f32>,         // amount, scale, phase, other amount
  glyph_color: vec4<f32>,
  head_color: vec4<f32>,
  phases: vec4<f32>,       // rain, fall, swaps, audio bass
  world: vec4<f32>,        // height, width, camera z, fov scale
  counts: vec4<f32>,       // instances, glyph count, atlas cols, mirror
};

@group(0) @binding(0) var<uniform> u: GlyphRainUniforms;
@group(0) @binding(1) var input_texture: texture_2d<f32>;
@group(0) @binding(2) var input_sampler: sampler;
@group(0) @binding(3) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(4) var glyph_sampler: sampler;

struct VsOut {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) color: vec4<f32>,
  @location(2) @interpolate(flat) glyph_info: u32,
  @location(3) local: vec2<f32>,
};

fn rain_hash(p: vec3<u32>) -> vec3<u32> {
  var v = p * 1664525u + 1013904223u;
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  v ^= v >> vec3<u32>(16u);
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  return v;
}

fn rain_random(v: vec3<u32>) -> vec3<f32> {
  return vec3<f32>(rain_hash(v) >> vec3<u32>(8u)) / 16777216.0;
}

// x: trail brightness 0..1, y: 1 on the leading glyph of a drop.
fn rain_at(p: vec3<f32>) -> vec2<f32> {
  let size = max(u.glyph.y, 0.0001);
  let h = rain_random(bitcast<vec3<u32>>(vec3<i32>(vec2<i32>(floor(p.xz / size)), 17)));
  let spacing = u.rain.z * mix(0.7, 1.3, h.y);
  let trail = u.rain.y * mix(0.6, 1.4, h.z);
  let row = floor(p.y / size);
  let x = row + u.phases.x * mix(0.6, 1.4, h.x) + h.x * spacing;
  let d = x - spacing * floor(x / spacing);
  return vec2<f32>(
    select(0.0, pow(1.0 - d / max(trail, 0.0001), 2.0), d < trail),
    select(0.0, 1.0, d < 1.0),
  );
}

fn rain_turbulence(p: vec3<f32>) -> vec3<f32> {
  var q = p * u.turb.y;
  var o = vec3<f32>(0.0);
  var a = 1.0;
  for (var i = 0; i < 3; i++) {
    o += a * sin(q.yzx * 1.3 + o.zxy + u.turb.z * vec3<f32>(1.0, 1.3, 0.7) + f32(i) * 1.7);
    q *= 2.1;
    a *= 0.5;
  }
  return o / 1.75;
}

fn sample_input(uv: vec2<f32>) -> vec4<f32> {
  if (u.resolution.w > 0.5) {
    return textureSampleLevel(input_texture, input_sampler, uv, 0.0);
  }
  // Gallery/preview fallback when no Group canvas is bound.
  let hue = vec3<f32>(0.5) + 0.5 * cos(6.2831853 * (uv.x + vec3<f32>(0.0, 0.33, 0.67)));
  let bands = 0.55 + 0.45 * sin(uv.y * 36.0 + uv.x * 6.0);
  return vec4<f32>(hue * bands, 1.0);
}

@vertex
fn vs_main(
  @builtin(vertex_index) vertex_index: u32,
  @builtin(instance_index) instance_index: u32,
) -> VsOut {
  var quad = array<vec2<f32>, 6>(
    vec2<f32>(-0.5, 0.5),
    vec2<f32>(-0.5, -0.5),
    vec2<f32>(0.5, -0.5),
    vec2<f32>(-0.5, 0.5),
    vec2<f32>(0.5, -0.5),
    vec2<f32>(0.5, 0.5),
  );
  var quad_uv = array<vec2<f32>, 6>(
    vec2<f32>(0.0, 0.0),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(0.0, 0.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(1.0, 0.0),
  );

  var out: VsOut;
  let corner = quad[vertex_index];
  out.uv = quad_uv[vertex_index];
  out.local = corner * 2.0;

  let cols = max(1u, u32(u.fall.z));
  let rows = max(1u, u32(u.fall.w));
  let cx = instance_index % cols;
  let cy = instance_index / cols;
  let image_uv = (vec2<f32>(f32(cx), f32(cy)) + 0.5) / vec2<f32>(f32(cols), f32(rows));
  let src = sample_input(image_uv);
  let lum = dot(src.rgb, vec3<f32>(0.299, 0.587, 0.114));
  let has_pixel = src.a > 0.02 || u.resolution.w < 0.5;

  let aspect = max(u.resolution.z, 0.0001);
  let world_height = u.world.x;
  let world_width = world_height * aspect;
  let z = select(0.0, (lum - 0.5) * u.others_look.z, has_pixel);
  let p = vec3<f32>(
    (image_uv.x - 0.5) * world_width,
    (0.5 - image_uv.y) * world_height,
    z,
  );

  let r = rain_random(vec3<u32>(cx, cy, u32(u.others_look.w)));
  var kind = 0u;
  var center = p;
  var color = vec3<f32>(0.0);
  var alpha = 0.0;
  var size = 0.0;
  var glyph_info = 0u;

  if (r.x < u.glyph.x) {
    kind = 1u;
    let glyph_size = max(u.glyph.y, 0.001);
    var home = p;
    if (u.glyph.z > 0.5) {
      home = vec3<f32>((floor(p.xy / glyph_size) + 0.5) * glyph_size, p.z);
    }
    center = home;
    var fade = 1.0;
    if (u.fall.x > 0.0) {
      let phase = fract(u.fall.y + r.y);
      center.y += u.fall.x * (0.5 - phase);
      let edge = smoothstep(0.0, 0.2, phase) * smoothstep(1.0, 0.8, phase);
      fade = mix(1.0, edge, min(u.fall.x * 10.0, 1.0));
    }
    let rain_home = center;
    if (u.turb.x > 0.0) {
      center += u.turb.x * rain_turbulence(rain_home);
    }
    let rain = rain_at(vec3<f32>(rain_home.x, rain_home.y, 0.0));
    let shade = mix(1.0, clamp(lum * 2.0, 0.0, 1.0), u.glyph_look.z);
    let rgb = u.glyph_color.rgb * (u.glyph_look.y + rain.x) * shade;
    let h = rain_random(vec3<u32>(cx, cy, 7u));
    let swaps = floor(u.phases.z * mix(0.3, 1.7, h.x) + h.y * 8.0);
    let glyph = rain_hash(vec3<u32>(u32(h.z * 16777215.0) + 1u, u32(swaps), 7u)).x
      % u32(max(u.counts.y, 1.0));
    glyph_info = glyph | 64u | (u32(clamp(u.glyph_look.w * fade, 0.0, 1.0) * 255.0 + 0.5) << 8u);
    color = mix(rgb, u.head_color.rgb, rain.y * u.rain.w) * u.glyph_look.x;
    color *= 1.0 + u.phases.w * 0.8;
    alpha = clamp(u.glyph_look.w * fade, 0.0, 1.0);
    size = glyph_size * 1.41421356;
  } else if (r.y < u.others.x && has_pixel) {
    kind = 2u;
    let rain = rain_at(vec3<f32>(p.x, p.y, 0.0));
    let mono = u.glyph_color.rgb * lum * 2.0;
    color = mix(src.rgb, mono, u.others_look.x) * u.others.w
      * (1.0 + rain.x * u.others_look.y * 4.0);
    alpha = src.a * u.others.z;
    size = (world_height / f32(rows)) * u.others.y * 2.2;
  } else {
    out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    out.color = vec4<f32>(0.0);
    out.glyph_info = 0u;
    return out;
  }

  let depth = u.world.z - center.z;
  if (depth <= 0.05) {
    out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    out.color = vec4<f32>(0.0);
    out.glyph_info = 0u;
    return out;
  }
  let ndc = vec2<f32>(center.x * u.world.w / aspect, center.y * u.world.w) / depth;
  let ndc_size = vec2<f32>(size * u.world.w / aspect, size * u.world.w) / depth;
  out.position = vec4<f32>(ndc + corner * ndc_size, 0.0, 1.0);
  out.color = vec4<f32>(color, alpha);
  out.glyph_info = glyph_info;
  return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  if ((in.glyph_info & 64u) != 0u) {
    let g = in.local * 1.41421356;
    let index = f32(in.glyph_info & 63u);
    var cell = clamp(g * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    if (u.counts.w > 0.5) {
      cell.x = 1.0 - cell.x;
    }
    let uv = (vec2<f32>(index % 8.0, floor(index / 8.0))
      + vec2<f32>(cell.x, 1.0 - cell.y)) / 8.0;
    let mask = textureSampleLevel(glyph_atlas, glyph_sampler, uv, 0.0).r;
    let inside = step(max(abs(g.x), abs(g.y)), 1.0);
    let alpha = mask * inside * in.color.a;
    if (alpha < 0.004) {
      discard;
    }
    return vec4<f32>(in.color.rgb * alpha, alpha);
  }

  let r2 = dot(in.local, in.local);
  let gauss = exp(-r2 * 3.0) * (1.0 - smoothstep(0.85, 1.0, sqrt(r2)));
  let alpha = in.color.a * gauss;
  if (alpha < 0.004) {
    discard;
  }
  return vec4<f32>(in.color.rgb * alpha, alpha);
}
"#;

/// Glyph Rain scene.
pub struct GlyphRain {
    size: (u32, u32),
    props: GlyphRainProps,
    phases: Phases,
    audio_bass: f32,
    gpu: Option<GlyphRainGpu>,
}

/// Resolved prop values.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GlyphRainProps {
    glyph_fraction: f32,
    glyph_size: f32,
    snap_to_grid: bool,
    swap_rate: f32,
    glyph_brightness: f32,
    resting_glow: f32,
    scene_shading: f32,
    glyph_opacity: f32,
    glyph_hue: f32,
    rain_speed: f32,
    trail_length: f32,
    drop_spacing: f32,
    head_intensity: f32,
    fall_distance: f32,
    fall_speed: f32,
    other_density: f32,
    other_size: f32,
    other_opacity: f32,
    other_brightness: f32,
    other_tint: f32,
    other_rain: f32,
    depth: f32,
    turbulence: f32,
    turbulence_scale: f32,
    turbulence_speed: f32,
    turbulence_others: f32,
    mirror: bool,
}

impl Default for GlyphRainProps {
    fn default() -> Self {
        Self {
            glyph_fraction: 0.25,
            glyph_size: 0.04,
            snap_to_grid: true,
            swap_rate: 1.5,
            glyph_brightness: 1.5,
            resting_glow: 0.15,
            scene_shading: 0.6,
            glyph_opacity: 1.0,
            glyph_hue: 0.08,
            rain_speed: 15.0,
            trail_length: 14.0,
            drop_spacing: 50.0,
            head_intensity: 1.0,
            fall_distance: 0.0,
            fall_speed: 0.3,
            other_density: 0.5,
            other_size: 1.0,
            other_opacity: 0.6,
            other_brightness: 0.25,
            other_tint: 0.5,
            other_rain: 0.5,
            depth: 0.6,
            turbulence: 0.0,
            turbulence_scale: 0.5,
            turbulence_speed: 0.5,
            turbulence_others: 0.0,
            mirror: true,
        }
    }
}

impl GlyphRain {
    /// Create the scene (CPU state only; GPU resources come from `init`).
    pub fn new() -> Self {
        Self {
            size: (1, 1),
            props: GlyphRainProps::default(),
            phases: Phases::default(),
            audio_bass: 0.0,
            gpu: None,
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        for (key, value) in read_scene_props(GLYPH_RAIN_PROPS, props) {
            let p = &mut self.props;
            match key {
                "glyphFraction" => p.glyph_fraction = value,
                "glyphSize" => p.glyph_size = value,
                "snapToGrid" => p.snap_to_grid = value != 0.0,
                "swapRate" => p.swap_rate = value,
                "glyphBrightness" => p.glyph_brightness = value,
                "restingGlow" => p.resting_glow = value,
                "sceneShading" => p.scene_shading = value,
                "glyphOpacity" => p.glyph_opacity = value,
                "glyphHue" => p.glyph_hue = value,
                "rainSpeed" => p.rain_speed = value,
                "trailLength" => p.trail_length = value,
                "dropSpacing" => p.drop_spacing = value,
                "headIntensity" => p.head_intensity = value,
                "fallDistance" => p.fall_distance = value,
                "fallSpeed" => p.fall_speed = value,
                "otherDensity" => p.other_density = value,
                "otherSize" => p.other_size = value,
                "otherOpacity" => p.other_opacity = value,
                "otherBrightness" => p.other_brightness = value,
                "otherTint" => p.other_tint = value,
                "otherRain" => p.other_rain = value,
                "depth" => p.depth = value,
                "turbulence" => p.turbulence = value,
                "turbulenceScale" => p.turbulence_scale = value,
                "turbulenceSpeed" => p.turbulence_speed = value,
                "turbulenceOthers" => p.turbulence_others = value,
                "mirror" => p.mirror = value != 0.0,
                _ => {}
            }
        }
    }
}

impl Point10Scene for GlyphRain {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.size = (ctx.width.max(1), ctx.height.max(1));
        self.gpu = Some(GlyphRainGpu::new(ctx, self.size, &self.props, self.phases));
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.grid = grid_for_size(self.size.0, self.size.1);
        }
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        self.audio_bass = if audio.bands[0].is_finite() {
            audio.bands[0].clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.phases.advance(
            dt,
            self.props.rain_speed,
            self.props.fall_speed,
            self.props.swap_rate,
            self.props.turbulence_speed,
        );
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        self.render_with_input(encoder, target, None);
    }

    fn render_with_input(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        input: Option<&wgpu::TextureView>,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        gpu.uniforms = GlyphRainUniforms::for_scene(
            self.size.0,
            self.size.1,
            gpu.grid,
            &self.props,
            self.phases,
            self.audio_bass,
            input.is_some(),
        );
        gpu.draw(encoder, target, input);
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(GLYPH_RAIN_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene(NAME, "effects")
    }
}

impl Default for GlyphRain {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_plane_fills_the_camera_view() {
        let uniforms = GlyphRainUniforms::for_scene(
            1920,
            1080,
            (160, 90),
            &GlyphRainProps::default(),
            Phases::default(),
            0.0,
            true,
        );
        let visible_height = 2.0 * CAMERA_Z * (CAMERA_FOV_DEGREES.to_radians() * 0.5).tan();
        assert!(
            (uniforms.world[0] - visible_height).abs() < 1e-4,
            "image plane height {} should match the camera's visible height {visible_height}",
            uniforms.world[0]
        );
        let aspect = 1920.0 / 1080.0;
        assert!(
            (uniforms.world[1] - visible_height * aspect).abs() < 1e-4,
            "image plane width {} should match the camera's visible width {}",
            uniforms.world[1],
            visible_height * aspect
        );
    }

    #[test]
    fn grid_keeps_aspect_and_caps_instances() {
        let (cols, rows) = grid_for_size(1920, 1080);
        assert!(cols >= MIN_COLS && rows >= MIN_ROWS);
        assert!(cols <= MAX_COLS && rows <= MAX_ROWS);
        assert!(cols * rows <= MAX_INSTANCES);
        let aspect = cols as f32 / rows as f32;
        assert!(
            (aspect - 16.0 / 9.0).abs() < 0.2,
            "grid aspect {aspect} should follow the output aspect"
        );

        let (cols4k, rows4k) = grid_for_size(3840, 2160);
        assert!(cols4k * rows4k <= MAX_INSTANCES);

        let (tiny_cols, tiny_rows) = grid_for_size(16, 16);
        assert!(tiny_cols >= MIN_COLS && tiny_rows >= MIN_ROWS);

        let (portrait_cols, portrait_rows) = grid_for_size(1080, 1920);
        assert!(portrait_cols * portrait_rows <= MAX_INSTANCES);
        assert!((portrait_cols as f32 / portrait_rows as f32 - 9.0 / 16.0).abs() < 0.2);
    }

    #[test]
    fn phases_advance_and_wrap() {
        let mut phases = Phases::default();
        phases.advance(0.5, 15.0, 0.3, 1.5, 0.5);
        assert!((phases.rain - 7.5).abs() < 1e-5);
        assert!((phases.fall - 0.15).abs() < 1e-5);
        assert!((phases.swaps - 0.75).abs() < 1e-5);
        assert!((phases.turbulence - 0.25).abs() < 1e-5);

        phases.advance(1000.0, 15.0, 0.0, 1.5, 0.5);
        assert!((0.0..65_536.0).contains(&phases.rain));
        assert!((0.0..65_536.0).contains(&phases.swaps));
        assert!((0.0..65_536.0).contains(&phases.turbulence));
        assert!((0.0..1.0).contains(&phases.fall));
    }

    #[test]
    fn glyph_set_is_64_unique_chars() {
        let chars: Vec<char> = GLYPHS.chars().collect();
        assert_eq!(chars.len(), (ATLAS_COLS * ATLAS_COLS) as usize);
        let mut unique = chars.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), chars.len(), "atlas glyphs must be unique");
        assert!(chars.iter().all(|c| !c.is_control()));
    }

    #[test]
    fn atlas_is_8x8_cells_with_coverage() {
        let (width, height, pixels) = build_atlas();
        assert_eq!(width, ATLAS_COLS * ATLAS_CELL);
        assert_eq!(height, ATLAS_COLS * ATLAS_CELL);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        let lit = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 0)
            .count();
        assert!(
            lit > 256,
            "glyph atlas should contain rasterised glyphs, got {lit} lit pixels"
        );
        for cell in 0..(ATLAS_COLS * ATLAS_COLS) {
            assert!(
                cell_has_coverage(&pixels, width, cell),
                "atlas cell {cell} is empty"
            );
        }
    }

    #[test]
    fn wgsl_parses_with_naga() {
        assert!(!GLYPH_RAIN_WGSL.is_empty(), "WGSL source is empty");
        if let Err(error) = naga::front::wgsl::parse_str(GLYPH_RAIN_WGSL) {
            panic!(
                "Glyph Rain WGSL does not parse: {}",
                error.emit_to_string(GLYPH_RAIN_WGSL)
            );
        }
    }

    #[test]
    fn props_bind_and_clamp() {
        let mut scene = GlyphRain::new();
        scene.apply_props(|key| match key {
            "glyphFraction" => Some(0.42),
            "snapToGrid" => Some(0.0),
            "glyphHue" => Some(0.33),
            "glyphSize" => Some(99.0),
            _ => None,
        });
        let props = scene.props;
        assert!((props.glyph_fraction - 0.42).abs() < 1e-6);
        assert!(!props.snap_to_grid);
        assert!((props.glyph_hue - 0.33).abs() < 1e-6);
        assert!(
            (props.glyph_size - 0.2).abs() < 1e-6,
            "glyphSize must clamp to the schema maximum"
        );
    }

    #[test]
    fn input_is_a_texture_prop_defaulting_to_inherit() {
        let scene = GlyphRain::new();
        let input = scene
            .props()
            .into_iter()
            .find(|prop| prop.name == "input")
            .expect("Glyph Rain should expose an input source prop");
        assert_eq!(input.label, "Input");
        assert_eq!(input.kind, crate::point10::ScenePropKind::Texture);
    }

    #[test]
    fn meta_and_props_match_the_effect_contract() {
        let scene = GlyphRain::new();
        let meta = scene.meta();
        assert_eq!(meta.name, NAME);
        assert_eq!(meta.module_type, "2d");
        assert_eq!(meta.category, "effects");

        let props = scene.props();
        assert!(props.iter().any(|p| p.name == "glyphFraction"));
        assert!(props.iter().any(|p| p.name == "rainSpeed"));
        assert!(props.iter().any(|p| p.name == "snapToGrid"));
        assert!(props.iter().any(|p| p.name == "bassGain"));
    }

    #[test]
    fn hue_to_rgb_hits_the_primaries() {
        assert_eq!(hue_to_rgb(0.0), [1.0, 0.0, 0.0]);
        assert_eq!(hue_to_rgb(1.0 / 3.0), [0.0, 1.0, 0.0]);
        assert_eq!(hue_to_rgb(2.0 / 3.0), [0.0, 0.0, 1.0]);
    }

    /// Create an opaque or transparent input image and render the scene over
    /// it. Returns the RGBA8 frame, or `None` when no adapter is available.
    fn render_with_image(
        transparent: bool,
        props: impl FnMut(&str) -> Option<f32>,
    ) -> Option<Vec<u8>> {
        use crate::point10::test_support::{TestTarget, gpu};

        let (device, queue) = gpu()?;
        const SIZE: u32 = 256;
        let mut scene = GlyphRain::new();
        scene.apply_props(props);
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(SIZE, SIZE);
        scene.init(&mut ctx);
        scene.resize(SIZE, SIZE);

        let input = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-rain-test-input"),
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let index = ((y * SIZE + x) * 4) as usize;
                if !transparent {
                    if x < SIZE / 2 {
                        pixels[index] = 255;
                        pixels[index + 3] = 255;
                    } else {
                        pixels[index + 1] = 255;
                        pixels[index + 3] = 255;
                    }
                }
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &input,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
            wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
        let input_view = input.create_view(&wgpu::TextureViewDescriptor::default());
        let target = TestTarget::new(&device, SIZE, SIZE);
        let mut bridge = AudioBridge::new();
        bridge.update(1.0 / 60.0, None, &Default::default());
        scene.update(1.0 / 60.0, &bridge);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("glyph-rain-test"),
        });
        scene.render_with_input(&mut encoder, &target.view, Some(&input_view));
        queue.submit(Some(encoder.finish()));
        Some(target.read(&device, &queue))
    }

    #[test]
    fn inherited_image_is_the_splat_source() {
        let Some(frame) = render_with_image(false, |key| match key {
            "glyphFraction" => Some(0.0),
            "otherDensity" => Some(1.0),
            "otherOpacity" => Some(1.0),
            "otherBrightness" => Some(1.0),
            "otherTint" => Some(0.0),
            "otherSize" => Some(3.0),
            "depth" => Some(0.0),
            _ => None,
        }) else {
            return;
        };
        let mut red = 0usize;
        let mut green = 0usize;
        for pixel in frame.as_chunks::<4>().0 {
            if pixel[0] > 128 && pixel[1] < 64 && pixel[3] > 0 {
                red += 1;
            }
            if pixel[1] > 128 && pixel[0] < 64 && pixel[3] > 0 {
                green += 1;
            }
        }
        assert!(
            red > 0,
            "left (red) half of the inherited image did not render"
        );
        assert!(
            green > 0,
            "right (green) half of the inherited image did not render"
        );
    }

    #[test]
    fn preview_fallback_renders_without_an_input() {
        use crate::point10::test_support::{TestTarget, any_lit, gpu};

        let Some((device, queue)) = gpu() else {
            return;
        };
        const SIZE: u32 = 256;
        let mut scene = GlyphRain::new();
        scene.apply_props(|key| match key {
            "glyphFraction" => Some(0.5),
            "otherDensity" => Some(1.0),
            "otherBrightness" => Some(1.0),
            _ => None,
        });
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(SIZE, SIZE);
        scene.init(&mut ctx);
        scene.resize(SIZE, SIZE);
        let target = TestTarget::new(&device, SIZE, SIZE);
        let mut bridge = AudioBridge::new();
        bridge.update(1.0 / 60.0, None, &Default::default());
        scene.update(1.0 / 60.0, &bridge);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("glyph-rain-preview-test"),
        });
        scene.render_with_input(&mut encoder, &target.view, None);
        queue.submit(Some(encoder.finish()));
        let frame = target.read(&device, &queue);
        assert!(
            any_lit(&frame),
            "the procedural preview fallback should render without a Group canvas"
        );
    }

    #[test]
    fn transparent_inherited_image_still_grows_the_rain() {
        use crate::point10::test_support::any_lit;

        let Some(frame) = render_with_image(true, |key| match key {
            "glyphFraction" => Some(0.6),
            "glyphSize" => Some(0.2),
            "glyphBrightness" => Some(3.0),
            "otherDensity" => Some(0.0),
            "mirror" => Some(0.0),
            _ => None,
        }) else {
            return;
        };
        assert!(
            any_lit(&frame),
            "glyphs should render over a fully transparent inherited image"
        );
    }
}
