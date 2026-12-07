//! Bumpy Metaballs — a faithful port of Jaume Sánchez's MIT-licensed
//! [Bumpy Metaballs 2026](https://github.com/spite/bumpy-metaballs-2026).
//!
//! Metaballs are polygonised on the GPU with marching cubes, the surface is
//! bump-mapped without UVs and lit from a prefiltered HDR environment, a glass
//! shell draws its far and near walls over a blurred backdrop copy around an
//! inner core, occlusion and field-traced shadows composite, and the frame is
//! graded with bloom, chromatic aberration, ACES, grain, dither and FXAA.
//!
//! # Layout
//!
//! ```text
//! bumpy/
//!   mod.rs        this scene: props, look synchronisation, Point10Scene
//!   gpu.rs        the GPU resources, targets, bind groups and every pass
//!   shapes.rs     the shape catalogue (sdf.js)
//!   polyhedra.rs  the polyhedron WGSL generator (polyhedra.js)
//!   look.rs       the material look, presets and URL state (presets.js, urlState.js)
//!   blobs.rs      blob placement (blobMotion.js) and surfaceOffset
//!   light.rs      the environment's dominant light (sh.js)
//!   hdr.rs        Radiance RGBE decoding (RGBELoader)
//!   tri_table.rs  the marching cubes triangle table
//!   field.wgsl    the scalar field + blur (field.js, shapes.js)
//!   pyramid.wgsl  histopyramid base/reduce/budget (HistoPyramid.js)
//!   march.wgsl    the marching-cubes vertex shader (marchVs.js)
//!   surface.wgsl  the surface fragment shader (surfaceFs.js, common.js)
//!   background.wgsl the gradient backdrop (backgroundVs/Fs.js)
//!   ao*.wgsl      occlusion, resolve and composite (ao.js, aoResolve.js, aoComposite.js)
//!   copy/bloom/final/fxaa.wgsl  the post chain (Pipeline.js)
//!   env.wgsl      the environment prefilter (three's PMREMGenerator, reimplemented)
//! ```
//!
//! # Deviations
//!
//! * three's PMREM cubeUV atlas is reproduced as a real mipmapped cube map with
//!   the same GGX prefilter and a linear roughness-to-mip mapping.
//! * The histopyramid lives in a storage buffer and feeds an indirect draw, so
//!   the reference's asynchronous vertex-count readback (and its 1.25x + 1536
//!   headroom) is not needed.
//! * The field texture is `R32Float` sampled with manual trilinear filtering:
//!   WebGPU's baseline does not make 32-bit float textures filterable.
//! * Suzanne's baked model field is not imported (it needs the reference's OBJ
//!   subdivision and BVH baker); every other shape is present.
//! * Pointer-driven twists and the debug/term views are not exposed: the module
//!   has no pointer and the Inspector is the interface. Axis twists are props.
//! * The reference is a standalone explorer; the module adds an Orbit prop so
//!   the camera can move, and the six responsiveness levers feed it.

#![forbid(unsafe_code)]

pub mod blobs;
pub mod blue_noise;
pub mod gpu;
pub mod hdr;
pub mod light;
pub mod look;
pub mod polyhedra;
pub mod shapes;
pub mod tri_table;

use crate::point10::{Point10Scene, SceneContext, SceneMeta, SceneProp, scene_props_with_levers};

use look::Look;

/// Registry name.
pub const NAME: &str = "Bumpy Metaballs";

/// The camera: `PerspectiveCamera(90, aspect, 0.01, 100)` at
/// `(1.45, 0.39, 0)` looking at the origin.
pub const CAMERA_FOV_DEGREES: f32 = 90.0;
/// Near plane.
pub const CAMERA_NEAR: f32 = 0.01;
/// Far plane.
pub const CAMERA_FAR: f32 = 100.0;
/// Camera eye.
pub const CAMERA_EYE: [f32; 3] = [1.45, 0.39, 0.0];

