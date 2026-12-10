//! Caustic Observatory — a standalone audio-reactive raymarched scene ported
//! from mrdoob's MIT-licensed Codevember 2026 / 10 "Caustic".
//!
//! # Source and changes
//!
//! The upstream scene (`https://mrdoob.github.io/codevember-2026/10/`, source
//! `github.com/mrdoob/codevember-2026`, MIT) is a Three.js WebGPU study: a
//! sunken limestone rotunda, a floating water-filled glass orb, caustics,
//! light shafts, algae and drifting particles. This port keeps
//! the architecture, the orb, the water, the caustics, the shafts, the marine
//! life and the particles, and deliberately:
//!
//! * folds the eight upstream camera views into a `View` prop instead of the
//!   interactive orbit controls (the observatory view still auto-orbits);
//! * makes the **light and water react to music** out of the box;
//! * approximates the multi-pass renderer (photon maps, SSR/SVGF, bloom) with
//!   one raymarch; the Point10 scene carries the HDR bloom chain.
//!
//! The single pass keeps the upstream showpieces that fit: a four-interface
//! glass shell with per-channel dispersion, water-to-air Fresnel and total
//! internal reflection, traced water reflections, spectral caustics, polished
//! stone sheen, noise-modulated light shafts, swaying algae, suspended grains and a bloom-like canopy halo. The true
//! multi-pass UnrealBloom/SSR/SVGF chain belongs to the Point10 scene.
//!
//! The glass bowl also acts as a viewer-facing lens for the Group canvas below
//! the module, so the previous composition is seen inside the sphere while the
//! camera orbits. The shader renderer only binds the Group canvas; the Point10
//! scene exposes the same lens as a `Sample` texture input with the full
//! image/video/camera/module picker.
//!
//! # Music reactivity
//!
//! The module requests `["bass", "mid", "treble"]` and reads the shared
//! uniform block, so it responds with no user setup (like Bands and the
//! Point10 scenes). Audio never moves the camera:
//!
//! * **bass** — grows the water waves, brightens the caustics on the stone,
//!   lifts the bowl's focused glow and pulses the shaft.
//! * **mid** — sharpens the caustic contrast, brightens the overhead light and
//!   strengthens the spectral fringe on the glass.
//! * **treble** — adds the fine water shimmer and particle sparkle.
//! * **kick** (`u.u_kick`) — a soft light/water breath and stronger ripple
//!   packets, never a camera shake.
//!
//! `Audio Response` scales every contribution. `Speed` sets the animation
//! clock, `Orbit Speed` turns the observatory view (unless `Sync BPM` is
//! ticked, which drives it from the beat instead: half a column per beat, so a
//! column passes the middle every other beat), `View` selects the upstream
//! camera cuts, `Lens` zooms about the view's focus point (1.0 is the
//! upstream framing), `Wave Height` and `Caustic Light` shape the water, `Bowl Glow`
//! the orb and its focused ring, `Dispersion` the glass fringes, `Glass
//! Thickness` the shell, `Stone Sheen` the polished treads, `Light Shafts` the
//! volume, `Algae`/`Particles` the marine life, the grading props the
//! final image, and `Quality` trades raymarch steps and dispersion traces for
//! speed.

#![forbid(unsafe_code)]

use crate::shader::default_shader::direct_fragment;
use crate::shader::modules::{ShaderModule, fragment_with_props};
use crate::shader::uniforms::{PropKind, ShaderProp};

/// The shared scene body plus this module's ISF entry point.
const BODY: &str = concat!(
    include_str!("../../caustic_common.wgsl"),
    r#"
// The portable shader renderer always binds the Group canvas to
// `u_modVCanvas`, so the shader module's example of the bowl sample is the
// same `inherit` the Point10 scene defaults to. The 3D scene exposes a texture
// picker for image/video/camera/module sources; this module has only the
// Group canvas available in its binding layout.
fn causticSampleEnabled() -> bool { return true; }

fn causticSampleSize() -> vec2<f32> {
  return vec2<f32>(textureDimensions(u_modVCanvas));
}

fn causticSampleImage(uv: vec2<f32>) -> vec4<f32> {
  return textureSampleLevel(
    u_modVCanvas,
    modvGroupSampler,
    clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
    0.0,
  );
}
"#,
    r#"
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let res = u.iResolution.xy;
  let pix = vec2<f32>(position.x, res.y - position.y);

  let A = props.u_audioResponse.x;
  let bassR = clamp(u.u_bass * A, 0.0, 2.0);
  let midR = clamp(u.u_mid * A, 0.0, 2.0);
  let trebleR = clamp(u.u_treble * A, 0.0, 2.0);
  let kickF = clamp(f32(u.u_kick) * A, 0.0, 1.5);

  var sp: SceneParams;
  sp.clock = u.iTime;
  let speed = clamp(props.u_speed.x, 0.0, 3.0);
  sp.time = u.iTime * (0.55 * speed + 0.20 * speed * midR);
  sp.bass = bassR;
  sp.mid = midR;
  sp.treble = trebleR;
  sp.kick = kickF;
  sp.waves = props.u_waves.x;
  sp.caustics = props.u_caustics.x;
  sp.glow = props.u_glow.x;
  sp.dispersion = props.u_dispersion.x;
  sp.thickness = props.u_glassThickness.x;
  sp.reflections = props.u_reflections.x;
  sp.shafts = props.u_shafts.x;
  sp.quality = clamp(props.u_quality.x, 0.4, 2.0);
  sp.view = i32(round(clamp(props.u_view.x, 0.0, 7.0)));
  sp.lens = clamp(props.u_lens.x, 0.25, 4.0);
  sp.orbitSpeed = props.u_orbitSpeed.x;
  sp.syncBpm = f32(props.u_syncBpm.x);
  sp.beatPhase = u.u_beat_phase;
  sp.algae = clamp(props.u_algae.x, 0.0, 1.0);
  sp.particles = clamp(props.u_particles.x, 0.0, 1.0);
  sp.exposure = clamp(props.u_exposure.x, 0.05, 4.0);
  sp.temperature = props.u_temperature.x;
  sp.tint = props.u_tint.x;
  sp.saturation = props.u_saturation.x;
  sp.contrast = props.u_contrast.x;
  sp.vignette = props.u_vignette.x;
  sp.orbY = orbHeight(sp.clock);

  var col = causticRender(pix, res, sp);
  col = col * whiteBalance(sp);
  col = tonemap(col, sp);
  col = gradeTonal(col, pix / res, sp);
  return vec4<f32>(col, 1.0);
}
"#
);

