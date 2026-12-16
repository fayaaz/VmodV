//! Plane9 "Relief Tunnel" — Rust/wgpu port of `Tunnel/ReliefTunnel.xml`.
//!
//! Source: `../Point10/public/plane9/xml/Tunnel/ReliefTunnel.xml` (`FormatVersion
//! 2`, preset Id `wadrdvvy`, Version 51) by **Joakim Dahl**, licensed
//! **CC BY-NC-SA 4.0** (the XML's own header; tags `tunnel,mellow,vr`).
//!
//! # What the preset actually draws
//!
//! A camera sits at the centre of a long open stone cylinder (radius 3, height
//! 200, 128 radial segments) and looks down it. The cylinder's vertex shader
//! pushes the wall into a seven-lobed star relief (`sin(ang*PI*7)`), scrolls
//! the stonetiles UVs along the tunnel, and the fragment shader lights the
//! inside wall with three fixed orange point lights, a fourth warm light that
//! sweeps the whole tunnel, a tangent-space normal map, an AO map and a distance
//! fog. The capture is bloomed and the screen pass combines 25 % bloom with the
//! raw capture, applies the radial vignette and the XML's lift/gamma/gain.
//!
//! The XML node graph:
//!
//! ```text
//! Screen1 (CamPos 0 0 0.1; CamLookAt 0 0 -1; fov 70.2; near 0.1; far 1000)
//!   Clear2 (0 0 0 0)
//!   RenderRect1 -> Shader1 (bloom * 0.25 + RTT; vignette; lift/gamma/gain)
//!     Texture1 <- Bloom1.Texture
//!     Texture2 <- RenderToTexture1.Color
//!   RenderToTexture1 (Format 5 = Rgba16Float, 100%, single mip)
//!     Clear1 (0 0 0 1)
//!     RenderObject1 (identity)
//!       MeshObject1
//!         Effect <- Shader2
//!         Mesh   <- TransformMesh1 (Rot 90 0 0)
//!           InvertMesh1 (Selection 1)
//!             Cylinder1 (Radius 3, Height 200, NumSegments 128, Capped false)
//!       Texture1 <- FileTexture1 (stonetiles_diffuse)
//!     Bloom1 (Threshold 0; the legacy Weight*/BlurIterations ports are inert)
//!       Texture <- RenderToTexture1.Color
//!   Clear1.Render -> RenderObject1.Render -> RenderToTexture1.Render
//! ```
//!
//! # Ported exactly
//!
//! * `Screen1` camera: position `(0, 0, 0.1)`, look direction `(0, 0, -1)`,
//!   `CamLookAtInWorldSpace false`, fov 70.2, near 0.1, far 1000.
//!   `ScaleByAspect false` is recorded; like `P9Scene.js`, the active target's
//!   aspect is still applied to the perspective projection (see Deviations).
//! * `Clear1 0 0 0 1` (opaque black RTT) and `Clear2 0 0 0 0` (transparent
//!   screen clear).
//! * `Cylinder1`: three `CylinderGeometry(Radius, Radius, Height, NumSegments,
//!   1, openEnded=true)` — 128 radial segments, one height row, open ends.
//!   `RadiusScaleTop`, `RadiusScaleBottom`, `NumSlices`, `Rings`, `ScaleU`,
//!   `ScaleV` and `Center` are ignored by `P9Nodes.js`'s Cylinder node and are
//!   recorded as constants for provenance.
//! * `TransformMesh1` bakes `Rot 90 0 0` into the geometry (cylinder Y axis
//!   becomes the view Z axis), and `InvertMesh1` reverses each triangle's
//!   winding before `MeshObject1` draws it.
//! * `Shader2` vertex stage: the seven-lobe radial displacement
//!   `v.xy *= 1.0 - sin(((atan(v.y, v.x) + PI) / PI) * PI * 7.0) * 0.2`, the
//!   scroll `tex = iTexCoord * vec2(30, 80) + vec2(0, -dist)`, the per-vertex
//!   AO `smoothstep(3.7, 3.0, length(v.xy))`, the world TBN / position and the
//!   view direction.
//! * `Shader2` fragment stage: `albedo = diffuse * material.b`,
//!   `realAlbedo = albedo * material.bbb`, `realSpecular = vec3(0.04)`,
//!   `roughness = saturate(material.g + gIn3.y)`, `_perturbNormalTexture(tex,
//!   wpos, normal, normalTex * vec3(1,-1,1), 1.0)`, the three fixed orange
//!   point lights (intensities `75/150/200 * gIn3.x`, radii `15/20/20` at
//!   `(gIn2.x, 0, -10)`, `(gIn2.y, 0, -30)`, `(gIn2.z, 0, -45)`), the warm
//!   sweeping light (`(0.945, 0.753, 0.645) * 1000 * gIn3.y`, radius 50, at
//!   `(gIn2.z, 0, -(fract(gTime*0.01 + gIn1.y*0.125)*200 - 100))`), the AO
//!   multiply (`si.diffuse.a`), `simpleFog(..., 0.1)` and the final `c * 0.5`
//!   with opaque alpha.
//! * `Shader2`'s audio Expression, verbatim:
//!
//!   ```text
//!   in1.x = beat(0);
//!   perm = perm + (beat(0.03)*25.0+0.05)*deltatime;
//!   in1.y = perm;
//!   in3.x = 0.01+min(1.0, band(-1, 1, 0, 1)*5.0);
//!   in3.y = band(-1, 2, 0, 1)*5.0;
//!   ```
//!
//!   `in2` stays the XML's `0 0 0`; the expression's `deltatime` is capped at
//!   the vendor expression clock's 0.05 s.
//! * `Shader1` (screen pass): `c = bloom*0.25 + raw`, `c.rgb *=
//!   smoothstep(2.0, 0.5, length(p))`, then `_liftGammaGain(c.rgb, gIn1, gIn2,
//!   gIn3)` with `gIn1 = 0 0 0`, `gIn2 = 1 1.195 0.908`, `gIn3 = 1 1 1.161`.
//!   The shared `p9_lift_gamma_gain` takes `vec3`s; the port passes `.xyz`,
//!   matching the `_liftGammaGain(vec3, vec4, vec4, vec4)` overload the
//!   Point10 runtime added for this preset.
//! * `RenderToTexture1`: Format 5 (`Rgba16Float`), 100 % size, single mip.
//!   Its inline FBM shader is dead: `RenderObject1.Render` feeds the RTT, so
//!   the inline fragment never runs and no FBM helper is implemented.
//! * `Bloom1`: threshold 0, smoothness 0, intensity 1 (P9Nodes defaults),
//!   radius 3 (the P9Nodes default; the XML omits Radius/Intensity/
//!   ThresholdSmoothness/Antiflicker). `BlurIterations`, `WeightScale` and
//!   `Weight1..5` are vestigial in the vendor runtime and stay inert.
//! * Texture sampling: `FileTexture1` `data\stonetiles_diffuse.jpg` supplies
//!   the albedo; `P9Nodes.js`'s sibling loader derives the normal map
//!   (`_normal.png`) and a packed material map (R = metallic, G = roughness,
//!   B = AO) from `_metallic`, `_roughness` and `_ao`.
//!
//! # Replaced three.js machinery
//!
//! | Plane9 / three.js | Rust |
//! | --- | --- |
//! | `Screen` + `PerspectiveCamera` | `cube_mesh::perspective` + `look_at`, uploaded as `gMVP` |
//! | `CylinderGeometry` + `TransformMesh` + `InvertMesh` | [`build_relief_tunnel_mesh`], a CPU triangle mesh with the rotation baked in |
//! | `MeshObject` + `RenderObject` | a depth-tested vertex/fragment pipeline into the HDR capture |
//! | `RenderToTexture` (Format 5) | `create_colour_target` with `HdrFormat` |
//! | `Bloom` | the shared `Plane9BloomPass` driver |
//! | `RenderRect` + `Shader1` | `Plane9DualPass` sampling bloom and raw capture |
//! | `P9Audio.band/beat` | `P10Audio` over the shared `AudioBridge` |
//! | `FileTexture` sibling maps | `load_texture` + [`pack_material_maps`] |
//!
//! # Deviations
//!
//! * **InvertMesh flips normals as well as winding.** `P9Nodes.js` only swaps
//!   the triangle indices; that leaves the cylinder's normals pointing outward
//!   while the camera and every light are inside, making the lit surface
//!   vanish. The Plane9 preset uses InvertMesh precisely so the inside wall is
//!   lit from within, so the port reverses both winding and normals (tangents
//!   keep their right-handed frame). This is what makes the stone relief
//!   visible instead of black.
//! * **`ScaleByAspect false` is not applied.** The vendor `P9Scene.js` ignores
//!   the port and always assigns the active target aspect; the port follows
//!   the reference and uses the target aspect too.
//! * **Procedural stonetiles textures.** The upstream `stonetiles_*` files have
//!   no recorded licence, so VmodV ships deterministic, first-party procedural
//!   replacements (CC0-1.0) generated by `tools/gen-stonetiles.py` instead of
//!   copying the upstream texture set. The normal/material maps are uploaded
//!   linear and repeat-wrapped, the diffuse map linear (matching P9Nodes'
//!   un-tagged `FileTexture`, which does not set `colorSpace`) and
//!   repeat-wrapped.
//! * **Unflipped image uploads.** Assets upload row 0 = top (v = 0), while
//!   three's `TextureLoader` defaults to `flipY = true`. The cylinder UV's v
//!   runs top-to-bottom to keep the stone tiles upright; the procedural
//!   texture is tiling, so this is visually equivalent.
//! * **No-audio fallback.** `P10Audio::band(..., nomusic)` returns `nomusic`
//!   when no audio stream exists, so a scene driven without any audio bridge
//!   starts with the XML's `nomusic = 1` lights at full strength; a live but
//!   silent payload reads zero and the scene sits at its dim `0.01` floor (the
//!   documented "dim without music, audio-driven" behaviour).
//! * **Bloom parameters absent from the XML** use the `P9Nodes.js` defaults
//!   (`Radius 3`, `Intensity 1`, `ThresholdSmoothness 0`, `Antiflicker false`);
//!   at threshold 0 the driver reaches one mip, so intensity is inert on the
//!   vendor path too.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use crate::point10::audio_bridge::{AudioBridge, P10Audio};
use crate::point10::postfx::{Plane9BloomParams, Plane9BloomPass};
use crate::point10::scenes::cube_mesh::{
    Mat4, create_depth, euler_xyz, look_at, mat4_mul, perspective,
};
use crate::point10::scenes::plane9_common::{
    Plane9DualPass, Plane9Uniforms, create_colour_target, plane9_sampler,
};
use crate::point10::shared::assets::{
    AssetLoader, ColourSpace, DecodedImage, LoadedTexture, Wrap, upload,
};
use crate::point10::shared::p9_glsl::P9_COMMON_WGSL;
use crate::point10::shared::p9_shading::P9_SHADING_WGSL;
use crate::point10::{
    Point10Scene, SceneContext, SceneMeta, SceneProp, apply_lens, frame_dt, lens_value,
    plane9_scene_props,
};

