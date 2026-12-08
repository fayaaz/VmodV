//! Cyber Spore — a faithful port of Jaume Sanchez's MIT-licensed Codevember
//! 2026 / 16 "Spore" (<https://spite.github.io/codevember-2026/16/>).
//!
//! The upstream is a WebGL2 colony: 512x512 grains simulated as a particle
//! system on the GPU, splatted into a coarse 64³ density field and a fine 128³
//! packing field, held together by clump bonds and a curl-noise current, and
//! shaded as ellipsoid impostors under a warm studio key. Air and light are
//! added afterwards: a volumetrically marched key beam with god rays, a warm
//! halo behind the colony, and dust/bokeh motes drawn after the depth of
//! field. The display chain is DOF -> bloom -> AgX -> FXAA.
//!
//! Unlike the older `Spore Grove` scene (mrdoob's Codevember 16 experiment,
//! a different author's take on the same day), this module is a direct port of
//! thespite's implementation; the two are independent and share nothing.
//!
//! # Layout
//!
//! ```text
//! spore/
//!   mod.rs        this file: props, settings, camera, GPU resources and the pass graph
//!   data.rs       the initial grain data (initialState/mulberry32), exact
//!   life.rs       pulses, sporulation, buds, colonies, springs, camera
//!   studio.rs     the procedural studio environment (cube map + SH9)
//!   simulation.wgsl  splats, blur, update, init/copy/lerp, per-grain light
//!   impostor.wgsl    grain impostor material + shadow variant
//!   atmosphere.wgsl  volumetric beam, god rays, upsample, halo, dust/bokeh
//!   post.wgsl        DOF, bloom, AgX final, FXAA, weighted copy
//! ```
//!
//! # Faithfulness notes
//!
//! * Every simulation texture is the source size: 512x512 grains, a 512x512
//!   coarse atlas (8x8 tiles of 64² slices) and a 2048x1024 fine atlas
//!   (16x8 tiles of 128² slices). The particle count only limits how many rows
//!   are drawn and simulated: any prefix of the initial data is a valid
//!   colony, exactly as upstream (`geometry.instanceCount`).
//! * The simulation is fixed-step (`STEP = 1/60`), at most four steps per
//!   rendered frame, with the drawn positions interpolated between the last
//!   two steps (`interpolate`). The default is one update substep per step
//!   (`ONE_PASS_DRAG = 0.875`); the `Substeps` prop reaches the source's
//!   `?substeps=` comparison path up to four.
//! * The shadow map is depth32float. WebGL stores window depth
//!   `(ndc.z + 1) / 2`; wgpu stores `ndc.z` in `[0, 1]`. The simulation's light
//!   shader keeps the source's `* 0.5 + 0.5` expression, so it receives a
//!   shadow matrix whose z row is `2 * P.z - P.w` (the same projective
//!   transform, re-expressed) and whose y row is negated (wgpu's render
//!   targets are top-left). The atmosphere reads wgpu depth directly and gets
//!   the untouched matrix. Both then compare exactly like the source.
//! * The light pass runs after this frame's shadow map instead of one frame
//!   behind; the eased per-grain light (`blend = 0.35`) keeps the look.
//! * MSAA and the depth prepass are omitted. The impostors depth-test and
//!   depth-write directly, and FXAA handles the edges.
//! * WebGPU's baseline `maxColorAttachmentBytesPerSample` is 32 bytes, so the
//!   source's four RGBA32F simulation outputs cannot share one pipeline. The
//!   update and init passes are split into two two-target passes
//!   (`fs_update_main`/`fs_update_aux`) that evaluate the identical shader
//!   body, giving bit-identical results at twice the pass cost.
//! * The fine splat's 2x2 point is two triangles; the cell corner comes from
//!   the fragment's place in the quad instead of a flat varying (flat would
//!   give the whole triangle one provoking vertex's corner).
//! * The upstream studio bake is reproduced analytically in [`studio`]:
//!   feathered key/fill panels, the cyc profile with its Lambertian bounce and
//!   the tinted surround, integrated into a cube map and SH9. It is the only
//!   non-procedural-looking input and carries the source's dark, warm mood.
//! * Pointer interaction (stir/puff/grab/attract) becomes the `Attract`
//!   prop's centreless default of zero: there is no pointer in a VJ render.
//!   The camera's idle orbit is kept through [`life::Life`].
//! * The source's sound design and its optional motion-blur pass are out of
//!   scope. The host's kick envelope and bass band drive the colony swell
//!   through [`life::Life::set_audio`], so the responsiveness levers reach it.
//! * Fixed steps inside one frame share the post-step controls. At 60 fps there
//!   is exactly one step per frame, so this only differs below that rate.

#![forbid(unsafe_code)]

pub mod data;
pub mod life;
pub mod studio;

use crate::point10::scenes::cube_mesh::{Mat4, look_at, mat4_mul, perspective};
use crate::point10::{
    Point10Scene, SceneContext, SceneMeta, SceneProp, frame_dt, read_scene_props,
    scene_props_with_levers,
};
use bytemuck::{Pod, Zeroable};
use life::{Life, SimControls, SimStep, SporeParams, linear_palette};
use wgpu::util::DeviceExt;

/// Registry name.
pub const NAME: &str = "Cyber Spore";

/// Module author, from the upstream repository (Jaume Sanchez / thespite).
pub const AUTHOR: &str = "thespite";

/// Upstream source, kept for notices and tests.
pub const SOURCE: &str = "https://spite.github.io/codevember-2026/16/";

/// The grain simulation is a fixed 512x512 grid (`SIZE` in spores.js).
pub const GRAIN_SIZE: u32 = data::SIZE as u32;

/// The largest usable grain count (`MAX_SPORES = SIZE * SIZE`).
pub const MAX_PARTICLES: u32 = (data::SIZE * data::SIZE) as u32;

/// Default particle count (the upstream `high` quality tier, 160000).
pub const DEFAULT_PARTICLES: f32 = 160_000.0;

/// The coarse density grid (`G = 64`, eight tiles to an axis).
pub const COARSE_GRID: u32 = 64;
/// Coarse atlas edge (`G * TILES`).
pub const COARSE_ATLAS: u32 = COARSE_GRID * 8;

/// The fine collision grid (`GF = 128`, 16x8 tiles).
pub const FINE_GRID: u32 = 128;
/// Fine atlas width (`GF * TFX`).
pub const FINE_ATLAS_WIDTH: u32 = FINE_GRID * 16;
/// Fine atlas height (`GF * TFY`).
pub const FINE_ATLAS_HEIGHT: u32 = FINE_GRID * 8;

/// Shadow map edge (the source's `high` tier).
pub const SHADOW_SIZE: u32 = 2048;

/// Airborne dust motes (`DUST` in atmosphere.js).
pub const DUST_COUNT: usize = 30_000;
/// Half-size of the dust box.
pub const DUST_BOX: f32 = 4.0;
/// Large out-of-focus motes (`BOKEH`).
pub const BOKEH_COUNT: usize = 1_400;
/// Half-size of the bokeh box.
pub const BOKEH_BOX: f32 = 7.0;

/// Camera field of view (`PerspectiveCamera(35, ...)`).
pub const CAMERA_FOV: f32 = 35.0;
/// Camera near plane.
pub const CAMERA_NEAR: f32 = 0.1;
/// Camera far plane.
pub const CAMERA_FAR: f32 = 100.0;

/// The scene's own controls, after the six responsiveness levers.
pub const SPORE_PROPS: &[SceneProp] = &[
    SceneProp::float(
        "spores",
        "Spores",
        DEFAULT_PARTICLES,
        10_000.0,
        MAX_PARTICLES as f32,
        1_000.0,
    ),
    SceneProp::float("size", "Size", 1.0, 0.5, 2.0, 0.01),
    SceneProp::float("palette", "Palette", 0.0, 0.0, 7.0, 1.0),
    SceneProp::float("crust", "Crust", 0.45, 0.0, 1.0, 0.01),
    SceneProp::float("translucency", "Translucency", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("detail", "Detail", 0.6, 0.0, 1.0, 0.01),
    SceneProp::float("wildness", "Wildness", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("colonies", "Colonies", 1.0, 1.0, 3.0, 1.0),
    SceneProp::float("sorting", "Sorting", 0.6, 0.0, 2.0, 0.01),
    SceneProp::float("speed", "Speed", 1.0, 0.1, 2.0, 0.01),
    SceneProp::float("pace", "Pace", 0.5, 0.05, 1.0, 0.01),
    SceneProp::float("flow", "Flow", 0.7, 0.0, 2.0, 0.01),
    SceneProp::float("turbulence", "Turbulence", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("scale", "Scale", 1.0, 0.4, 2.5, 0.01),
    SceneProp::float("cohesion", "Cohesion", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("bonds", "Bonds", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("tear", "Tear", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("pressure", "Pressure", 1.0, 0.2, 3.0, 0.01),
    SceneProp::float("collisions", "Collisions", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("drag", "Drag", 1.0, 0.1, 3.0, 0.01),
    SceneProp::float("breathe", "Pulse", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("sporulation", "Sporulation", 1.0, 0.0, 4.0, 0.01),
    SceneProp::float("budding", "Budding", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("halo", "Halo", 0.3, 0.0, 3.0, 0.01),
    SceneProp::float("beam", "Beam", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("haze", "Haze", 0.5, 0.0, 2.0, 0.01),
    SceneProp::float("dust", "Dust", 1.0, 0.0, 3.0, 0.01),
    SceneProp::float("focusBlur", "Depth of Field", 0.5, 0.0, 1.0, 0.01),
    SceneProp::float("focus", "Focus", -0.35, -1.0, 1.0, 0.01),
    SceneProp::float("cameraSpeed", "Camera Speed", 1.0, 0.2, 3.0, 0.01),
    SceneProp::float("spin", "Spin", 0.12, 0.0, 1.0, 0.01),
    SceneProp::float("substeps", "Update Substeps", 1.0, 1.0, 4.0, 1.0),
];

/// The fixed-step simulation can run at most four steps per rendered frame.
pub const MAX_STEPS: usize = 4;
/// The most bloom mips any resolution produces (Pipeline.js caps the chain at
/// seven levels).
pub const MAX_BLOOM_LEVELS: usize = 7;
/// The update pass can be repeated up to four times per step.
pub const MAX_SUBSTEPS: u32 = 4;

/// The source's one-pass drag compensation (`ONE_PASS_DRAG`).
pub const ONE_PASS_DRAG: f32 = 0.875;

// ---------------------------------------------------------------------------
// Uniform mirrors. Field order and padding match the WGSL declarations.
// ---------------------------------------------------------------------------

/// `SimUniforms` (simulation.wgsl): 672 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct SimUniforms {
    pub slice_offset: f32,
    pub weight: f32,
    pub grain_volume: f32,
    pub crust: f32,
    pub viscosity: f32,
    pub dt: f32,
    pub time: f32,
    pub flow_time: f32,
    pub turbulence: f32,
    pub scale: f32,
    pub pressure: f32,
    pub cohesion: f32,
    pub bond: f32,
    pub drag: f32,
    pub drag_scale: f32,
    pub centering: f32,
    pub tear: f32,
    pub heal: f32,
    pub rest_density: f32,
    pub pulse_amp: f32,
    pub pulse_focus: f32,
    pub pulse_rate: f32,
    pub burst_strength: f32,
    pub burst_radius: f32,
    pub pointer_radius: f32,
    pub pointer_force: f32,
    pub fine_pressure: f32,
    pub fine_rest: f32,
    pub spore_cone: f32,
    pub spore_chance: f32,
    pub step_id: f32,
    pub bud_neck: f32,
    pub bud_grow: f32,
    pub bud_pinch: f32,
    pub bud_pull: f32,
    pub bud_mark: f32,
    pub bud_clear: f32,
    pub recall: f32,
    pub sorting: f32,
    pub colonies: f32,
    pub grab_radius: f32,
    pub grab_mark: f32,
    pub grab_clear: f32,
    pub grab_pull: f32,
    pub attract: f32,
    pub fling: f32,
    pub alpha: f32,
    pub blend: f32,
    pub shadow_enabled: f32,
    pub radius: f32,
    pub translucency: f32,
    pub first: f32,
    pub offset: [f32; 3],
    pub _pad_offset: f32,
    pub axis: [f32; 3],
    pub _pad_axis: f32,
    pub pulse_dir: [f32; 3],
    pub _pad_pulse_dir: f32,
    pub burst_origin: [f32; 3],
    pub _pad_burst_origin: f32,
    pub burst_dir: [f32; 3],
    pub _pad_burst_dir: f32,
    pub burst_centre: [f32; 3],
    pub _pad_burst_centre: f32,
    pub ray_origin: [f32; 3],
    pub _pad_ray_origin: f32,
    pub ray_dir: [f32; 3],
    pub _pad_ray_dir: f32,
    pub ray_vel: [f32; 3],
    pub _pad_ray_vel: f32,
    pub spore_dir: [f32; 3],
    pub _pad_spore_dir: f32,
    pub bud_dir: [f32; 3],
    pub _pad_bud_dir: f32,
    pub bud_centre: [f32; 3],
    pub _pad_bud_centre: f32,
    pub grab_origin: [f32; 3],
    pub _pad_grab_origin: f32,
    pub grab_dir: [f32; 3],
    pub _pad_grab_dir: f32,
    pub grab_target: [f32; 3],
    pub _pad_grab_target: f32,
    pub attract_point: [f32; 3],
    pub _pad_attract_point: f32,
    pub light_direction: [f32; 3],
    pub _pad_light_direction: f32,
    pub shadow_map_size: [f32; 2],
    pub _pad_shadow_map_size: [f32; 2],
    pub colony_matrix: [[f32; 4]; 4],
    pub shadow_matrix: [[f32; 4]; 4],
    /// `array<vec3f, 3>`: each element occupies a 16-byte slot, so the last
    /// float of every slot stays zero.
    pub centres: [f32; 12],
}

/// `ImpostorUniforms` (impostor.wgsl): 688 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ImpostorUniforms {
    pub model: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
    pub projection: [[f32; 4]; 4],
    pub env_rotation: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub resolution: [f32; 4],
    pub size_transition: [f32; 4],
    pub colonies: [f32; 4],
    pub look: [f32; 4],
    pub motion: [f32; 4],
    pub roughness: [f32; 4],
    pub light_direction: [f32; 4],
    pub light_color: [f32; 4],
    pub environment: [f32; 4],
    pub ambient: [f32; 4],
    pub ao_color: [f32; 4],
    pub crust_color: [f32; 4],
    pub crust_color2: [f32; 4],
    pub core_color: [f32; 4],
    pub prev_crust_color: [f32; 4],
    pub prev_crust_color2: [f32; 4],
    pub prev_core_color: [f32; 4],
    pub sh_irradiance: [[f32; 4]; 9],
}

impl Default for ImpostorUniforms {
    fn default() -> Self {
        Self {
            model: identity4(),
            view: identity4(),
            projection: identity4(),
            env_rotation: identity4(),
            camera_position: [0.0; 4],
            resolution: [1.0, 1.0, 0.0, 0.0],
            size_transition: [data::GRAIN as f32, data::GRAIN as f32, 100.0, 100.0],
            colonies: [0.5, 0.5, 1.0, 1.0],
            look: [0.0, 1.0, 0.6, 0.5],
            motion: [1.0, 0.0, 0.0, 0.0],
            roughness: [0.68, 0.55, 0.0, 0.0],
            light_direction: [
                studio::KEY_DIRECTION[0],
                studio::KEY_DIRECTION[1],
                studio::KEY_DIRECTION[2],
                0.490_4,
            ],
            light_color: [1.0, 1.0, 1.0, 1.0],
            environment: [0.0, 1.0, 0.0, 1.0],
            ambient: [1.0, 0.0, 0.0, 0.0],
            ao_color: [0.0, 0.0, 0.0, 0.0],
            crust_color: [1.0, 0.0, 0.0, 0.0],
            crust_color2: [1.0, 0.0, 0.0, 0.0],
            core_color: [0.0, 0.0, 0.0, 0.0],
            prev_crust_color: [1.0, 0.0, 0.0, 0.0],
            prev_crust_color2: [1.0, 0.0, 0.0, 0.0],
            prev_core_color: [0.0, 0.0, 0.0, 0.0],
            sh_irradiance: [[0.0; 4]; 9],
        }
    }
}

/// `AtmosphereUniforms` (atmosphere.wgsl): 432 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AtmosphereUniforms {
    pub projection_inverse: [[f32; 4]; 4],
    pub camera_world: [[f32; 4]; 4],
    pub shadow_matrix: [[f32; 4]; 4],
    pub view_projection: [[f32; 4]; 4],
    pub camera_position: [f32; 4],
    pub light_direction: [f32; 4],
    pub centre: [f32; 4],
    pub beam_centre: [f32; 4],
    pub beam_color: [f32; 4],
    pub resolution: [f32; 4],
    pub lens: [f32; 4],
    pub lighting: [f32; 4],
    pub sun_uv: [f32; 4],
    pub halo: [f32; 4],
    pub halo_color: [f32; 4],
}

impl Default for AtmosphereUniforms {
    fn default() -> Self {
        Self {
            projection_inverse: identity4(),
            camera_world: identity4(),
            shadow_matrix: identity4(),
            view_projection: identity4(),
            camera_position: [0.0; 4],
            light_direction: [0.0, 1.0, 0.0, 0.0],
            centre: [0.0, 0.0, 0.0, 1.4],
            beam_centre: [0.0; 4],
            beam_color: [1.0, 0.9, 0.75, 1.1],
            resolution: [1.0, 1.0, 1.0, 1.0],
            lens: [1.0, 5.0, 0.0, 5.0],
            lighting: [0.005, 1.0, 1.5, 2.5],
            sun_uv: [0.5, 0.5, 1.0, 0.0],
            halo: [0.5, 0.5, 0.3, 1.0],
            halo_color: [0.0; 4],
        }
    }
}

/// `DofUniforms` (post.wgsl): 32 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DofUniforms {
    pub camera_near: f32,
    pub camera_far: f32,
    pub focus: f32,
    pub aperture: f32,
    pub max_coc: f32,
    pub _pad: [f32; 3],
}

/// `DofTileUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DofTileUniforms {
    pub tile: i32,
    pub _pad: [i32; 3],
}

/// `DofDilateUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DofDilateUniforms {
    pub reach: i32,
    pub _pad: [i32; 3],
}

/// `DofGatherUniforms`: 32 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DofGatherUniforms {
    pub resolution: [f32; 2],
    pub tile: i32,
    pub max_samples: i32,
    pub density: f32,
    pub _pad: [f32; 3],
}

/// `DofAccumulateUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct DofAccumulateUniforms {
    pub weight: f32,
    pub _pad: [f32; 3],
}

/// `BloomDownUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct BloomDownUniforms {
    pub texel: [f32; 2],
    pub karis: f32,
    pub clamp_max: f32,
}

/// `BloomUpUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct BloomUpUniforms {
    pub texel: [f32; 2],
    pub radius: f32,
    pub _pad: f32,
}

