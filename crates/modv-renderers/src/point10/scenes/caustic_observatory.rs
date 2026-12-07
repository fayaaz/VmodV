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

#![forbid(unsafe_code)]

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::postfx::{Composer, ToneMapping};
use crate::point10::{
    FULLSCREEN_TRIANGLE_WGSL, Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt,
    read_scene_props, scene_props_with_levers,
};

/// Registry name.
pub const NAME: &str = "Caustic Observatory 3D";

/// The scene's own controls, after the six responsiveness levers.
pub const CAUSTIC_PROPS: &[SceneProp] = &[
    SceneProp::float("speed", "Speed", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("orbitSpeed", "Orbit Speed", 0.15, 0.0, 1.0, 0.01),
    SceneProp::boolean("syncBpm", "Sync BPM", false),
    SceneProp::float("view", "View", 0.0, 0.0, 7.0, 1.0),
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
    SceneProp::float("quality", "Quality", 1.0, 0.4, 2.0, 0.05),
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
/// `Point10CausticUniforms` in `caustic_observatory.wgsl` (112 bytes).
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
}

struct CausticGpu {
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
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
                "quality" => self.params.quality = value,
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
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-caustic-observatory-uniforms"),
            size: std::mem::size_of::<CausticUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("point10-caustic-observatory-bind-group"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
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
            queue: queue.clone(),
            pipeline,
            bind_group,
            uniform_buffer,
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
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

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
            pass.set_bind_group(0, &gpu.bind_group, &[]);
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
            "quality",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(props.len(), 26);
        assert_eq!(
            props
                .iter()
                .find(|prop| prop.name == "view")
                .map(|prop| prop.default),
            Some(0.0)
        );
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
    fn the_uniform_block_matches_the_wgsl_layout() {
        // `Point10CausticUniforms` in caustic_observatory.wgsl: 28 floats
        // (the last two are the sync flag and the beat clock), a 112-byte
        // uniform block.
        assert_eq!(std::mem::size_of::<CausticUniforms>(), 112);
        let uniforms = CausticObservatory::new().uniforms();
        assert_eq!(uniforms.resolution, [1.0, 1.0]);
        assert_eq!(uniforms.view, 0.0);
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
}
