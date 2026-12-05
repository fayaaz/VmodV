//! Caustic Observatory — a standalone audio-reactive raymarched scene ported
//! from mrdoob's MIT-licensed Codevember 2026 / 10 "Caustic".
//!
//! # Source and changes
//!
//! The upstream scene (`https://mrdoob.github.io/codevember-2026/10/`, source
//! `github.com/mrdoob/codevember-2026`, MIT) is a Three.js WebGPU study: a
//! sunken limestone rotunda, a floating water-filled glass orb, caustics and
//! light shafts. This port keeps the architecture, the orb, the water and the
//! caustics, and deliberately:
//!
//! * **removes the fish** (all four schools and the reef fish);
//! * **keeps the camera on the glass bowl**, with an adjustable orbit speed
//!   instead of following fish;
//! * makes the **light and water react to music** out of the box.
//!
//! The single pass keeps the upstream showpieces that fit: a four-interface
//! glass shell with per-channel dispersion, water-to-air Fresnel and total
//! internal reflection, traced water reflections, spectral caustics, polished
//! stone sheen, noise-modulated light shafts, suspended motes and a bloom-like
//! canopy halo. The true multi-pass UnrealBloom/SSR/SVGF chain belongs to a
//! Point10 scene; this module is the portable single-pass version.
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
//! * **treble** — adds the fine water shimmer and suspended-mote sparkle.
//! * **kick** (`u.u_kick`) — a soft light/water breath, never a camera shake.
//!
//! `Audio Response` scales every contribution. `Speed` sets the animation
//! clock, `Orbit Speed` turns the camera around the orb, `Wave Height` and
//! `Caustic Light` shape the water, `Bowl Glow` the orb and its focused ring,
//! `Dispersion` the glass fringes, `Glass Thickness` the shell, `Stone Sheen`
//! the polished treads, `Light Shafts` the volume, and `Quality` trades
//! raymarch steps and dispersion traces for speed.

#![forbid(unsafe_code)]

use crate::shader::default_shader::direct_fragment;
use crate::shader::modules::{ShaderModule, fragment_with_props};
use crate::shader::uniforms::{PropKind, ShaderProp};

const BODY: &str = r#"
// ---------------------------------------------------------------------------
// scene constants (metres; the upstream room is built in the same scale)
// ---------------------------------------------------------------------------
const PI: f32 = 3.14159265358979;
const WATER_Y: f32 = 5.2;
const BOWL_Y: f32 = 3.02;
const BOWL_R: f32 = 1.80;
const PLINTH_R: f32 = 2.2;
const PLINTH_TOP: f32 = 0.55;
const RING_R: f32 = 7.7;
const COL_R: f32 = 0.44;
const COL_BASE: f32 = 0.735;
const COL_TOP: f32 = 5.26;
const TER_START: f32 = 4.45;
const TER_STEP: f32 = 0.440625;
const TER_RISE: f32 = 0.105;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------
fn hash11(p: f32) -> f32 {
  return fract(sin(p * 127.1) * 43758.5453);
}