pub(crate) fn module() -> ShaderModule {
    let props = vec![
        ShaderProp {
            name: "u_speed".into(),
            kind: PropKind::Float,
            label: "Speed".into(),
            min: 0.0,
            max: 3.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_orbitSpeed".into(),
            kind: PropKind::Float,
            label: "Orbit Speed".into(),
            min: 0.0,
            max: 1.0,
            step: 0.01,
            default: 0.15,
        },
        ShaderProp {
            name: "u_syncBpm".into(),
            kind: PropKind::Bool,
            label: "Sync BPM".into(),
            min: 0.0,
            max: 1.0,
            step: 1.0,
            default: 0.0,
        },
        ShaderProp {
            name: "u_view".into(),
            kind: PropKind::Float,
            label: "View".into(),
            min: 0.0,
            max: 7.0,
            step: 1.0,
            default: 0.0,
        },
        ShaderProp {
            name: "u_lens".into(),
            kind: PropKind::Float,
            label: "Lens".into(),
            min: 0.25,
            max: 4.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_waves".into(),
            kind: PropKind::Float,
            label: "Wave Height".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_caustics".into(),
            kind: PropKind::Float,
            label: "Caustic Light".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_glow".into(),
            kind: PropKind::Float,
            label: "Bowl Glow".into(),
            min: 0.0,
            max: 3.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_dispersion".into(),
            kind: PropKind::Float,
            label: "Dispersion".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 0.8,
        },
        ShaderProp {
            name: "u_glassThickness".into(),
            kind: PropKind::Float,
            label: "Glass Thickness".into(),
            min: 0.02,
            max: 0.5,
            step: 0.01,
            default: 0.16,
        },
        ShaderProp {
            name: "u_reflections".into(),
            kind: PropKind::Float,
            label: "Stone Sheen".into(),
            min: 0.0,
            max: 1.0,
            step: 0.01,
            default: 0.5,
        },
        ShaderProp {
            name: "u_shafts".into(),
            kind: PropKind::Float,
            label: "Light Shafts".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_algae".into(),
            kind: PropKind::Float,
            label: "Algae".into(),
            min: 0.0,
            max: 1.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_particles".into(),
            kind: PropKind::Float,
            label: "Particles".into(),
            min: 0.0,
            max: 1.0,
            step: 0.01,
            default: 0.8,
        },
        ShaderProp {
            name: "u_exposure".into(),
            kind: PropKind::Float,
            label: "Exposure".into(),
            min: 0.1,
            max: 3.0,
            step: 0.01,
            default: 1.5,
        },
        ShaderProp {
            name: "u_temperature".into(),
            kind: PropKind::Float,
            label: "Temperature".into(),
            min: -1.0,
            max: 1.0,
            step: 0.01,
            default: 0.25,
        },
        ShaderProp {
            name: "u_tint".into(),
            kind: PropKind::Float,
            label: "Tint".into(),
            min: -1.0,
            max: 1.0,
            step: 0.01,
            default: 0.0,
        },
        ShaderProp {
            name: "u_saturation".into(),
            kind: PropKind::Float,
            label: "Saturation".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.15,
        },
        ShaderProp {
            name: "u_contrast".into(),
            kind: PropKind::Float,
            label: "Contrast".into(),
            min: 0.5,
            max: 2.0,
            step: 0.01,
            default: 1.5,
        },
        ShaderProp {
            name: "u_vignette".into(),
            kind: PropKind::Float,
            label: "Vignette".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_audioResponse".into(),
            kind: PropKind::Float,
            label: "Audio Response".into(),
            min: 0.0,
            max: 3.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_quality".into(),
            kind: PropKind::Float,
            label: "Quality".into(),
            min: 0.4,
            max: 2.0,
            step: 0.05,
            default: 1.0,
        },
    ];
    ShaderModule {
        name: "Caustic Observatory".into(),
        fragment_wgsl: direct_fragment(&fragment_with_props(BODY, &props)),
        meta_author: "mrdoob (MIT)".into(),
        meta_version: "1.0.0".into(),
        category: None,
        audio: true,
        audio_features: &["bass", "mid", "treble"],
        preview_with_output: true,
        props,
    }
}