/// The scene's own controls, after the six responsiveness levers.
pub const BUMPY_PROPS: &[SceneProp] = &[
    // The material look: one of the reference's fifty presets.
    SceneProp::float("look", "Look", 0.0, 0.0, 49.0, 1.0),
    // Geometry.
    SceneProp::float("resolution", "Resolution", 50.0, 20.0, 80.0, 1.0),
    SceneProp::float("coreResolution", "Core Resolution", 50.0, 20.0, 80.0, 1.0),
    SceneProp::float("blobs", "Blobs", 20.0, 1.0, 64.0, 1.0),
    SceneProp::float("motion", "Motion", 1.0, 0.0, 2.0, 1.0),
    SceneProp::float("isolation", "Isolation", 80.0, 20.0, 200.0, 1.0),
    SceneProp::float("coreIsolation", "Core Isolation", 170.0, 20.0, 300.0, 1.0),
    SceneProp::float("shape", "Shape", 0.0, 0.0, 21.0, 1.0),
    SceneProp::float("shapeSize", "Shape Size", 0.2, 0.0, 0.5, 0.005),
    SceneProp::float("shapeThickness", "Shape Thickness", 0.055, 0.0, 0.2, 0.001),
    SceneProp::float("shapeRounding", "Shape Rounding", 0.14, 0.0, 0.2, 0.001),
    SceneProp::float("shapeHeight", "Shape Height", 0.28, 0.0, 0.8, 0.005),
    SceneProp::float("shapeWidth", "Shape Width", 0.1, 0.0, 0.2, 0.001),
    SceneProp::float("shapeAngle", "Shape Angle", 252.0, 0.0, 360.0, 1.0),
    SceneProp::float("twist", "Twist", 0.0, 0.0, 2.0, 0.01),
    SceneProp::float("twistRadius", "Twist Radius", 0.28, 0.05, 0.5, 0.01),
    SceneProp::float("axisTwistX", "Axis Twist X", 0.0, -360.0, 360.0, 1.0),
    SceneProp::float("axisTwistY", "Axis Twist Y", 0.0, -360.0, 360.0, 1.0),
    SceneProp::float("axisTwistZ", "Axis Twist Z", 0.0, -360.0, 360.0, 1.0),
    SceneProp::float("smoothing", "Smoothing", 0.0, 0.0, 0.5, 0.01),
    SceneProp::float("speed", "Speed", 1.0, 0.0, 3.0, 0.01),
    SceneProp::boolean("blobsOn", "Blobs On", true),
    SceneProp::float("orbit", "Orbit", 0.0, 0.0, 1.0, 0.01),
    // Material overrides, applied on top of the selected look when edited.
    SceneProp::float("transmission", "Transmission", 1.0, 0.0, 1.0, 0.01),
    SceneProp::float("environment", "Environment", 0.0, 0.0, 5.0, 1.0),
    SceneProp::float("envIntensity", "Environment Intensity", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("roughness", "Roughness", 0.0, 0.0, 1.0, 0.01),
    SceneProp::float("metalness", "Metalness", 0.0, 0.0, 1.0, 0.01),
    SceneProp::float("exposure", "Exposure", 1.0, 0.2, 3.0, 0.01),
    SceneProp::float("bloom", "Bloom", 0.35, 0.0, 3.0, 0.01),
    SceneProp::float("aberration", "Aberration", 6.0, 0.0, 30.0, 0.1),
    SceneProp::float("vignette", "Vignette", 0.35, 0.0, 1.0, 0.01),
    SceneProp::float("grain", "Grain", 0.05, 0.0, 0.2, 0.001),
    SceneProp::float("aoStrength", "AO Strength", 3.0, 0.0, 10.0, 0.1),
    SceneProp::float("aoRadius", "AO Radius", 40.0, 4.0, 160.0, 1.0),
    SceneProp::boolean("farWall", "Far Wall", true),
    SceneProp::boolean("coreOcclusion", "Core Occlusion", true),
    SceneProp::boolean("fxaa", "FXAA", true),
];

/// Every prop name the scene reads, for the guard test.
pub fn prop_names() -> Vec<&'static str> {
    BUMPY_PROPS.iter().map(|prop| prop.name).collect()
}

/// The resolved prop values. Change-tracked: a field is pushed into the look
/// only when it differs from the previous frame, so selecting a preset resets
/// the look exactly like the reference's panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BumpyParams {
    pub look: f32,
    pub resolution: f32,
    pub core_resolution: f32,
    pub blobs: f32,
    pub motion: f32,
    pub isolation: f32,
    pub core_isolation: f32,
    pub shape: f32,
    pub shape_size: f32,
    pub shape_thickness: f32,
    pub shape_rounding: f32,
    pub shape_height: f32,
    pub shape_width: f32,
    pub shape_angle: f32,
    pub twist: f32,
    pub twist_radius: f32,
    pub axis_twist_x: f32,
    pub axis_twist_y: f32,
    pub axis_twist_z: f32,
    pub smoothing: f32,
    pub speed: f32,
    pub blobs_on: bool,
    pub orbit: f32,
    pub transmission: f32,
    pub environment: f32,
    pub env_intensity: f32,
    pub roughness: f32,
    pub metalness: f32,
    pub exposure: f32,
    pub bloom: f32,
    pub aberration: f32,
    pub vignette: f32,
    pub grain: f32,
    pub ao_strength: f32,
    pub ao_radius: f32,
    pub far_wall: bool,
    pub core_occlusion: bool,
    pub fxaa: bool,
}