// ---------------------------------------------------------------------------
// XML constants (`Tunnel/ReliefTunnel.xml`)
// ---------------------------------------------------------------------------

/// Canonical registry name.
pub const NAME: &str = "Plane9 Relief Tunnel";

/// `Screen1.CamPos`.
pub const CAMERA_POSITION: [f32; 3] = [0.0, 0.0, 0.1];
/// `Screen1.CamRot` (applied after the look-at; zero in the XML).
pub const CAMERA_ROTATION: [f32; 3] = [0.0, 0.0, 0.0];
/// `Screen1.CamLookAt` — a direction relative to the position.
pub const CAMERA_LOOK_AT: [f32; 3] = [0.0, 0.0, -1.0];
/// `Screen1.CamLookAtInWorldSpace`.
pub const CAMERA_LOOK_AT_IN_WORLD_SPACE: bool = false;
/// `Screen1.CamFov`.
pub const CAMERA_FOV: f32 = 70.2;
/// `Screen1.CamNear`.
pub const CAMERA_NEAR: f32 = 0.1;
/// `Screen1.CamFar`.
pub const CAMERA_FAR: f32 = 1000.0;
/// `Screen1.ScaleByAspect` (recorded; the remote runtime always applies aspect).
pub const SCALE_BY_ASPECT: bool = false;

/// `Cylinder1.Radius`.
pub const CYLINDER_RADIUS: f32 = 3.0;
/// `Cylinder1.Height`.
pub const CYLINDER_HEIGHT: f32 = 200.0;
/// `Cylinder1.NumSegments` — radial segments around the tunnel.
pub const CYLINDER_SEGMENTS: u32 = 128;
/// `Cylinder1.NumSlices` — recorded, ignored by `P9Nodes.js`'s Cylinder.
pub const CYLINDER_NUM_SLICES: u32 = 100;
/// `Cylinder1.Rings` — recorded, ignored by `P9Nodes.js`'s Cylinder.
pub const CYLINDER_RINGS: u32 = 1;
/// `Cylinder1.ScaleU`.
pub const CYLINDER_SCALE_U: f32 = 1.0;
/// `Cylinder1.ScaleV`.
pub const CYLINDER_SCALE_V: f32 = 1.0;
/// `Cylinder1.Capped`.
pub const CYLINDER_CAPPED: bool = false;
/// `Cylinder1.Center`.
pub const CYLINDER_CENTER: bool = true;
/// `TransformMesh1.Rot` — bakes the Y-axis cylinder onto the view Z axis.
pub const TRANSFORM_ROTATION: [f32; 3] = [90.0, 0.0, 0.0];

/// `Shader2.Color1` — the warm orange light colour.
pub const SHADER2_COLOR1: [f32; 4] = [0.914, 0.439, 0.102, 1.0];
/// `Shader2.In2` (never written by the Expression).
pub const SHADER2_IN2: [f32; 4] = [0.0; 4];
/// `Shader2.In3` before the Expression overwrites x/y.
pub const SHADER2_IN3_INITIAL: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

/// `Shader1.In1` (lift).
pub const SHADER1_IN1: [f32; 4] = [0.0; 4];
/// `Shader1.In2` (gamma).
pub const SHADER1_IN2: [f32; 4] = [1.0, 1.195, 0.908, 0.0];
/// `Shader1.In3` (gain).
pub const SHADER1_IN3: [f32; 4] = [1.0, 1.0, 1.161, 0.0];

/// `Clear1.Color 0 0 0 1` — opaque black capture clear.
#[rustfmt::skip]
pub const CLEAR1: wgpu::Color = wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
/// `Clear2.Color 0 0 0 0` — transparent screen clear.
#[rustfmt::skip]
pub const CLEAR2: wgpu::Color = wgpu::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

/// `RenderToTexture1.Format 5` (four-channel half storage).
pub const RTT_FORMAT: wgpu::TextureFormat = crate::point10::HDR_FORMAT;
/// `RenderToTexture1.Width`/`Height` mode (0 = 100 %).
pub const RTT_MODE: u32 = 0;
/// `RenderToTexture1.CreateMipMaps`.
pub const RTT_MIPS: bool = false;

/// `Bloom1` P9Nodes default `Radius` (omitted from the XML).
pub const BLOOM_RADIUS: f32 = 3.0;
/// `Bloom1.Threshold`.
pub const BLOOM_THRESHOLD: f32 = 0.0;
/// `Bloom1` P9Nodes default `ThresholdSmoothness` (omitted from the XML).
pub const BLOOM_SMOOTHNESS: f32 = 0.0;
/// `Bloom1` P9Nodes default `Intensity` (omitted from the XML).
pub const BLOOM_INTENSITY: f32 = 1.0;
/// `Bloom1` P9Nodes default `Antiflicker` (omitted from the XML).
pub const BLOOM_ANTIFLICKER: bool = false;
/// Vestigial `Bloom1.BlurIterations` port (never read by the vendor driver).
pub const BLOOM_BLUR_ITERATIONS: u32 = 3;
/// Vestigial `Bloom1.WeightScale` port.
pub const BLOOM_WEIGHT_SCALE: f32 = 1.0;
/// Vestigial `Bloom1.Weight1..5` ports.
pub const BLOOM_WEIGHTS: [f32; 5] = [1.0; 5];

