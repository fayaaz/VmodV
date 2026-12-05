//! Point10 Caustic Observatory — the multi-pass, HDR version of mrdoob's
//! MIT-licensed Codevember 2026 / 10 "Caustic".
//!
//! The portable shader module ([`crate::shader::modules`]) carries the same
//! raymarch in one pass. This Point10 scene owns a [`Composer`] so the desktop
//! build gets the upstream renderer's GPU chain: HDR scene target, Unreal
//! bloom, and the OutputPass tone map/sRGB transfer. The camera orbits the
//! glass bowl at the `Orbit Speed` prop; the light and water read the Point10
//! audio bridge (and its responsiveness levers).

#![forbid(unsafe_code)]

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::postfx::{Composer, ToneMapping};
use crate::point10::{
    FULLSCREEN_TRIANGLE_WGSL, Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt,
    read_scene_props, scene_props_with_levers,
};

/// Registry name.
pub const NAME: &str = "Point10 Caustic Observatory";

/// The scene's own controls, after the six responsiveness levers.
pub const CAUSTIC_PROPS: &[SceneProp] = &[
    SceneProp::float("speed", "Speed", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("orbitSpeed", "Orbit Speed", 0.15, 0.0, 1.0, 0.01),
    SceneProp::float("waves", "Wave Height", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("caustics", "Caustic Light", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("glow", "Bowl Glow", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("dispersion", "Dispersion", 0.8, 0.0, 2.0, 0.01),
    SceneProp::float("glassThickness", "Glass Thickness", 0.16, 0.02, 0.5, 0.01),
    SceneProp::float("reflections", "Stone Sheen", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("shafts", "Light Shafts", 1.0, 0.0, 2.0, 0.01),
    SceneProp::float("quality", "Quality", 1.0, 0.4, 2.0, 0.05),
];

/// Scene uniforms. The field order and padding are mirrored by
/// `Point10CausticUniforms` in `caustic_observatory.wgsl` (80 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct CausticUniforms {
    resolution: [f32; 2],
    time: f32,
    _pad0: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    speed: f32,
    orbit_speed: f32,
    waves: f32,
    caustics: f32,
    glow: f32,
    dispersion: f32,
    glass_thickness: f32,
    reflections: f32,
    shafts: f32,
    quality: f32,
    _pad1: f32,
    _pad2: f32,
}

struct CausticGpu {
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    uniform_buffer: wgpu::Buffer,
    composer: Composer,
}

/// The Point10 Caustic Observatory scene.
pub struct CausticObservatory {
    time: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    kick: f32,
    speed: f32,
    orbit_speed: f32,
    waves: f32,
    caustics: f32,
    glow: f32,
    dispersion: f32,
    glass_thickness: f32,
    reflections: f32,
    shafts: f32,
    quality: f32,
    size: (u32, u32),
    gpu: Option<CausticGpu>,
}

impl Default for CausticObservatory {
    fn default() -> Self {
        Self::new()
    }
}

impl CausticObservatory {
    /// Create the scene. GPU resources are built in
    /// [`Point10Scene::init`].
    pub fn new() -> Self {
        Self {
            time: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            kick: 0.0,
            speed: 1.0,
            orbit_speed: 0.15,
            waves: 1.0,
            caustics: 1.0,
            glow: 1.0,
            dispersion: 0.8,
            glass_thickness: 0.16,
            reflections: 0.5,
            shafts: 1.0,
            quality: 1.0,
            size: (1, 1),
            gpu: None,
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        for (key, value) in read_scene_props(CAUSTIC_PROPS, props) {
            match key {
                "speed" => self.speed = value,
                "orbitSpeed" => self.orbit_speed = value,
                "waves" => self.waves = value,
                "caustics" => self.caustics = value,
                "glow" => self.glow = value,
                "dispersion" => self.dispersion = value,
                "glassThickness" => self.glass_thickness = value,
                "reflections" => self.reflections = value,
                "shafts" => self.shafts = value,
                "quality" => self.quality = value,
                _ => {}
            }
        }
    }

    fn sanitize(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// Current uniform block (also used by the unit tests).
    fn uniforms(&self) -> CausticUniforms {
        CausticUniforms {
            resolution: [self.size.0 as f32, self.size.1 as f32],
            time: self.time,
            _pad0: 0.0,
            bass: self.bass,
            mid: self.mid,
            treble: self.treble,
            kick: self.kick,
            speed: self.speed,
            orbit_speed: self.orbit_speed,
            waves: self.waves,
            caustics: self.caustics,
            glow: self.glow,
            dispersion: self.dispersion,
            glass_thickness: self.glass_thickness,
            reflections: self.reflections,
            shafts: self.shafts,
            quality: self.quality,
            _pad1: 0.0,
            _pad2: 0.0,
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
                    "{FULLSCREEN_TRIANGLE_WGSL}\n{}",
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
        composer
            .output_mut()
            .set_tone_mapping(ToneMapping::AcesFilmic);
        composer.output_mut().set_exposure(2.4);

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
        // in the shader, while `Orbit Speed` reads this clock directly.
        self.time += frame_dt(dt);
        self.bass = Self::sanitize(audio.bands[0]).clamp(0.0, 2.0);
        self.mid = Self::sanitize(audio.bands[1]).clamp(0.0, 2.0);
        self.treble = Self::sanitize(audio.bands[2]).clamp(0.0, 2.0);
        self.kick = Self::sanitize(audio.beat_env).clamp(0.0, 1.5);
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
        SceneMeta::for_scene(NAME, "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props_include_orbit_speed_and_the_glass_controls() {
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
            "waves",
            "caustics",
            "glow",
            "dispersion",
            "glassThickness",
            "reflections",
            "shafts",
            "quality",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(props.len(), 16);
        assert_eq!(
            props
                .iter()
                .find(|prop| prop.name == "orbitSpeed")
                .map(|prop| prop.default),
            Some(0.15)
        );
    }

    #[test]
    fn apply_props_sets_the_orbit_and_audio_glow() {
        let mut scene = CausticObservatory::new();
        scene.apply_props(|key| match key {
            "orbitSpeed" => Some(0.6),
            "glassThickness" => Some(0.31),
            "dispersion" => Some(1.4),
            _ => None,
        });
        assert!((scene.orbit_speed - 0.6).abs() < 1e-6);
        assert!((scene.glass_thickness - 0.31).abs() < 1e-6);
        assert!((scene.dispersion - 1.4).abs() < 1e-6);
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