/// `FinalUniforms`: 64 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct FinalUniforms {
    pub exposure: f32,
    pub bloom_strength: f32,
    pub bloom_scale: f32,
    pub vignette: f32,
    pub grain: f32,
    pub aberration: f32,
    pub saturation: f32,
    pub contrast: f32,
    pub frame: f32,
    pub display_p3: f32,
    pub clip_warning: f32,
    pub camera_near: f32,
    pub camera_far: f32,
    pub is_ortho: f32,
    pub tonemapper: u32,
    pub debug_view: i32,
}

/// `CopyUniforms`: 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct CopyUniforms {
    pub weight: f32,
    pub _pad: [f32; 3],
}

const fn identity4() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// Build the uniform mirror for one simulation pass from the CPU life state.
#[allow(clippy::too_many_arguments)]
fn sim_uniforms(
    step: &SimStep,
    count: u32,
    grain: f32,
    colony_matrix: [[f32; 4]; 4],
    shadow_matrix: [[f32; 4]; 4],
    shadow_map_size: [f32; 2],
    shadow_enabled: bool,
) -> SimUniforms {
    let c: SimControls = step.controls;
    let cell = (2.0 * 2.2) / COARSE_GRID as f32;
    let volume = 4.0 / 3.0 * std::f32::consts::PI;
    SimUniforms {
        slice_offset: 0.0,
        weight: volume / (count as f32 * cell * cell * cell),
        grain_volume: (4.0 / 3.0 * std::f32::consts::PI * grain * grain * grain)
            / (0.026_562_5_f32).powi(3),
        crust: c.crust,
        viscosity: 12.0,
        dt: step.dt,
        time: step.sim_time,
        flow_time: step.flow_time,
        turbulence: c.turbulence,
        scale: c.scale,
        pressure: c.pressure,
        cohesion: c.cohesion,
        bond: c.bond,
        drag: c.drag,
        drag_scale: ONE_PASS_DRAG,
        centering: 1.5,
        tear: c.tear,
        heal: 0.5,
        rest_density: 1.0,
        pulse_amp: c.pulse_amp,
        pulse_focus: c.pulse_focus,
        pulse_rate: c.pulse_rate,
        burst_strength: 0.0,
        burst_radius: 0.3,
        pointer_radius: 0.25,
        pointer_force: 0.0,
        fine_pressure: c.fine_pressure,
        fine_rest: 0.35,
        spore_cone: c.spore_cone,
        spore_chance: c.spore_chance,
        step_id: c.step_id,
        bud_neck: c.bud_neck,
        bud_grow: c.bud_grow,
        bud_pinch: c.bud_pinch,
        bud_pull: 3.0,
        bud_mark: c.bud_mark,
        bud_clear: c.bud_clear,
        recall: 12.0,
        sorting: c.sorting,
        colonies: c.colonies,
        grab_radius: 0.22,
        grab_mark: 0.0,
        grab_clear: 0.0,
        grab_pull: 0.0,
        attract: 0.0,
        fling: 0.0,
        alpha: 1.0,
        blend: 1.0,
        shadow_enabled: if shadow_enabled { 1.0 } else { 0.0 },
        radius: grain,
        translucency: 0.5,
        first: 0.0,
        offset: c.offset,
        _pad_offset: 0.0,
        axis: [0.0; 3],
        _pad_axis: 0.0,
        pulse_dir: c.pulse_dir,
        _pad_pulse_dir: 0.0,
        burst_origin: [0.0; 3],
        _pad_burst_origin: 0.0,
        burst_dir: [0.0, 0.0, -1.0],
        _pad_burst_dir: 0.0,
        burst_centre: [0.0; 3],
        _pad_burst_centre: 0.0,
        ray_origin: [0.0, 0.0, 100.0],
        _pad_ray_origin: 0.0,
        ray_dir: [0.0, 0.0, -1.0],
        _pad_ray_dir: 0.0,
        ray_vel: [0.0; 3],
        _pad_ray_vel: 0.0,
        spore_dir: c.spore_dir,
        _pad_spore_dir: 0.0,
        bud_dir: c.bud_dir,
        _pad_bud_dir: 0.0,
        bud_centre: c.bud_centre,
        _pad_bud_centre: 0.0,
        grab_origin: [0.0; 3],
        _pad_grab_origin: 0.0,
        grab_dir: [0.0, 0.0, -1.0],
        _pad_grab_dir: 0.0,
        grab_target: [0.0; 3],
        _pad_grab_target: 0.0,
        attract_point: [0.0; 3],
        _pad_attract_point: 0.0,
        light_direction: studio::KEY_DIRECTION,
        _pad_light_direction: 0.0,
        shadow_map_size,
        _pad_shadow_map_size: [0.0; 2],
        colony_matrix,
        shadow_matrix,
        centres: [
            c.centres[0][0],
            c.centres[0][1],
            c.centres[0][2],
            0.0,
            c.centres[1][0],
            c.centres[1][1],
            c.centres[1][2],
            0.0,
            c.centres[2][0],
            c.centres[2][1],
            c.centres[2][2],
            0.0,
        ],
    }
}

/// The scene's own CPU configuration that is not part of [`life::Life`].
#[derive(Clone, Copy, Debug)]
pub struct SporeSettings {
    pub palette: usize,
    pub substeps: u32,
}

impl Default for SporeSettings {
    fn default() -> Self {
        Self {
            palette: 0,
            substeps: 1,
        }
    }
}

/// Apply the particle/look/body/motion/camera props to a parameter set.
fn apply_params(params: &mut SporeParams, settings: &mut SporeSettings, values: &[(&str, f32)]) {
    for &(key, value) in values {
        match key {
            "palette" => settings.palette = value.round().clamp(0.0, 7.0) as usize,
            "substeps" => settings.substeps = (value.round() as u32).clamp(1, MAX_SUBSTEPS),
            "spores" => params.spores = value.clamp(10_000.0, MAX_PARTICLES as f32),
            "size" => params.size = value,
            "crust" => params.crust = value,
            "translucency" => params.translucency = value,
            "detail" => params.detail = value,
            "wildness" => params.wildness = value,
            "colonies" => params.colonies = value.round().clamp(1.0, 3.0),
            "sorting" => params.sorting = value,
            "speed" => params.speed = value,
            "pace" => params.pace = value,
            "flow" => params.flow = value,
            "turbulence" => params.turbulence = value,
            "scale" => params.scale = value,
            "cohesion" => params.cohesion = value,
            "bonds" => params.bonds = value,
            "tear" => params.tear = value,
            "pressure" => params.pressure = value,
            "collisions" => params.collisions = value,
            "drag" => params.drag = value,
            "breathe" => params.breathe = value,
            "sporulation" => params.sporulation = value,
            "budding" => params.budding = value,
            "halo" => params.halo = value,
            "beam" => params.beam = value,
            "haze" => params.haze = value,
            "dust" => params.dust = value,
            "focusBlur" => params.focus_blur = value,
            "focus" => params.focus = value,
            "cameraSpeed" => params.camera_speed = value,
            "spin" => params.spin = value,
            _ => {}
        }
    }
}

/// The Spore scene. GPU work lives in [`SporeGpu`] and is built in
/// [`Point10Scene::init`].
pub struct Spore {
    size: (u32, u32),
    settings: SporeSettings,
    life: Life,
    gpu: Option<SporeGpu>,
    /// Fixed steps run by the last [`Point10Scene::update`], for the GPU.
    pending_steps: Vec<SimStep>,
    /// Interpolation fraction between the last two steps.
    alpha: f32,
    last_dt: f32,
    frame: u64,
    /// The Wildness value last pushed into the physics springs. The source
    /// only re-derives the physics when the Wildness slider changes, so the
    /// individual controls stay authoritative in between.
    last_wildness: Option<f32>,
}

impl Default for Spore {
    fn default() -> Self {
        Self::new()
    }
}

impl Spore {
    /// Create the scene. GPU resources are built in [`Point10Scene::init`].
    pub fn new() -> Self {
        Self {
            size: (1, 1),
            settings: SporeSettings::default(),
            life: Life::new(0x5eed16),
            gpu: None,
            pending_steps: Vec::with_capacity(MAX_STEPS),
            alpha: 1.0,
            last_dt: 0.0,
            frame: 0,
            last_wildness: Some(SporeParams::default().wildness),
        }
    }

    /// Apply the resolved modV props.
    pub fn apply_props(&mut self, mut props: impl FnMut(&str) -> Option<f32>) {
        let values = read_scene_props(SPORE_PROPS, &mut props);
        apply_params(&mut self.life.params, &mut self.settings, &values);
        // Wildness re-derives the physics controls exactly like the slider,
        // but only when it actually changes.
        let wildness = self.life.params.wildness;
        if self.last_wildness != Some(wildness) {
            self.life.set_wildness(wildness);
            self.last_wildness = Some(wildness);
        }
    }

    /// The number of grains drawn and simulated for the current props.
    pub fn particle_count(&self) -> u32 {
        let count = self.life.params.spores.round();
        if !count.is_finite() {
            return DEFAULT_PARTICLES as u32;
        }
        (count.max(1.0) as u32).min(MAX_PARTICLES)
    }

    /// The camera for this frame: eye, target, view and projection.
    pub fn camera(&self) -> ([f32; 3], [f32; 3], Mat4, Mat4) {
        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let (eye, target) = self.life.camera(aspect);
        let view = look_at(eye, target, [0.0, 1.0, 0.0]);
        let projection = perspective(CAMERA_FOV.to_radians(), aspect, CAMERA_NEAR, CAMERA_FAR);
        (eye, target, view, projection)
    }
}

impl Point10Scene for Spore {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.size = (ctx.width.max(1), ctx.height.max(1));
        self.life.fit_view(self.size.0 as f32 / self.size.1 as f32);
        self.gpu = Some(SporeGpu::new(
            &ctx.device,
            &ctx.queue,
            self.size.0,
            self.size.1,
            ctx.target_format,
        ));
        self.pending_steps.clear();
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        self.life
            .fit_view(self.size.0 as f32 / self.size.1.max(1) as f32);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.resize(self.size.0, self.size.1);
        }
    }

    fn update(&mut self, dt: f32, audio: &crate::point10::audio_bridge::AudioBridge) {
        self.last_dt = frame_dt(dt);
        // Music response: the kick envelope and bass band ride the scene's own
        // pulse mechanism, which expands each colony from its centre of mass.
        if audio.has_audio {
            self.life.set_audio(audio.bands[0], audio.beat_env);
        } else {
            self.life.set_audio(0.0, 0.0);
        }
        self.frame += 1;
        let advance = self.life.advance(self.last_dt);
        self.alpha = advance.alpha;
        // `Life::advance` already ran the fixed steps on the CPU side. The GPU
        // replays the same number of update passes with the post-step controls;
        // the step ids are reconstructed so each pass keeps its own random draw.
        self.pending_steps.clear();
        let steps = advance.steps.min(MAX_STEPS as u32);
        let controls = self.life.controls();
        for i in 0..steps {
            let mut controls = controls;
            // One-shot events only happened on the last step; keep them there.
            if i + 1 < steps {
                controls.spore_chance = 0.0;
                controls.bud_mark = 0.0;
                controls.bud_clear = 0.0;
            }
            self.pending_steps.push(SimStep {
                dt: life::STEP,
                sim_time: self.life.sim_time - (steps - 1 - i) as f32 * life::STEP,
                flow_time: self.life.flow_time,
                controls,
            });
        }
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        if self.gpu.is_none() {
            return;
        }
        let (eye, target_point, view, projection) = self.camera();
        let colony_matrix = self.life.colony_matrix();
        let palette = linear_palette(life::PALETTES[self.settings.palette.min(7)].0);
        let controls = self.life.controls();
        let crust = controls.crust;
        let frame = FrameData {
            view,
            projection,
            eye,
            target: target_point,
            colony_matrix,
            palette,
            controls,
            steps: &self.pending_steps,
            alpha: self.alpha,
            count: self.particle_count(),
            grain: controls.spore_size,
            substeps: self.settings.substeps,
            dt: self.last_dt,
            frame: self.frame as f32,
            crust,
            detail: self.life.params.detail,
            translucency: self.life.params.translucency,
            halo: self.life.params.halo,
            beam: self.life.params.beam,
            haze: self.life.params.haze,
            dust: self.life.params.dust,
            blur: self.life.params.blur,
            focus_blur: self.life.params.focus_blur,
            focus: self.life.focus_distance(),
        };
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.render(encoder, target, &frame);
        }
    }

    fn dispose(&mut self) {
        self.gpu = None;
        self.pending_steps.clear();
    }

    fn props(&self) -> Vec<SceneProp> {
        scene_props_with_levers(SPORE_PROPS)
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_scene_with_author(NAME, AUTHOR, "3d-scenes")
    }
}

