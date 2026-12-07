//! Tesseract — a faithful port of mrdoob's MIT-licensed Codevember 2026 / 08
//! "Tesseract", a love letter to @nonotakstudio.
//!
//! The upstream experiment is a Three.js WebGPU study: a 4D hypercube
//! projected into a dark industrial room, its thirty-two edges drawn as neon
//! phosphor tubes that act as analytical cylindrical area lights, a concrete
//! floor and a dense exposed-services ceiling, GPU-simulated dust in a small
//! incompressible airflow, and a bloom / ACES / grade / FXAA display chain.
//! Everything is generated in code; the upstream has no model or image
//! assets.
//!
//! # Layout
//!
//! ```text
//! tesseract/
//!   mod.rs    this file: props, settings, camera, the 4D clock, Point10Scene
//!   data.rs   hypercube/pose/projection/neon/room/camera maths + textures
//!   mesh.rs   geometry primitives + the dynamic sculpture instance transforms
//!   room.rs   the industrial room (studio.js + ceiling.js) and its proxy lights
//!   gpu.rs    wgpu resources, passes, uniforms
//!   common.wgsl  shared LTC tube lighting / material / shadow helpers
//!   room.wgsl    room shell and ceiling services
//!   tube.wgsl    phosphor tubes and machined fittings
//!   composite.wgsl / final.wgsl / fxaa.wgsl  the display chain
//!   ltc.bin      three's LTC BRDF tables (MIT, see THIRD_PARTY_NOTICES.md)
//! ```
//!
//! # Deviations
//!
//! * The sculpture is drawn with instanced cylinders/tori/lathes instead of
//!   three's `InstancedMesh`, and the room geometry is batched per material in
//!   world space. Winding is not relied on (cull mode none, depth tested), the
//!   same trade-off other Point10 mesh ports document.
//! * MSAA is replaced by FXAA only; the upstream room pass is 4x MSAA.
//! * The LTC tables are sampled manually with `textureLoad` (full float
//!   precision, no `float32-filterable` feature).
//! * Pointer orbit/turn controls become `Orbit Speed`, `Auto Orbit` and
//!   `Camera View` props; the GUI's pause becomes a `Pause` prop.
//! * The dust and airflow simulations are ported as compute passes into
//!   storage buffers (no 3D storage textures, for WebGPU portability).
//! * Dust Brightness defaults to 4 instead of the upstream GUI's 16: the
//!   120 000-particle additive field reads as a haze at modV render sizes and
//!   16 washes the frame out. The prop range still reaches the upstream value.

#![forbid(unsafe_code)]

pub mod data;
pub mod dust;
pub mod gpu;
pub mod mesh;
pub mod room;

use crate::point10::audio_bridge::AudioBridge;
use crate::point10::scenes::cube_mesh::{self, look_at, mat4_mul, perspective, rotation_z};
use crate::point10::{
    Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt, read_scene_props,
    scene_props_with_levers,
};
use data::{
    BLINK_PER_RADIAN, MAX_PERSPECTIVE, MIN_PERSPECTIVE, MotionMode, POSE_LOOP_SECONDS, camera_view,
    framing, pose_motion, pose_rotation,
};
use gpu::{SceneFrame, TesseractGpu};
use mesh::{SculptureParams, sculpture_instances};

/// Registry name.
pub const NAME: &str = "Tesseract";