fn hash21(p: vec2<f32>) -> f32 {
  return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

// Vertical capped cylinder, `h` is the half height.
fn sdCylY(p: vec3<f32>, r: f32, h: f32) -> f32 {
  let d = vec2<f32>(length(p.xz) - r, abs(p.y) - h);
  return min(max(d.x, d.y), 0.0) + length(max(d, vec2<f32>(0.0)));
}

fn nearestColumn(p: vec3<f32>) -> vec2<f32> {
  let seg = PI * 2.0 / 12.0;
  let idx = round(atan2(p.x, p.z) / seg - 0.5);
  let a = (idx + 0.5) * seg;
  return vec2<f32>(sin(a), cos(a)) * RING_R;
}

// ---------------------------------------------------------------------------
// scene parameters, derived once per frame from the shared audio uniforms
// ---------------------------------------------------------------------------
struct SceneParams {
  time: f32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
  waves: f32,
  caustics: f32,
  glow: f32,
  dispersion: f32,
  thickness: f32,
  reflections: f32,
  shafts: f32,
  quality: f32,
}

// The floor is a stepped dais inside a ring of sixteen terraces (the upstream
// architecture). Each tread is flat and each riser is a short smooth step so a
// heightfield SDF can march it without a wall of cylinder loops.
fn floorH(r: f32) -> f32 {
  var h = 0.2;
  h = h - 0.08 * smoothstep(3.52, 3.64, r);
  h = h - 0.06 * smoothstep(3.77, 3.89, r);
  h = h - 0.06 * smoothstep(4.02, 4.14, r);
  let s = clamp((r - TER_START) / TER_STEP, 0.0, 16.0);
  let whole = floor(s);
  let f = s - whole;
  let rise = whole + smoothstep(0.93, 1.0, f);
  h = h + TER_RISE * rise * smoothstep(TER_START - 0.02, TER_START + 0.02, r);
  return h;
}

fn stoneMap(p: vec3<f32>) -> vec2<f32> {
  // 0.5 makes the heightfield conservative on the risers.
  var d = (p.y - floorH(length(p.xz))) * 0.5;
  var mat = 0.0;

  // The crystal plinth: a shallow disc between the dais and the bowl.
  let ped = sdCylY(p - vec3<f32>(0.0, 0.375, 0.0), PLINTH_R - 0.025, 0.130) - 0.045;
  if (ped < d) { d = ped; mat = 3.0; }

  // One nearest column instead of twelve: the ring is uniform and the
  // nearest-angle lookup is exact for a point outside every column.
  let c = nearestColumn(p);
  let mid = (COL_BASE + COL_TOP) * 0.5;
  let half = (COL_TOP - COL_BASE) * 0.5;
  let shaft = sdCylY(vec3<f32>(p.x - c.x, p.y - mid, p.z - c.y), COL_R, half);
  let capital = sdCylY(vec3<f32>(p.x - c.x, p.y - (COL_TOP - 0.18), p.z - c.y), COL_R + 0.12, 0.18) - 0.03;
  let base = sdCylY(vec3<f32>(p.x - c.x, p.y - (COL_BASE + 0.18), p.z - c.y), COL_R + 0.10, 0.18) - 0.03;
  let col = min(shaft, min(capital, base));
  if (col < d) { d = col; mat = 2.0; }

  return vec2<f32>(d, mat);
}

fn sceneMap(p: vec3<f32>) -> vec2<f32> {
  var res = stoneMap(p);
  let bowl = length(p - vec3<f32>(0.0, BOWL_Y, 0.0)) - (BOWL_R + 0.012);
  if (bowl < res.x) {
    res = vec2<f32>(bowl, 1.0);
  }
  return res;
}

fn calcStoneNormal(p: vec3<f32>) -> vec3<f32> {
  let e = 0.0028;
  let a = stoneMap(p + vec3<f32>(e, 0.0, 0.0)).x;
  let b = stoneMap(p - vec3<f32>(e, 0.0, 0.0)).x;
  let c = stoneMap(p + vec3<f32>(0.0, e, 0.0)).x;
  let d = stoneMap(p - vec3<f32>(0.0, e, 0.0)).x;
  let f = stoneMap(p + vec3<f32>(0.0, 0.0, e)).x;
  let g = stoneMap(p - vec3<f32>(0.0, 0.0, e)).x;
  let grad = vec3<f32>(a - b, c - d, f - g);
  if (!(dot(grad, grad) > 1e-12)) {
    return vec3<f32>(0.0, 1.0, 0.0);
  }
  return normalize(grad);
}

// ---------------------------------------------------------------------------
// water field: analytic gradient, so the surface normal and the caustics share
// one clock and one audio response
// ---------------------------------------------------------------------------
fn waveGrad(p: vec2<f32>, sp: SceneParams) -> vec2<f32> {
  var g = vec2<f32>(0.0, 0.0);
  let amp = 0.045 * sp.waves * (1.0 + 0.70 * sp.bass + 0.25 * sp.kick);
  for (var i: i32 = 0; i < 6; i = i + 1) {
    let fi = f32(i);
    let ang = fi * 2.399963 + 0.7;
    let dir = vec2<f32>(cos(ang), sin(ang));
    let k = 1.7 + fi * 0.62;
    let w = sqrt(9.8 * k) * 0.33;
    let phase = dot(p, dir) * k + sp.time * w + fi * 7.13;
    g = g + dir * (cos(phase) * amp * k);
  }
  // A slow ring radiating from the bowl, lifted by the kick.
  let r = length(p);
  let ringAmp = 0.0035 * sp.waves * (0.35 + 0.90 * sp.kick);
  let ring = cos(r * 4.2 - sp.time * 1.9);
  g = g + (p / max(r, 0.001)) * (ring * ringAmp * 4.2);
  // Fine treble shimmer.
  g = g + vec2<f32>(sin(p.y * 5.3 + sp.time * 2.1), cos(p.x * 4.7 - sp.time * 1.7))
        * (0.0012 * sp.treble);
  return g;
}

// Refracted-light web. Three warped, self-crossing sine sheets produce broad
// bright filaments (not a field of sparkles): the exponential line masks keep
// each fold smooth at every ray footprint, and the crossings are the caustic
// network's bright knots.
fn causticField(p: vec2<f32>, sp: SceneParams) -> f32 {
  let t = sp.time;
  let q = p * 0.62;
  let w1 = sin(q.x * 1.9 + sin(q.y * 1.2 + t * 0.35) * 1.7 + t * 0.45);
  let w2 = sin(q.y * 1.7 + sin(q.x * 1.0 - t * 0.28) * 1.7 - t * 0.38);
  let w3 = sin((q.x + q.y) * 1.3 + sin((q.x - q.y) * 1.5 + t * 0.22) * 1.4 + t * 0.30);
  let broad = max(exp(-abs(w1) * 3.8), exp(-abs(w2) * 3.8));
  let fine = max(exp(-abs(w1) * 9.0), exp(-abs(w2) * 9.0));
  let lc = exp(-abs(w3) * 6.0);
  let grain = exp(-abs(sin(q.x * 4.1 + q.y * 3.3 + t * 0.7)) * 12.0);
  return (0.45 * broad + 0.75 * fine + 0.35 * lc + 0.18 * grain) * 1.6;
}

// ---------------------------------------------------------------------------
// raymarch
// ---------------------------------------------------------------------------
struct March {
  t: f32,
  mat: f32,
  hit: bool,
}

fn traceScene(ro: vec3<f32>, rd: vec3<f32>, tMax: f32, quality: f32, withBowl: bool) -> March {
  var t = 0.02;
  var mat = 0.0;
  var hit = false;
  let steps = i32(clamp(44.0 + 48.0 * quality, 26.0, 140.0));
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let p = ro + rd * t;
    var s: vec2<f32>;
    if (withBowl) {
      s = sceneMap(p);
    } else {
      s = stoneMap(p);
    }
    let eps = (0.0012 + 0.0011 * t) / quality;
    if (s.x < eps) {
      hit = true;
      mat = s.y;
      break;
    }
    t = t + clamp(s.x * 0.75, 0.006, 0.50);
    if (t > tMax) {
      break;
    }
  }
  return March(t, mat, hit);
}

