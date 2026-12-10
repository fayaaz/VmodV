//! Caustic Observatory 3D — the multi-pass, HDR version of mrdoob's
//! MIT-licensed Codevember 2026 / 10 "Caustic".
//!
//! The portable shader module ([`crate::shader::modules`]) carries the same
//! raymarch in one pass. This Point10 scene owns a [`Composer`] so the desktop
//! build gets the upstream renderer's GPU chain: HDR scene target, Unreal
//! bloom, the OutputPass tone map/sRGB transfer and the upstream display
//! grading. The shared WGSL body lives in `caustic_common.wgsl`, so the room,
//! water, orb, algae, particles, shafts and camera views stay identical
//! between the two modules; this file swaps the ISF uniform block for the
//! scene's own props and hands linear HDR to the composer.
//!
//! # Sample
//!
//! The `Sample` input defaults to `inherit`: the Group canvas below the module
//! is projected through the floating glass bowl, so the previous composition is
//! seen inside the glass while the observatory orbits. The Inspector can point
//! the prop at an image, video, camera, screen or another module/group; a
//! transparent sample leaves the room behind the glass visible.

#![forbid(unsafe_code)]

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::postfx::{Composer, ToneMapping};
use crate::point10::{
    FULLSCREEN_TRIANGLE_WGSL, LENS_PROP, Point10Scene, SceneContext, SceneMeta, SceneProp,
    frame_dt, read_scene_props, scene_props_with_levers,
};

/// Registry name.
pub const NAME: &str = "Caustic Observatory 3D";