impl Default for BumpyParams {
    fn default() -> Self {
        Self {
            look: 0.0,
            resolution: 50.0,
            core_resolution: 50.0,
            blobs: 20.0,
            motion: 1.0,
            isolation: 80.0,
            core_isolation: 170.0,
            shape: 0.0,
            shape_size: 0.2,
            shape_thickness: 0.055,
            shape_rounding: 0.14,
            shape_height: 0.28,
            shape_width: 0.1,
            shape_angle: 252.0,
            twist: 0.0,
            twist_radius: 0.28,
            axis_twist_x: 0.0,
            axis_twist_y: 0.0,
            axis_twist_z: 0.0,
            smoothing: 0.0,
            speed: 1.0,
            blobs_on: true,
            orbit: 0.0,
            transmission: 1.0,
            environment: 0.0,
            env_intensity: 1.0,
            roughness: 0.0,
            metalness: 0.0,
            exposure: 1.0,
            bloom: 0.35,
            aberration: 6.0,
            vignette: 0.35,
            grain: 0.05,
            ao_strength: 3.0,
            ao_radius: 40.0,
            far_wall: true,
            core_occlusion: true,
            fxaa: true,
        }
    }
}

impl BumpyParams {
    /// Resolve the prop bag against [`BUMPY_PROPS`] defaults and ranges.
    fn read(get: &mut dyn FnMut(&str) -> Option<f32>) -> Self {
        fn value(name: &str, get: &mut dyn FnMut(&str) -> Option<f32>) -> f32 {
            BUMPY_PROPS
                .iter()
                .find(|prop| prop.name == name)
                .map(|prop| prop.read(get(name)))
                .unwrap_or(0.0)
        }
        fn flag(name: &str, get: &mut dyn FnMut(&str) -> Option<f32>) -> bool {
            value(name, get) != 0.0
        }

        Self {
            look: value("look", get),
            resolution: value("resolution", get),
            core_resolution: value("coreResolution", get),
            blobs: value("blobs", get),
            motion: value("motion", get),
            isolation: value("isolation", get),
            core_isolation: value("coreIsolation", get),
            shape: value("shape", get),
            shape_size: value("shapeSize", get),
            shape_thickness: value("shapeThickness", get),
            shape_rounding: value("shapeRounding", get),
            shape_height: value("shapeHeight", get),
            shape_width: value("shapeWidth", get),
            shape_angle: value("shapeAngle", get),
            twist: value("twist", get),
            twist_radius: value("twistRadius", get),
            axis_twist_x: value("axisTwistX", get),
            axis_twist_y: value("axisTwistY", get),
            axis_twist_z: value("axisTwistZ", get),
            smoothing: value("smoothing", get),
            speed: value("speed", get),
            blobs_on: flag("blobsOn", get),
            orbit: value("orbit", get),
            transmission: value("transmission", get),
            environment: value("environment", get),
            env_intensity: value("envIntensity", get),
            roughness: value("roughness", get),
            metalness: value("metalness", get),
            exposure: value("exposure", get),
            bloom: value("bloom", get),
            aberration: value("aberration", get),
            vignette: value("vignette", get),
            grain: value("grain", get),
            ao_strength: value("aoStrength", get),
            ao_radius: value("aoRadius", get),
            far_wall: flag("farWall", get),
            core_occlusion: flag("coreOcclusion", get),
            fxaa: flag("fxaa", get),
        }
    }
}

/// The scene.
pub struct BumpyMetaballs {
    size: (u32, u32),
    time: f32,
    orbit_angle: f32,
    params: BumpyParams,
    look: Look,
    gpu: Option<gpu::Gpu>,
    grain_frame: f32,
}