// Soft analytic shadow of the orb on the plinth and floor.
fn sphereShadow(p: vec3<f32>, L: vec3<f32>) -> f32 {
  let oc = vec3<f32>(0.0, BOWL_Y, 0.0) - p;
  let t = dot(oc, L);
  if (t <= 0.0) {
    return 1.0;
  }
  let d = length(oc - L * t);
  return smoothstep(BOWL_R * 0.80, BOWL_R * 1.25, d);
}

// ---------------------------------------------------------------------------
// atmosphere
// ---------------------------------------------------------------------------
fn skyAbove(d: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  let up = clamp(d.y, 0.0, 1.0);
  var c = mix(vec3<f32>(0.04, 0.22, 0.26), vec3<f32>(0.45, 0.82, 0.88), pow(up, 1.4));
  let sunDir = normalize(vec3<f32>(0.06, 1.0, 0.04));
  let s = pow(max(dot(d, sunDir), 0.0), 260.0);
  c = c + vec3<f32>(1.2, 1.05, 0.85) * s * (4.5 + 2.0 * sp.mid + 1.5 * sp.kick);
  let glow = exp(-pow((1.0 - up) * 4.5, 2.0));
  c = c + vec3<f32>(0.16, 0.52, 0.60) * glow * 0.8;
  return c;
}

fn applyFog(col: vec3<f32>, dist: f32) -> vec3<f32> {
  let fogCol = vec3<f32>(0.035, 0.17, 0.21);
  let f = 1.0 - exp(-pow(max(dist - 4.5, 0.0) * 0.09, 2.0));
  return mix(col, fogCol, f * 0.85);
}