/// The scene's own controls, after the six responsiveness levers.
pub const TESSERACT_PROPS: &[SceneProp] = &[
    SceneProp::float("speed", "Speed", 2.0, 0.1, 2.0, 0.05),
    SceneProp::boolean("syncBpm", "Sync BPM", false),
    SceneProp::float("beatsPerChange", "Beats Per Change", 4.0, 1.0, 16.0, 1.0),
    SceneProp::float("motion", "Rotation", 3.0, 0.0, 3.0, 1.0),
    SceneProp::float(
        "perspective",
        "4D Perspective",
        3.6,
        MIN_PERSPECTIVE,
        MAX_PERSPECTIVE,
        0.05,
    ),
    SceneProp::boolean("autoOrbit", "Auto Orbit", true),
    SceneProp::float("orbitSpeed", "Orbit Speed", 0.5, 0.1, 2.0, 0.05),
    SceneProp::float("view", "Camera View", 0.0, 0.0, 7.0, 1.0),
    SceneProp::float("color", "Colour", 0.0, 0.0, 3.0, 1.0),
    SceneProp::float("power", "Radiance", 45.0, 5.0, 160.0, 1.0),
    SceneProp::float("radius", "Tube Radius", 0.035, 0.004, 0.06, 0.0005),
    SceneProp::boolean("illumination", "Light The Room", true),
    SceneProp::boolean("blinking", "Blink During Moves", true),
    SceneProp::float("blinkSpeed", "Blink Speed", 8.0, 0.25, 8.0, 0.05),
    SceneProp::float("flicker", "Electrical Shimmer", 0.0, 0.0, 1.0, 0.05),
    SceneProp::float("floorRoughness", "Floor Roughness", 0.15, 0.05, 0.95, 0.01),
    SceneProp::float(
        "floorRoughnessMax",
        "Floor Roughness Max",
        0.6,
        0.05,
        0.95,
        0.01,
    ),
    SceneProp::float(
        "floorTextureLow",
        "Floor Texture Low",
        0.15,
        0.0,
        0.99,
        0.01,
    ),
    SceneProp::float(
        "floorTextureHigh",
        "Floor Texture High",
        1.0,
        0.01,
        1.0,
        0.01,
    ),
    SceneProp::float("bloom", "Bloom", 0.05, 0.0, 1.2, 0.01),
    SceneProp::float("glowRadius", "Glow Spread", 0.5, 0.0, 1.0, 0.01),
    SceneProp::boolean("particles", "Floating Particles", true),
    SceneProp::float(
        "particleBrightness",
        "Particle Brightness",
        4.0,
        0.0,
        16.0,
        0.5,
    ),
    SceneProp::float("particleSize", "Grain Size", 0.012, 0.0003, 0.012, 0.0001),
    SceneProp::float("airSpeed", "Air Speed", 3.0, 0.0, 3.0, 0.1),
    SceneProp::float("airTurbulence", "Air Turbulence", 2.0, 0.0, 2.0, 0.05),
    SceneProp::boolean("ceilingShadows", "Ceiling Shadows", true),
    SceneProp::float("shadowSpeed", "Shadow Movement", 2.0, 0.0, 4.0, 0.1),
    SceneProp::float("shadowSoftness", "Shadow Softness", 6.0, 1.0, 12.0, 0.5),
    SceneProp::float("exposure", "Exposure", 0.6, 0.3, 1.6, 0.01),
    SceneProp::float("contrast", "Contrast", 1.04, 0.85, 1.2, 0.01),
    SceneProp::float("saturation", "Saturation", 0.85, 0.0, 1.5, 0.01),
    SceneProp::boolean("pause", "Pause", false),
];