/// Everything one frame needs that lives on the CPU side.
struct FrameData<'a> {
    view: [[f32; 4]; 4],
    projection: [[f32; 4]; 4],
    eye: [f32; 3],
    target: [f32; 3],
    colony_matrix: [[f32; 4]; 4],
    palette: [[f32; 3]; 3],
    controls: SimControls,
    steps: &'a [SimStep],
    alpha: f32,
    count: u32,
    grain: f32,
    substeps: u32,
    dt: f32,
    frame: f32,
    crust: f32,
    detail: f32,
    translucency: f32,
    halo: f32,
    beam: f32,
    haze: f32,
    dust: f32,
    blur: f32,
    focus_blur: f32,
    focus: f32,
}

// ---------------------------------------------------------------------------
// Small wgpu helpers
// ---------------------------------------------------------------------------

const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SIM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
const FIELD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const FINE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const LIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const LDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const ATTACHMENT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);

/// A texture and its default view.
struct Target {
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
        usage: wgpu::TextureUsages,
    ) -> Self {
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
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view }
    }

    fn cube(
        device: &wgpu::Device,
        label: &str,
        size: u32,
        mips: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(label),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            base_mip_level: 0,
            mip_level_count: Some(mips),
            base_array_layer: 0,
            array_layer_count: Some(6),
            ..Default::default()
        });
        Self { texture, view }
    }
}

/// The four MRT textures of one simulation state (position, velocity, bond
/// health, spore state).
struct SimSet {
    pos: Target,
    vel: Target,
    bond: Target,
    state: Target,
}

impl SimSet {
    fn new(device: &wgpu::Device, label: &str) -> Self {
        let usage = ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        Self {
            pos: Target::new(
                device,
                &format!("{label}-pos"),
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                usage,
            ),
            vel: Target::new(
                device,
                &format!("{label}-vel"),
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                usage,
            ),
            bond: Target::new(
                device,
                &format!("{label}-bond"),
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                usage,
            ),
            state: Target::new(
                device,
                &format!("{label}-state"),
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                usage,
            ),
        }
    }
}

/// One bloom mip: the downsample and the tent-upsampled result above it.
struct BloomLevel {
    down: Target,
    up: Target,
    width: u32,
    height: u32,
}

/// Every screen-sized target, rebuilt on resize.
struct ScreenTargets {
    hdr: Target,
    depth: Target,
    halo: Target,
    atmosphere: Target,
    after: Target,
    scatter: Target,
    rays: Target,
    dof_half_color: Target,
    dof_tiles: Target,
    dof_reach: Target,
    dof_blur: Target,
    dof_output: Target,
    bloom: Vec<BloomLevel>,
    final_ldr: Target,
}

impl ScreenTargets {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let half = ((width / 2).max(1), (height / 2).max(1));
        let dof_half = (width.div_ceil(2), height.div_ceil(2));
        let tiles = (dof_half.0.div_ceil(8), dof_half.1.div_ceil(8));
        let mut bloom = Vec::new();
        let mut bloom_width = width;
        let mut bloom_height = height;
        for _ in 0..7 {
            bloom_width = (bloom_width / 2).max(1);
            bloom_height = (bloom_height / 2).max(1);
            bloom.push(BloomLevel {
                down: Target::new(
                    device,
                    "spore-bloom-down",
                    bloom_width,
                    bloom_height,
                    HDR_FORMAT,
                    ATTACHMENT,
                ),
                up: Target::new(
                    device,
                    "spore-bloom-up",
                    bloom_width,
                    bloom_height,
                    HDR_FORMAT,
                    ATTACHMENT,
                ),
                width: bloom_width,
                height: bloom_height,
            });
            if bloom_width.min(bloom_height) <= 8 {
                break;
            }
        }
        Self {
            hdr: Target::new(device, "spore-hdr", width, height, HDR_FORMAT, ATTACHMENT),
            depth: Target::new(
                device,
                "spore-depth",
                width,
                height,
                DEPTH_FORMAT,
                ATTACHMENT,
            ),
            halo: Target::new(device, "spore-halo", width, height, HDR_FORMAT, ATTACHMENT),
            atmosphere: Target::new(
                device,
                "spore-atmosphere",
                width,
                height,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            after: Target::new(device, "spore-after", width, height, HDR_FORMAT, ATTACHMENT),
            scatter: Target::new(
                device,
                "spore-scatter",
                half.0,
                half.1,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            rays: Target::new(device, "spore-rays", half.0, half.1, HDR_FORMAT, ATTACHMENT),
            dof_half_color: Target::new(
                device,
                "spore-dof-half",
                dof_half.0,
                dof_half.1,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            dof_tiles: Target::new(
                device,
                "spore-dof-tiles",
                tiles.0,
                tiles.1,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            dof_reach: Target::new(
                device,
                "spore-dof-reach",
                tiles.0,
                tiles.1,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            dof_blur: Target::new(
                device,
                "spore-dof-blur",
                dof_half.0,
                dof_half.1,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            dof_output: Target::new(
                device,
                "spore-dof-output",
                width,
                height,
                HDR_FORMAT,
                ATTACHMENT,
            ),
            bloom,
            final_ldr: Target::new(device, "spore-final", width, height, LDR_FORMAT, ATTACHMENT),
        }
    }
}

fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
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

fn texture_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn comparison_sampler_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
        count: None,
    }
}

fn color_target(
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

const ADDITIVE: wgpu::BlendState = wgpu::BlendState {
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

#[allow(clippy::too_many_arguments)]
fn render_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    vertex_entry: &str,
    fragment_entry: &str,
    targets: &[Option<wgpu::ColorTargetState>],
    depth: Option<wgpu::DepthStencilState>,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    topology: wgpu::PrimitiveTopology,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vertex_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: depth,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn depth_state(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

// ---------------------------------------------------------------------------
// Matrices
// ---------------------------------------------------------------------------

fn transform_point(matrix: &[[f32; 4]; 4], point: [f32; 3]) -> [f32; 4] {
    let mut out = [0.0_f32; 4];
    for (row, value) in out.iter_mut().enumerate() {
        *value = matrix[0][row] * point[0]
            + matrix[1][row] * point[1]
            + matrix[2][row] * point[2]
            + matrix[3][row];
    }
    out
}

/// General 4x4 inverse (column-major, the layout the shaders use).
fn invert4(m: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut inv = [[0.0f32; 4]; 4];
    inv[0][0] =
        m[1][1] * m[2][2] * m[3][3] - m[1][1] * m[2][3] * m[3][2] - m[2][1] * m[1][2] * m[3][3]
            + m[2][1] * m[1][3] * m[3][2]
            + m[3][1] * m[1][2] * m[2][3]
            - m[3][1] * m[1][3] * m[2][2];
    inv[1][0] =
        -m[1][0] * m[2][2] * m[3][3] + m[1][0] * m[2][3] * m[3][2] + m[2][0] * m[1][2] * m[3][3]
            - m[2][0] * m[1][3] * m[3][2]
            - m[3][0] * m[1][2] * m[2][3]
            + m[3][0] * m[1][3] * m[2][2];
    inv[2][0] =
        m[1][0] * m[2][1] * m[3][3] - m[1][0] * m[2][3] * m[3][1] - m[2][0] * m[1][1] * m[3][3]
            + m[2][0] * m[1][3] * m[3][1]
            + m[3][0] * m[1][1] * m[2][3]
            - m[3][0] * m[1][3] * m[2][1];
    inv[3][0] =
        -m[1][0] * m[2][1] * m[3][2] + m[1][0] * m[2][2] * m[3][1] + m[2][0] * m[1][1] * m[3][2]
            - m[2][0] * m[1][2] * m[3][1]
            - m[3][0] * m[1][1] * m[2][2]
            + m[3][0] * m[1][2] * m[2][1];
    inv[0][1] =
        -m[0][1] * m[2][2] * m[3][3] + m[0][1] * m[2][3] * m[3][2] + m[2][1] * m[0][2] * m[3][3]
            - m[2][1] * m[0][3] * m[3][2]
            - m[3][1] * m[0][2] * m[2][3]
            + m[3][1] * m[0][3] * m[2][2];
    inv[1][1] =
        m[0][0] * m[2][2] * m[3][3] - m[0][0] * m[2][3] * m[3][2] - m[2][0] * m[0][2] * m[3][3]
            + m[2][0] * m[0][3] * m[3][2]
            + m[3][0] * m[0][2] * m[2][3]
            - m[3][0] * m[0][3] * m[2][2];
    inv[2][1] =
        -m[0][0] * m[2][1] * m[3][3] + m[0][0] * m[2][3] * m[3][1] + m[2][0] * m[0][1] * m[3][3]
            - m[2][0] * m[0][3] * m[3][1]
            - m[3][0] * m[0][1] * m[2][3]
            + m[3][0] * m[0][3] * m[2][1];
    inv[3][1] =
        m[0][0] * m[2][1] * m[3][2] - m[0][0] * m[2][2] * m[3][1] - m[2][0] * m[0][1] * m[3][2]
            + m[2][0] * m[0][2] * m[3][1]
            + m[3][0] * m[0][1] * m[2][2]
            - m[3][0] * m[0][2] * m[2][1];
    inv[0][2] =
        m[0][1] * m[1][2] * m[3][3] - m[0][1] * m[1][3] * m[3][2] - m[1][1] * m[0][2] * m[3][3]
            + m[1][1] * m[0][3] * m[3][2]
            + m[3][1] * m[0][2] * m[1][3]
            - m[3][1] * m[0][3] * m[1][2];
    inv[1][2] =
        -m[0][0] * m[1][2] * m[3][3] + m[0][0] * m[1][3] * m[3][2] + m[1][0] * m[0][2] * m[3][3]
            - m[1][0] * m[0][3] * m[3][2]
            - m[3][0] * m[0][2] * m[1][3]
            + m[3][0] * m[0][3] * m[1][2];
    inv[2][2] =
        m[0][0] * m[1][1] * m[3][3] - m[0][0] * m[1][3] * m[3][1] - m[1][0] * m[0][1] * m[3][3]
            + m[1][0] * m[0][3] * m[3][1]
            + m[3][0] * m[0][1] * m[1][3]
            - m[3][0] * m[0][3] * m[1][1];
    inv[3][2] =
        -m[0][0] * m[1][1] * m[3][2] + m[0][0] * m[1][2] * m[3][1] + m[1][0] * m[0][1] * m[3][2]
            - m[1][0] * m[0][2] * m[3][1]
            - m[3][0] * m[0][1] * m[1][2]
            + m[3][0] * m[0][2] * m[1][1];
    inv[0][3] =
        -m[0][1] * m[1][2] * m[2][3] + m[0][1] * m[1][3] * m[2][2] + m[1][1] * m[0][2] * m[2][3]
            - m[1][1] * m[0][3] * m[2][2]
            - m[2][1] * m[0][2] * m[1][3]
            + m[2][1] * m[0][3] * m[1][2];
    inv[1][3] =
        m[0][0] * m[1][2] * m[2][3] - m[0][0] * m[1][3] * m[2][2] - m[1][0] * m[0][2] * m[2][3]
            + m[1][0] * m[0][3] * m[2][2]
            + m[2][0] * m[0][2] * m[1][3]
            - m[2][0] * m[0][3] * m[1][2];
    inv[2][3] =
        -m[0][0] * m[1][1] * m[2][3] + m[0][0] * m[1][3] * m[2][1] + m[1][0] * m[0][1] * m[2][3]
            - m[1][0] * m[0][3] * m[2][1]
            - m[2][0] * m[0][1] * m[1][3]
            + m[2][0] * m[0][3] * m[1][1];
    inv[3][3] =
        m[0][0] * m[1][1] * m[2][2] - m[0][0] * m[1][2] * m[2][1] - m[1][0] * m[0][1] * m[2][2]
            + m[1][0] * m[0][2] * m[2][1]
            + m[2][0] * m[0][1] * m[1][2]
            - m[2][0] * m[0][2] * m[1][1];
    let det = m[0][0] * inv[0][0] + m[0][1] * inv[1][0] + m[0][2] * inv[2][0] + m[0][3] * inv[3][0];
    let inv_det = 1.0 / det;
    for column in inv.iter_mut() {
        for value in column.iter_mut() {
            *value *= inv_det;
        }
    }
    inv
}

/// wgpu orthographic projection (right-handed, z in `[0, 1]`).
fn orthographic(
    left: f32,
    right: f32,
    bottom: f32,
    top: f32,
    near: f32,
    far: f32,
) -> [[f32; 4]; 4] {
    let mut m = [[0.0f32; 4]; 4];
    m[0][0] = 2.0 / (right - left);
    m[1][1] = 2.0 / (top - bottom);
    m[2][2] = 1.0 / (near - far);
    m[3][0] = -(right + left) / (right - left);
    m[3][1] = -(top + bottom) / (top - bottom);
    m[3][2] = near / (near - far);
    m[3][3] = 1.0;
    m
}

/// The light's orthographic shadow camera (`ShadowPass.updateCamera`).
fn shadow_camera() -> (Mat4, Mat4, Mat4) {
    let light = normalize3(studio::KEY_DIRECTION);
    // The colony's world bounding sphere: BOX * sqrt(2), quantised to eighths
    // of an octave like the source.
    let bounds_radius = 2.2 * std::f32::consts::SQRT_2;
    let radius = 2.0f32.powf((bounds_radius.log2() * 8.0).ceil() / 8.0);
    let texel = 2.0 * radius / SHADOW_SIZE as f32;
    let up = if light[1].abs() > 0.99 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let eye = [
        light[0] * 2.0 * radius,
        light[1] * 2.0 * radius,
        light[2] * 2.0 * radius,
    ];
    let view = look_at(eye, [0.0, 0.0, 0.0], up);
    let far = 3.0 * radius + texel;
    let projection = orthographic(-radius, radius, radius, -radius, 0.0, far);
    let view_projection = mat4_mul(&projection, &view);
    (view, projection, view_projection)
}

/// The simulation keeps the source's WebGL window-depth expression, so its
/// matrix converts wgpu NDC into that space (`z` -> `2z - 1`, then the shader's
/// `* 0.5 + 0.5` gives back the stored depth) and flips y for wgpu's top-left
/// render targets. The atmosphere's shader reads wgpu depth directly and keeps
/// the untouched matrix.
fn simulation_shadow_matrix(shadow: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut m = *shadow;
    for column in 0..4 {
        m[column][1] = -shadow[column][1];
        m[column][2] = 2.0 * shadow[column][2] - shadow[column][3];
    }
    m
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-8);
    [v[0] / length, v[1] / length, v[2] / length]
}

// ---------------------------------------------------------------------------
// Bind group layouts and pipeline layouts
// ---------------------------------------------------------------------------

/// One simulation pass's texture bind group layout and pipeline layout.
struct SimPass {
    textures: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
}

struct Layouts {
    sim_uniform: wgpu::BindGroupLayout,
    init: SimPass,
    splat: SimPass,
    fine: SimPass,
    blur: SimPass,
    update: SimPass,
    copy: SimPass,
    lerp: SimPass,
    light: SimPass,
    impostor: wgpu::BindGroupLayout,
    impostor_pipeline: wgpu::PipelineLayout,
    atmosphere: wgpu::BindGroupLayout,
    atmosphere_pipeline: wgpu::PipelineLayout,
    post_uniform: wgpu::BindGroupLayout,
    post_texture: wgpu::BindGroupLayout,
    post: wgpu::PipelineLayout,
}

fn float_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    texture_entry(
        binding,
        wgpu::ShaderStages::VERTEX_FRAGMENT,
        wgpu::TextureSampleType::Float { filterable },
        wgpu::TextureViewDimension::D2,
    )
}

fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    texture_entry(
        binding,
        wgpu::ShaderStages::VERTEX_FRAGMENT,
        wgpu::TextureSampleType::Depth,
        wgpu::TextureViewDimension::D2,
    )
}

impl Layouts {
    fn new(device: &wgpu::Device) -> Self {
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let sim_uniform = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-sim-uniform"),
            entries: &[uniform_entry(0, both)],
        });
        let sim_pass = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            let textures = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(&sim_uniform), Some(&textures)],
                immediate_size: 0,
            });
            SimPass { textures, layout }
        };
        let init = sim_pass("spore-sim-init", &[float_entry(9, false)]);
        let splat = sim_pass(
            "spore-sim-splat",
            &[float_entry(0, false), float_entry(1, false)],
        );
        let fine = sim_pass(
            "spore-sim-fine",
            &[
                float_entry(0, false),
                float_entry(2, false),
                float_entry(5, false),
            ],
        );
        let blur = sim_pass(
            "spore-sim-blur",
            &[float_entry(6, true), float_entry(7, true)],
        );
        let update = sim_pass(
            "spore-sim-update",
            &[
                float_entry(0, false),
                float_entry(1, false),
                float_entry(2, false),
                float_entry(3, false),
                float_entry(4, false),
                float_entry(5, false),
                float_entry(6, true),
                float_entry(7, true),
                float_entry(8, true),
                depth_entry(14),
                sampler_entry(15, both),
                comparison_sampler_entry(16, both),
            ],
        );
        let copy = sim_pass("spore-sim-copy", &[float_entry(10, false)]);
        let lerp = sim_pass(
            "spore-sim-lerp",
            &[float_entry(11, false), float_entry(12, false)],
        );
        let light = sim_pass(
            "spore-sim-light",
            &[
                float_entry(0, false),
                float_entry(13, true),
                depth_entry(14),
                comparison_sampler_entry(16, both),
            ],
        );

        let impostor = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-impostor"),
            entries: &[
                uniform_entry(0, both),
                float_entry(1, false),
                float_entry(2, false),
                float_entry(3, false),
                float_entry(4, false),
                float_entry(5, false),
                float_entry(6, true),
                texture_entry(
                    7,
                    fragment,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::Cube,
                ),
                sampler_entry(8, fragment),
            ],
        });
        let atmosphere = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-atmosphere"),
            entries: &[
                uniform_entry(0, both),
                depth_entry(1),
                comparison_sampler_entry(2, both),
                depth_entry(3),
                float_entry(4, true),
                float_entry(5, true),
                float_entry(6, true),
                sampler_entry(7, fragment),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
        let mut post_uniform_entries = Vec::new();
        for binding in 0..=8 {
            post_uniform_entries.push(uniform_entry(binding, fragment));
        }
        let post_uniform = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-post-uniform"),
            entries: &post_uniform_entries,
        });
        let mut post_texture_entries = vec![
            texture_entry(
                0,
                fragment,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ),
            texture_entry(
                1,
                fragment,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
            ),
        ];
        for binding in 2..=12 {
            post_texture_entries.push(texture_entry(
                binding,
                fragment,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2,
            ));
        }
        post_texture_entries.push(sampler_entry(13, fragment));
        post_texture_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 14,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
            count: None,
        });
        let post_texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("spore-post-texture"),
            entries: &post_texture_entries,
        });

        let impostor_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spore-impostor-layout"),
            bind_group_layouts: &[Some(&impostor)],
            immediate_size: 0,
        });
        let atmosphere_pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spore-atmosphere-layout"),
            bind_group_layouts: &[Some(&atmosphere)],
            immediate_size: 0,
        });
        let post = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("spore-post-layout"),
            bind_group_layouts: &[Some(&post_uniform), Some(&post_texture)],
            immediate_size: 0,
        });
        Self {
            sim_uniform,
            init,
            splat,
            fine,
            blur,
            update,
            copy,
            lerp,
            light,
            impostor,
            impostor_pipeline,
            atmosphere,
            atmosphere_pipeline,
            post_uniform,
            post_texture,
            post,
        }
    }
}