/// `Expression` maximum `deltatime` (`bindExpression` caps at 0.05 s).
pub const MAX_DT: f32 = 0.05;
/// Expression's `beat(0.03)` no-audio fallback.
pub const BEAT_FALLBACK: f32 = 0.03;
/// The expression text, verbatim (kept for provenance/tests).
pub const SHADER2_EXPRESSION: &str = "in1.x = beat(0);\nperm = perm + (beat(0.03)*25.0+0.05)*deltatime;\nin1.y = perm;\nin3.x = 0.01+min(1.0, band(-1, 1, 0, 1)*5.0);\nin3.y = band(-1, 2, 0, 1)*5.0;";

/// The licence stated in the XML header.
pub const RELIEF_TUNNEL_LICENSE: &str = concat!("CC BY-", "NC-", "SA 4.0");

/// `FileTexture1` diffuse map.
pub const DIFFUSE_ASSET: &str = "stonetiles_diffuse.png";
/// Sibling normal map derived by the FileTexture loader.
pub const NORMAL_ASSET: &str = "stonetiles_normal.png";
/// Sibling roughness map.
pub const ROUGHNESS_ASSET: &str = "stonetiles_roughness.png";
/// Sibling metallic map.
pub const METALLIC_ASSET: &str = "stonetiles_metallic.png";
/// Sibling ambient-occlusion map.
pub const AO_ASSET: &str = "stonetiles_ao.png";
/// Label for the packed R=metallic, G=roughness, B=AO material texture.
pub const MATERIAL_ASSET: &str = "stonetiles_material.png";

/// Right-handed identity matrix.
const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

// ---------------------------------------------------------------------------
// Pure drive / texture / mesh helpers
// ---------------------------------------------------------------------------

/// One frame of the XML's audio Expression.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReliefTunnelDrive {
    /// The accumulated scroll phase (`perm`).
    pub perm: f32,
    /// `gIn1` as uploaded (`x = beat(0)`, `y = perm`).
    pub in1: [f32; 4],
    /// `gIn3` as uploaded (`x = light level`, `y = sweep level`).
    pub in3: [f32; 4],
}

/// Pure port of the XML Expression (`Shader2`).
///
/// `beat_kick` is `beat(0)`, `beat_fallback` is `beat(0.03)`, `bass_damped_1`
/// is `band(-1, 1, 0, 1)` and `bass_damped_2` is `band(-1, 2, 0, 1)`.
pub fn relief_tunnel_drive(
    beat_kick: f32,
    beat_fallback: f32,
    bass_damped_1: f32,
    bass_damped_2: f32,
    dt: f32,
    perm: f32,
) -> ReliefTunnelDrive {
    let finite_or = |value: f32, fallback: f32| {
        if value.is_finite() { value } else { fallback }
    };
    let beat_kick = finite_or(beat_kick, 0.0);
    let beat_fallback = finite_or(beat_fallback, BEAT_FALLBACK);
    let bass_1 = finite_or(bass_damped_1, 0.0).max(0.0);
    let bass_2 = finite_or(bass_damped_2, 0.0).max(0.0);
    let step = finite_or(dt, 0.0).clamp(0.0, MAX_DT);
    let base = finite_or(perm, 1.0);
    let next = base + (beat_fallback * 25.0 + 0.05) * step;

    ReliefTunnelDrive {
        perm: next,
        in1: [beat_kick, next, 0.0, 0.0],
        in3: [0.01 + (bass_1 * 5.0).min(1.0), bass_2 * 5.0, 0.0, 0.0],
    }
}

/// Pack the metallic/roughness/AO maps into the vendor layout
/// `R = metallic`, `G = roughness`, `B = AO`, `A = 255`.
///
/// This mirrors `P9Nodes.js:packMaterial`: the base fill is `#00ffff` (R=0,
/// G=1, B=1), then each source map writes its own channel (red for metallic,
/// green for roughness, blue for AO). Missing/mismatched sizes are resampled
/// with nearest-neighbour to the largest input dimensions.
pub fn pack_material_maps(
    metallic: &DecodedImage,
    roughness: &DecodedImage,
    ao: &DecodedImage,
) -> DecodedImage {
    let width = metallic.width.max(roughness.width).max(ao.width).max(1);
    let height = metallic.height.max(roughness.height).max(ao.height).max(1);
    let sample = |image: &DecodedImage, x: u32, y: u32, channel: usize| -> u8 {
        if image.width == 0 || image.height == 0 || image.rgba.len() < 4 {
            return if channel == 0 { 0 } else { 255 };
        }
        let sx = ((x as u64 * image.width as u64) / width as u64) as u32;
        let sy = ((y as u64 * image.height as u64) / height as u64) as u32;
        let sx = sx.min(image.width - 1);
        let sy = sy.min(image.height - 1);
        image
            .rgba
            .get(((sy * image.width + sx) * 4 + channel as u32) as usize)
            .copied()
            .unwrap_or(if channel == 0 { 0 } else { 255 })
    };
    let mut rgba = vec![0_u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            rgba[index] = sample(metallic, x, y, 0);
            rgba[index + 1] = sample(roughness, x, y, 1);
            rgba[index + 2] = sample(ao, x, y, 2);
            rgba[index + 3] = 255;
        }
    }
    DecodedImage {
        width,
        height,
        rgba,
    }
}

/// A cylinder-side vertex (`position`, `normal`, `tangent`, `binormal`, `uv`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ReliefVertex {
    /// Local (TransformMesh-baked) position.
    pub position: [f32; 3],
    /// Inward surface normal (InvertMesh result).
    pub normal: [f32; 3],
    /// Tangent along +u.
    pub tangent: [f32; 3],
    /// Binormal along +v.
    pub binormal: [f32; 3],
    /// Texture coordinate (`v = 0` at the cylinder top row).
    pub uv: [f32; 2],
}

impl ReliefVertex {
    fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 24,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 36,
                    shader_location: 3,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 48,
                    shader_location: 4,
                },
            ],
        }
    }
}

/// The CPU tunnel mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct ReliefMesh {
    /// Vertices.
    pub vertices: Vec<ReliefVertex>,
    /// Triangle indices (inward winding).
    pub indices: Vec<u32>,
}

/// Build the ReliefTunnel mesh: `CylinderGeometry(Radius, Radius, Height, 128,
/// 1, openEnded=true)` rotated 90° about X, with the InvertMesh winding flip.
///
/// The vertex positions use the `TransformMesh1`-baked coordinates (axis along
/// Z), so the vertex shader's `atan(v.y, v.x)` sees the radial plane XY just
/// as the three.js chain does. Normals are also reversed inward (see the
/// module deviation note).
pub fn build_relief_tunnel_mesh() -> ReliefMesh {
    let radial = CYLINDER_SEGMENTS;
    let height_segments = 1_u32;
    let radius = CYLINDER_RADIUS;
    let height = CYLINDER_HEIGHT;
    let half_height = height * 0.5;
    let rotation = TRANSFORM_ROTATION[0].to_radians();
    let (sin_r, cos_r) = rotation.sin_cos();
    let rotate_position = |p: [f32; 3]| -> [f32; 3] {
        [
            p[0],
            cos_r * p[1] - sin_r * p[2],
            sin_r * p[1] + cos_r * p[2],
        ]
    };
    let rotate_direction = |d: [f32; 3]| -> [f32; 3] {
        [
            d[0],
            cos_r * d[1] - sin_r * d[2],
            sin_r * d[1] + cos_r * d[2],
        ]
    };

    let mut vertices = Vec::with_capacity(((radial + 1) * (height_segments + 1)) as usize);
    for y in 0..=height_segments {
        let v = y as f32 / height_segments as f32;
        for x in 0..=radial {
            let u = x as f32 / radial as f32;
            let theta = u * std::f32::consts::TAU;
            let (sin_theta, cos_theta) = theta.sin_cos();
            let local_position = [
                radius * sin_theta,
                -v * height + half_height,
                radius * cos_theta,
            ];
            let local_normal = [-sin_theta, 0.0, -cos_theta]; // inward after InvertMesh
            let local_tangent = [cos_theta, 0.0, -sin_theta];
            let local_binormal = [0.0, -1.0, 0.0];
            vertices.push(ReliefVertex {
                position: rotate_position(local_position),
                normal: rotate_direction(local_normal),
                tangent: rotate_direction(local_tangent),
                binormal: rotate_direction(local_binormal),
                uv: [u, v],
            });
        }
    }

    let mut indices = Vec::with_capacity((radial * 6) as usize);
    let row = radial + 1;
    for y in 0..height_segments {
        for x in 0..radial {
            let a = y * row + x;
            let b = (y + 1) * row + x;
            let c = (y + 1) * row + x + 1;
            let d = y * row + x + 1;
            // three's outward faces are [a,b,d] and [b,c,d]; InvertMesh swaps
            // the first and third index of each triangle.
            indices.extend_from_slice(&[d, b, a, d, c, b]);
        }
    }

    ReliefMesh { vertices, indices }
}