/// Resolved controls (`createSettings` in `settings.js`).
#[derive(Clone, Copy, Debug)]
pub struct TesseractSettings {
    /// Fourth-dimension speed.
    pub speed: f32,
    /// Whether the 4D clock follows the live tempo.
    pub sync_bpm: bool,
    /// Beats between two key poses when synced.
    pub beats_per_change: f32,
    /// Rotation choreography.
    pub motion: MotionMode,
    /// 4D perspective.
    pub perspective: f32,
    /// Whether the camera auto-orbits.
    pub auto_orbit: bool,
    /// Orbit speed.
    pub orbit_speed: f32,
    /// Camera view preset.
    pub view: usize,
    /// Neon colour mode.
    pub color: data::ColorMode,
    /// Emitter radiance.
    pub power: f32,
    /// Tube radius.
    pub radius: f32,
    /// Whether emitters light the room.
    pub illumination: bool,
    /// Whether the tubes blink.
    pub blinking: bool,
    /// Blink speed.
    pub blink_speed: f32,
    /// Electrical shimmer.
    pub flicker: f32,
    /// Floor minimum roughness.
    pub floor_roughness: f32,
    /// Floor maximum roughness.
    pub floor_roughness_max: f32,
    /// Floor wear threshold low.
    pub floor_texture_low: f32,
    /// Floor wear threshold high.
    pub floor_texture_high: f32,
    /// Bloom strength.
    pub bloom: f32,
    /// Bloom radius.
    pub glow_radius: f32,
    /// Whether dust is drawn.
    pub particles: bool,
    /// Dust brightness.
    pub particle_brightness: f32,
    /// Dust size.
    pub particle_size: f32,
    /// Air speed.
    pub air_speed: f32,
    /// Air turbulence.
    pub air_turbulence: f32,
    /// Ceiling spot shadows.
    pub ceiling_shadows: bool,
    /// Ceiling shadow motion.
    pub shadow_speed: f32,
    /// Ceiling shadow softness.
    pub shadow_softness: f32,
    /// Display exposure.
    pub exposure: f32,
    /// Display contrast.
    pub contrast: f32,
    /// Display saturation.
    pub saturation: f32,
    /// Paused.
    pub paused: bool,
}

impl Default for TesseractSettings {
    fn default() -> Self {
        Self {
            speed: 2.0,
            sync_bpm: false,
            beats_per_change: 4.0,
            motion: MotionMode::InsideOut,
            perspective: 3.6,
            auto_orbit: true,
            orbit_speed: 0.5,
            view: 0,
            color: data::ColorMode::Multicolor,
            power: 45.0,
            radius: data::DEFAULT_TUBE_RADIUS,
            illumination: true,
            blinking: true,
            blink_speed: 8.0,
            flicker: 0.0,
            floor_roughness: 0.15,
            floor_roughness_max: 0.6,
            floor_texture_low: 0.15,
            floor_texture_high: 1.0,
            bloom: 0.05,
            glow_radius: 0.5,
            particles: true,
            particle_brightness: 4.0,
            particle_size: 0.012,
            air_speed: 3.0,
            air_turbulence: 2.0,
            ceiling_shadows: true,
            shadow_speed: 2.0,
            shadow_softness: 6.0,
            exposure: 0.6,
            contrast: 1.04,
            saturation: 0.85,
            paused: false,
        }
    }
}

/// The Tesseract scene.
pub struct Tesseract {
    /// Position in the pose choreography loop.
    time: f32,
    /// Absolute light clock.
    light_time: f32,
    /// Accumulated angular travel scaled by [`BLINK_PER_RADIAN`].
    blink_time: f32,
    /// Travel at the previous frame.
    previous_travel: f32,
    /// Motion mode at the previous frame.
    blink_mode: MotionMode,
    /// Orbit angle.
    orbit_angle: f32,
    /// Audio bands.
    bass: f32,
    /// Mid band.
    mid: f32,
    /// Treble band.
    treble: f32,
    /// Kick envelope.
    kick: f32,
    /// The beat clock is live (tempo detected), so BPM sync can drive time.
    beat_clock: bool,
    /// Resolved controls.
    pub settings: TesseractSettings,
    /// Last real frame delta.
    last_dt: f32,
    size: (u32, u32),
    gpu: Option<TesseractGpu>,
}

impl Default for Tesseract {
    fn default() -> Self {
        Self::new()
    }
}