/// The scene's own controls, after the six responsiveness levers.
pub const CAUSTIC_PROPS: &[SceneProp] = &[
    SceneProp::texture("sample", "Sample"),
    SceneProp::float("speed", "Speed", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("orbitSpeed", "Orbit Speed", 0.15, 0.0, 1.0, 0.01),
    SceneProp::boolean("syncBpm", "Sync BPM", false),
    SceneProp::float("view", "View", 0.0, 0.0, 7.0, 1.0),
    LENS_PROP,
    SceneProp::float("waves", "Wave Height", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("caustics", "Caustic Light", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("glow", "Bowl Glow", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("dispersion", "Dispersion", 0.8, 0.0, 2.0, 0.01),
    SceneProp::float("glassThickness", "Glass Thickness", 0.16, 0.02, 0.5, 0.01),
    SceneProp::float("reflections", "Stone Sheen", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("shafts", "Light Shafts", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("algae", "Algae", 1.0, 0.0, 1.0, 0.01),
    SceneProp::float("particles", "Particles", 0.8, 0.0, 1.0, 0.01),
    SceneProp::float("exposure", "Exposure", 1.5, 0.1, 3.0, 0.01),
    SceneProp::float("temperature", "Temperature", 0.25, -1.0, 1.0, 0.01),
    SceneProp::float("tint", "Tint", 0.0, -1.0, 1.0, 0.01),
    SceneProp::float("saturation", "Saturation", 1.15, 0.0, 2.0, 0.01),
    SceneProp::float("contrast", "Contrast", 1.5, 0.5, 2.0, 0.01),
    SceneProp::float("vignette", "Vignette", 1.0, 0.0, 2.0, 0.01),
];

/// The resolved scene controls.
#[derive(Clone, Copy, Debug)]
pub struct CausticParams {
    /// Animation speed multiplier.
    pub speed: f32,
    /// Observatory-view orbit speed.
    pub orbit_speed: f32,
    /// Beat-sync the orbit to the live tempo (ignores `orbit_speed`).
    pub sync_bpm: bool,
    /// Camera view index (0 Observatory, 1-4 schools, 5-7 room views).
    pub view: f32,
    /// Focal zoom about the view's focus point (1.0 = upstream framing).
    pub lens: f32,
    /// Water wave height.
    pub waves: f32,
    /// Caustic light strength.
    pub caustics: f32,
    /// Orb glow.
    pub glow: f32,
    /// Glass dispersion.
    pub dispersion: f32,
    /// Glass shell thickness.
    pub glass_thickness: f32,
    /// Polished-stone sheen.
    pub reflections: f32,
    /// Light-shaft strength.
    pub shafts: f32,
    /// Algae amount.
    pub algae: f32,
    /// Particle amount.
    pub particles: f32,
    /// Display exposure.
    pub exposure: f32,
    /// White-balance temperature.
    pub temperature: f32,
    /// White-balance tint.
    pub tint: f32,
    /// Display saturation.
    pub saturation: f32,
    /// Display contrast.
    pub contrast: f32,
    /// Display vignette.
    pub vignette: f32,
    /// Raymarch quality.
    pub quality: f32,
}

impl Default for CausticParams {
    fn default() -> Self {
        Self {
            speed: 1.0,
            orbit_speed: 0.15,
            sync_bpm: false,
            view: 0.0,
            lens: 1.0,
            waves: 1.0,
            caustics: 1.0,
            glow: 1.0,
            dispersion: 0.8,
            glass_thickness: 0.16,
            reflections: 0.5,
            shafts: 1.0,
            algae: 1.0,
            particles: 0.8,
            exposure: 1.5,
            temperature: 0.25,
            tint: 0.0,
            saturation: 1.15,
            contrast: 1.5,
            vignette: 1.0,
            quality: 1.0,
        }
    }
}

/// Scene uniforms. The field order and padding are mirrored by
/// `Point10CausticUniforms` in `caustic_observatory.wgsl` (144 bytes: the
/// `lens` float sits before the 16-byte-aligned `sample` vec4, so three
/// padding floats separate them in both layouts).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct CausticUniforms {
    resolution: [f32; 2],
    time: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    speed: f32,
    orbit_speed: f32,
    view: f32,
    waves: f32,
    caustics: f32,
    glow: f32,
    dispersion: f32,
    glass_thickness: f32,
    reflections: f32,
    shafts: f32,
    algae: f32,
    particles: f32,
    exposure: f32,
    temperature: f32,
    tint: f32,
    saturation: f32,
    contrast: f32,
    vignette: f32,
    quality: f32,
    sync_bpm: f32,
    beat_phase: f32,
    lens: f32,
    _pad: [f32; 3],
    /// `.x` is `1` when a sample texture is bound; `yzw` is padding.
    sample: [f32; 4],
}

struct CausticGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    sample_sampler: wgpu::Sampler,
    dummy_sample: wgpu::TextureView,
    composer: Composer,
}

/// The Caustic Observatory 3D scene.
pub struct CausticObservatory {
    time: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    /// Accumulated musical beats from the shared beat clock.
    beat_phase: f32,
    /// Whether the caller supplied a sample texture this frame.
    sample_on: bool,
    /// The resolved prop bag.
    pub params: CausticParams,
    size: (u32, u32),
    gpu: Option<CausticGpu>,
}

impl Default for CausticObservatory {
    fn default() -> Self {
        Self::new()
    }
}

impl CausticObservatory {
    /// Create the scene. GPU resources are built in [`Point10Scene::init`].
    pub fn new() -> Self {
        Self {
            time: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            kick: 0.0,
            beat_phase: 0.0,
            sample_on: false,
            params: CausticParams::default(),
            size: (1, 1),
            gpu: None,
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        for (key, value) in read_scene_props(CAUSTIC_PROPS, props) {
            match key {
                "speed" => self.params.speed = value,
                "orbitSpeed" => self.params.orbit_speed = value,
                "syncBpm" => self.params.sync_bpm = value > 0.5,
                "view" => self.params.view = value,
                "lens" => self.params.lens = value,
                "waves" => self.params.waves = value,
                "caustics" => self.params.caustics = value,
                "glow" => self.params.glow = value,
                "dispersion" => self.params.dispersion = value,
                "glassThickness" => self.params.glass_thickness = value,
                "reflections" => self.params.reflections = value,
                "shafts" => self.params.shafts = value,
                "algae" => self.params.algae = value,
                "particles" => self.params.particles = value,
                "exposure" => self.params.exposure = value,
                "temperature" => self.params.temperature = value,
                "tint" => self.params.tint = value,
                "saturation" => self.params.saturation = value,
                "contrast" => self.params.contrast = value,
                "vignette" => self.params.vignette = value,
                _ => {}
            }
        }
    }

    fn sanitize(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// Current uniform block (also used by the unit tests).
    fn uniforms(&self) -> CausticUniforms {
        let p = &self.params;
        CausticUniforms {
            resolution: [self.size.0 as f32, self.size.1 as f32],
            time: self.time,
            bass: self.bass,
            mid: self.mid,
            treble: self.treble,
            kick: self.kick,
            speed: p.speed,
            orbit_speed: p.orbit_speed,
            view: p.view,
            waves: p.waves,
            caustics: p.caustics,
            glow: p.glow,
            dispersion: p.dispersion,
            glass_thickness: p.glass_thickness,
            reflections: p.reflections,
            shafts: p.shafts,
            algae: p.algae,
            particles: p.particles,
            exposure: p.exposure,
            temperature: p.temperature,
            tint: p.tint,
            saturation: p.saturation,
            contrast: p.contrast,
            vignette: p.vignette,
            quality: p.quality,
            sync_bpm: if p.sync_bpm { 1.0 } else { 0.0 },
            beat_phase: self.beat_phase,
            lens: p.lens,
            _pad: [0.0; 3],
            sample: [if self.sample_on { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
        }
    }

    fn upload(&self) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        gpu.queue
            .write_buffer(&gpu.uniform_buffer, 0, bytemuck::bytes_of(&self.uniforms()));
    }
}

impl CausticGpu {
    /// Bind the frame's sample view (or the transparent dummy).
    fn bind_group(&self, input: Option<&wgpu::TextureView>) -> wgpu::BindGroup {
        let sample = input.unwrap_or(&self.dummy_sample);
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("point10-caustic-observatory-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(sample),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sample_sampler),
                },
            ],
        })
    }
}

impl Point10Scene for CausticObservatory {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        let device = &ctx.device;
        let queue = &ctx.queue;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("point10-caustic-observatory-shader"),
            source: wgpu::ShaderSource::Wgsl(
                format!(
                    "{FULLSCREEN_TRIANGLE_WGSL}\n{}\n{}",
                    include_str!("../../caustic_common.wgsl"),
                    include_str!("caustic_observatory.wgsl")
                )
                .into(),
            ),
        });

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("point10-caustic-observatory-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-caustic-observatory-uniforms"),
            size: std::mem::size_of::<CausticUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // A transparent 1×1 stand-in keeps the sample binding valid when the
        // Inspector leaves the source unassigned or a preview has no Group.
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("point10-caustic-observatory-dummy-sample"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &dummy,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[0, 0, 0, 0],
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
        let dummy_sample = dummy.create_view(&wgpu::TextureViewDescriptor::default());
        let sample_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("point10-caustic-observatory-sample-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("point10-caustic-observatory-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = ctx.fullscreen_pipeline_with_format(
            "point10-caustic-observatory-pipeline",
            &shader,
            &pipeline_layout,
            Composer::scene_format(),
            None,
        );

        let mut composer =
            Composer::new(device, queue, self.size.0, self.size.1, ctx.target_format);
        // The upstream `bloom` default is 0.28; a touch more keeps the canopy
        // opening and the bowl's gathered shaft glowing on a projector.
        composer.enable_bloom(0.02, 0.40, 0.95);
        // The scene applies the tone curve itself (shared with the portable
        // module), so the OutputPass only grades and transfers.
        composer.output_mut().set_tone_mapping(ToneMapping::None);
        composer.output_mut().set_exposure(1.0);
        composer.output_mut().set_grade(
            self.params.saturation,
            self.params.contrast,
            self.params.vignette,
        );

        self.gpu = Some(CausticGpu {
            device: device.clone(),
            queue: queue.clone(),
            pipeline,
            bind_group_layout: layout,
            uniform_buffer,
            sample_sampler,
            dummy_sample,
            composer,
        });
        self.upload();
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.composer.resize(self.size.0, self.size.1);
        }
        self.upload();
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        // The scene clock is absolute; `Speed` scales the water/caustic phases
        // in the shader, while the float cycle reads this clock.
        self.time += frame_dt(dt);
        self.bass = Self::sanitize(audio.bands[0]).clamp(0.0, 2.0);
        self.mid = Self::sanitize(audio.bands[1]).clamp(0.0, 2.0);
        self.treble = Self::sanitize(audio.bands[2]).clamp(0.0, 2.0);
        self.kick = Self::sanitize(audio.beat_env).clamp(0.0, 1.5);
        self.beat_phase = Self::sanitize(audio.beat_phase).max(0.0);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.composer.output_mut().set_grade(
                self.params.saturation,
                self.params.contrast,
                self.params.vignette,
            );
        }
        self.upload();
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
        self.sample_on = input.is_some();
        self.upload();
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let bind_group = gpu.bind_group(input);

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("point10-caustic-observatory-scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: gpu.composer.scene_view(),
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
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }

        gpu.composer.render(encoder, target);
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(CAUSTIC_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        // The upstream experiment is mrdoob's Codevember 2026 / 10 "Caustic".
        SceneMeta::for_scene_with_author(NAME, "mrdoob", "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props_include_every_upstream_effect() {
        let scene = CausticObservatory::new();
        let props = scene.props();
        let names: Vec<&str> = props.iter().map(|prop| prop.name).collect();
        for name in [
            "gain",
            "smoothing",
            "bassGain",
            "midGain",
            "trebleGain",
            "useAgc",
            "speed",
            "orbitSpeed",
            "syncBpm",
            "view",
            "lens",
            "waves",
            "caustics",
            "glow",
            "dispersion",
            "glassThickness",
            "reflections",
            "shafts",
            "algae",
            "particles",
            "exposure",
            "temperature",
            "tint",
            "saturation",
            "contrast",
            "vignette",
            "sample",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(props.len(), 27);
        assert_eq!(
            props
                .iter()
                .find(|prop| prop.name == "view")
                .map(|prop| prop.default),
            Some(0.0)
        );
    }

    #[test]
    fn lens_is_a_zoom_prop_defaulting_to_identity() {
        let scene = CausticObservatory::new();
        let lens = scene
            .props()
            .into_iter()
            .find(|prop| prop.name == "lens")
            .expect("Caustic Observatory 3D should expose a Lens zoom prop");
        assert_eq!(lens.label, "Lens");
        assert_eq!(lens.kind, crate::point10::ScenePropKind::Float);
        assert_eq!(
            (lens.default, lens.min, lens.max, lens.step),
            (1.0, 0.25, 4.0, 0.01),
            "Lens must match the shared Point10 lens magnification range"
        );
    }

    #[test]
    fn sample_is_a_texture_prop_defaulting_to_inherit() {
        let scene = CausticObservatory::new();
        let sample = scene
            .props()
            .into_iter()
            .find(|prop| prop.name == "sample")
            .expect("Caustic Observatory should expose a sample source prop");
        assert_eq!(sample.label, "Sample");
        assert_eq!(sample.kind, crate::point10::ScenePropKind::Texture);
    }

    #[test]
    fn apply_props_sets_the_marine_life_and_grading() {
        let mut scene = CausticObservatory::new();
        scene.apply_props(|key| match key {
            "orbitSpeed" => Some(0.6),
            "glassThickness" => Some(0.31),
            "dispersion" => Some(1.4),
            "algae" => Some(0.25),
            "view" => Some(3.0),
            "contrast" => Some(1.8),
            _ => None,
        });
        assert!((scene.params.orbit_speed - 0.6).abs() < 1e-6);
        assert!((scene.params.glass_thickness - 0.31).abs() < 1e-6);
        assert!((scene.params.dispersion - 1.4).abs() < 1e-6);
        assert!((scene.params.algae - 0.25).abs() < 1e-6);
        assert!((scene.params.view - 3.0).abs() < 1e-6);
        assert!((scene.params.contrast - 1.8).abs() < 1e-6);
    }

    #[test]
    fn sync_bpm_is_a_checkbox_and_reaches_the_uniforms() {
        let mut scene = CausticObservatory::new();
        assert!(!scene.params.sync_bpm, "Sync BPM defaults to off");
        assert_eq!(scene.uniforms().sync_bpm, 0.0);

        scene.apply_props(|key| (key == "syncBpm").then_some(1.0));
        assert!(scene.params.sync_bpm);
        assert_eq!(scene.uniforms().sync_bpm, 1.0);

        let prop = scene
            .props()
            .into_iter()
            .find(|prop| prop.name == "syncBpm")
            .expect("syncBpm prop");
        assert_eq!(prop.kind, crate::point10::ScenePropKind::Bool);
        assert_eq!(prop.label, "Sync BPM");
    }

    #[test]
    fn sync_bpm_centres_a_column_on_odd_beats() {
        // Mirror of `cameraFor`'s beat-synced orbit (caustic_common.wgsl): the
        // camera starts opposite a column and turns half a column per beat.
        // Twelve columns at TAU/12, so a column is centred when the view
        // azimuth (orbit + PI) lands on a column.
        let orbit = |beat: f32| {
            std::f32::consts::PI - std::f32::consts::TAU / 24.0
                + beat * std::f32::consts::TAU / 24.0
        };
        let column = std::f32::consts::TAU / 12.0;
        for beat in [1.0_f32, 3.0, 5.0, 23.0] {
            let view = (orbit(beat) + std::f32::consts::PI) / column;
            assert!(
                (view - view.round()).abs() < 1e-4,
                "beat {beat} must put a column in the middle (got {view} columns)"
            );
        }
        for beat in [2.0_f32, 4.0, 6.0] {
            let view = (orbit(beat) + std::f32::consts::PI) / column;
            let fraction = view - view.floor();
            assert!(
                (fraction - 0.5).abs() < 1e-4,
                "beat {beat} must sit between columns (got {view} columns)"
            );
        }
    }

    #[test]
    fn lens_reaches_params_and_the_uniform_block() {
        let mut scene = CausticObservatory::new();
        assert_eq!(
            scene.params.lens, 1.0,
            "Lens defaults to the vendor framing"
        );
        assert_eq!(scene.uniforms().lens, 1.0);

        scene.apply_props(|key| (key == "lens").then_some(2.5));
        assert_eq!(scene.params.lens, 2.5);
        assert_eq!(scene.uniforms().lens, 2.5);

        // Out-of-range values clamp through `SceneProp::read`, like every
        // other numeric prop.
        scene.apply_props(|key| (key == "lens").then_some(99.0));
        assert_eq!(scene.params.lens, 4.0);
        scene.apply_props(|key| (key == "lens").then_some(0.0));
        assert_eq!(scene.params.lens, 0.25);
    }

    #[test]
    fn the_uniform_block_matches_the_wgsl_layout() {
        // `Point10CausticUniforms` in caustic_observatory.wgsl: 29 floats for
        // the scene controls (the last three are the sync flag, the beat
        // clock and the lens), three padding floats, then the `sample` vec4
        // at its 16-byte alignment: a 144-byte uniform block.
        assert_eq!(std::mem::size_of::<CausticUniforms>(), 144);
        let uniforms = CausticObservatory::new().uniforms();
        assert_eq!(uniforms.resolution, [1.0, 1.0]);
        assert_eq!(uniforms.view, 0.0);
        assert_eq!(uniforms.lens, 1.0);
        assert_eq!(uniforms.contrast, 1.5);
    }

    #[test]
    fn update_advances_the_clock_and_reads_the_bridge_bands() {
        use crate::point10::audio_bridge::{AUDIO_SAMPLES, BandPayload};

        let mut scene = CausticObservatory::new();
        let mut bridge = AudioBridge::new();
        let mut payload = BandPayload::silent(44_100.0);
        payload.lanes[0] = 0.8;
        payload.lanes[1] = 0.4;
        payload.lanes[2] = 0.2;
        payload.beat = 1.0;
        payload.wave = [0.25; AUDIO_SAMPLES];
        bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
        scene.update(0.05, &bridge);

        assert!((scene.time - 0.05).abs() < 1e-6);
        assert!(scene.bass > 0.0);
        assert!(scene.mid > 0.0);
        assert!(scene.treble > 0.0);
        assert!(scene.kick > 0.0);
        // The scene clock is absolute: a clamped/large frame cannot jump it by
        // more than MAX_FRAME_SECONDS (0.1 s).
        scene.update(5.0, &bridge);
        assert!((scene.time - 0.15).abs() < 1e-6);
    }

    /// Render the observatory view with a caller-supplied sample and clock.
    /// Returns `None` when no GPU adapter is available.
    fn render_with_sample_pixels(
        time_seconds: f32,
        pixel_at: impl Fn(u32, u32) -> [u8; 4],
    ) -> Option<Vec<u8>> {
        use crate::point10::test_support::{TestTarget, gpu};

        let (device, queue) = gpu()?;
        const SIZE: u32 = 192;
        let mut scene = CausticObservatory::new();
        scene.apply_props(|key| match key {
            "view" => Some(0.0),
            "algae" | "particles" | "shafts" | "glow" | "reflections" | "waves" | "dispersion"
            | "temperature" | "tint" => Some(0.0),
            "saturation" | "contrast" => Some(1.0),
            "vignette" => Some(0.0),
            _ => None,
        });

        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(SIZE, SIZE);
        scene.init(&mut ctx);
        scene.resize(SIZE, SIZE);

        let input = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("caustic-sample-test"),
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
        let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
        for y in 0..SIZE {
            for x in 0..SIZE {
                pixels.extend_from_slice(&pixel_at(x, y));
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
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("caustic-sample-test"),
        });
        // `update` clamps a frame to MAX_FRAME_SECONDS, so walk the clock in
        // bounded steps instead of jumping to the requested time.
        let mut elapsed = 0.0;
        while elapsed < time_seconds {
            let dt = (time_seconds - elapsed).min(0.1);
            bridge.update(dt, None, &Default::default());
            scene.update(dt, &bridge);
            elapsed += dt;
        }
        for _ in 0..2 {
            bridge.update(1.0 / 60.0, None, &Default::default());
            scene.update(1.0 / 60.0, &bridge);
            scene.render_with_input(&mut encoder, &target.view, Some(&input_view));
        }
        queue.submit(Some(encoder.finish()));
        Some(target.read(&device, &queue))
    }

    fn render_with_sample(colour: [u8; 4]) -> Option<Vec<u8>> {
        render_with_sample_pixels(0.0, move |_, _| colour)
    }

    #[test]
    fn the_inherited_sample_is_projected_through_the_bowl() {
        let Some(red) = render_with_sample([255, 0, 0, 255]) else {
            return;
        };
        let Some(green) = render_with_sample([0, 255, 0, 255]) else {
            return;
        };

        // The centre box sits inside the floating bowl, which is the only
        // place the sample is projected.
        let mean = |frame: &[u8], channel: usize| {
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in 96..145 {
                for x in 96..145 {
                    sum += u64::from(frame[(y * 192 + x) * 4 + channel]);
                    count += 1;
                }
            }
            sum as f64 / count as f64
        };

        let (red_r, red_g) = (mean(&red, 0), mean(&red, 1));
        let (green_r, green_g) = (mean(&green, 0), mean(&green, 1));
        assert!(
            red_r > red_g + 25.0,
            "the red inherited sample did not reach the bowl (r {red_r:.1}, g {red_g:.1})"
        );
        assert!(
            green_g > green_r + 25.0,
            "the green inherited sample did not reach the bowl (r {green_r:.1}, g {green_g:.1})"
        );
    }

    #[test]
    fn the_sample_stays_upright_while_the_observatory_orbits() {
        let mean = |frame: &[u8], x0: usize, x1: usize, channel: usize| {
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in 84..108 {
                for x in x0..x1 {
                    sum += u64::from(frame[(y * 192 + x) * 4 + channel]);
                    count += 1;
                }
            }
            sum as f64 / count as f64
        };
        // Left half red, right half green.
        let frame_at = |time: f32| {
            render_with_sample_pixels(time, |x, _| {
                if x < 96 {
                    [255, 0, 0, 255]
                } else {
                    [0, 255, 0, 255]
                }
            })
        };

        for time in [0.0_f32, 6.0] {
            let Some(frame) = frame_at(time) else {
                return;
            };
            let left_red = mean(&frame, 58, 86, 0);
            let left_green = mean(&frame, 58, 86, 1);
            let right_red = mean(&frame, 106, 134, 0);
            let right_green = mean(&frame, 106, 134, 1);
            assert!(
                left_red > left_green + 20.0,
                "at t={time} the bowl's left side lost the sample's red half \
                 (r {left_red:.1}, g {left_green:.1})"
            );
            assert!(
                right_green > right_red + 20.0,
                "at t={time} the bowl's right side lost the sample's green half \
                 (r {right_red:.1}, g {right_green:.1})"
            );
        }
    }

    #[test]
    fn the_sample_keeps_its_vertical_orientation() {
        let mean = |frame: &[u8], y0: usize, y1: usize, channel: usize| {
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in y0..y1 {
                for x in 84..108 {
                    sum += u64::from(frame[(y * 192 + x) * 4 + channel]);
                    count += 1;
                }
            }
            sum as f64 / count as f64
        };
        // Top half red, bottom half green.
        let Some(frame) = render_with_sample_pixels(0.0, |_, y| {
            if y < 96 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            }
        }) else {
            return;
        };
        let top_red = mean(&frame, 58, 86, 0);
        let top_green = mean(&frame, 58, 86, 1);
        let bottom_red = mean(&frame, 106, 134, 0);
        let bottom_green = mean(&frame, 106, 134, 1);
        assert!(
            top_red > top_green + 20.0,
            "the bowl's top lost the sample's red half (r {top_red:.1}, g {top_green:.1})"
        );
        assert!(
            bottom_green > bottom_red + 20.0,
            "the bowl's bottom lost the sample's green half \
             (r {bottom_red:.1}, g {bottom_green:.1})"
        );
    }
}