// ---------------------------------------------------------------------------
// stone shading: warm limestone, cold canopy fill, caustics and the bowl's
// focused ring
// ---------------------------------------------------------------------------
fn shadeStone(
  p: vec3<f32>,
  n: vec3<f32>,
  rd: vec3<f32>,
  dist: f32,
  mat: f32,
  sp: SceneParams,
) -> vec3<f32> {
  let up = clamp(n.y, 0.0, 1.0);
  let r = length(p.xz);
  let mottle = 0.82 + 0.18 * hash21(floor(p.xz * 4.0));
  var alb = vec3<f32>(0.68, 0.58, 0.43) * mottle;

  // Concentric seams on the treads.
  let seam = smoothstep(0.0, 0.05, abs(fract(r * 2.3 + 0.5) - 0.5));
  alb = alb * mix(1.0, 0.78, (1.0 - seam) * up);

  // Moss gathers near the waterline and in the vertical joints.
  let moss = smoothstep(3.6, 5.1, p.y) * (1.0 - smoothstep(0.3, 0.85, up));
  alb = mix(alb, vec3<f32>(0.20, 0.30, 0.16), moss * 0.45);

  // Vertical flutes on the distant columns.
  if (mat > 1.5 && mat < 2.5) {
    let c = nearestColumn(p);
    let local = atan2(p.x - c.x, p.z - c.y);
    alb = mix(alb, vec3<f32>(0.72, 0.68, 0.58), 0.45);
    alb = alb * (0.82 + 0.18 * cos(local * 16.0));
  }

  let toLight = vec3<f32>(0.0, 8.5, 0.0) - p;
  let d2 = dot(toLight, toLight);
  let L = toLight * inverseSqrt(d2);
  let ndl = max(dot(n, L), 0.0);
  let shadow = sphereShadow(p, L);
  let sun = vec3<f32>(1.0, 0.92, 0.78) * (30.0 / (1.0 + 0.16 * d2)) * ndl * shadow;

  let canopy = mix(vec3<f32>(0.03, 0.10, 0.11), vec3<f32>(0.14, 0.36, 0.38), up);
  let bounce = vec3<f32>(0.16, 0.13, 0.09) * (0.4 + 0.6 * (1.0 - up));
  var col = alb * (canopy + bounce + sun);

  // Caustics on upward faces. The network is brightest where the light is
  // not occluded by the orb; the orb contributes its own focused ring below.
  let cz = causticField(p.xz, sp);
  let causticFade = 1.0 - smoothstep(10.0, 26.0, dist);
  let causticAmt = max(cz - 0.50, 0.0) * 1.70 * sp.caustics * causticFade
    * (0.35 + 0.85 * sp.bass + 0.45 * sp.kick);
  let spectral = 0.5 + 0.5 * cos(6.2831853 * (vec3<f32>(0.0, 0.33, 0.67)
    + cz * 0.10 + 0.04 * sin(p.x * 0.7 + sp.time)));
  let causticCol = mix(vec3<f32>(0.55, 0.92, 1.0), spectral, 0.18 + 0.22 * sp.dispersion);
  col = col + causticCol * causticAmt * up * smoothstep(0.0, 0.5, shadow);

  let br = length(p.xz);
  let focus = exp(-pow((br - 1.25) * 2.1, 2.0)) + 0.55 * exp(-pow(br * 1.7, 2.0));
  col = col + mix(vec3<f32>(0.45, 0.85, 1.0), vec3<f32>(1.0, 0.78, 0.48), 0.3)
    * focus * (0.30 + 0.75 * sp.bass + 0.4 * sp.kick) * sp.glow * 1.5 * up;

  let V = -rd;
  let hv = L + V;
  var H = V;
  if (dot(hv, hv) > 0.000001) {
    H = normalize(hv);
  }
  let spec = pow(max(dot(n, H), 0.0), 64.0) * (0.4 + 0.6 * sp.mid) * shadow;
  col = col + vec3<f32>(1.0, 0.9, 0.75) * spec * 0.5;

  let sheen = smoothstep(4.4, 5.2, p.y) * pow(1.0 - clamp(dot(n, V), 0.0, 1.0), 3.0);
  col = col + vec3<f32>(0.25, 0.55, 0.60) * sheen * 0.35;
  // Polished-stone sheen. A cheap Fresnel environment reflection (no second
  // trace, so it cannot recurse) gives the treads the wet, mirror-like finish.
  let fresStone = 0.04 + 0.96 * pow(1.0 - clamp(dot(n, V), 0.0, 1.0), 5.0);
  let reflDir = reflect(rd, n);
  let envRefl = mix(
    vec3<f32>(0.02, 0.10, 0.12),
    skyAbove(vec3<f32>(reflDir.x, abs(reflDir.y) + 0.20, reflDir.z), sp),
    0.55,
  );
  col = col + envRefl * fresStone * sp.reflections * 0.45 * smoothstep(0.25, 0.9, up);
  col = col + shaftGlow(p, sp) * 0.55 * (0.35 + 0.65 * up);
  return col;
}