impl Tesseract {
    /// Create the scene. GPU resources are built in [`Point10Scene::init`].
    pub fn new() -> Self {
        let settings = TesseractSettings::default();
        Self {
            time: 0.0,
            light_time: 0.0,
            blink_time: 0.0,
            previous_travel: pose_motion(0.0, settings.motion).travel,
            blink_mode: settings.motion,
            orbit_angle: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            kick: 0.0,
            beat_clock: false,
            settings,
            last_dt: 0.0,
            size: (1, 1),
            gpu: None,
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, props: impl FnMut(&str) -> Option<f32>) {
        let previous_motion = self.settings.motion;
        for (key, value) in read_scene_props(TESSERACT_PROPS, props) {
            match key {
                "speed" => self.settings.speed = value,
                "syncBpm" => self.settings.sync_bpm = value > 0.5,
                "beatsPerChange" => self.settings.beats_per_change = value,
                "motion" => self.settings.motion = MotionMode::from_prop(value),
                "perspective" => self.settings.perspective = value,
                "autoOrbit" => self.settings.auto_orbit = value > 0.5,
                "orbitSpeed" => self.settings.orbit_speed = value,
                "view" => self.settings.view = value.round().clamp(0.0, 7.0) as usize,
                "color" => self.settings.color = data::ColorMode::from_prop(value),
                "power" => self.settings.power = value,
                "radius" => self.settings.radius = value,
                "illumination" => self.settings.illumination = value > 0.5,
                "blinking" => self.settings.blinking = value > 0.5,
                "blinkSpeed" => self.settings.blink_speed = value,
                "flicker" => self.settings.flicker = value,
                "floorRoughness" => {
                    self.settings.floor_roughness = value;
                    self.settings.floor_roughness_max =
                        self.settings.floor_roughness_max.max(value);
                }
                "floorRoughnessMax" => {
                    self.settings.floor_roughness_max = value;
                    self.settings.floor_roughness = self.settings.floor_roughness.min(value);
                }
                "floorTextureLow" => {
                    self.settings.floor_texture_low = value;
                    self.settings.floor_texture_high =
                        self.settings.floor_texture_high.max(value + 0.01);
                }
                "floorTextureHigh" => {
                    self.settings.floor_texture_high = value;
                    self.settings.floor_texture_low =
                        self.settings.floor_texture_low.min(value - 0.01);
                }
                "bloom" => self.settings.bloom = value,
                "glowRadius" => self.settings.glow_radius = value,
                "particles" => self.settings.particles = value > 0.5,
                "particleBrightness" => self.settings.particle_brightness = value,
                "particleSize" => self.settings.particle_size = value,
                "airSpeed" => self.settings.air_speed = value,
                "airTurbulence" => self.settings.air_turbulence = value,
                "ceilingShadows" => self.settings.ceiling_shadows = value > 0.5,
                "shadowSpeed" => self.settings.shadow_speed = value,
                "shadowSoftness" => self.settings.shadow_softness = value,
                "exposure" => self.settings.exposure = value,
                "contrast" => self.settings.contrast = value,
                "saturation" => self.settings.saturation = value,
                "pause" => self.settings.paused = value > 0.5,
                _ => {}
            }
        }
        if previous_motion != self.settings.motion {
            // The upstream restarts the blink accumulator on a mode change.
            self.previous_travel = pose_motion(self.time, self.settings.motion).travel;
            self.blink_mode = self.settings.motion;
        }
    }

    fn sanitize(value: f32) -> f32 {
        if value.is_finite() { value } else { 0.0 }
    }

    /// Advance the 4D clock (`advance` + the blink accumulator in `render`).
    fn advance(&mut self, dt: f32) {
        if !self.settings.paused {
            if !(self.settings.sync_bpm && self.beat_clock) {
                self.time = (self.time + dt * self.settings.speed).rem_euclid(POSE_LOOP_SECONDS);
            }
            self.light_time += dt;
            if self.settings.auto_orbit {
                // OrbitControls: 2*PI/60 * autoRotateSpeed per second.
                self.orbit_angle += dt * (std::f32::consts::TAU / 60.0) * self.settings.orbit_speed;
            }
        }
        let pose = pose_motion(self.time, self.settings.motion);
        if self.blink_mode == self.settings.motion {
            let travel = pose.travel - self.previous_travel;
            self.blink_time += (if travel < 0.0 {
                travel + pose.total_travel
            } else {
                travel
            }) * BLINK_PER_RADIAN;
        }
        self.previous_travel = pose.travel;
        self.blink_mode = self.settings.motion;
    }

    /// The camera for this frame: eye, target, view matrix, projection.
    fn camera(&self) -> ([f32; 3], [f32; 3], cube_mesh::Mat4, cube_mesh::Mat4) {
        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let view = camera_view(self.settings.view);
        let (fov, composition_x) = framing(aspect, self.settings.view);
        let base_target_x = if self.settings.view == 0 {
            data::TARGET_OFFSET[0]
        } else {
            view.target[0]
        };
        let mut position = view.position;
        position[0] += composition_x - base_target_x;
        let target = [composition_x, view.target[1], view.target[2]];
        position[1] = position[1].clamp(data::CAMERA_MIN_Y, data::CAMERA_MAX_Y);
        // Orbit around the target on a sphere, like OrbitControls' autoRotate.
        let offset = [
            position[0] - target[0],
            position[1] - target[1],
            position[2] - target[2],
        ];
        let radius = (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2])
            .sqrt()
            .max(1e-4);
        let phi = (offset[1] / radius).clamp(-1.0, 1.0).acos();
        let theta = offset[0].atan2(offset[2]) + self.orbit_angle;
        let position = [
            target[0] + radius * phi.sin() * theta.sin(),
            target[1] + radius * phi.cos(),
            target[2] + radius * phi.sin() * theta.cos(),
        ];
        let look = look_at(position, target, [0.0, 1.0, 0.0]);
        let view_matrix = mat4_mul(&rotation_z(-view.roll), &look);
        let projection = perspective(fov.to_radians(), aspect, gpu::NEAR, gpu::FAR);
        (position, target, view_matrix, projection)
    }