// ---------------------------------------------------------------------------
// Pipelines
// ---------------------------------------------------------------------------

struct Pipelines {
    init_main: wgpu::RenderPipeline,
    init_aux: wgpu::RenderPipeline,
    splat: wgpu::RenderPipeline,
    fine_splat: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    update_main: wgpu::RenderPipeline,
    update_aux: wgpu::RenderPipeline,
    copy: wgpu::RenderPipeline,
    lerp: wgpu::RenderPipeline,
    light: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    impostor: wgpu::RenderPipeline,
    march: wgpu::RenderPipeline,
    rays: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    halo: wgpu::RenderPipeline,
    atmo_copy: wgpu::RenderPipeline,
    dust: wgpu::RenderPipeline,
    bokeh: wgpu::RenderPipeline,
    dof_prefilter: wgpu::RenderPipeline,
    dof_tile: wgpu::RenderPipeline,
    dof_dilate: wgpu::RenderPipeline,
    dof_gather: wgpu::RenderPipeline,
    dof_composite: wgpu::RenderPipeline,
    bloom_down: wgpu::RenderPipeline,
    bloom_up: wgpu::RenderPipeline,
    final_pass: wgpu::RenderPipeline,
    fxaa: wgpu::RenderPipeline,
}

impl Pipelines {
    fn new(device: &wgpu::Device, layouts: &Layouts, target_format: wgpu::TextureFormat) -> Self {
        let sim_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-simulation"),
            source: wgpu::ShaderSource::Wgsl(include_str!("simulation.wgsl").into()),
        });
        let impostor_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-impostor"),
            source: wgpu::ShaderSource::Wgsl(include_str!("impostor.wgsl").into()),
        });
        let atmosphere_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-atmosphere"),
            source: wgpu::ShaderSource::Wgsl(include_str!("atmosphere.wgsl").into()),
        });
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("spore-post"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });

        let blur_targets: [Option<wgpu::ColorTargetState>; 2] =
            std::array::from_fn(|_| color_target(FIELD_FORMAT, None));
        let hdr = [color_target(HDR_FORMAT, None)];
        let ldr = [color_target(LDR_FORMAT, None)];
        let out = [color_target(target_format, None)];

        let pair_targets: [Option<wgpu::ColorTargetState>; 2] =
            std::array::from_fn(|_| color_target(SIM_FORMAT, None));
        let init_main = render_pipeline(
            device,
            "spore-init-main",
            &layouts.init.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_init_main",
            &pair_targets,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let init_aux = render_pipeline(
            device,
            "spore-init-aux",
            &layouts.init.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_init_aux",
            &pair_targets,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let splat = render_pipeline(
            device,
            "spore-splat",
            &layouts.splat.layout,
            &sim_shader,
            "vs_splat",
            "fs_splat",
            &[color_target(FIELD_FORMAT, Some(ADDITIVE))],
            None,
            &[],
            wgpu::PrimitiveTopology::PointList,
        );
        let fine_splat = render_pipeline(
            device,
            "spore-fine-splat",
            &layouts.fine.layout,
            &sim_shader,
            "vs_fine_splat",
            "fs_fine_splat",
            &[color_target(FINE_FORMAT, Some(ADDITIVE))],
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let blur = render_pipeline(
            device,
            "spore-blur",
            &layouts.blur.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_blur",
            &blur_targets,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let update_main = render_pipeline(
            device,
            "spore-update-main",
            &layouts.update.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_update_main",
            &pair_targets,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let update_aux = render_pipeline(
            device,
            "spore-update-aux",
            &layouts.update.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_update_aux",
            &pair_targets,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let copy = render_pipeline(
            device,
            "spore-copy",
            &layouts.copy.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_copy",
            &[color_target(SIM_FORMAT, None)],
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let lerp = render_pipeline(
            device,
            "spore-lerp",
            &layouts.lerp.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_lerp",
            &[color_target(SIM_FORMAT, None)],
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let light = render_pipeline(
            device,
            "spore-light",
            &layouts.light.layout,
            &sim_shader,
            "vs_fullscreen",
            "fs_light",
            &[color_target(LIGHT_FORMAT, None)],
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let shadow = render_pipeline(
            device,
            "spore-shadow",
            &layouts.impostor_pipeline,
            &impostor_shader,
            "shadow_vs",
            "shadow_fs",
            &[],
            Some(depth_state(true)),
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let impostor = render_pipeline(
            device,
            "spore-impostor",
            &layouts.impostor_pipeline,
            &impostor_shader,
            "vs_main",
            "fs_main",
            &hdr,
            Some(depth_state(true)),
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let march = render_pipeline(
            device,
            "spore-march",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_fullscreen",
            "fs_march",
            &hdr,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let rays = render_pipeline(
            device,
            "spore-rays",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_fullscreen",
            "fs_rays",
            &hdr,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let upsample = render_pipeline(
            device,
            "spore-upsample",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_fullscreen",
            "fs_upsample",
            &hdr,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let halo = render_pipeline(
            device,
            "spore-halo",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_fullscreen",
            "fs_halo",
            &hdr,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let atmo_copy = render_pipeline(
            device,
            "spore-atmo-copy",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_fullscreen",
            "fs_copy",
            &hdr,
            None,
            &[],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let seed_layout = wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 0,
            }],
        };
        let dust = render_pipeline(
            device,
            "spore-dust",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_dust",
            "fs_dust",
            &[color_target(HDR_FORMAT, Some(ADDITIVE))],
            None,
            &[Some(seed_layout.clone())],
            wgpu::PrimitiveTopology::TriangleList,
        );
        let bokeh = render_pipeline(
            device,
            "spore-bokeh",
            &layouts.atmosphere_pipeline,
            &atmosphere_shader,
            "vs_bokeh",
            "fs_bokeh",
            &[color_target(HDR_FORMAT, Some(ADDITIVE))],
            None,
            &[Some(seed_layout)],
            wgpu::PrimitiveTopology::TriangleList,
        );

        let post = |label: &str, fs: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            render_pipeline(
                device,
                label,
                &layouts.post,
                &post_shader,
                "vs_fullscreen",
                fs,
                targets,
                None,
                &[],
                wgpu::PrimitiveTopology::TriangleList,
            )
        };
        let dof_prefilter = post("spore-dof-prefilter", "fs_dof_prefilter", &hdr);
        let dof_tile = post("spore-dof-tile", "fs_dof_tile", &hdr);
        let dof_dilate = post("spore-dof-dilate", "fs_dof_dilate", &hdr);
        let dof_gather = post("spore-dof-gather", "fs_dof_gather", &hdr);
        let dof_composite = post("spore-dof-composite", "fs_dof_composite", &hdr);
        let bloom_down = post("spore-bloom-down", "fs_bloom_down", &hdr);
        let bloom_up = post("spore-bloom-up", "fs_bloom_up", &hdr);
        let final_pass = post("spore-final", "fs_final", &ldr);
        let fxaa = post("spore-fxaa", "fs_fxaa", &out);

        Self {
            init_main,
            init_aux,
            splat,
            fine_splat,
            blur,
            update_main,
            update_aux,
            copy,
            lerp,
            light,
            shadow,
            impostor,
            march,
            rays,
            upsample,
            halo,
            atmo_copy,
            dust,
            bokeh,
            dof_prefilter,
            dof_tile,
            dof_dilate,
            dof_gather,
            dof_composite,
            bloom_down,
            bloom_up,
            final_pass,
            fxaa,
        }
    }
}

// ---------------------------------------------------------------------------
// Per-pass uniform buffers
// ---------------------------------------------------------------------------

/// All uniform buffers. Each pass that runs more than once per frame gets its
/// own buffer, because every write is visible to the whole submission.
struct Uniforms {
    init: wgpu::Buffer,
    /// Two slice draws per fixed step.
    splat: Vec<wgpu::Buffer>,
    fine: Vec<wgpu::Buffer>,
    /// Three blur axes per fixed step.
    blur: Vec<wgpu::Buffer>,
    /// One per update pass (fixed steps x substeps).
    update: Vec<wgpu::Buffer>,
    lerp: wgpu::Buffer,
    light: wgpu::Buffer,
    impostor: wgpu::Buffer,
    shadow: wgpu::Buffer,
    atmosphere: wgpu::Buffer,
    dof: wgpu::Buffer,
    dof_tile: wgpu::Buffer,
    dof_dilate: wgpu::Buffer,
    dof_gather: wgpu::Buffer,
    bloom_down: Vec<wgpu::Buffer>,
    bloom_up: Vec<wgpu::Buffer>,
    final_pass: wgpu::Buffer,
}

impl Uniforms {
    fn new(device: &wgpu::Device, bloom_levels: usize) -> Self {
        let sim_size = std::mem::size_of::<SimUniforms>() as u64;
        let sim_buffers = |label: &str, count: usize| -> Vec<wgpu::Buffer> {
            (0..count)
                .map(|i| uniform_buffer(device, &format!("{label}-{i}"), sim_size))
                .collect()
        };
        Self {
            init: uniform_buffer(device, "spore-u-init", sim_size),
            splat: sim_buffers("spore-u-splat", MAX_STEPS * 2),
            fine: sim_buffers("spore-u-fine", MAX_STEPS),
            blur: sim_buffers("spore-u-blur", MAX_STEPS * 3),
            update: sim_buffers("spore-u-update", MAX_STEPS * MAX_SUBSTEPS as usize),
            lerp: uniform_buffer(device, "spore-u-lerp", sim_size),
            light: uniform_buffer(device, "spore-u-light", sim_size),
            impostor: uniform_buffer(
                device,
                "spore-u-impostor",
                std::mem::size_of::<ImpostorUniforms>() as u64,
            ),
            shadow: uniform_buffer(
                device,
                "spore-u-shadow",
                std::mem::size_of::<ImpostorUniforms>() as u64,
            ),
            atmosphere: uniform_buffer(
                device,
                "spore-u-atmosphere",
                std::mem::size_of::<AtmosphereUniforms>() as u64,
            ),
            dof: uniform_buffer(
                device,
                "spore-u-dof",
                std::mem::size_of::<DofUniforms>() as u64,
            ),
            dof_tile: uniform_buffer(
                device,
                "spore-u-dof-tile",
                std::mem::size_of::<DofTileUniforms>() as u64,
            ),
            dof_dilate: uniform_buffer(
                device,
                "spore-u-dof-dilate",
                std::mem::size_of::<DofDilateUniforms>() as u64,
            ),
            dof_gather: uniform_buffer(
                device,
                "spore-u-dof-gather",
                std::mem::size_of::<DofGatherUniforms>() as u64,
            ),
            bloom_down: (0..bloom_levels)
                .map(|i| {
                    uniform_buffer(
                        device,
                        &format!("spore-u-bloom-down-{i}"),
                        std::mem::size_of::<BloomDownUniforms>() as u64,
                    )
                })
                .collect(),
            bloom_up: (0..bloom_levels)
                .map(|i| {
                    uniform_buffer(
                        device,
                        &format!("spore-u-bloom-up-{i}"),
                        std::mem::size_of::<BloomUpUniforms>() as u64,
                    )
                })
                .collect(),
            final_pass: uniform_buffer(
                device,
                "spore-u-final",
                std::mem::size_of::<FinalUniforms>() as u64,
            ),
        }
    }
}

/// Bind-group inputs for the post passes. Unused slots reuse `hdr`.
struct PostTextures<'a> {
    color: &'a wgpu::TextureView,
    depth: &'a wgpu::TextureView,
    half: &'a wgpu::TextureView,
    tiles: &'a wgpu::TextureView,
    reach: &'a wgpu::TextureView,
    blur: &'a wgpu::TextureView,
    prev: &'a wgpu::TextureView,
    current: &'a wgpu::TextureView,
    input: &'a wgpu::TextureView,
    low: &'a wgpu::TextureView,
    high: &'a wgpu::TextureView,
    bloom: &'a wgpu::TextureView,
    normal_velocity: &'a wgpu::TextureView,
}

// ---------------------------------------------------------------------------
// The scene's GPU state
// ---------------------------------------------------------------------------

/// Every GPU resource the Spore scene owns.
pub struct SporeGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    size: (u32, u32),
    studio: studio::Studio,
    // Constant-size simulation resources.
    init_pos: Target,
    init_meta: Target,
    init_rest: Target,
    sim: [SimSet; 2],
    step_start: Target,
    shown: [Target; 2],
    light: [Target; 2],
    splat: Target,
    fields: [[Target; 2]; 2],
    fine: Target,
    shadow: Target,
    env: Target,
    // Screen-sized targets.
    screen: ScreenTargets,
    // Instanced dust seeds.
    dust_seeds: wgpu::Buffer,
    bokeh_seeds: wgpu::Buffer,
    // Static resources.
    layouts: Layouts,
    pipelines: Pipelines,
    uniforms: Uniforms,
    linear: wgpu::Sampler,
    nearest: wgpu::Sampler,
    compare: wgpu::Sampler,
    env_sampler: wgpu::Sampler,
    // Ping-pong and history state.
    sim_current: usize,
    shown_current: usize,
    light_current: usize,
    light_rows: u32,
    light_fresh: bool,
    initialized: bool,
    time: f32,
    step_id: f32,
}

impl SporeGpu {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let studio = studio::Studio::bake();
        let initial = data::initial_state(&mut data::Mulberry32::new(1), data::GRAIN);
        let init_usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let init_pos = Target::new(
            device,
            "spore-init-pos",
            GRAIN_SIZE,
            GRAIN_SIZE,
            SIM_FORMAT,
            init_usage,
        );
        let init_meta = Target::new(
            device,
            "spore-init-meta",
            GRAIN_SIZE,
            GRAIN_SIZE,
            SIM_FORMAT,
            init_usage,
        );
        let init_rest = Target::new(
            device,
            "spore-init-rest",
            GRAIN_SIZE,
            GRAIN_SIZE,
            SIM_FORMAT,
            init_usage,
        );
        let upload = |texture: &wgpu::Texture, values: &[f32]| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(values),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(GRAIN_SIZE * 16),
                    rows_per_image: Some(GRAIN_SIZE),
                },
                wgpu::Extent3d {
                    width: GRAIN_SIZE,
                    height: GRAIN_SIZE,
                    depth_or_array_layers: 1,
                },
            );
        };
        upload(&init_pos.texture, &initial.pos);
        upload(&init_meta.texture, &initial.meta);
        upload(&init_rest.texture, &initial.rest);

        let sim = [
            SimSet::new(device, "spore-sim-a"),
            SimSet::new(device, "spore-sim-b"),
        ];
        let pos_usage = ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let step_start = Target::new(
            device,
            "spore-step-start",
            GRAIN_SIZE,
            GRAIN_SIZE,
            SIM_FORMAT,
            pos_usage,
        );
        let shown = [
            Target::new(
                device,
                "spore-shown-a",
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                pos_usage,
            ),
            Target::new(
                device,
                "spore-shown-b",
                GRAIN_SIZE,
                GRAIN_SIZE,
                SIM_FORMAT,
                pos_usage,
            ),
        ];
        let light_usage = ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        let light = [
            Target::new(
                device,
                "spore-light-a",
                GRAIN_SIZE,
                GRAIN_SIZE,
                LIGHT_FORMAT,
                light_usage,
            ),
            Target::new(
                device,
                "spore-light-b",
                GRAIN_SIZE,
                GRAIN_SIZE,
                LIGHT_FORMAT,
                light_usage,
            ),
        ];
        let splat = Target::new(
            device,
            "spore-splat",
            COARSE_ATLAS,
            COARSE_ATLAS,
            FIELD_FORMAT,
            ATTACHMENT,
        );
        let fields = [
            [
                Target::new(
                    device,
                    "spore-field-a0",
                    COARSE_ATLAS,
                    COARSE_ATLAS,
                    FIELD_FORMAT,
                    ATTACHMENT,
                ),
                Target::new(
                    device,
                    "spore-field-a1",
                    COARSE_ATLAS,
                    COARSE_ATLAS,
                    FIELD_FORMAT,
                    ATTACHMENT,
                ),
            ],
            [
                Target::new(
                    device,
                    "spore-field-b0",
                    COARSE_ATLAS,
                    COARSE_ATLAS,
                    FIELD_FORMAT,
                    ATTACHMENT,
                ),
                Target::new(
                    device,
                    "spore-field-b1",
                    COARSE_ATLAS,
                    COARSE_ATLAS,
                    FIELD_FORMAT,
                    ATTACHMENT,
                ),
            ],
        ];
        let fine = Target::new(
            device,
            "spore-fine",
            FINE_ATLAS_WIDTH,
            FINE_ATLAS_HEIGHT,
            FINE_FORMAT,
            ATTACHMENT,
        );
        let shadow = Target::new(
            device,
            "spore-shadow-map",
            SHADOW_SIZE,
            SHADOW_SIZE,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let env = Target::cube(
            device,
            "spore-env",
            studio::CUBE_SIZE,
            studio::CUBE_MIPS,
            HDR_FORMAT,
        );
        {
            let mut size = studio::CUBE_SIZE;
            for (mip, level) in studio.cube_mips.iter().enumerate() {
                for face in 0..6u32 {
                    let start = (face * size * size * 4) as usize;
                    let end = start + (size * size * 4) as usize;
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &env.texture,
                            mip_level: mip as u32,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: face,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        bytemuck::cast_slice(&level[start..end]),
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(size * 8),
                            rows_per_image: Some(size),
                        },
                        wgpu::Extent3d {
                            width: size,
                            height: size,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                size = (size / 2).max(1);
            }
        }
        let screen = ScreenTargets::new(device, width, height);
        let dust_seeds = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("spore-dust-seeds"),
            contents: bytemuck::cast_slice(&studio::dust_seeds(DUST_COUNT, DUST_BOX, 11)),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let bokeh_seeds = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("spore-bokeh-seeds"),
            contents: bytemuck::cast_slice(&studio::dust_seeds(BOKEH_COUNT, BOKEH_BOX, 23)),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let layouts = Layouts::new(device);
        let pipelines = Pipelines::new(device, &layouts, target_format);
        let uniforms = Uniforms::new(device, MAX_BLOOM_LEVELS);
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-linear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-nearest"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let compare = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-shadow-compare"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let env_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("spore-env-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let gpu = Self {
            device: device.clone(),
            queue: queue.clone(),
            size: (width.max(1), height.max(1)),
            studio,
            init_pos,
            init_meta,
            init_rest,
            sim,
            step_start,
            shown,
            light,
            splat,
            fields,
            fine,
            shadow,
            env,
            screen,
            dust_seeds,
            bokeh_seeds,
            layouts,
            pipelines,
            uniforms,
            linear,
            nearest,
            compare,
            env_sampler,
            sim_current: 0,
            shown_current: 0,
            light_current: 0,
            light_rows: 0,
            light_fresh: true,
            initialized: false,
            time: 0.0,
            step_id: 0.0,
        };
        queue.write_buffer(
            &gpu.uniforms.init,
            0,
            bytemuck::bytes_of(&SimUniforms {
                colonies: 1.0,
                ..SimUniforms::default()
            }),
        );
        gpu
    }

    fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.size == (width, height) {
            return;
        }
        self.size = (width, height);
        self.screen = ScreenTargets::new(&self.device, width, height);
    }
}

// ---------------------------------------------------------------------------
// Bind groups and draw helpers
// ---------------------------------------------------------------------------

fn tex(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn sampler(binding: u32, sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}

fn uniform(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

/// One recorded draw: pipeline, bind groups, attachments and geometry.
struct Draw<'a> {
    pipeline: &'a wgpu::RenderPipeline,
    bind_groups: &'a [&'a wgpu::BindGroup],
    color: &'a [&'a wgpu::TextureView],
    clear: Option<wgpu::Color>,
    depth: Option<(&'a wgpu::TextureView, f32)>,
    vertices: std::ops::Range<u32>,
    instances: std::ops::Range<u32>,
    scissor: Option<(u32, u32)>,
    vertex_buffer: Option<&'a wgpu::Buffer>,
}

fn draw(encoder: &mut wgpu::CommandEncoder, label: &str, d: Draw<'_>) {
    let color_attachments: Vec<_> = d
        .color
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: match d.clear {
                        Some(color) => wgpu::LoadOp::Clear(color),
                        None => wgpu::LoadOp::Load,
                    },
                    store: wgpu::StoreOp::Store,
                },
            })
        })
        .collect();
    let depth_attachment = d
        .depth
        .map(|(view, clear)| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &color_attachments,
        depth_stencil_attachment: depth_attachment,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(d.pipeline);
    for (index, bind_group) in d.bind_groups.iter().enumerate() {
        pass.set_bind_group(index as u32, *bind_group, &[]);
    }
    if let Some((width, height)) = d.scissor {
        pass.set_scissor_rect(0, 0, width, height);
    }
    if let Some(buffer) = d.vertex_buffer {
        pass.set_vertex_buffer(0, buffer.slice(..));
    }
    pass.draw(d.vertices, d.instances);
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

impl SporeGpu {
    fn bind(
        &self,
        label: &str,
        layout: &wgpu::BindGroupLayout,
        entries: &[wgpu::BindGroupEntry<'_>],
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries,
        })
    }

    fn init_targets(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.initialized {
            return;
        }
        for set_index in 0..2 {
            let set = &self.sim[set_index];
            let group0 = self.bind(
                "spore-init-u",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.init)],
            );
            let group1 = self.bind(
                "spore-init-t",
                &self.layouts.init.textures,
                &[tex(9, &self.init_pos.view)],
            );
            let main = [&set.pos.view, &set.vel.view];
            draw(
                encoder,
                "spore-init-main",
                Draw {
                    pipeline: &self.pipelines.init_main,
                    bind_groups: &[&group0, &group1],
                    color: &main,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
            let aux = [&set.bond.view, &set.state.view];
            draw(
                encoder,
                "spore-init-aux",
                Draw {
                    pipeline: &self.pipelines.init_aux,
                    bind_groups: &[&group0, &group1],
                    color: &aux,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }
        // The drawn positions start as the initial state; the first lerp then
        // overwrites them from the first step's ends.
        let copy = |encoder: &mut wgpu::CommandEncoder, destination: &wgpu::TextureView| {
            let group0 = self.bind(
                "spore-copy-u",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.init)],
            );
            let group1 = self.bind(
                "spore-copy-t",
                &self.layouts.copy.textures,
                &[tex(10, &self.sim[0].pos.view)],
            );
            draw(
                encoder,
                "spore-copy",
                Draw {
                    pipeline: &self.pipelines.copy,
                    bind_groups: &[&group0, &group1],
                    color: &[destination],
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        };
        copy(encoder, &self.step_start.view);
        copy(encoder, &self.shown[0].view);
        copy(encoder, &self.shown[1].view);
        self.initialized = true;
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_step(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        step_index: usize,
        step: &SimStep,
        count: u32,
        rows: u32,
        frame: &FrameData<'_>,
        sim_shadow: &[[f32; 4]; 4],
    ) {
        let current = self.sim_current;
        // 1. The positions at the start of the step, for the interpolation.
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.sim[current].pos.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.step_start.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: GRAIN_SIZE,
                height: GRAIN_SIZE,
                depth_or_array_layers: 1,
            },
        );
        let base = sim_uniforms(
            step,
            count,
            frame.grain,
            frame.colony_matrix,
            *sim_shadow,
            [SHADOW_SIZE as f32; 2],
            true,
        );

        // 2a. Coarse density: one point per grain, two z slices.
        let mut slice0 = base;
        slice0.slice_offset = 0.0;
        let mut slice1 = base;
        slice1.slice_offset = 1.0;
        self.queue.write_buffer(
            &self.uniforms.splat[step_index * 2],
            0,
            bytemuck::bytes_of(&slice0),
        );
        self.queue.write_buffer(
            &self.uniforms.splat[step_index * 2 + 1],
            0,
            bytemuck::bytes_of(&slice1),
        );
        {
            let pos = &self.sim[current].pos.view;
            let vel = &self.sim[current].vel.view;
            let u0 = self.bind(
                "spore-splat-u0",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.splat[step_index * 2])],
            );
            let u1 = self.bind(
                "spore-splat-u1",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.splat[step_index * 2 + 1])],
            );
            let t0 = self.bind(
                "spore-splat-t0",
                &self.layouts.splat.textures,
                &[tex(0, pos), tex(1, vel)],
            );
            let t1 = self.bind(
                "spore-splat-t1",
                &self.layouts.splat.textures,
                &[tex(0, pos), tex(1, vel)],
            );
            let color = [&self.splat.view];
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spore-splat"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.splat.view,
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
            let _ = color;
            pass.set_pipeline(&self.pipelines.splat);
            pass.set_bind_group(0, &u0, &[]);
            pass.set_bind_group(1, &t0, &[]);
            pass.draw(0..count, 0..1);
            pass.set_bind_group(0, &u1, &[]);
            pass.set_bind_group(1, &t1, &[]);
            pass.draw(0..count, 0..1);
        }

        // 2b. Fine packing (collisions).
        self.queue.write_buffer(
            &self.uniforms.fine[step_index],
            0,
            bytemuck::bytes_of(&base),
        );
        {
            let group0 = self.bind(
                "spore-fine-u",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.fine[step_index])],
            );
            let group1 = self.bind(
                "spore-fine-t",
                &self.layouts.fine.textures,
                &[
                    tex(0, &self.sim[current].pos.view),
                    tex(2, &self.init_meta.view),
                    tex(5, &self.sim[current].state.view),
                ],
            );
            let color = [&self.fine.view];
            draw(
                encoder,
                "spore-fine",
                Draw {
                    pipeline: &self.pipelines.fine_splat,
                    bind_groups: &[&group0, &group1],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..12,
                    instances: 0..count,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        // 3. Three-axis blur into two density/momentum targets.
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for axis in 0..3 {
            let mut blur = base;
            blur.axis = axes[axis];
            blur.first = if axis == 0 { 1.0 } else { 0.0 };
            self.queue.write_buffer(
                &self.uniforms.blur[step_index * 3 + axis],
                0,
                bytemuck::bytes_of(&blur),
            );
            let (density, momentum) = if axis == 0 {
                (&self.splat.view, &self.splat.view)
            } else {
                (
                    &self.fields[(axis + 1) % 2][0].view,
                    &self.fields[(axis + 1) % 2][1].view,
                )
            };
            let group0 = self.bind(
                "spore-blur-u",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.blur[step_index * 3 + axis])],
            );
            let group1 = self.bind(
                "spore-blur-t",
                &self.layouts.blur.textures,
                &[tex(6, density), tex(7, momentum)],
            );
            let color = [
                &self.fields[axis % 2][0].view,
                &self.fields[axis % 2][1].view,
            ];
            draw(
                encoder,
                "spore-blur",
                Draw {
                    pipeline: &self.pipelines.blur,
                    bind_groups: &[&group0, &group1],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        // 4. Forces and motion, one or more substeps.
        let substeps = frame.substeps.clamp(1, MAX_SUBSTEPS);
        let h = step.dt.min(1.0 / 30.0) / substeps as f32;
        for substep in 0..substeps {
            let mut update = base;
            update.dt = h;
            update.drag_scale = if substeps == 1 { ONE_PASS_DRAG } else { 1.0 };
            update.step_id = self.step_id;
            self.step_id = (self.step_id + 1.0) % 4096.0;
            if substep > 0 {
                // The source clears these after every update pass; only the
                // first substep can consume an event.
                update.spore_chance = 0.0;
                update.bud_mark = 0.0;
                update.bud_clear = 0.0;
                update.grab_mark = 0.0;
                update.grab_clear = 0.0;
                update.fling = 0.0;
                update.burst_strength = 0.0;
            }
            let slot = step_index * MAX_SUBSTEPS as usize + substep as usize;
            self.queue
                .write_buffer(&self.uniforms.update[slot], 0, bytemuck::bytes_of(&update));
            let source = self.sim_current;
            let destination = 1 - source;
            let group0 = self.bind(
                "spore-update-u",
                &self.layouts.sim_uniform,
                &[uniform(0, &self.uniforms.update[slot])],
            );
            let group1 = self.bind(
                "spore-update-t",
                &self.layouts.update.textures,
                &[
                    tex(0, &self.sim[source].pos.view),
                    tex(1, &self.sim[source].vel.view),
                    tex(2, &self.init_meta.view),
                    tex(3, &self.init_rest.view),
                    tex(4, &self.sim[source].bond.view),
                    tex(5, &self.sim[source].state.view),
                    tex(6, &self.fields[0][0].view),
                    tex(7, &self.fields[0][1].view),
                    tex(8, &self.fine.view),
                    tex(14, &self.shadow.view),
                    sampler(15, &self.linear),
                    sampler(16, &self.compare),
                ],
            );
            let main = [
                &self.sim[destination].pos.view,
                &self.sim[destination].vel.view,
            ];
            draw(
                encoder,
                "spore-update-main",
                Draw {
                    pipeline: &self.pipelines.update_main,
                    bind_groups: &[&group0, &group1],
                    color: &main,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: Some((GRAIN_SIZE, rows)),
                    vertex_buffer: None,
                },
            );
            let aux = [
                &self.sim[destination].bond.view,
                &self.sim[destination].state.view,
            ];
            draw(
                encoder,
                "spore-update-aux",
                Draw {
                    pipeline: &self.pipelines.update_aux,
                    bind_groups: &[&group0, &group1],
                    color: &aux,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: Some((GRAIN_SIZE, rows)),
                    vertex_buffer: None,
                },
            );
            self.sim_current = destination;
        }
    }

    fn encode_lerp(&mut self, encoder: &mut wgpu::CommandEncoder, alpha: f32) {
        let lerp = SimUniforms {
            alpha: alpha.clamp(0.0, 1.0),
            ..SimUniforms::default()
        };
        self.queue
            .write_buffer(&self.uniforms.lerp, 0, bytemuck::bytes_of(&lerp));
        let next = 1 - self.shown_current;
        let group0 = self.bind(
            "spore-lerp-u",
            &self.layouts.sim_uniform,
            &[uniform(0, &self.uniforms.lerp)],
        );
        let group1 = self.bind(
            "spore-lerp-t",
            &self.layouts.lerp.textures,
            &[
                tex(11, &self.step_start.view),
                tex(12, &self.sim[self.sim_current].pos.view),
            ],
        );
        let color = [&self.shown[next].view];
        draw(
            encoder,
            "spore-lerp",
            Draw {
                pipeline: &self.pipelines.lerp,
                bind_groups: &[&group0, &group1],
                color: &color,
                clear: Some(wgpu::Color::TRANSPARENT),
                depth: None,
                vertices: 0..3,
                instances: 0..1,
                scissor: None,
                vertex_buffer: None,
            },
        );
        self.shown_current = next;
    }

    fn impostor_bind(&self, label: &str, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
        self.bind(
            label,
            &self.layouts.impostor,
            &[
                uniform(0, buffer),
                tex(1, &self.shown[self.shown_current].view),
                tex(2, &self.sim[self.sim_current].vel.view),
                tex(3, &self.init_meta.view),
                tex(4, &self.sim[self.sim_current].state.view),
                tex(5, &self.shown[1 - self.shown_current].view),
                tex(6, &self.light[self.light_current].view),
                tex(7, &self.env.view),
                sampler(8, &self.env_sampler),
            ],
        )
    }

    fn encode_shadow(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameData<'_>,
        shadow_view: [[f32; 4]; 4],
        shadow_projection: [[f32; 4]; 4],
        count: u32,
    ) {
        let light = normalize3(studio::KEY_DIRECTION);
        let uniform = ImpostorUniforms {
            model: frame.colony_matrix,
            view: shadow_view,
            projection: shadow_projection,
            light_direction: [light[0], light[1], light[2], 0.0],
            ..ImpostorUniforms::default()
        };
        self.queue
            .write_buffer(&self.uniforms.shadow, 0, bytemuck::bytes_of(&uniform));
        let group0 = self.impostor_bind("spore-shadow-bind", &self.uniforms.shadow);
        draw(
            encoder,
            "spore-shadow",
            Draw {
                pipeline: &self.pipelines.shadow,
                bind_groups: &[&group0],
                color: &[],
                clear: None,
                depth: Some((&self.shadow.view, 1.0)),
                vertices: 0..6,
                instances: 0..count,
                scissor: None,
                vertex_buffer: None,
            },
        );
    }

    fn encode_light(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameData<'_>,
        sim_shadow: &[[f32; 4]; 4],
        rows: u32,
    ) {
        let light = SimUniforms {
            colony_matrix: frame.colony_matrix,
            shadow_matrix: *sim_shadow,
            shadow_map_size: [SHADOW_SIZE as f32; 2],
            light_direction: normalize3(studio::KEY_DIRECTION),
            radius: frame.grain,
            translucency: frame.translucency,
            shadow_enabled: 1.0,
            blend: if self.light_fresh || rows > self.light_rows {
                1.0
            } else {
                0.35
            },
            ..SimUniforms::default()
        };
        self.queue
            .write_buffer(&self.uniforms.light, 0, bytemuck::bytes_of(&light));
        let group0 = self.bind(
            "spore-light-u",
            &self.layouts.sim_uniform,
            &[uniform(0, &self.uniforms.light)],
        );
        let group1 = self.bind(
            "spore-light-t",
            &self.layouts.light.textures,
            &[
                tex(0, &self.shown[self.shown_current].view),
                tex(13, &self.light[self.light_current].view),
                tex(14, &self.shadow.view),
                sampler(16, &self.compare),
            ],
        );
        let color = [&self.light[1 - self.light_current].view];
        draw(
            encoder,
            "spore-light",
            Draw {
                pipeline: &self.pipelines.light,
                bind_groups: &[&group0, &group1],
                color: &color,
                clear: Some(wgpu::Color::TRANSPARENT),
                depth: None,
                vertices: 0..3,
                instances: 0..1,
                scissor: Some((GRAIN_SIZE, rows)),
                vertex_buffer: None,
            },
        );
        self.light_current = 1 - self.light_current;
        self.light_rows = rows;
        self.light_fresh = false;
    }

    fn encode_beauty(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameData<'_>,
        count: u32,
    ) {
        let light = normalize3(studio::KEY_DIRECTION);
        let studio = &self.studio;
        let crust = |c: [f32; 3]| [c[0], c[1], c[2], 0.0];
        let mut sh = [[0.0f32; 4]; 9];
        for (target, source) in sh.iter_mut().zip(studio.sh.iter()) {
            target[0] = source[0];
            target[1] = source[1];
            target[2] = source[2];
            target[3] = 0.0;
        }
        let uniform = ImpostorUniforms {
            model: frame.colony_matrix,
            view: frame.view,
            projection: frame.projection,
            camera_position: [frame.eye[0], frame.eye[1], frame.eye[2], 0.0],
            resolution: [self.size.0 as f32, self.size.1 as f32, 0.0, 0.0],
            size_transition: [frame.grain, frame.grain, 100.0, 100.0],
            colonies: [
                frame.crust,
                frame.crust,
                frame.controls.colonies,
                frame.controls.colonies,
            ],
            look: [0.0, 1.0, frame.detail, frame.translucency],
            motion: [
                if frame.steps.is_empty() { 0.0 } else { 1.0 },
                frame.blur,
                0.0,
                0.0,
            ],
            light_direction: [light[0], light[1], light[2], 0.0],
            light_color: [
                studio.light_color[0],
                studio.light_color[1],
                studio.light_color[2],
                1.0,
            ],
            environment: [(studio::CUBE_MIPS - 1) as f32, 1.0, 0.0, 1.0],
            crust_color: crust(frame.palette[0]),
            crust_color2: crust(frame.palette[1]),
            core_color: crust(frame.palette[2]),
            prev_crust_color: crust(frame.palette[0]),
            prev_crust_color2: crust(frame.palette[1]),
            prev_core_color: crust(frame.palette[2]),
            sh_irradiance: sh,
            ..ImpostorUniforms::default()
        };
        self.queue
            .write_buffer(&self.uniforms.impostor, 0, bytemuck::bytes_of(&uniform));
        let group0 = self.impostor_bind("spore-impostor-bind", &self.uniforms.impostor);
        let background = srgb_u8_to_linear(0x1e, 0x22, 0x26);
        draw(
            encoder,
            "spore-impostor",
            Draw {
                pipeline: &self.pipelines.impostor,
                bind_groups: &[&group0],
                color: &[&self.screen.hdr.view],
                clear: Some(wgpu::Color {
                    r: background[0] as f64,
                    g: background[1] as f64,
                    b: background[2] as f64,
                    a: 1.0,
                }),
                depth: Some((&self.screen.depth.view, 1.0)),
                vertices: 0..6,
                instances: 0..count,
                scissor: None,
                vertex_buffer: None,
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_atmosphere(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &FrameData<'_>,
        aspect: f32,
        aperture_px: f32,
        dust_after_focus: bool,
    ) {
        let width = self.size.0;
        let height = self.size.1;
        let light = normalize3(studio::KEY_DIRECTION);
        let view_projection = mat4_mul(&frame.projection, &frame.view);
        let projection_inverse = invert4(&frame.projection);
        let camera_world = invert4(&frame.view);
        let (_, _, shadow_plain) = shadow_camera();
        let target = frame.target;
        let eye = frame.eye;
        let forward = normalize3([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
        let distance = ((eye[0] - target[0]).powi(2)
            + (eye[1] - target[1]).powi(2)
            + (eye[2] - target[2]).powi(2))
        .sqrt();
        let half_fov_tan = (CAMERA_FOV.to_radians() * 0.5).tan();
        let pixel_scale = height as f32 * 0.004 / half_fov_tan;

        // The key's place on screen.
        let sun_world = [
            eye[0] + light[0] * 1000.0,
            eye[1] + light[1] * 1000.0,
            eye[2] + light[2] * 1000.0,
        ];
        let sun_clip = transform_point(&view_projection, sun_world);
        let sun_ndc = [sun_clip[0] / sun_clip[3], sun_clip[1] / sun_clip[3]];
        let sun_uv = [sun_ndc[0] * 0.5 + 0.5, 0.5 - sun_ndc[1] * 0.5];
        let facing = forward[0] * light[0] + forward[1] * light[1] + forward[2] * light[2];
        let on_screen = sun_ndc[0].abs().max(sun_ndc[1].abs());
        let rays = 1.5
            * frame.beam
            * smoothstep01((facing - 0.1) / 0.4)
            * (1.0 - smoothstep01((on_screen - 1.5) / 1.5));

        // The colony's place on screen, for the halo.
        let centre_clip = transform_point(&view_projection, target);
        let centre_uv = [
            centre_clip[0] / centre_clip[3] * 0.5 + 0.5,
            0.5 - centre_clip[1] / centre_clip[3] * 0.5,
        ];
        let halo_radius = 1.15 / (distance * half_fov_tan);

        let atmo = AtmosphereUniforms {
            projection_inverse,
            camera_world,
            shadow_matrix: shadow_plain,
            view_projection,
            camera_position: [eye[0], eye[1], eye[2], 0.0],
            light_direction: [light[0], light[1], light[2], 1.0],
            centre: [target[0], target[1], target[2], 1.4],
            beam_centre: [target[0], target[1], target[2], self.time],
            beam_color: [1.0, 0.9, 0.78, 1.1 * frame.beam],
            resolution: [
                width as f32,
                height as f32,
                1.0 / width as f32,
                1.0 / height as f32,
            ],
            lens: [
                pixel_scale,
                distance,
                if dust_after_focus { aperture_px } else { 0.0 },
                frame.focus,
            ],
            lighting: [0.01 * frame.haze, frame.beam, rays, 2.5 * frame.dust],
            sun_uv: [sun_uv[0], sun_uv[1], aspect, 0.0],
            halo: [centre_uv[0], centre_uv[1], halo_radius, frame.halo],
            halo_color: [
                frame.palette[1][0] * 0.012,
                frame.palette[1][1] * 0.012,
                frame.palette[1][2] * 0.012,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.uniforms.atmosphere, 0, bytemuck::bytes_of(&atmo));

        // Halo: background-only warm glow behind the colony.
        {
            let group0 = self.bind(
                "spore-halo-bind",
                &self.layouts.atmosphere,
                &[
                    uniform(0, &self.uniforms.atmosphere),
                    tex(1, &self.shadow.view),
                    sampler(2, &self.compare),
                    tex(3, &self.screen.depth.view),
                    tex(4, &self.screen.hdr.view),
                    tex(5, &self.screen.hdr.view),
                    tex(6, &self.screen.hdr.view),
                    sampler(7, &self.linear),
                    sampler(8, &self.nearest),
                ],
            );
            let color = [&self.screen.halo.view];
            draw(
                encoder,
                "spore-halo",
                Draw {
                    pipeline: &self.pipelines.halo,
                    bind_groups: &[&group0],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        // Volumetric march at half resolution.
        {
            let group0 = self.bind(
                "spore-march-bind",
                &self.layouts.atmosphere,
                &[
                    uniform(0, &self.uniforms.atmosphere),
                    tex(1, &self.shadow.view),
                    sampler(2, &self.compare),
                    tex(3, &self.screen.depth.view),
                    tex(4, &self.screen.hdr.view),
                    tex(5, &self.screen.hdr.view),
                    tex(6, &self.screen.hdr.view),
                    sampler(7, &self.linear),
                    sampler(8, &self.nearest),
                ],
            );
            let color = [&self.screen.scatter.view];
            draw(
                encoder,
                "spore-march",
                Draw {
                    pipeline: &self.pipelines.march,
                    bind_groups: &[&group0],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        // God rays.
        {
            let group0 = self.bind(
                "spore-rays-bind",
                &self.layouts.atmosphere,
                &[
                    uniform(0, &self.uniforms.atmosphere),
                    tex(1, &self.shadow.view),
                    sampler(2, &self.compare),
                    tex(3, &self.screen.depth.view),
                    tex(4, &self.screen.hdr.view),
                    tex(5, &self.screen.hdr.view),
                    tex(6, &self.screen.hdr.view),
                    sampler(7, &self.linear),
                    sampler(8, &self.nearest),
                ],
            );
            let color = [&self.screen.rays.view];
            draw(
                encoder,
                "spore-rays",
                Draw {
                    pipeline: &self.pipelines.rays,
                    bind_groups: &[&group0],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        // Depth-aware upsample and composite.
        {
            let group0 = self.bind(
                "spore-upsample-bind",
                &self.layouts.atmosphere,
                &[
                    uniform(0, &self.uniforms.atmosphere),
                    tex(1, &self.shadow.view),
                    sampler(2, &self.compare),
                    tex(3, &self.screen.depth.view),
                    tex(4, &self.screen.scatter.view),
                    tex(5, &self.screen.rays.view),
                    tex(6, &self.screen.halo.view),
                    sampler(7, &self.linear),
                    sampler(8, &self.nearest),
                ],
            );
            let color = [&self.screen.atmosphere.view];
            draw(
                encoder,
                "spore-upsample",
                Draw {
                    pipeline: &self.pipelines.upsample,
                    bind_groups: &[&group0],
                    color: &color,
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }

        if !dust_after_focus {
            self.draw_dust(encoder, &self.screen.atmosphere.view);
        }
    }

    fn draw_dust(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let group0 = self.bind(
            "spore-dust-bind",
            &self.layouts.atmosphere,
            &[
                uniform(0, &self.uniforms.atmosphere),
                tex(1, &self.shadow.view),
                sampler(2, &self.compare),
                tex(3, &self.screen.depth.view),
                tex(4, &self.screen.hdr.view),
                tex(5, &self.screen.hdr.view),
                tex(6, &self.screen.hdr.view),
                sampler(7, &self.linear),
                sampler(8, &self.nearest),
            ],
        );
        let color = [target];
        draw(
            encoder,
            "spore-dust",
            Draw {
                pipeline: &self.pipelines.dust,
                bind_groups: &[&group0],
                color: &color,
                clear: None,
                depth: None,
                vertices: 0..6,
                instances: 0..DUST_COUNT as u32,
                scissor: None,
                vertex_buffer: Some(&self.dust_seeds),
            },
        );
        draw(
            encoder,
            "spore-bokeh",
            Draw {
                pipeline: &self.pipelines.bokeh,
                bind_groups: &[&group0],
                color: &color,
                clear: None,
                depth: None,
                vertices: 0..6,
                instances: 0..BOKEH_COUNT as u32,
                scissor: None,
                vertex_buffer: Some(&self.bokeh_seeds),
            },
        );
    }
}

impl<'a> PostTextures<'a> {
    fn new(color: &'a wgpu::TextureView, depth: &'a wgpu::TextureView) -> Self {
        Self {
            color,
            depth,
            half: color,
            tiles: color,
            reach: color,
            blur: color,
            prev: color,
            current: color,
            input: color,
            low: color,
            high: color,
            bloom: color,
            normal_velocity: color,
        }
    }
}

impl SporeGpu {
    fn post_bind(
        &self,
        label: &str,
        uniform_buffer: &wgpu::Buffer,
        textures: &PostTextures<'_>,
    ) -> (wgpu::BindGroup, wgpu::BindGroup) {
        let group0 = self.bind(
            &format!("{label}-u"),
            &self.layouts.post_uniform,
            &[
                uniform(0, uniform_buffer),
                uniform(1, uniform_buffer),
                uniform(2, uniform_buffer),
                uniform(3, uniform_buffer),
                uniform(4, uniform_buffer),
                uniform(5, uniform_buffer),
                uniform(6, uniform_buffer),
                uniform(7, uniform_buffer),
                uniform(8, uniform_buffer),
            ],
        );
        let group1 = self.bind(
            &format!("{label}-t"),
            &self.layouts.post_texture,
            &[
                tex(0, textures.color),
                tex(1, textures.depth),
                tex(2, textures.half),
                tex(3, textures.tiles),
                tex(4, textures.reach),
                tex(5, textures.blur),
                tex(6, textures.prev),
                tex(7, textures.current),
                tex(8, textures.input),
                tex(9, textures.low),
                tex(10, textures.high),
                tex(11, textures.bloom),
                tex(12, textures.normal_velocity),
                sampler(13, &self.linear),
                sampler(14, &self.nearest),
            ],
        );
        (group0, group1)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_post(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        frame: &FrameData<'_>,
        aperture_px: f32,
        dust_after_focus: bool,
    ) {
        let width = self.size.0;
        let height = self.size.1;
        let depth = &self.screen.depth.view;
        let show = |encoder: &mut wgpu::CommandEncoder,
                    label: &str,
                    pipeline: &wgpu::RenderPipeline,
                    groups: (&wgpu::BindGroup, &wgpu::BindGroup),
                    view: &wgpu::TextureView| {
            draw(
                encoder,
                label,
                Draw {
                    pipeline,
                    bind_groups: &[groups.0, groups.1],
                    color: &[view],
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        };

        // Depth of field: prefilter, tile, dilate, gather, composite.
        if aperture_px > 0.5 {
            let max_coc = aperture_px.min(0.02 * height as f32).max(1.0);
            let dof = DofUniforms {
                camera_near: CAMERA_NEAR,
                camera_far: CAMERA_FAR,
                focus: frame.focus.max(0.5),
                aperture: aperture_px,
                max_coc,
                _pad: [0.0; 3],
            };
            self.queue
                .write_buffer(&self.uniforms.dof, 0, bytemuck::bytes_of(&dof));
            let tile = DofTileUniforms {
                tile: 8,
                _pad: [0; 3],
            };
            self.queue
                .write_buffer(&self.uniforms.dof_tile, 0, bytemuck::bytes_of(&tile));
            let reach = (max_coc / 16.0).ceil().clamp(1.0, 4.0) as i32;
            let dilate = DofDilateUniforms {
                reach,
                _pad: [0; 3],
            };
            self.queue
                .write_buffer(&self.uniforms.dof_dilate, 0, bytemuck::bytes_of(&dilate));
            let gather = DofGatherUniforms {
                resolution: [width as f32, height as f32],
                tile: 8,
                max_samples: 128,
                density: 0.6,
                _pad: [0.0; 3],
            };
            self.queue
                .write_buffer(&self.uniforms.dof_gather, 0, bytemuck::bytes_of(&gather));

            let default = PostTextures::new(&self.screen.atmosphere.view, depth);
            let groups = self.post_bind(
                "spore-dof-prefilter",
                &self.uniforms.dof,
                &PostTextures {
                    color: &self.screen.atmosphere.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-dof-prefilter",
                &self.pipelines.dof_prefilter,
                (&groups.0, &groups.1),
                &self.screen.dof_half_color.view,
            );

            let default = PostTextures::new(&self.screen.atmosphere.view, depth);
            let groups = self.post_bind(
                "spore-dof-tile",
                &self.uniforms.dof_tile,
                &PostTextures {
                    half: &self.screen.dof_half_color.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-dof-tile",
                &self.pipelines.dof_tile,
                (&groups.0, &groups.1),
                &self.screen.dof_tiles.view,
            );

            let default = PostTextures::new(&self.screen.atmosphere.view, depth);
            let groups = self.post_bind(
                "spore-dof-dilate",
                &self.uniforms.dof_dilate,
                &PostTextures {
                    tiles: &self.screen.dof_tiles.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-dof-dilate",
                &self.pipelines.dof_dilate,
                (&groups.0, &groups.1),
                &self.screen.dof_reach.view,
            );

            let default = PostTextures::new(&self.screen.atmosphere.view, depth);
            let groups = self.post_bind(
                "spore-dof-gather",
                &self.uniforms.dof_gather,
                &PostTextures {
                    half: &self.screen.dof_half_color.view,
                    reach: &self.screen.dof_reach.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-dof-gather",
                &self.pipelines.dof_gather,
                (&groups.0, &groups.1),
                &self.screen.dof_blur.view,
            );

            let default = PostTextures::new(&self.screen.atmosphere.view, depth);
            let groups = self.post_bind(
                "spore-dof-composite",
                &self.uniforms.dof,
                &PostTextures {
                    color: &self.screen.atmosphere.view,
                    blur: &self.screen.dof_blur.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-dof-composite",
                &self.pipelines.dof_composite,
                (&groups.0, &groups.1),
                &self.screen.dof_output.view,
            );
        }

        if dust_after_focus {
            // The dust draws after the depth of field so it is not blurred twice.
            let group0 = self.bind(
                "spore-after-copy-bind",
                &self.layouts.atmosphere,
                &[
                    uniform(0, &self.uniforms.atmosphere),
                    tex(1, &self.shadow.view),
                    sampler(2, &self.compare),
                    tex(3, &self.screen.depth.view),
                    tex(4, &self.screen.hdr.view),
                    tex(5, &self.screen.hdr.view),
                    tex(6, &self.screen.dof_output.view),
                    sampler(7, &self.linear),
                    sampler(8, &self.nearest),
                ],
            );
            draw(
                encoder,
                "spore-after-copy",
                Draw {
                    pipeline: &self.pipelines.atmo_copy,
                    bind_groups: &[&group0],
                    color: &[&self.screen.after.view],
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
            self.draw_dust(encoder, &self.screen.after.view);
        }

        let display_source = if dust_after_focus {
            &self.screen.after.view
        } else if aperture_px > 0.5 {
            &self.screen.dof_output.view
        } else {
            &self.screen.atmosphere.view
        };

        // Bloom.
        let mut norm = 1.0;
        {
            let mut source = display_source;
            let mut source_size = (width, height);
            for (index, level) in self.screen.bloom.iter().enumerate() {
                let down = BloomDownUniforms {
                    texel: [1.0 / source_size.0 as f32, 1.0 / source_size.1 as f32],
                    karis: if index == 0 { 1.0 } else { 0.0 },
                    clamp_max: 64.0,
                };
                self.queue.write_buffer(
                    &self.uniforms.bloom_down[index],
                    0,
                    bytemuck::bytes_of(&down),
                );
                let default = PostTextures::new(display_source, depth);
                let groups = self.post_bind(
                    "spore-bloom-down",
                    &self.uniforms.bloom_down[index],
                    &PostTextures {
                        input: source,
                        ..default
                    },
                );
                show(
                    encoder,
                    "spore-bloom-down",
                    &self.pipelines.bloom_down,
                    (&groups.0, &groups.1),
                    &level.down.view,
                );
                source = &level.down.view;
                source_size = (level.width, level.height);
            }
        }
        {
            let last = self.screen.bloom.len() - 1;
            let mut low = &self.screen.bloom[last].down.view;
            for index in (0..last).rev() {
                let low_level = &self.screen.bloom[index + 1];
                let up = BloomUpUniforms {
                    texel: [1.0 / low_level.width as f32, 1.0 / low_level.height as f32],
                    radius: 0.85,
                    _pad: 0.0,
                };
                self.queue
                    .write_buffer(&self.uniforms.bloom_up[index], 0, bytemuck::bytes_of(&up));
                let default = PostTextures::new(display_source, depth);
                let groups = self.post_bind(
                    "spore-bloom-up",
                    &self.uniforms.bloom_up[index],
                    &PostTextures {
                        low,
                        high: &self.screen.bloom[index].down.view,
                        ..default
                    },
                );
                show(
                    encoder,
                    "spore-bloom-up",
                    &self.pipelines.bloom_up,
                    (&groups.0, &groups.1),
                    &self.screen.bloom[index].up.view,
                );
                low = &self.screen.bloom[index].up.view;
                norm = 1.0 + 0.85 * norm;
            }
        }

        // Final grade (AgX) and FXAA.
        let final_uniform = FinalUniforms {
            exposure: 0.95,
            bloom_strength: 0.025,
            bloom_scale: 1.0 / norm,
            vignette: 0.35,
            grain: 0.025,
            aberration: 0.0,
            saturation: 1.45,
            contrast: 1.08,
            frame: frame.frame,
            display_p3: 0.0,
            clip_warning: 0.0,
            camera_near: CAMERA_NEAR,
            camera_far: CAMERA_FAR,
            is_ortho: 0.0,
            tonemapper: 0,
            debug_view: 0,
        };
        self.queue.write_buffer(
            &self.uniforms.final_pass,
            0,
            bytemuck::bytes_of(&final_uniform),
        );
        {
            let default = PostTextures::new(display_source, depth);
            let groups = self.post_bind(
                "spore-final",
                &self.uniforms.final_pass,
                &PostTextures {
                    color: display_source,
                    bloom: &self.screen.bloom[0].up.view,
                    ..default
                },
            );
            show(
                encoder,
                "spore-final",
                &self.pipelines.final_pass,
                (&groups.0, &groups.1),
                &self.screen.final_ldr.view,
            );
        }
        {
            let default = PostTextures::new(display_source, depth);
            let groups = self.post_bind(
                "spore-fxaa",
                &self.uniforms.final_pass,
                &PostTextures {
                    input: &self.screen.final_ldr.view,
                    ..default
                },
            );
            draw(
                encoder,
                "spore-fxaa",
                Draw {
                    pipeline: &self.pipelines.fxaa,
                    bind_groups: &[&groups.0, &groups.1],
                    color: &[target],
                    clear: Some(wgpu::Color::TRANSPARENT),
                    depth: None,
                    vertices: 0..3,
                    instances: 0..1,
                    scissor: None,
                    vertex_buffer: None,
                },
            );
        }
    }

    /// Record one whole frame.
    fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        frame: &FrameData<'_>,
    ) {
        self.time += frame.dt.max(0.0);
        let count = frame.count.max(1);
        let rows = count.div_ceil(GRAIN_SIZE).min(GRAIN_SIZE);
        let (shadow_view, shadow_projection, shadow_vp) = shadow_camera();
        let sim_shadow = simulation_shadow_matrix(&shadow_vp);

        self.init_targets(encoder);
        for (index, step) in frame.steps.iter().enumerate() {
            self.encode_step(encoder, index, step, count, rows, frame, &sim_shadow);
        }
        if !frame.steps.is_empty() {
            self.encode_lerp(encoder, frame.alpha);
        }
        self.encode_shadow(encoder, frame, shadow_view, shadow_projection, count);
        self.encode_light(encoder, frame, &sim_shadow, rows);
        self.encode_beauty(encoder, frame, count);
        let aspect = self.size.0 as f32 / self.size.1 as f32;
        let aperture_px = (0.05 * frame.focus_blur * self.size.1 as f32).max(0.0);
        let dust_after_focus = aperture_px > 0.5;
        self.encode_atmosphere(encoder, frame, aspect, aperture_px, dust_after_focus);
        self.encode_post(encoder, target, frame, aperture_px, dust_after_focus);
    }
}

/// three's `Color` conversion of an authored sRGB hex.
fn srgb_u8_to_linear(r: u8, g: u8, b: u8) -> [f32; 3] {
    let channel = |value: u8| {
        let s = value as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    [channel(r), channel(g), channel(b)]
}

fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::audio_bridge::AudioBridge;
    use crate::point10::test_support::{TestTarget, gpu};
    use std::mem::{offset_of, size_of};

    fn read_rgba32(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> Vec<[f32; 4]> {
        let width = texture.width();
        let height = texture.height();
        let row = width * 16;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-readback"),
            size: (row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("spore-readback"),
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll must succeed");
        receiver
            .recv()
            .expect("map callback must run")
            .expect("mapping must succeed");
        let mapped = slice.get_mapped_range().expect("buffer must be mapped");
        let floats: Vec<f32> = bytemuck::cast_slice(&mapped).to_vec();
        drop(mapped);
        buffer.unmap();
        floats
            .as_chunks::<4>()
            .0
            .iter()
            .map(|texel| [texel[0], texel[1], texel[2], texel[3]])
            .collect()
    }

    fn half_to_f32(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = ((bits >> 10) & 0x1f) as i32;
        let mantissa = (bits & 0x3ff) as f32;
        if exponent == 0 {
            sign * mantissa * 2.0f32.powi(-24)
        } else if exponent == 0x1f {
            if mantissa == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        } else {
            sign * (1.0 + mantissa / 1024.0) * 2.0f32.powi(exponent - 15)
        }
    }

    fn read_rg16f(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        rows: u32,
    ) -> Vec<f32> {
        let width = texture.width();
        let row = width * 4;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("spore-readback-rg16f"),
            size: (row * rows) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("spore-readback-rg16f"),
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(rows),
                },
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll must succeed");
        receiver
            .recv()
            .expect("map callback must run")
            .expect("mapping must succeed");
        let mapped = slice.get_mapped_range().expect("buffer must be mapped");
        let halves: Vec<u16> = bytemuck::cast_slice(&mapped).to_vec();
        drop(mapped);
        buffer.unmap();
        halves
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| half_to_f32(pair[0]))
            .collect()
    }

    fn validate_wgsl(source: &str, label: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{label} must parse: {}", error.emit_to_string(source)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|error| panic!("{label} must validate: {error:?}"));
    }

    #[test]
    fn every_spore_shader_parses_and_validates() {
        validate_wgsl(include_str!("simulation.wgsl"), "simulation.wgsl");
        validate_wgsl(include_str!("impostor.wgsl"), "impostor.wgsl");
        validate_wgsl(include_str!("atmosphere.wgsl"), "atmosphere.wgsl");
        validate_wgsl(include_str!("post.wgsl"), "post.wgsl");
        // The studio bake is Rust-only; the fifth WGSL-like artifact is the
        // palette/initial data, checked by data.rs's own bit-exact tests.
        assert_eq!(data::SIZE, 512);
    }

    #[test]
    fn uniform_mirrors_match_the_wgsl_layouts() {
        assert_eq!(size_of::<SimUniforms>(), 672);
        assert_eq!(offset_of!(SimUniforms, slice_offset), 0);
        assert_eq!(offset_of!(SimUniforms, first), 204);
        assert_eq!(offset_of!(SimUniforms, offset), 208);
        assert_eq!(offset_of!(SimUniforms, light_direction), 464);
        assert_eq!(offset_of!(SimUniforms, shadow_map_size), 480);
        assert_eq!(offset_of!(SimUniforms, colony_matrix), 496);
        assert_eq!(offset_of!(SimUniforms, shadow_matrix), 560);
        assert_eq!(offset_of!(SimUniforms, centres), 624);

        assert_eq!(size_of::<ImpostorUniforms>(), 688);
        assert_eq!(offset_of!(ImpostorUniforms, model), 0);
        assert_eq!(offset_of!(ImpostorUniforms, env_rotation), 192);
        assert_eq!(offset_of!(ImpostorUniforms, camera_position), 256);
        assert_eq!(offset_of!(ImpostorUniforms, sh_irradiance), 544);

        assert_eq!(size_of::<AtmosphereUniforms>(), 432);
        assert_eq!(offset_of!(AtmosphereUniforms, projection_inverse), 0);
        assert_eq!(offset_of!(AtmosphereUniforms, camera_position), 256);
        assert_eq!(offset_of!(AtmosphereUniforms, halo_color), 416);

        assert_eq!(size_of::<DofUniforms>(), 32);
        assert_eq!(size_of::<DofTileUniforms>(), 16);
        assert_eq!(size_of::<DofDilateUniforms>(), 16);
        assert_eq!(size_of::<DofGatherUniforms>(), 32);
        assert_eq!(size_of::<DofAccumulateUniforms>(), 16);
        assert_eq!(size_of::<BloomDownUniforms>(), 16);
        assert_eq!(size_of::<BloomUpUniforms>(), 16);
        assert_eq!(size_of::<FinalUniforms>(), 64);
        assert_eq!(size_of::<CopyUniforms>(), 16);
    }

    #[test]
    fn the_initial_grain_data_fills_the_512_square_textures() {
        let state = data::initial_state(&mut data::Mulberry32::new(1), data::GRAIN);
        let texels = data::SIZE * data::SIZE * 4;
        assert_eq!(state.pos.len(), texels);
        assert_eq!(state.meta.len(), texels);
        assert_eq!(state.rest.len(), texels);
        // Every clump's metadata is a valid prefix range.
        for texel in 0..data::SIZE * data::SIZE {
            let start = state.meta[texel * 4] as usize;
            let size = state.meta[texel * 4 + 1] as usize;
            assert!(size >= 1 && start + size <= data::SIZE * data::SIZE);
            assert!(size <= 40);
        }
        assert_eq!(MAX_PARTICLES, 262_144);
    }

    #[test]
    fn the_camera_is_the_upstream_perspective() {
        let mut scene = Spore::new();
        scene.resize(1600, 900);
        let (eye, target, _view, projection) = scene.camera();
        assert_eq!(target, [0.0, 0.0, 0.0]);
        assert_eq!(eye[0], 0.0);
        assert!((eye[1] - 0.2).abs() < 1e-6);
        assert!((eye[2] - 5.6).abs() < 1e-6);
        let expected = 1.0 / (CAMERA_FOV.to_radians() * 0.5).tan();
        assert!((projection[1][1] - expected).abs() < 1e-5);
        assert!((projection[2][2] - CAMERA_FAR / (CAMERA_NEAR - CAMERA_FAR)).abs() < 1e-5);
        assert_eq!(projection[2][3], -1.0);
        assert_eq!(
            projection[3][2],
            CAMERA_FAR * CAMERA_NEAR / (CAMERA_NEAR - CAMERA_FAR)
        );
    }

    #[test]
    fn the_props_publish_the_upstream_controls() {
        let scene = Spore::new();
        let props = scene.props();
        let names: Vec<&str> = props.iter().map(|prop| prop.name).collect();
        for name in [
            "spores",
            "size",
            "palette",
            "crust",
            "translucency",
            "detail",
            "wildness",
            "colonies",
            "sorting",
            "speed",
            "pace",
            "flow",
            "turbulence",
            "scale",
            "cohesion",
            "bonds",
            "tear",
            "pressure",
            "collisions",
            "drag",
            "breathe",
            "sporulation",
            "budding",
            "halo",
            "beam",
            "haze",
            "dust",
            "focusBlur",
            "focus",
            "cameraSpeed",
            "spin",
            "substeps",
        ] {
            assert!(names.contains(&name), "missing prop {name}");
        }
        let spores = props.iter().find(|prop| prop.name == "spores").unwrap();
        assert_eq!(spores.default, DEFAULT_PARTICLES);
        assert_eq!(spores.min, 10_000.0);
        assert_eq!(spores.max, MAX_PARTICLES as f32);
    }

    #[test]
    fn the_particle_prefix_is_clamped_to_the_simulation_grid() {
        let mut scene = Spore::new();
        assert_eq!(scene.particle_count(), 160_000);
        scene.apply_props(|key| match key {
            "spores" => Some(262_144.0),
            _ => None,
        });
        assert_eq!(scene.particle_count(), MAX_PARTICLES);
        scene.apply_props(|key| match key {
            "spores" => Some(1_000_000.0),
            _ => None,
        });
        assert_eq!(scene.particle_count(), MAX_PARTICLES);
        scene.apply_props(|key| match key {
            "spores" => Some(12_345.0),
            _ => None,
        });
        assert_eq!(scene.particle_count(), 12_345);
    }

    #[test]
    fn the_registry_entry_is_the_thespite_spore() {
        let scenes = crate::point10::all_scenes();
        let scene = scenes
            .iter()
            .find(|scene| scene.name() == NAME)
            .expect("Cyber Spore must be registered");
        let meta = scene.meta();
        assert_eq!(meta.name, "Cyber Spore");
        assert_eq!(meta.author, "thespite");
        assert_eq!(meta.category, "3d-scenes");
        // No alias may merge it with the independent Spore Grove scene.
        assert_eq!(
            crate::point10::canonical_scene_name("Spore Grove"),
            None,
            "Spore Grove is a separate mrdoob scene, not an alias"
        );
        assert_eq!(crate::point10::canonical_scene_name("Cyber Spore"), None);
        assert!(scenes.iter().any(|scene| scene.name() == "Spore Grove"));
    }

    #[test]
    fn texture_dimensions_match_the_source_grids() {
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping: no GPU adapter in this environment");
            return;
        };
        let mut scene = Spore::new();
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(96, 54);
        scene.init(&mut ctx);
        let gpu = scene.gpu.as_ref().expect("init must build the GPU state");
        assert_eq!(gpu.sim[0].pos.texture.width(), GRAIN_SIZE);
        assert_eq!(gpu.sim[0].pos.texture.height(), GRAIN_SIZE);
        assert_eq!(gpu.sim[0].pos.texture.format(), SIM_FORMAT);
        assert_eq!(gpu.splat.texture.width(), COARSE_ATLAS);
        assert_eq!(gpu.splat.texture.format(), FIELD_FORMAT);
        assert_eq!(gpu.fine.texture.width(), FINE_ATLAS_WIDTH);
        assert_eq!(gpu.fine.texture.height(), FINE_ATLAS_HEIGHT);
        assert_eq!(gpu.fine.texture.format(), FINE_FORMAT);
        assert_eq!(gpu.shadow.texture.width(), SHADOW_SIZE);
        assert_eq!(gpu.shadow.texture.format(), DEPTH_FORMAT);
        assert_eq!(gpu.shown[0].texture.format(), SIM_FORMAT);
        assert_eq!(gpu.light[0].texture.format(), LIGHT_FORMAT);
        assert_eq!(gpu.screen.hdr.texture.width(), 96);
        assert_eq!(gpu.screen.depth.texture.format(), DEPTH_FORMAT);
        assert_eq!(gpu.env.texture.mip_level_count(), studio::CUBE_MIPS);
    }

    #[test]
    fn the_scene_renders_a_meaningful_frame() {
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping: no GPU adapter in this environment");
            return;
        };
        let width = 96;
        let height = 54;
        let mut scene = Spore::new();
        scene.apply_props(|key| match key {
            "spores" => Some(30_000.0),
            _ => None,
        });
        let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
        ctx.resize(width, height);
        scene.init(&mut ctx);
        let target = TestTarget::new(&device, width, height);
        let mut bridge = AudioBridge::new();
        for frame in 0..2 {
            scene.update(1.0 / 60.0, &bridge);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spore-smoke"),
            });
            scene.render(&mut encoder, &target.view);
            queue.submit(Some(encoder.finish()));
            let _ = frame;
        }
        let moved = {
            let gpu = scene.gpu.as_ref().unwrap();
            let position = &gpu.sim[gpu.sim_current].pos;
            let first = read_rgba32(&device, &queue, &position.texture);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("spore-smoke-third"),
            });
            scene.update(1.0 / 60.0, &bridge);
            scene.render(&mut encoder, &target.view);
            queue.submit(Some(encoder.finish()));
            let gpu = scene.gpu.as_ref().unwrap();
            let second = read_rgba32(&device, &queue, &gpu.sim[gpu.sim_current].pos.texture);
            first
                .iter()
                .zip(second.iter())
                .filter(|(a, b)| a != b)
                .count()
        };
        assert!(
            moved > 0,
            "the fixed-step update must move at least one grain"
        );
        // The per-grain light must vary: all 1 means no shadowing was found,
        // all 0 means the depth comparison never passed.
        let rows = 30_000u32.div_ceil(GRAIN_SIZE);
        let light = {
            let gpu = scene.gpu.as_ref().unwrap();
            read_rg16f(&device, &queue, &gpu.light[gpu.light_current].texture, rows)
        };
        assert!(
            light
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value)),
            "per-grain light must stay in [0, 1]"
        );
        let lit = light.iter().filter(|value| **value > 0.75).count();
        let blocked = light.iter().filter(|value| **value < 0.5).count();
        eprintln!(
            "spore light: lit={lit} blocked={blocked} of {}",
            light.len()
        );
        assert!(lit > 0, "some grains must see the key light");
        assert!(blocked > 0, "the colony must shadow some of its own grains");
        let pixels = target.read(&device, &queue);
        let background = [pixels[0] as i32, pixels[1] as i32, pixels[2] as i32];
        let mut different = 0;
        let mut warm = 0;
        let mut bright = 0;
        let total = (width * height) as f32;
        for pixel in pixels.as_chunks::<4>().0 {
            let delta = (pixel[0] as i32 - background[0]).abs()
                + (pixel[1] as i32 - background[1]).abs()
                + (pixel[2] as i32 - background[2]).abs();
            if delta > 12 {
                different += 1;
            }
            if pixel[0] as u32 > pixel[2] as u32 + 8 && pixel[0] > 24 {
                warm += 1;
            }
            if pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32 > 160 {
                bright += 1;
            }
        }
        eprintln!(
            "spore smoke: background={background:?} different={different} warm={warm} bright={bright} of {}",
            width * height
        );
        assert!(
            different as f32 > total * 0.03,
            "the colony must cover a meaningful part of the frame ({different} of {})",
            width * height
        );
        assert!(warm > 10, "the warm studio palette must reach the screen");
        assert!(bright > 10, "lit grains must be visible");
        let _ = &mut bridge;
    }

    #[test]
    fn music_moves_the_colony() {
        let mut scene = Spore::new();
        let mut bridge = AudioBridge::new();
        scene.update(1.0 / 60.0, &bridge);
        let rest = scene.life.controls().pulse_amp;
        assert_eq!(rest, 0.0, "silence must leave the colony at rest");

        // A kick opens the swell, and its rising edge is an outward push.
        bridge.has_audio = true;
        bridge.beat_env = 1.0;
        scene.update(1.0 / 60.0, &bridge);
        let kick = scene.life.controls();
        assert!(kick.pulse_amp > 0.0, "a kick must expand the colony");
        assert!(kick.pulse_rate > 0.0, "a kick must push outward");

        // Bass holds the swell open after the kick envelope falls.
        bridge.beat_env = 0.0;
        bridge.bands[0] = 1.0;
        scene.update(1.0 / 60.0, &bridge);
        assert!(
            scene.life.controls().pulse_amp > 0.0,
            "bass must pulse the colony"
        );

        // Releasing the music pulls the mass back toward its centre.
        bridge.bands[0] = 0.0;
        scene.update(1.0 / 60.0, &bridge);
        assert!(
            scene.life.controls().pulse_rate < 0.0,
            "the release must pull inward"
        );

        // Without an audio feed the response is forced silent, whatever the
        // stale bridge values say.
        bridge.has_audio = false;
        bridge.bands[0] = 1.0;
        bridge.beat_env = 1.0;
        scene.update(1.0 / 60.0, &bridge);
        assert_eq!(scene.life.controls().pulse_amp, 0.0);
    }
}