// A broad approximated light shaft below the canopy opening. It is a volume,
// so the same term lifts the stone, the plinth and the glass as it passes.
fn shaftGlow(p: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  let h = clamp((WATER_Y - p.y) / 4.5, 0.0, 1.0);
  let radius = 0.85 + h * 3.0;
  let flicker = 0.82 + 0.18 * sin(p.x * 2.3 + sp.time * 0.7)
    * sin(p.z * 1.9 - sp.time * 0.5);
  let beam = exp(-pow(length(p.xz) / radius, 2.0)) * exp(-h * 1.1) * flicker;
  return vec3<f32>(0.20, 0.62, 0.72) * beam
    * (0.35 + 0.55 * sp.bass + 0.25 * sp.kick) * sp.glow * sp.shafts;
}

// The water's mirror ray. Marching the stone again (without the orb, so the
// reflection cannot recurse) keeps the columns and treads in the surface
// instead of replacing them with a flat gradient.
fn reflectedUnder(p: vec3<f32>, rd: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  let m = traceScene(p + rd * 0.03, rd, 30.0, clamp(sp.quality * 0.55, 0.4, 2.0), false);
  if (m.hit) {
    let hp = p + rd * m.t;
    let c = shadeStone(hp, calcStoneNormal(hp), rd, m.t, m.mat, sp);
    return c * exp(-m.t * vec3<f32>(0.06, 0.02, 0.015));
  }
  return vec3<f32>(0.01, 0.05, 0.06);
}

// ---------------------------------------------------------------------------
// water surface: analytic Fresnel, total internal reflection, the bright
// canopy opening and a shaft that breathes with the music
// ---------------------------------------------------------------------------
fn shadeWater(p: vec3<f32>, rd: vec3<f32>, dist: f32, sp: SceneParams) -> vec3<f32> {
  let grad = waveGrad(p.xz, sp);
  let nUp = normalize(vec3<f32>(-grad.x, 1.0, -grad.y));
  let cosI = clamp(dot(-rd, nUp), 0.0, 1.0);
  let eta = 1.333;
  let sin2 = (1.0 - cosI * cosI) * eta * eta;
  let tir = sin2 >= 1.0;
  let cosT = sqrt(max(1.0 - sin2, 0.0));
  let rs = pow((cosI * eta - cosT) / (cosI * eta + cosT + 1e-4), 2.0);
  let rp = pow((cosT * eta - cosI) / (cosT * eta + cosI + 1e-4), 2.0);
  var fres = 0.5 * (rs + rp);
  if (tir) {
    fres = 1.0;
  }

  let refl = reflect(rd, nUp);
  // The mirror shows the lit room, but heavily damped and smoothed toward the
  // water's own teal: the underside of a rippling surface is a soft
  // reflection, not a second caustic projector.
  let reflected = mix(vec3<f32>(0.030, 0.16, 0.19), reflectedUnder(p, refl, sp), 0.24);
  var outDir = refl;
  if (!tir) {
    let refr = refract(rd, -nUp, eta);
    if (dot(refr, refr) > 0.000001) {
      outDir = normalize(refr);
    }
  }
  let sky = skyAbove(outDir, sp);
  var col = mix(sky, reflected, fres);

  // The canopy opening: a white core inside a wide cyan halo, centred on the
  // aperture the overhead lamp burns through the surface.
  let ap = exp(-dot(p.xz, p.xz) * 0.07);
  let core = pow(ap, 4.0);
  let glow = (0.90 + 0.40 * sp.mid + 0.45 * sp.kick) * sp.glow;
  col = col + vec3<f32>(0.40, 0.95, 1.05) * ap * glow * 1.35;
  col = col + vec3<f32>(3.8, 3.7, 3.2) * core
    * (0.9 + 0.8 * sp.bass + 0.8 * sp.kick) * sp.glow;

  // The opening's reflection in the ripples.
  let glint = pow(max(dot(refl, normalize(vec3<f32>(0.0, 1.0, 0.0))), 0.0), 24.0);
  col = col + vec3<f32>(0.20, 0.55, 0.60) * glint * (0.10 + 0.35 * sp.treble);
  // A shallow canopy is never fully black between the reflected room and the
  // opening: scattering lifts the whole underside toward cyan.
  col = col + vec3<f32>(0.020, 0.10, 0.12) * (0.45 + 0.55 * sp.mid) * sp.glow;
  // Moving specular glints from the overhead lamp, sharpened by the treble.
  let Lw = normalize(vec3<f32>(0.0, 8.5, 0.0) - p);
  let Hw = normalize(Lw + (-rd));
  let sparkle = pow(max(dot(nUp, Hw), 0.0), 180.0)
    * (0.35 + 1.40 * sp.treble + 0.70 * sp.kick);
  col = col + vec3<f32>(1.0, 0.96, 0.86) * sparkle * 2.2;
  return col;
}