    /// Build this frame's uniform/instance data.
    fn frame(&self) -> SceneFrame {
        let pose = pose_motion(self.time, self.settings.motion);
        let matrix = pose_rotation(&pose, self.settings.motion, 0.0, 0.0);
        let params = SculptureParams {
            perspective: self.settings.perspective,
            radius: self.settings.radius,
            power: self.settings.power,
            illumination: if self.settings.illumination { 1.0 } else { 0.0 },
            flicker: (self.settings.flicker + self.treble * 0.15).min(1.0),
            blinking: self.settings.blinking,
            blink_speed: self.settings.blink_speed,
            color: self.settings.color,
            audio_power: 1.0 + self.bass * 0.8 + self.kick * 0.35,
            sync: self.settings.sync_bpm && self.beat_clock,
            beat: self.kick,
        };
        let (sculpture, lights) = sculpture_instances(&matrix, self.blink_time, &params);
        let travel = self.blink_time / BLINK_PER_RADIAN;
        let spots = room::ceiling_spots(&lights, travel, self.settings.shadow_speed);
        let mut spot_data = [[0.0f32; 4]; 9];
        for (i, spot) in spots.iter().enumerate() {
            let direction = mesh::normalize3([
                spot.target[0] - spot.position[0],
                spot.target[1] - spot.position[1],
                spot.target[2] - spot.position[2],
            ]);
            spot_data[i * 3] = [spot.position[0], spot.position[1], spot.position[2], 1.0];
            spot_data[i * 3 + 1] = [direction[0], direction[1], direction[2], 0.0];
            spot_data[i * 3 + 2] = [
                spot.color[0] * spot.intensity,
                spot.color[1] * spot.intensity,
                spot.color[2] * spot.intensity,
                if self.settings.ceiling_shadows {
                    1.0
                } else {
                    0.0
                },
            ];
        }
        let (_eye, _target, view, projection) = self.camera();
        SceneFrame {
            view,
            projection,
            camera_position: self.camera().0,
            time: self.light_time,
            blink_seconds: travel,
            exposure: self.settings.exposure,
            floor: [
                self.settings.floor_roughness,
                self.settings.floor_roughness_max,
                self.settings.floor_texture_low,
                self.settings.floor_texture_high,
            ],
            spots: spot_data,
            tubes: lights,
            sculpture,
            contrast: self.settings.contrast,
            saturation: self.settings.saturation,
            bloom: self.settings.bloom + self.kick * 0.02,
            glow_radius: self.settings.glow_radius,
            delta: self.last_dt,
            particles: self.settings.particles,
            air_speed: self.settings.air_speed,
            air_turbulence: self.settings.air_turbulence,
            particle_brightness: self.settings.particle_brightness * (1.0 + self.mid * 0.5),
            particle_size: self.settings.particle_size,
        }
    }