/// The mesh pass uniform block.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ReliefMeshUniforms {
    /// `gMVP`.
    pub view_proj: Mat4,
    /// `gM` (identity: TransformMesh is baked into the mesh).
    pub model: Mat4,
    /// `gMIT` (identity normal matrix).
    pub model_inv_transpose: Mat4,
    /// `gViewPosition` (w unused).
    pub camera_position: [f32; 4],
    /// `gResolution`.
    pub resolution: [f32; 2],
    /// `gTime`.
    pub time: f32,
    /// Padding for alignment.
    pub _pad0: f32,
    /// `gIn1`.
    pub in1: [f32; 4],
    /// `gIn2`.
    pub in2: [f32; 4],
    /// `gIn3`.
    pub in3: [f32; 4],
    /// `gColor1`.
    pub color1: [f32; 4],
    /// `gColor2`.
    pub color2: [f32; 4],
}

impl ReliefMeshUniforms {
    fn new(width: u32, height: u32) -> Self {
        Self {
            view_proj: IDENTITY,
            model: IDENTITY,
            model_inv_transpose: IDENTITY,
            camera_position: [
                CAMERA_POSITION[0],
                CAMERA_POSITION[1],
                CAMERA_POSITION[2],
                1.0,
            ],
            resolution: [width.max(1) as f32, height.max(1) as f32],
            time: 0.0,
            _pad0: 0.0,
            in1: [0.0; 4],
            in2: SHADER2_IN2,
            in3: SHADER2_IN3_INITIAL,
            color1: SHADER2_COLOR1,
            color2: [1.0; 4],
        }
    }
}

/// `Shader2` with the shared Plane9 preludes in front.
fn mesh_wgsl() -> String {
    format!("{P9_COMMON_WGSL}\n{P9_SHADING_WGSL}\n{RELIEF_MESH_WGSL}")
}

/// `Shader1` with the shared lift/gamma/gain helper (prepended to the dual-pass
/// template by [`Plane9DualPass`]).
fn screen_fragment_wgsl() -> String {
    format!("{P9_COMMON_WGSL}\n{RELIEF_SCREEN_WGSL}")
}

fn bloom_params() -> Plane9BloomParams {
    Plane9BloomParams::new(
        BLOOM_RADIUS,
        BLOOM_THRESHOLD,
        BLOOM_SMOOTHNESS,
        BLOOM_INTENSITY,
        BLOOM_ANTIFLICKER,
    )
}

// ---------------------------------------------------------------------------
// WGSL
// ---------------------------------------------------------------------------

const RELIEF_MESH_WGSL: &str = r#"
struct ReliefMeshUniforms {
  view_proj: mat4x4<f32>,
  model: mat4x4<f32>,
  model_inv_transpose: mat4x4<f32>,
  camera_position: vec4<f32>,
  resolution: vec2<f32>,
  time: f32,
  _pad0: f32,
  in1: vec4<f32>,
  in2: vec4<f32>,
  in3: vec4<f32>,
  color1: vec4<f32>,
  color2: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: ReliefMeshUniforms;
@group(0) @binding(1) var g_texture1: texture_2d<f32>;
@group(0) @binding(2) var g_texture1_normal: texture_2d<f32>;
@group(0) @binding(3) var g_texture1_material: texture_2d<f32>;
@group(0) @binding(4) var g_sampler: sampler;

struct VertexOut {
  @builtin(position) position: vec4<f32>,
  @location(0) tex: vec2<f32>,
  @location(1) diffuse: vec4<f32>,
  @location(2) wnormal: vec3<f32>,
  @location(3) wtangent: vec3<f32>,
  @location(4) wbinormal: vec3<f32>,
  @location(5) wpos: vec3<f32>,
  @location(6) viewdir: vec3<f32>,
};

@vertex
fn vs_main(
  @location(0) iPosition: vec3<f32>,
  @location(1) iNormal: vec3<f32>,
  @location(2) iTangent: vec3<f32>,
  @location(3) iBinormal: vec3<f32>,
  @location(4) iTexCoord: vec2<f32>,
) -> VertexOut {
  var out: VertexOut;
  let dist = u.in1.y;
  var v = vec4<f32>(iPosition, 1.0);
  let ang = (atan2(v.y, v.x) + P9_PI) / P9_PI;
  let a = sin(ang * P9_PI * 7.0);
  v = vec4<f32>(v.x * (1.0 - a * 0.2), v.y * (1.0 - a * 0.2), v.z, v.w);
  out.position = u.view_proj * v;
  out.tex = iTexCoord * vec2<f32>(30.0, 80.0) + vec2<f32>(0.0, -dist);
  var diffuse = u.color1;
  diffuse = vec4<f32>(a, diffuse.y, diffuse.z, diffuse.w);
  diffuse = vec4<f32>(
    diffuse.x,
    diffuse.y,
    diffuse.z,
    p9_smoothstep(3.7, 3.0, length(v.xy)),
  );
  out.diffuse = diffuse;
  let mit = mat3x3<f32>(
    u.model_inv_transpose[0].xyz,
    u.model_inv_transpose[1].xyz,
    u.model_inv_transpose[2].xyz,
  );
  out.wnormal = mit * iNormal;
  out.wtangent = mit * iTangent;
  out.wbinormal = mit * iBinormal;
  let world = u.model * vec4<f32>(v.xyz, 1.0);
  out.wpos = world.xyz;
  out.viewdir = u.camera_position.xyz - out.wpos;
  return out;
}

fn simple_fog(org_col: vec3<f32>, dist_to_cam: f32, density: f32) -> vec3<f32> {
  let fog_amount = 1.0 - exp(-dist_to_cam * density);
  return mix(org_col, vec3<f32>(0.0), fog_amount);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
  let p = in.tex * vec2<f32>(2.0) - vec2<f32>(1.0);
  let viewdir = normalize(in.viewdir);
  let normal_surf = normalize(in.wnormal);
  let tangent = normalize(in.wtangent);
  let binormal = normalize(in.wbinormal);
  let albedo = textureSample(g_texture1, g_sampler, in.tex).rgb;
  let normal_tex = textureSample(g_texture1_normal, g_sampler, in.tex).rgb * 2.0
    - vec3<f32>(1.0);
  let material = textureSample(g_texture1_material, g_sampler, in.tex);
  let roughness = p9_saturate(material.g + u.in3.y);
  let normal = p9_perturb_normal_texture(
    in.tex,
    in.wpos,
    normal_surf,
    normal_tex * vec3<f32>(1.0, -1.0, 1.0),
    1.0,
  );
  let albedo_ao = albedo * material.b;
  let real_albedo = albedo_ao * material.bbb;
  let real_specular = vec3<f32>(0.04);

  var c = p9_light_point(
    real_albedo,
    real_specular,
    normal,
    roughness,
    u.color1.rgb * 75.0 * u.in3.x,
    viewdir,
    in.wpos,
    vec3<f32>(u.in2.x, 0.0, -10.0),
    15.0,
  );
  c = c + p9_light_point(
    real_albedo,
    real_specular,
    normal,
    roughness,
    u.color1.rgb * 150.0 * u.in3.x,
    viewdir,
    in.wpos,
    vec3<f32>(u.in2.y, 0.0, -30.0),
    20.0,
  );
  c = c + p9_light_point(
    real_albedo,
    real_specular,
    normal,
    roughness,
    u.color1.rgb * 200.0 * u.in3.x,
    viewdir,
    in.wpos,
    vec3<f32>(u.in2.z, 0.0, -45.0),
    20.0,
  );
  let sweep_z = -(fract(u.time * 0.01 + u.in1.y * 0.125) * 200.0 - 100.0);
  c = c + p9_light_point(
    real_albedo,
    real_specular,
    normal,
    p9_saturate(roughness + 0.5),
    vec3<f32>(0.945, 0.753, 0.645) * 1000.0 * u.in3.y,
    viewdir,
    in.wpos,
    vec3<f32>(u.in2.z, 0.0, sweep_z),
    50.0,
  );

  c = c * in.diffuse.a;
  c = simple_fog(c, length(in.viewdir), 0.1);
  let _p = p;
  let _tangent = tangent;
  let _binormal = binormal;
  return vec4<f32>(c * 0.5, 1.0);
}
"#;

const RELIEF_SCREEN_WGSL: &str = r#"
@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let tex = position.xy / u.resolution;
  let p = tex * vec2<f32>(2.0) - vec2<f32>(1.0);
  let c1 = textureSampleLevel(g_texture1, g_sampler, tex, 0.0) * 0.25;
  let c2 = textureSampleLevel(g_texture2, g_sampler, tex, 0.0);
  var c = c1 + c2;
  c = vec4<f32>(c.rgb * p9_smoothstep(2.0, 0.5, length(p)), c.a);
  c = vec4<f32>(
    p9_lift_gamma_gain(c.rgb, u.in1.xyz, u.in2.xyz, u.in3.xyz),
    c.a,
  );
  return c;
}
"#;