impl BumpyMetaballs {
    /// A scene with the reference's startup look ("Blood Ice").
    pub fn new() -> Self {
        let mut look = Look::default();
        look.apply_preset(0);
        Self {
            size: (1, 1),
            time: 0.0,
            orbit_angle: 0.0,
            params: BumpyParams::default(),
            look,
            gpu: None,
            grain_frame: 0.0,
        }
    }

    /// The live look (used by tests and the GPU pass).
    pub fn current_look(&self) -> &Look {
        &self.look
    }

    /// Push a prop bag into the look.
    ///
    /// Geometry fields are always assigned (presets never carry them); the
    /// material overrides only when they changed, so a preset switch is not
    /// immediately undone by a stale slider value.
    pub fn apply_props(&mut self, mut get: impl FnMut(&str) -> Option<f32>) {
        let next = BumpyParams::read(&mut get);
        if next == self.params {
            return;
        }

        if next.look != self.params.look {
            self.look = Look::default();
            self.look.apply_preset(next.look as usize);
        }

        // Geometry.
        self.look.resolution = next.resolution;
        self.look.core_resolution = next.core_resolution;
        self.look.num_blobs = next.blobs;
        self.look.motion = next.motion as usize;
        self.look.isolation = next.isolation;
        self.look.core_isolation = next.core_isolation;
        self.look.shape = next.shape as u32;
        self.look.shape_size = next.shape_size;
        self.look.shape_thickness = next.shape_thickness;
        self.look.shape_rounding = next.shape_rounding;
        self.look.shape_height = next.shape_height;
        self.look.shape_width = next.shape_width;
        self.look.shape_angle = next.shape_angle;
        self.look.twist_strength = next.twist;
        self.look.twist_radius = next.twist_radius;
        self.look.axis_twist = [next.axis_twist_x, next.axis_twist_y, next.axis_twist_z];
        self.look.smoothing = next.smoothing;
        self.look.speed = next.speed;
        self.look.blobs_on = next.blobs_on;

        // Material overrides, only when edited.
        let previous = self.params;
        if next.transmission != previous.transmission {
            self.look.outer.transmission = next.transmission;
        }
        if next.environment != previous.environment {
            self.look.environment = next.environment as usize;
        }
        if next.env_intensity != previous.env_intensity {
            self.look.env_intensity = next.env_intensity;
        }
        if next.roughness != previous.roughness {
            self.look.outer.roughness = next.roughness;
        }
        if next.metalness != previous.metalness {
            self.look.outer.metalness = next.metalness;
        }
        if next.exposure != previous.exposure {
            self.look.post.exposure = next.exposure;
        }
        if next.bloom != previous.bloom {
            self.look.post.bloom = next.bloom;
        }
        if next.aberration != previous.aberration {
            self.look.post.aberration = next.aberration;
        }
        if next.vignette != previous.vignette {
            self.look.post.vignette = next.vignette;
        }
        if next.grain != previous.grain {
            self.look.post.grain = next.grain;
        }
        if next.ao_strength != previous.ao_strength {
            self.look.ao.strength = next.ao_strength;
        }
        if next.ao_radius != previous.ao_radius {
            self.look.ao.radius = next.ao_radius;
        }
        if next.far_wall != previous.far_wall {
            self.look.far_wall = next.far_wall;
        }
        if next.core_occlusion != previous.core_occlusion {
            self.look.core_occlusion = next.core_occlusion;
        }
        if next.fxaa != previous.fxaa {
            self.look.post.fxaa = next.fxaa;
        }

        self.params = next;
    }

    /// The camera for the current size and orbit.
    fn camera(&self) -> gpu::Camera {
        let (width, height) = self.size;
        let aspect = width.max(1) as f32 / height.max(1) as f32;
        let (sin, cos) = self.orbit_angle.sin_cos();
        let eye = [
            CAMERA_EYE[0] * cos + CAMERA_EYE[2] * sin,
            CAMERA_EYE[1],
            -CAMERA_EYE[0] * sin + CAMERA_EYE[2] * cos,
        ];
        gpu::Camera::new(eye, [0.0, 0.0, 0.0], aspect)
    }
}

impl Default for BumpyMetaballs {
    fn default() -> Self {
        Self::new()
    }
}