    /// Upload the current frame.
    fn push_frame(&mut self) {
        let frame = self.frame();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.update(&frame);
        }
    }
}

impl Point10Scene for Tesseract {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.size = (ctx.width.max(1), ctx.height.max(1));
        self.gpu = Some(TesseractGpu::new(
            &ctx.device,
            &ctx.queue,
            self.size.0,
            self.size.1,
            ctx.target_format,
        ));
        self.push_frame();
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(self.size.0, self.size.1);
        }
        self.push_frame();
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        self.last_dt = frame_dt(dt);
        self.bass = Self::sanitize(audio.bands[0]).clamp(0.0, 2.0);
        self.mid = Self::sanitize(audio.bands[1]).clamp(0.0, 2.0);
        self.treble = Self::sanitize(audio.bands[2]).clamp(0.0, 2.0);
        self.kick = Self::sanitize(audio.beat_env).clamp(0.0, 1.5);
        let beats = Self::sanitize(audio.beat_phase).max(0.0);
        self.beat_clock = beats > 0.0;
        if self.settings.sync_bpm && self.beat_clock {
            // One key pose per `X` beats: the pose ease spans the whole group,
            // landing exactly on the next pose at each boundary.
            let poses = beats / self.settings.beats_per_change.max(1.0);
            self.time = (poses * data::POSE_INTERVAL).rem_euclid(POSE_LOOP_SECONDS);
        }
        self.advance(self.last_dt);
        self.push_frame();
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.render(encoder, target);
        }
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(TESSERACT_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, "mrdoob", "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::scenes::tesseract::data::{CEILING_Y, FLOOR_Y, SCULPTURE_SCALE};

    #[test]
    fn props_include_the_upstream_controls_and_the_levers() {
        let scene = Tesseract::new();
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
            "syncBpm",
            "beatsPerChange",
            "motion",
            "perspective",
            "autoOrbit",
            "orbitSpeed",
            "view",
            "color",
            "power",
            "radius",
            "illumination",
            "blinking",
            "blinkSpeed",
            "flicker",
            "floorRoughness",
            "bloom",
            "particles",
            "exposure",
            "contrast",
            "saturation",
            "pause",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(props.len(), 6 + TESSERACT_PROPS.len());
    }

    #[test]
    fn apply_props_sets_the_defaults_and_clamps_the_view() {
        let mut scene = Tesseract::new();
        scene.apply_props(|key| match key {
            "motion" => Some(0.0),
            "view" => Some(9.0),
            "color" => Some(2.0),
            "perspective" => Some(1.0),
            _ => None,
        });
        assert_eq!(scene.settings.motion, MotionMode::MultiAxisPoses);
        assert_eq!(scene.settings.view, 7);
        assert_eq!(scene.settings.color, data::ColorMode::Green);
        // Reading through the schema clamps to the declared range.
        assert!((scene.settings.perspective - MIN_PERSPECTIVE).abs() < 1e-6);
    }

    #[test]
    fn bpm_sync_changes_the_shape_every_beat_group() {
        let mut scene = Tesseract::new();
        scene.apply_props(|key| match key {
            "syncBpm" => Some(1.0),
            "beatsPerChange" => Some(4.0),
            // A missing bool reads as true; keep the scene running.
            "pause" => Some(0.0),
            _ => None,
        });
        let mut bridge = AudioBridge::new();
        bridge.beat_phase = 8.0;
        scene.update(1.0 / 60.0, &bridge);
        // Eight beats at four beats per change = two key-pose intervals.
        assert!((scene.time - 2.0 * data::POSE_INTERVAL).abs() < 1e-4);
        // Half a beat later the pose is partway through the third group.
        bridge.beat_phase = 10.0;
        scene.update(1.0 / 60.0, &bridge);
        assert!((scene.time - 2.5 * data::POSE_INTERVAL).abs() < 1e-4);
        // A different beats-per-change rescales the same beat clock.
        scene.apply_props(|key| match key {
            "beatsPerChange" => Some(2.0),
            "pause" => Some(0.0),
            _ => None,
        });
        scene.update(1.0 / 60.0, &bridge);
        assert!((scene.time - 5.0 * data::POSE_INTERVAL).abs() < 1e-4);
        // No tempo: the clock falls back to the free-running motion.
        bridge.beat_phase = 0.0;
        let before = scene.time;
        scene.update(0.05, &bridge);
        assert!(scene.time > before);
    }

    #[test]
    fn the_clock_advances_and_accumulates_travel() {
        let mut scene = Tesseract::new();
        let bridge = AudioBridge::new();
        scene.update(0.05, &bridge);
        assert!(scene.time > 0.0);
        assert!(scene.light_time > 0.0);
        assert!(scene.blink_time.is_finite());
        // Pause freezes the clock.
        let paused_time = scene.time;
        scene.settings.paused = true;
        scene.update(0.05, &bridge);
        assert!((scene.time - paused_time).abs() < 1e-6);
    }

    #[test]
    fn camera_keeps_the_installation_framed_for_wide_and_narrow_targets() {
        let mut scene = Tesseract::new();
        for (width, height) in [(1600u32, 900u32), (600, 900), (900, 900)] {
            scene.size = (width, height);
            let (eye, target, view, projection) = scene.camera();
            assert!(eye.iter().all(|v| v.is_finite()));
            assert!(target.iter().all(|v| v.is_finite()));
            assert!(view.iter().flatten().all(|v| v.is_finite()));
            assert!(projection.iter().flatten().all(|v| v.is_finite()));
            // The installation centre projects near the middle of the screen.
            let clip = crate::point10::scenes::cube_mesh::transform_point(
                &mat4_mul(&projection, &view),
                [0.0, data::FLOAT_HEIGHT, 0.0],
            );
            let ndc = [clip[0] / clip[3], clip[1] / clip[3]];
            assert!(ndc[0].abs() < 0.9 && ndc[1].abs() < 0.9, "{ndc:?}");
        }
    }

    #[test]
    fn the_scene_frame_fills_every_uniform_slot() {
        let scene = Tesseract::new();
        let frame = scene.frame();
        assert_eq!(frame.tubes.len(), 32);
        assert_eq!(frame.sculpture.tubes.len(), 32);
        assert_eq!(frame.sculpture.rings.len(), 128);
        let uniforms = frame.uniforms(960, 540);
        assert_eq!(uniforms.tube_count[0], 32);
        assert!(uniforms.view_proj.iter().flatten().all(|v| v.is_finite()));
        // Room bounds are respected by the emitters.
        for light in &frame.tubes {
            assert!((FLOOR_Y..CEILING_Y).contains(&light.start[1]));
            assert!((FLOOR_Y..CEILING_Y).contains(&light.end[1]));
        }
        assert_eq!(SCULPTURE_SCALE, 4.0);
    }

    #[test]
    fn meta_credits_the_upstream_author() {
        let meta = Tesseract::new().meta();
        assert_eq!(meta.name, NAME);
        assert_eq!(meta.author, "mrdoob");
        assert_eq!(meta.category, "3d-scenes");
    }

    #[test]
    fn renders_a_frame_on_the_gpu() {
        let Some((device, queue)) = crate::point10::test_support::gpu() else {
            return;
        };
        let mut scene = Tesseract::new();
        let mut context = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        context.resize(320, 180);
        scene.init(&mut context);
        // A resize after init rebuilds every size-dependent bind group.
        context.resize(160, 90);
        scene.resize(160, 90);
        scene.update(1.0 / 60.0, &AudioBridge::new());
        let target = crate::point10::test_support::TestTarget::new(&device, 160, 90);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        scene.render(&mut encoder, &target.view);
        queue.submit([encoder.finish()]);
        let pixels = target.read(&device, &queue);
        assert!(
            crate::point10::test_support::any_lit(&pixels),
            "the Tesseract frame is black"
        );
        scene.dispose();
    }

    /// Writes `target/tesseract-*.ppm` debug captures for visual comparison
    /// against the upstream page. Ignored by default; run with
    /// `cargo test -p modv-renderers capture_reference_frame -- --ignored`.
    #[test]
    #[ignore = "writes reference frames for manual visual comparison"]
    fn capture_reference_frame() {
        let Some((device, queue)) = crate::point10::test_support::gpu() else {
            return;
        };
        let width = 960u32;
        let height = 540u32;
        let capture = |label: &str,
                       setup: &dyn Fn(
            &mut TesseractSettings,
            Option<&mut crate::point10::scenes::tesseract::gpu::TesseractGpu>,
        )| {
            let mut scene = Tesseract::new();
            scene.settings.particles =
                matches!(label, "frame-3s" | "dust-dim" | "dust-long" | "dust-app");
            let mut context = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
            context.resize(width, height);
            scene.init(&mut context);
            setup(&mut scene.settings, scene.gpu.as_mut());
            let bridge = AudioBridge::new();
            let frames = if label == "frame-3s" || label == "dust-dim" {
                180
            } else {
                4
            };
            for _ in 0..frames {
                scene.update(1.0 / 60.0, &bridge);
            }
            let target = crate::point10::test_support::TestTarget::new(&device, width, height);
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            scene.render(&mut encoder, &target.view);
            queue.submit([encoder.finish()]);
            let pixels = target.read(&device, &queue);
            let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
            for pixel in pixels.chunks(4) {
                ppm.extend_from_slice(&pixel[0..3]);
            }
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../target/tesseract-{label}.ppm"));
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create the capture directory");
            }
            std::fs::write(&path, ppm).expect("write the reference frame");
            println!("wrote {}", path.display());
            scene.dispose();
        };
        capture("frame", &|_, _| {});
        capture("frame-3s", &|_, _| {});
        capture("dust-dim", &|settings, _| {
            settings.particle_brightness = 1.5;
        });
        capture("dust-long", &|_, _| {});
        capture("dust-app", &|_, _| {});
        capture("dim", &|settings, _| {
            settings.power = 5.0;
        });
        capture("unlit", &|settings, _| {
            settings.illumination = false;
        });
        capture("distant", &|settings, _| {
            settings.view = 7;
        });
        capture("floor", &|settings, _| {
            settings.view = 3;
        });
        capture("room-only", &|_, gpu| {
            if let Some(gpu) = gpu {
                gpu.skip_neon = true;
            }
        });
        capture("neon-only", &|_, gpu| {
            if let Some(gpu) = gpu {
                gpu.skip_room = true;
                gpu.debug_neon_only = true;
            }
        });
        capture("no-tubes", &|settings, _| {
            settings.power = 0.0;
        });
        capture("no-tube-lights", &|_, gpu| {
            if let Some(gpu) = gpu {
                gpu.skip_tube_lights = true;
            }
        });
        capture("no-spots", &|_, gpu| {
            if let Some(gpu) = gpu {
                gpu.skip_spots = true;
            }
        });
    }
}