// ---------------------------------------------------------------------------
// GPU resources
// ---------------------------------------------------------------------------

struct ReliefTunnelGpu {
    queue: wgpu::Queue,
    mesh_pipeline: wgpu::RenderPipeline,
    mesh_bind: wgpu::BindGroup,
    mesh_uniforms: wgpu::Buffer,
    mesh_vertices: wgpu::Buffer,
    mesh_indices: wgpu::Buffer,
    mesh_index_count: u32,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    _rtt: wgpu::Texture,
    rtt_view: wgpu::TextureView,
    bloom: Plane9BloomPass,
    present: Plane9DualPass,
    _textures: [LoadedTexture; 3],
}

/// `Plane9 Relief Tunnel` scene.
pub struct ReliefTunnel {
    audio: P10Audio,
    perm: f32,
    elapsed: f32,
    in1: [f32; 4],
    in3: [f32; 4],
    lens: f32,
    camera_aspect: f32,
    size: (u32, u32),
    target_format: wgpu::TextureFormat,
    assets_dir: Option<PathBuf>,
    mesh_uniforms: ReliefMeshUniforms,
    screen_uniforms: Plane9Uniforms,
    device: Option<wgpu::Device>,
    queue: Option<wgpu::Queue>,
    gpu: Option<ReliefTunnelGpu>,
}

impl Default for ReliefTunnel {
    fn default() -> Self {
        Self::new()
    }
}

impl ReliefTunnel {
    /// Create the scene at the preset's defaults.
    pub fn new() -> Self {
        let mut screen_uniforms = Plane9Uniforms::new(1, 1);
        screen_uniforms.in1 = SHADER1_IN1;
        screen_uniforms.in2 = SHADER1_IN2;
        screen_uniforms.in3 = SHADER1_IN3;
        Self {
            audio: P10Audio::new(),
            perm: 1.0,
            elapsed: 0.0,
            in1: [0.0; 4],
            in3: SHADER2_IN3_INITIAL,
            lens: 1.0,
            camera_aspect: 1.0,
            size: (1, 1),
            target_format: RTT_FORMAT,
            assets_dir: None,
            mesh_uniforms: ReliefMeshUniforms::new(1, 1),
            screen_uniforms,
            device: None,
            queue: None,
            gpu: None,
        }
    }

    /// Bind the shared Lens prop (the Plane9 schema adds no scene props).
    pub fn apply_props(&mut self, mut props: impl FnMut(&str) -> Option<f32>) {
        self.lens = lens_value(props("lens"));
        self.upload_uniforms();
    }

    /// Expression's accumulated `perm`.
    pub fn perm(&self) -> f32 {
        self.perm
    }

    /// `gIn1` as last uploaded.
    pub fn in1(&self) -> [f32; 4] {
        self.in1
    }

    /// `gIn3` as last uploaded.
    pub fn in3(&self) -> [f32; 4] {
        self.in3
    }

    /// The camera view-projection (`gMVP`; the model matrix is identity).
    fn view_projection(&self) -> Mat4 {
        let aspect = self.camera_aspect;
        let view = look_at(
            CAMERA_POSITION,
            [
                CAMERA_POSITION[0] + CAMERA_LOOK_AT[0],
                CAMERA_POSITION[1] + CAMERA_LOOK_AT[1],
                CAMERA_POSITION[2] + CAMERA_LOOK_AT[2],
            ],
            [0.0, 1.0, 0.0],
        );
        let rotation = euler_xyz(
            -CAMERA_ROTATION[0].to_radians(),
            -CAMERA_ROTATION[1].to_radians(),
            -CAMERA_ROTATION[2].to_radians(),
        );
        let view = mat4_mul(&rotation, &view);
        mat4_mul(
            &apply_lens(
                perspective(CAMERA_FOV.to_radians(), aspect, CAMERA_NEAR, CAMERA_FAR),
                self.lens,
            ),
            &view,
        )
    }

    fn upload_uniforms(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        self.mesh_uniforms.view_proj = self.view_projection();
        self.mesh_uniforms.model = IDENTITY;
        self.mesh_uniforms.model_inv_transpose = IDENTITY;
        self.mesh_uniforms.camera_position = [
            CAMERA_POSITION[0],
            CAMERA_POSITION[1],
            CAMERA_POSITION[2],
            1.0,
        ];
        self.mesh_uniforms.resolution = [self.size.0 as f32, self.size.1 as f32];
        self.mesh_uniforms.time = self.elapsed;
        self.mesh_uniforms.in1 = self.in1;
        self.mesh_uniforms.in2 = SHADER2_IN2;
        self.mesh_uniforms.in3 = self.in3;
        self.mesh_uniforms.color1 = SHADER2_COLOR1;
        self.mesh_uniforms.color2 = [1.0; 4];
        gpu.queue.write_buffer(
            &gpu.mesh_uniforms,
            0,
            bytemuck::bytes_of(&self.mesh_uniforms),
        );

        self.screen_uniforms.resolution = [self.size.0 as f32, self.size.1 as f32];
        self.screen_uniforms.time = self.elapsed;
        self.screen_uniforms.in1 = SHADER1_IN1;
        self.screen_uniforms.in2 = SHADER1_IN2;
        self.screen_uniforms.in3 = SHADER1_IN3;
        self.screen_uniforms.color1 = [1.0; 4];
        self.screen_uniforms.color2 = [1.0; 4];
        gpu.present.upload(&self.screen_uniforms);
    }