impl Point10Scene for BumpyMetaballs {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.gpu = Some(gpu::Gpu::new(
            &ctx.device,
            &ctx.queue,
            ctx.target_format,
            self.size,
            &self.look,
            ctx.assets_dir.as_deref(),
        ));
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(&self.look, self.size);
        }
    }

    fn update(&mut self, dt: f32, audio: &crate::point10::audio_bridge::AudioBridge) {
        let dt = crate::point10::frame_dt(dt);
        // `time += 0.0005 * speed * elapsed` with elapsed in milliseconds:
        // half a time unit per second at speed 1.
        self.time += 0.5 * self.look.speed * dt;
        let bass = audio.bands[0].clamp(0.0, 2.0);
        self.orbit_angle += dt * self.params.orbit * (0.25 + bass);
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let camera = self.camera();
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        gpu.render(
            encoder,
            target,
            &self.look,
            &camera,
            self.time,
            self.grain_frame,
        );
        self.grain_frame = (self.grain_frame + 1.0) % 1_048_576.0;
    }

    fn dispose(&mut self) {
        self.gpu = None;
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(BUMPY_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, "thespite", "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn props_expose_the_reference_controls() {
        let scene = BumpyMetaballs::new();
        let names: Vec<&str> = scene.props().iter().map(|prop| prop.name).collect();
        for name in [
            "gain",
            "smoothing",
            "bassGain",
            "midGain",
            "trebleGain",
            "useAgc",
            "look",
            "resolution",
            "shape",
            "transmission",
            "environment",
            "orbit",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        assert_eq!(names.len(), 6 + BUMPY_PROPS.len());
    }

    #[test]
    fn starts_on_blood_ice() {
        let scene = BumpyMetaballs::new();
        assert!((scene.current_look().outer.transmission - 1.0).abs() < 1e-6);
        assert_eq!(scene.current_look().environment, 0);
        assert_eq!(scene.current_look().outer.normal_map, 2);
    }

    #[test]
    fn selecting_a_look_replaces_the_material() {
        let mut scene = BumpyMetaballs::new();
        // Lagoon is preset index 1.
        scene.apply_props(|key| (key == "look").then_some(1.0));
        let mut lagoon = Look::default();
        lagoon.apply_preset(1);
        assert_eq!(scene.current_look().outer, lagoon.outer);
        assert_eq!(scene.current_look().post, lagoon.post);
        // Geometry props still win afterwards.
        scene.apply_props(|key| match key {
            "look" => Some(1.0),
            "resolution" => Some(64.0),
            _ => None,
        });
        assert_eq!(scene.current_look().resolution, 64.0);
    }

    #[test]
    fn editing_an_override_leaves_the_rest_of_the_preset() {
        let mut scene = BumpyMetaballs::new();
        scene.apply_props(|key| (key == "bloom").then_some(2.0));
        assert!((scene.current_look().post.bloom - 2.0).abs() < 1e-6);
        // Blood Ice's own bloom was 0.35, and the other fields stay untouched.
        assert!((scene.current_look().outer.blur_strength - 12.4).abs() < 1e-5);
    }

    #[test]
    fn default_params_match_the_reference_state() {
        let params = BumpyParams::default();
        assert_eq!(params.resolution, 50.0);
        assert_eq!(params.blobs, 20.0);
        assert_eq!(params.isolation, 80.0);
        assert_eq!(params.core_isolation, 170.0);
        assert!(params.blobs_on);
        assert!(params.far_wall);
    }

    #[test]
    fn renders_blood_ice_on_the_gpu() {
        use crate::point10::audio_bridge::{AudioBridge, BandPayload};
        use crate::point10::test_support::{TestTarget, any_lit, gpu};

        let Some((device, queue)) = gpu() else {
            return;
        };
        let size = 96;
        let mut scene = BumpyMetaballs::new();
        let mut context = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        context.resize(size, size);
        scene.init(&mut context);
        scene.resize(size, size);
        let target = TestTarget::new(&device, size, size);
        let mut bridge = AudioBridge::new();
        let payload = BandPayload::silent(44_100.0);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("bumpy-smoke"),
        });
        for _ in 0..2 {
            bridge.update(1.0 / 60.0, Some(&payload), &Default::default());
            scene.update(1.0 / 60.0, &bridge);
            scene.render(&mut encoder, &target.view);
        }
        queue.submit(Some(encoder.finish()));
        let pixels = target.read(&device, &queue);
        assert!(any_lit(&pixels));
    }

    #[test]
    fn meta_credits_the_author() {
        let meta = BumpyMetaballs::new().meta();
        assert_eq!(meta.name, NAME);
        assert_eq!(meta.author, "thespite");
        assert_eq!(meta.category, "3d-scenes");
    }
}