// ---------------------------------------------------------------------------
// glass shell: four interfaces (water -> glass -> water core -> glass ->
// water). The upstream crystal-optics tracer does the same thing in TSL.
// ---------------------------------------------------------------------------
struct GlassRay {
  origin: vec3<f32>,
  dir: vec3<f32>,
  path: f32,
}

fn glassExit(entry: vec3<f32>, incident: vec3<f32>, ior: f32, thickness: f32) -> GlassRay {
  let center = vec3<f32>(0.0, BOWL_Y, 0.0);
  let nIn = normalize(entry - center);
  var dir = refract(incident, nIn, 1.333 / ior);
  if (!(dot(dir, dir) > 0.000001)) {
    dir = incident;
  }
  dir = normalize(dir);
  let innerR = max(BOWL_R - thickness, 0.25);
  let q = entry - center;

  // Enter the water core through the inner shell wall.
  let b = dot(q, dir);
  let c = dot(q, q) - innerR * innerR;
  let disc = b * b - c;
  if (disc > 0.0) {
    let tCore = -b - sqrt(disc);
    if (tCore > 0.0001) {
      let coreEntry = entry + dir * tCore;
      let nCore = normalize(coreEntry - center);
      var coreDir = refract(dir, nCore, ior / 1.333);
      if (dot(coreDir, coreDir) > 0.000001) {
        coreDir = normalize(coreDir);
        let coreChord = max(-2.0 * dot(coreEntry - center, coreDir), 0.0);
        let coreExit = coreEntry + coreDir * coreChord;
        let nCoreExit = normalize(coreExit - center);
        var shellDir = refract(coreDir, -nCoreExit, 1.333 / ior);
        if (dot(shellDir, shellDir) > 0.000001) {
          shellDir = normalize(shellDir);
          let q2 = coreExit - center;
          let b2 = dot(q2, shellDir);
          let c2 = dot(q2, q2) - BOWL_R * BOWL_R;
          let disc2 = b2 * b2 - c2;
          if (disc2 > 0.0) {
            let tShell = -b2 + sqrt(disc2);
            let exit = coreExit + shellDir * tShell;
            let nExit = normalize(exit - center);
            var outDir = refract(shellDir, -nExit, ior / 1.333);
            if (!(dot(outDir, outDir) > 0.000001)) {
              outDir = shellDir;
            }
            return GlassRay(exit, normalize(outDir), tCore + coreChord + tShell);
          }
        }
      }
    }
  }

  // Grazing or total internal reflection: leave through the outer wall.
  let b3 = dot(q, dir);
  let c3 = dot(q, q) - BOWL_R * BOWL_R;
  let tOuter = max(-b3 + sqrt(max(b3 * b3 - c3, 0.0)), 0.0);
  let exit = entry + dir * tOuter;
  let nExit = normalize(exit - center);
  var outDir = refract(dir, -nExit, ior / 1.333);
  if (!(dot(outDir, outDir) > 0.000001)) {
    outDir = dir;
  }
  return GlassRay(exit, normalize(outDir), tOuter);
}

fn glassTransmission(
  entry: vec3<f32>,
  incident: vec3<f32>,
  ior: f32,
  sp: SceneParams,
) -> vec3<f32> {
  let g = glassExit(entry, incident, ior, sp.thickness);
  let m = traceScene(
    g.origin + g.dir * 0.04,
    g.dir,
    28.0,
    clamp(sp.quality * 0.55, 0.4, 1.5),
    false,
  );
  var inner = vec3<f32>(0.02, 0.08, 0.09);
  if (m.hit) {
    let hp = g.origin + g.dir * m.t;
    inner = shadeStone(hp, calcStoneNormal(hp), g.dir, m.t, m.mat, sp);
  }
  return inner * exp(-vec3<f32>(0.06, 0.020, 0.012) * g.path);
}