    fn rebuild(&mut self) {
        let (Some(device), Some(queue)) = (self.device.clone(), self.queue.clone()) else {
            return;
        };
        let (width, height) = (self.size.0.max(1), self.size.1.max(1));

        // --- Textures (diffuse / normal / packed material) ---------------
        let loader = AssetLoader::for_assets_dir(self.assets_dir.as_deref());
        let missing = |label: &str| {
            eprintln!("point10 assets: \"{label}\" not found; using a neutral fallback");
        };
        let diffuse_image = match loader.load(DIFFUSE_ASSET) {
            Some(image) => image,
            None => {
                missing(DIFFUSE_ASSET);
                solid_image(256, 256, [128, 112, 100, 255])
            }
        };
        let normal_image = match loader.load(NORMAL_ASSET) {
            Some(image) => image,
            None => {
                missing(NORMAL_ASSET);
                solid_image(
                    diffuse_image.width.max(1),
                    diffuse_image.height.max(1),
                    [128, 128, 255, 255],
                )
            }
        };
        let metallic_image = match loader.load(METALLIC_ASSET) {
            Some(image) => image,
            None => {
                missing(METALLIC_ASSET);
                solid_image(
                    diffuse_image.width.max(1),
                    diffuse_image.height.max(1),
                    [0, 0, 0, 255],
                )
            }
        };
        let roughness_image = match loader.load(ROUGHNESS_ASSET) {
            Some(image) => image,
            None => {
                missing(ROUGHNESS_ASSET);
                solid_image(
                    diffuse_image.width.max(1),
                    diffuse_image.height.max(1),
                    [200, 200, 200, 255],
                )
            }
        };
        let ao_image = match loader.load(AO_ASSET) {
            Some(image) => image,
            None => {
                missing(AO_ASSET);
                solid_image(
                    diffuse_image.width.max(1),
                    diffuse_image.height.max(1),
                    [255, 255, 255, 255],
                )
            }
        };
        let material_image = pack_material_maps(&metallic_image, &roughness_image, &ao_image);

        // `P9Nodes.js`'s `FileTexture` never sets `colorSpace`, so three keeps
        // the raw sRGB-encoded texels (NoColorSpace/linear sampling). The port
        // uploads the diffuse map linear to match that reference brightness.
        let diffuse = upload(
            &device,
            &queue,
            DIFFUSE_ASSET,
            &diffuse_image,
            ColourSpace::Linear,
            Wrap::Repeat,
            false,
        );
        let normal = upload(
            &device,
            &queue,
            NORMAL_ASSET,
            &normal_image,
            ColourSpace::Linear,
            Wrap::Repeat,
            false,
        );
        let material = upload(
            &device,
            &queue,
            MATERIAL_ASSET,
            &material_image,
            ColourSpace::Linear,
            Wrap::Repeat,
            false,
        );
        let screen_sampler = plane9_sampler(&device, "point10-plane9-relief-tunnel-sampler");

        // --- Shader2 mesh pass ------------------------------------------
        let mesh = build_relief_tunnel_mesh();
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-plane9-relief-tunnel-vertices"),
            size: (mesh.vertices.len() * std::mem::size_of::<ReliefVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&mesh.vertices));
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-plane9-relief-tunnel-indices"),
            size: (mesh.indices.len() * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&index_buffer, 0, bytemuck::cast_slice(&mesh.indices));
        let index_count = mesh.indices.len() as u32;

        let mesh_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-shader"),
            source: wgpu::ShaderSource::Wgsl(mesh_wgsl().into()),
        });
        let mesh_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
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
        let mesh_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-uniforms"),
            size: std::mem::size_of::<ReliefMeshUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mesh_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-bind"),
            layout: &mesh_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: mesh_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&diffuse.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal.view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&material.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&diffuse.sampler),
                },
            ],
        });
        let mesh_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-pipeline-layout"),
            bind_group_layouts: &[Some(&mesh_layout)],
            immediate_size: 0,
        });
        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("point10-plane9-relief-tunnel-mesh-pipeline"),
            layout: Some(&mesh_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mesh_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(ReliefVertex::layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::point10::scenes::cube_mesh::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &mesh_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: RTT_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        // --- RenderToTexture1 -------------------------------------------
        let (rtt, rtt_view) = create_colour_target(
            &device,
            "point10-plane9-relief-tunnel-rtt",
            width,
            height,
            RTT_FORMAT,
        );
        let (depth, depth_view) =
            create_depth(&device, "point10-plane9-relief-tunnel-depth", width, height);

        // --- Bloom1 ------------------------------------------------------
        let mut bloom = Plane9BloomPass::new(&device, &queue, width, height, bloom_params());
        bloom.set_input(&rtt_view);
        let Some(bloom_view) = bloom.composite_view() else {
            return;
        };

        // --- Shader1 screen composite (bloom * 0.25 + raw RTT) -----------
        let screen_fragment = screen_fragment_wgsl();
        let present = Plane9DualPass::new(
            &device,
            &queue,
            self.target_format,
            "point10-plane9-relief-tunnel-screen",
            &screen_fragment,
            bloom_view,
            &rtt_view,
            &screen_sampler,
        );

        self.gpu = Some(ReliefTunnelGpu {
            queue,
            mesh_pipeline,
            mesh_bind,
            mesh_uniforms: mesh_uniform_buffer,
            mesh_vertices: vertex_buffer,
            mesh_indices: index_buffer,
            mesh_index_count: index_count,
            _depth: depth,
            depth_view,
            _rtt: rtt,
            rtt_view,
            bloom,
            present,
            _textures: [diffuse, normal, material],
        });
        self.upload_uniforms();
    }
}

fn solid_image(width: u32, height: u32, rgba: [u8; 4]) -> DecodedImage {
    let width = width.max(1);
    let height = height.max(1);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..width * height {
        pixels.extend_from_slice(&rgba);
    }
    DecodedImage {
        width,
        height,
        rgba: pixels,
    }
}