// ---------------------------------------------------------------------------
// the glass bowl: refraction through a water-filled shell, a spectral rim and
// a gathered shaft core
// ---------------------------------------------------------------------------
fn shadeBowl(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, dist: f32, sp: SceneParams) -> vec3<f32> {
  let cosI = clamp(dot(n, -rd), 0.0, 1.0);
  let fres = 0.04 + 0.96 * pow(1.0 - cosI, 5.0);

  let reflDir = reflect(rd, n);
  let refl = mix(
    vec3<f32>(0.03, 0.10, 0.11),
    skyAbove(normalize(vec3<f32>(reflDir.x, abs(reflDir.y) + 0.25, reflDir.z)), sp),
    smoothstep(-0.4, 0.4, reflDir.y),
  );

  // Chromatic shell: trace red/green/blue through slightly different IORs.
  var inner: vec3<f32>;
  let ior = 1.50;
  if (sp.dispersion > 0.02) {
    let spread = 0.012 * sp.dispersion;
    let red = glassTransmission(p, rd, ior - spread, sp);
    let green = glassTransmission(p, rd, ior, sp);
    let blue = glassTransmission(p, rd, ior + spread, sp);
    inner = vec3<f32>(red.r, green.g, blue.b);
  } else {
    inner = glassTransmission(p, rd, ior, sp);
  }

  // A water-filled glass globe is a lens: light crossing it is never a flat
  // dark void. Fold a slow, local caustic into the transmitted image so the
  // bowl carries the same light language as the room.
  let local = (p - vec3<f32>(0.0, BOWL_Y, 0.0)) / BOWL_R;
  let swirl = sin(local.y * 4.0 + sp.time * 0.62) * 1.6;
  let lens = 0.5 + 0.5 * sin(local.x * 5.2 + swirl + sp.time * 0.45)
    * sin(local.z * 4.8 + sin(local.x * 3.4 - sp.time * 0.37) * 1.5 - sp.time * 0.30);
  inner = inner + mix(vec3<f32>(0.30, 0.72, 0.82), vec3<f32>(1.0, 0.80, 0.50), 0.30)
    * pow(lens, 1.8) * (0.30 + 0.75 * sp.bass + 0.45 * sp.kick) * sp.glow * 0.95;
  let fill = exp(-pow(length(p - vec3<f32>(0.0, BOWL_Y + 0.15, 0.0)) * 0.95, 2.0));
  inner = inner + vec3<f32>(0.24, 0.62, 0.70)
    * fill * (0.30 + 0.7 * sp.bass + 0.4 * sp.kick) * sp.glow;
  // A concentrated lens core. The visible surface is a constant radius from
  // the centre, so the glow has to come from the facing normal: brightest
  // through the middle of the vessel, feathered at the silhouette.
  let facing = pow(cosI, 3.0);
  let veil = 0.18 + 0.82 * pow(lens, 1.2);
  inner = inner + vec3<f32>(0.55, 0.95, 1.05)
    * facing * veil * (0.55 + 0.95 * sp.bass + 0.55 * sp.kick) * sp.glow * 0.75;

  // Light caught inside the vessel, brightest at the crown where the shaft
  // enters. It breathes with the bass instead of turning the glass opaque.
  let crown = exp(-pow(length(p - vec3<f32>(0.0, BOWL_Y + 0.55, 0.0)) * 1.45, 2.0));
  inner = inner + mix(vec3<f32>(0.35, 0.78, 0.88), vec3<f32>(1.0, 0.82, 0.52), 0.3)
    * crown * (0.30 + 0.8 * sp.bass + 0.5 * sp.kick) * sp.glow * 0.55;

  // A hard lamp glint and the spectral rim make it read as glass.
  let toLight = normalize(vec3<f32>(0.0, 8.5, 0.0) - p);
  let hv = toLight + (-rd);
  var halfV = toLight;
  if (dot(hv, hv) > 0.000001) {
    halfV = normalize(hv);
  }
  let glint = pow(max(dot(n, halfV), 0.0), 220.0) * (1.0 + 0.8 * sp.mid);
  let rim = pow(1.0 - cosI, 3.0);
  let spectrum = 0.5 + 0.5 * cos(6.2831853 * (vec3<f32>(0.0, 0.33, 0.67) + 0.12 * sin(p.y * 2.7 + sp.time)));
  var col = mix(inner, refl, fres)
    + spectrum * rim * (0.25 + 0.5 * sp.mid + 0.25 * sp.dispersion) * sp.glow;
  col = col + vec3<f32>(1.0, 0.93, 0.80) * glint * 2.2;
  // A cool Fresnel edge keeps the silhouette readable against the water.
  col = col + vec3<f32>(0.25, 0.70, 0.78) * pow(1.0 - cosI, 6.0) * 0.7;
  col = col + shaftGlow(p, sp) * 0.35;
  return col;
}

// ---------------------------------------------------------------------------
// suspended motes (the upstream particles, reduced to a screen-space sparkle)
// ---------------------------------------------------------------------------
fn motes(pix: vec2<f32>, sp: SceneParams) -> vec3<f32> {
  let q = pix / u.iResolution.y * 8.0;
  let drift = vec2<f32>(0.0, -sp.time * 0.05);
  let cell = floor(q + drift);
  let h = hash21(cell);
  let f = fract(q + drift) - vec2<f32>(0.5);
  let d = length(f);
  let tw = 0.5 + 0.5 * sin(sp.time * 2.0 + h * 40.0);
  let grain = smoothstep(0.055, 0.0, d) * step(0.975, h);
  return vec3<f32>(0.55, 0.85, 0.95) * grain * tw
    * (0.10 + 0.45 * sp.treble + 0.25 * sp.kick);
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let pix = vec2<f32>(position.x, u.iResolution.y - position.y);
  let uv = (2.0 * pix - u.iResolution.xy) / u.iResolution.y;

  let A = props.u_audioResponse.x;
  let bassR = clamp(u.u_bass * A, 0.0, 2.0);
  let midR = clamp(u.u_mid * A, 0.0, 2.0);
  let trebleR = clamp(u.u_treble * A, 0.0, 2.0);
  let kickF = clamp(f32(u.u_kick) * A, 0.0, 1.5);

  var sp: SceneParams;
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

  // The camera orbits the glass bowl at the Orbit Speed prop. Audio never
  // moves the eye: it only reshapes the water, the caustics and the light.
  let orbit = u.iTime * props.u_orbitSpeed.x;
  let ro = vec3<f32>(sin(orbit) * 6.6, 3.15, cos(orbit) * 6.6);
  let look = vec3<f32>(0.0, BOWL_Y - 0.03, 0.0);
  let fw = normalize(look - ro);
  let rt = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), fw));
  let up = cross(fw, rt);
  let rd = normalize(uv.x * rt + uv.y * up + 1.8 * fw);

  // The water is a plane above the camera. Stop the stone march there so a
  // column that reaches the surface still occludes the water behind it.
  var waterT = -1.0;
  if (rd.y > 0.0001) {
    waterT = min((WATER_Y - ro.y) / rd.y, 70.0);
  }
  var tMax = 60.0;
  if (waterT > 0.0) {
    tMax = min(tMax, waterT);
  }

  let m = traceScene(ro, rd, tMax, sp.quality, true);
  var col = vec3<f32>(0.0);
  var dist = 60.0;
  if (m.hit) {
    let p = ro + rd * m.t;
    if (m.mat < 0.5) {
      col = shadeStone(p, calcStoneNormal(p), rd, m.t, m.mat, sp);
    } else if (m.mat < 1.5) {
      col = shadeBowl(p, normalize(p - vec3<f32>(0.0, BOWL_Y, 0.0)), rd, m.t, sp);
    } else {
      col = shadeStone(p, calcStoneNormal(p), rd, m.t, m.mat, sp);
    }
    dist = m.t;
  } else if (waterT > 0.0) {
    let p = ro + rd * waterT;
    col = shadeWater(p, rd, waterT, sp);
    dist = waterT;
  } else {
    col = skyAbove(rd, sp);
  }

  col = applyFog(col, dist);

  // A soft atmospheric halo around the projected canopy opening (a bloom
  // stand-in for the single-pass path; the Point10 scene adds real bloom).
  let toOpening = vec3<f32>(0.0, WATER_Y, 0.0) - ro;
  let openDepth = max(dot(toOpening, fw), 0.1);
  let openUv = vec2<f32>(dot(toOpening, rt), dot(toOpening, up)) * 1.8 / openDepth;
  let halo = exp(-dot(uv - openUv, uv - openUv) * 3.0);
  col = col + vec3<f32>(0.12, 0.34, 0.38) * halo
    * (0.10 + 0.20 * sp.mid + 0.20 * sp.kick) * sp.glow;

  col = col + motes(pix, sp);
  let grain = (hash21(pix + floor(sp.time * 60.0)) - 0.5) * 0.012;
  col = col + vec3<f32>(grain);

  // Vignette and exposure tonemap. Keep the frame opaque for the compositor.
  let c2 = pix / u.iResolution.xy - vec2<f32>(0.5);
  col = col * (1.0 - dot(c2, c2) * 0.70);
  col = 1.0 - exp(-col * 1.90);
  col = pow(col, vec3<f32>(1.06, 1.0, 0.98));
  return vec4<f32>(col, 1.0);
}
"#;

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