impl Point10Scene for ReliefTunnel {
    fn name(&self) -> &'static str {
        NAME
    }

    fn init(&mut self, ctx: &mut SceneContext) {
        self.device = Some(ctx.device.clone());
        self.queue = Some(ctx.queue.clone());
        self.target_format = ctx.target_format;
        self.size = (ctx.width.max(1), ctx.height.max(1));
        self.camera_aspect = self.size.0 as f32 / self.size.1 as f32;
        self.assets_dir = ctx.assets_dir.clone();
        self.rebuild();
    }

    fn resize(&mut self, width: u32, height: u32) {
        let size = (width.max(1), height.max(1));
        if size == self.size && self.gpu.is_some() {
            return;
        }
        self.size = size;
        self.camera_aspect = size.0 as f32 / size.1 as f32;
        self.rebuild();
    }

    fn update(&mut self, dt: f32, audio: &AudioBridge) {
        let dt = frame_dt(dt);
        self.audio.update(dt, audio);
        self.elapsed += dt;

        let drive = relief_tunnel_drive(
            self.audio.beat(0.0),
            self.audio.beat(0.03),
            self.audio.band(-1, 1, 0, 1.0),
            self.audio.band(-1, 2, 0, 1.0),
            dt,
            self.perm,
        );
        self.perm = drive.perm;
        self.in1 = drive.in1;
        self.in3 = drive.in3;
        self.upload_uniforms();
    }

    fn render(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };

        // Clear1 + RenderObject1/MeshObject1/Shader2 into RenderToTexture1.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("point10-plane9-relief-tunnel-mesh"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &gpu.rtt_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(CLEAR1),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &gpu.depth_view,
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
            pass.set_pipeline(&gpu.mesh_pipeline);
            pass.set_bind_group(0, &gpu.mesh_bind, &[]);
            pass.set_vertex_buffer(0, gpu.mesh_vertices.slice(..));
            pass.set_index_buffer(gpu.mesh_indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..gpu.mesh_index_count, 0, 0..1);
        }

        // Bloom1 over the capture.
        gpu.bloom.encode(encoder);

        // Clear2 + Shader1 to the destination.
        gpu.present.draw(
            encoder,
            target,
            CLEAR2,
            "point10-plane9-relief-tunnel-screen",
        );
    }

    fn dispose(&mut self) {
        self.gpu = None;
        self.device = None;
        self.queue = None;
        self.perm = 1.0;
        self.elapsed = 0.0;
        self.in1 = [0.0; 4];
        self.in3 = SHADER2_IN3_INITIAL;
        self.mesh_uniforms = ReliefMeshUniforms::new(1, 1);
    }

    fn props(&self) -> Vec<SceneProp> {
        plane9_scene_props(&[])
    }

    fn meta(&self) -> SceneMeta {
        SceneMeta::for_plane9_scene(NAME, "3d-scenes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::point10::audio_bridge::{AUDIO_SAMPLES, BandPayload};
    use crate::point10::test_support::{TestTarget, compact_contains, gpu};

    fn loud_payload() -> BandPayload {
        let mut payload = BandPayload::silent(44_100.0);
        payload.byte_frequency_data = vec![200; AUDIO_SAMPLES];
        payload.wave = [0.5; AUDIO_SAMPLES];
        payload.beat = 0.8;
        payload.lanes = [0.8; 12];
        payload.cells = [0.8; 16];
        payload.freq_mag = [0.4; AUDIO_SAMPLES];
        payload
    }

    #[test]
    fn stonetiles_assets_decode_with_real_variation() {
        let loader = AssetLoader::for_assets_dir(None);
        for name in [
            DIFFUSE_ASSET,
            NORMAL_ASSET,
            ROUGHNESS_ASSET,
            METALLIC_ASSET,
            AO_ASSET,
        ] {
            let image = loader
                .load(name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert_eq!((image.width, image.height), (512, 512), "{name}");
            let mut min = 255u8;
            let mut max = 0u8;
            for chunk in image.rgba.as_chunks::<4>().0 {
                min = min.min(chunk[0]);
                max = max.max(chunk[0]);
            }
            if name == METALLIC_ASSET {
                assert_eq!((min, max), (0, 0), "metallic stone map must be zero");
            } else {
                assert!(max > min, "{name} has no variation: {min}..{max}");
            }
            eprintln!("{name} range {min}..{max}");
        }
    }

    #[test]
    fn scene_metadata_and_constants_match_the_xml() {
        let scene = ReliefTunnel::new();
        assert_eq!(scene.name(), "Plane9 Relief Tunnel");
        let meta = scene.meta();
        assert_eq!(meta.name, NAME);
        assert_eq!(meta.author, "Plane9 (Joakim Dahl)");
        assert_eq!(meta.version, "1.0.0");
        assert_eq!(meta.module_type, "2d");
        assert_eq!(meta.category, "3d-scenes");
        assert_eq!(meta.audio_features, &["bass", "mid", "treble"]);
        assert_eq!(CAMERA_POSITION, [0.0, 0.0, 0.1]);
        assert_eq!(CAMERA_LOOK_AT, [0.0, 0.0, -1.0]);
        assert_eq!(CAMERA_FOV, 70.2);
        assert_eq!((CAMERA_NEAR, CAMERA_FAR), (0.1, 1000.0));
        const {
            assert!(!SCALE_BY_ASPECT);
        }
        assert_eq!((CYLINDER_RADIUS, CYLINDER_HEIGHT), (3.0, 200.0));
        assert_eq!(CYLINDER_SEGMENTS, 128);
        assert_eq!(TRANSFORM_ROTATION, [90.0, 0.0, 0.0]);
        assert_eq!(SHADER2_COLOR1, [0.914, 0.439, 0.102, 1.0]);
        assert_eq!(SHADER1_IN2, [1.0, 1.195, 0.908, 0.0]);
        assert_eq!(SHADER1_IN3, [1.0, 1.0, 1.161, 0.0]);
        assert_eq!(CLEAR1.a, 1.0);
        assert_eq!(CLEAR2.a, 0.0);
        assert_eq!(RTT_FORMAT, crate::point10::HDR_FORMAT);
        assert_eq!((RTT_MODE, RTT_MIPS), (0, false));
        assert_eq!(RELIEF_TUNNEL_LICENSE, "CC BY-NC-SA 4.0");
    }

    #[test]
    fn drive_matches_the_vendor_expression_and_audio_mapping() {
        // No audio: beat(0)=0, beat(0.03)=0.03, band fallback = 1.
        let drive = relief_tunnel_drive(0.0, 0.03, 1.0, 1.0, 0.1, 1.0);
        assert!((drive.perm - (1.0 + (0.03 * 25.0 + 0.05) * MAX_DT)).abs() < 1e-6);
        assert_eq!(drive.in1[0], 0.0);
        assert!((drive.in1[1] - drive.perm).abs() < 1e-6);
        assert!((drive.in3[0] - 1.01).abs() < 1e-6);
        assert!((drive.in3[1] - 5.0).abs() < 1e-6);

        // Live audio: beat(0.03) is the envelope, damped bass lanes scale.
        let drive = relief_tunnel_drive(0.7, 0.4, 0.2, 0.5, 1.0 / 60.0, 2.0);
        assert!((drive.perm - (2.0 + (0.4 * 25.0 + 0.05) / 60.0)).abs() < 1e-6);
        assert_eq!(drive.in1[0], 0.7);
        assert!((drive.in3[0] - 1.01).abs() < 1e-6); // 0.01 + min(1, 1.0)
        assert!((drive.in3[1] - 2.5).abs() < 1e-6);
        assert_eq!(drive.in3[2], 0.0);

        // Non-finite and over-long frames are sanitised.
        let drive = relief_tunnel_drive(f32::NAN, f32::NAN, f32::INFINITY, -3.0, 9.0, f32::NAN);
        assert!(drive.perm.is_finite());
        assert!(drive.in3[0] >= 0.01 && drive.in3[0] <= 1.01);
        assert_eq!(drive.in3[1], 0.0);
    }

    #[test]
    fn drive_reads_p10audio_bass_lanes_and_beat() {
        let mut payload = loud_payload();
        payload.lanes[3] = 0.1; // damping-1 bass (`1*3+0`)
        payload.lanes[6] = 0.3; // damping-2 bass (`2*3+0`)
        payload.beat = 0.6;
        let mut bridge = AudioBridge::new();
        let mut audio = P10Audio::new();
        bridge.update(0.0, Some(&payload), &Default::default());
        audio.update(0.0, &bridge);

        let drive = relief_tunnel_drive(
            audio.beat(0.0),
            audio.beat(0.03),
            audio.band(-1, 1, 0, 1.0),
            audio.band(-1, 2, 0, 1.0),
            1.0 / 60.0,
            1.0,
        );
        assert!((drive.in1[0] - 0.6).abs() < 1e-6);
        assert!((drive.in3[0] - (0.01 + 0.5)).abs() < 1e-6);
        assert!((drive.in3[1] - 1.5).abs() < 1e-6);
    }

    #[test]
    fn cylinder_mesh_is_inverted_closed_open_ended_and_oriented() {
        let mesh = build_relief_tunnel_mesh();
        let radial = CYLINDER_SEGMENTS as usize;
        assert_eq!(mesh.vertices.len(), (radial + 1) * 2);
        assert_eq!(mesh.indices.len(), radial * 6);
        for vertex in &mesh.vertices {
            let radius = (vertex.position[0].powi(2) + vertex.position[1].powi(2)).sqrt();
            assert!((radius - CYLINDER_RADIUS).abs() < 1e-4, "{vertex:?}");
            assert!((-100.0..=100.0).contains(&vertex.position[2]));
            // Inward normal: points toward the axis.
            let dot = vertex.position[0] * vertex.normal[0] + vertex.position[1] * vertex.normal[1];
            assert!(dot < 0.0, "normal is not inward: {vertex:?}");
            let n = vertex.normal;
            let t = vertex.tangent;
            let b = vertex.binormal;
            assert!((n[0] * t[0] + n[1] * t[1] + n[2] * t[2]).abs() < 1e-5);
            assert!((n[0] * b[0] + n[1] * b[1] + n[2] * b[2]).abs() < 1e-5);
            // T x B = inward normal (right-handed frame).
            let cross = [
                t[1] * b[2] - t[2] * b[1],
                t[2] * b[0] - t[0] * b[2],
                t[0] * b[1] - t[1] * b[0],
            ];
            assert!((cross[0] - n[0]).abs() < 1e-4, "{cross:?} vs {n:?}");
            assert!((cross[1] - n[1]).abs() < 1e-4, "{cross:?} vs {n:?}");
            assert!((cross[2] - n[2]).abs() < 1e-4, "{cross:?} vs {n:?}");
        }
        // Top row v = 0 sits at z = +half height; bottom row v = 1 at -half.
        assert_eq!(mesh.vertices[0].uv, [0.0, 0.0]);
        assert!((mesh.vertices[0].position[2] - 100.0).abs() < 1e-4);
        assert_eq!(mesh.vertices[radial].uv, [1.0, 0.0]);
        assert_eq!(mesh.vertices[radial + 1].uv, [0.0, 1.0]);
        assert!((mesh.vertices[radial + 1].position[2] + 100.0).abs() < 1e-4);

        // Front faces (after InvertMesh) wind inward.
        let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[mesh.indices[i] as usize].position);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let face = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        let centroid = [
            (a[0] + b[0] + c[0]) / 3.0,
            (a[1] + b[1] + c[1]) / 3.0,
            (a[2] + b[2] + c[2]) / 3.0,
        ];
        assert!(
            face[0] * centroid[0] + face[1] * centroid[1] < 0.0,
            "front face must point inward: {face:?} at {centroid:?}"
        );
    }

    #[test]
    fn packed_material_uses_r_metallic_g_roughness_b_ao() {
        let metallic = solid_image(2, 2, [12, 90, 200, 255]);
        let roughness = solid_image(2, 2, [33, 120, 250, 255]);
        let ao = solid_image(1, 1, [7, 44, 180, 255]);
        let packed = pack_material_maps(&metallic, &roughness, &ao);
        assert_eq!(packed.width, 2);
        assert_eq!(packed.height, 2);
        assert_eq!(&packed.rgba[0..4], &[12, 120, 180, 255]);
        assert_eq!(&packed.rgba[4..8], &[12, 120, 180, 255]);
        // Missing map falls back to R=0, G=1, B=1.
        let empty = DecodedImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        let fallback = pack_material_maps(&empty, &empty, &empty);
        assert_eq!(&fallback.rgba[0..4], &[0, 255, 255, 255]);
    }

    #[test]
    fn uniform_layout_and_props_match_uint_and_plane9_schema() {
        assert_eq!(std::mem::size_of::<ReliefMeshUniforms>(), 304);
        assert_eq!(std::mem::size_of::<ReliefVertex>(), 56);
        let params = bloom_params();
        assert_eq!(params.radius(), 3.0);
        assert_eq!(params.threshold(), 0.0);
        assert_eq!(params.mip_count(), 1);
        assert_eq!(BLOOM_BLUR_ITERATIONS, 3);
        assert_eq!(BLOOM_WEIGHT_SCALE, 1.0);
        assert_eq!(BLOOM_WEIGHTS, [1.0; 5]);

        let scene = ReliefTunnel::new();
        let props: Vec<&str> = scene.props().iter().map(|prop| prop.name).collect();
        assert_eq!(
            props,
            [
                "gain",
                "smoothing",
                "bassGain",
                "midGain",
                "trebleGain",
                "useAgc",
                "lens"
            ]
        );
        let mut scene = scene;
        scene.apply_props(|key| (key == "lens").then_some(2.0));
        assert_eq!(scene.lens, 2.0);
    }

    #[test]
    fn shaders_retain_the_vendor_maths_and_validate() {
        let mesh = mesh_wgsl();
        for needle in [
            "atan2(v.y, v.x)",
            "sin(ang * P9_PI * 7.0)",
            "1.0 - a * 0.2",
            "iTexCoord * vec2<f32>(30.0, 80.0) + vec2<f32>(0.0, -dist)",
            "p9_smoothstep(3.7, 3.0, length(v.xy))",
            "75.0 * u.in3.x",
            "150.0 * u.in3.x",
            "200.0 * u.in3.x",
            "vec3<f32>(0.945, 0.753, 0.645) * 1000.0 * u.in3.y",
            "fract(u.time * 0.01 + u.in1.y * 0.125) * 200.0 - 100.0",
            "p9_perturb_normal_texture(",
            "material.bbb",
            "simple_fog(c, length(in.viewdir), 0.1)",
            "vec4<f32>(c * 0.5, 1.0)",
        ] {
            assert!(compact_contains(&mesh, needle), "mesh shader lost {needle}");
        }
        let screen = screen_fragment_wgsl();
        for needle in [
            "textureSampleLevel(g_texture1, g_sampler, tex, 0.0) * 0.25",
            "textureSampleLevel(g_texture2, g_sampler, tex, 0.0)",
            "p9_smoothstep(2.0, 0.5, length(p))",
            "p9_lift_gamma_gain(c.rgb, u.in1.xyz, u.in2.xyz, u.in3.xyz)",
        ] {
            assert!(screen.contains(needle), "screen shader lost {needle}");
        }
        let mesh_module = naga::front::wgsl::parse_str(&mesh)
            .unwrap_or_else(|error| panic!("mesh WGSL failed to parse: {error}"));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&mesh_module)
        .expect("mesh WGSL validates");
        let screen_source = format!(
            "{}\n{}\n{}\n{}",
            crate::point10::FULLSCREEN_TRIANGLE_WGSL,
            crate::point10::scenes::plane9_common::PLANE9_UNIFORMS_WGSL,
            crate::point10::scenes::plane9_common::PLANE9_DUAL_TEXTURE_WGSL,
            screen
        );
        let screen_module = naga::front::wgsl::parse_str(&screen_source)
            .unwrap_or_else(|error| panic!("screen WGSL failed to parse: {error}"));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&screen_module)
        .expect("screen WGSL validates");
    }

    #[test]
    fn loud_audio_lights_the_tunnel_and_silence_stays_dim() {
        const SIZE: u32 = 64;
        let Some((device, queue)) = gpu() else {
            eprintln!("skipping Relief Tunnel GPU smoke test: no fallback adapter");
            return;
        };
        let render = |payload: Option<&BandPayload>| -> Vec<u8> {
            let mut scene = ReliefTunnel::new();
            let mut ctx = SceneContext::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
            ctx.resize(SIZE, SIZE);
            scene.init(&mut ctx);
            let mut bridge = AudioBridge::new();
            let target = TestTarget::new(&device, SIZE, SIZE);
            let mut encoder = device.create_command_encoder(&Default::default());
            // Twelve frames bring the warm sweep light into the tunnel on the
            // loud payload, exercising the moving-light path too.
            for _ in 0..12 {
                bridge.update(1.0 / 60.0, payload, &Default::default());
                scene.update(1.0 / 60.0, &bridge);
                scene.render(&mut encoder, &target.view);
            }
            queue.submit(Some(encoder.finish()));
            target.read(&device, &queue)
        };
        let mean_luma = |pixels: &[u8]| -> f32 {
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| (pixel[0] as f32 + pixel[1] as f32 + pixel[2] as f32) / 3.0)
                .sum::<f32>()
                / (SIZE * SIZE) as f32
        };

        let mut silent_payload = loud_payload();
        silent_payload.lanes = [0.0; 12];
        silent_payload.cells = [0.0; 16];
        silent_payload.beat = 0.0;
        silent_payload.byte_frequency_data = vec![0; AUDIO_SAMPLES];
        let silent = render(Some(&silent_payload));
        let loud = render(Some(&loud_payload()));

        assert!(
            silent
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255),
            "screen pass must be opaque"
        );
        assert!(
            loud.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255),
            "screen pass must be opaque"
        );
        let silent_mean = mean_luma(&silent);
        let loud_mean = mean_luma(&loud);
        assert!(
            loud_mean > silent_mean * 1.5 + 0.5,
            "audio must light the tunnel: silent={silent_mean}, loud={loud_mean}"
        );
        assert!(
            loud_mean > 2.0,
            "the loud tunnel must be clearly visible, got mean {loud_mean}"
        );
        // Not degenerate: the tunnel has bright and dark pixels.
        let bright = loud
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| (pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32) > 120)
            .count();
        let dark = loud
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| (pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32) < 12)
            .count();
        assert!(bright > 100, "expected lit tunnel pixels, got {bright}");
        assert!(dark > 100, "expected dark tunnel depth, got {dark}");
    }
}
