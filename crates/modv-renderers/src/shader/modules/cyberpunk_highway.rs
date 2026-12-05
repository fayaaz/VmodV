//! Cyberpunk Highway — a standalone audio-reactive raymarched scene: a neon
//! car drives an endless highway through wireframe terrain toward a synthwave
//! city skyline.
//!
//! # Music reactivity
//!
//! The module requests `["bass", "mid", "treble"]` and reads the shared
//! uniform block directly, so it responds to music out of the box (like the
//! Bands module and the Point10 effects). Audio never moves the camera or
//! the car — it reshapes the world and its atmosphere:
//!
//! * **bass** — procedurally grows the terrain range, and drives the
//!   horizon haze, underglow, tail-light bar and wireframe grid pulse.
//! * **mid** — stretches the hill spacing and ridge strength (the terrain
//!   is regenerated around it), brightens city windows and the sun.
//! * **treble** — adds crisp high-frequency terrain detail, star twinkle
//!   and wireframe sparkle.
//! * **kick** (`u.u_kick`) — a soft atmospheric glow lift (no flash, no
//!   shake).
//!
//! The `Audio Response` prop scales every one of those contributions;
//! `Speed`, `Terrain Height`, `Wireframe Glow`, `Neon Intensity`,
//! `Camera Height` and `Quality` shape the scene. `Quality` trades
//! raymarch steps and hit precision for frame rate (and vice versa).
//!
//! # Scene layout
//!
//! One sphere-traced heightfield: the road (flat, `|x| < ROAD_HALF`, masked
//! out of the terrain) with scrolling lane dashes and glowing edge lines,
//! rolling hills on both sides draped in a footprint anti-aliased wireframe
//! grid (line width from the ray footprint on the surface, crowded lines
//! dissolved into haze — no `fwidth`), repeating light pylons, and the
//! car itself as a rounded-box composition (body, glass cabin, spoiler,
//! four cylinder wheels, emissive tail bar). The sky is procedural:
//! gradient, sliced sun, hash stars and a parallax city silhouette. Fog,
//! vignette, scanlines and an exposure tonemap finish the frame.

#![forbid(unsafe_code)]

use crate::shader::default_shader::direct_fragment;
use crate::shader::modules::{ShaderModule, fragment_with_props};
use crate::shader::uniforms::{PropKind, ShaderProp};

const BODY: &str = r#"
// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------
const PI: f32 = 3.14159265;
const ROAD_HALF: f32 = 4.2;
const CAR_Z: f32 = 5.0;
const PYLON_SEG: f32 = 26.0;

fn hash11(p: f32) -> f32 {
  return fract(sin(p * 127.1) * 43758.5453);
}

fn hash21(p: vec2<f32>) -> f32 {
  return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn sdBox(p: vec3<f32>, b: vec3<f32>) -> f32 {
  let q = abs(p) - b;
  return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0);
}

fn sdRoundBox(p: vec3<f32>, b: vec3<f32>, r: f32) -> f32 {
  return sdBox(p, b) - r;
}

// Cylinder along the x axis (wheel).
fn sdCylX(p: vec3<f32>, r: f32, h: f32) -> f32 {
  let d = vec2<f32>(length(p.yz) - r, abs(p.x) - h);
  return min(max(d.x, d.y), 0.0) + length(max(d, vec2<f32>(0.0)));
}

// ---------------------------------------------------------------------------
// scene parameters (derived once per frame from the shared audio uniforms)
// ---------------------------------------------------------------------------
struct SceneParams {
  travel: f32,    // scrolled world distance along +z
  amp: f32,       // terrain height amplitude
  bassR: f32,
  midR: f32,
  trebleR: f32,
  kickF: f32,
  neon: f32,
  gridGlow: f32,
  quality: f32,   // raymarch quality multiplier (steps + precision)
  pxAngle: f32,     // world size of one device pixel at unit distance
}

// The hill pattern scrolls with travel; fold it into the sine phases.
fn travelPhase(z: f32, sp: SceneParams) -> f32 {
  return (z + sp.travel) * 0.05;
}

// Rolling wireframe hills, procedurally generated from the audio: bass
// grows how tall the range gets, mid stretches the hill spacing and
// ridge strength, treble adds crisp high-frequency detail. Flat (zero)
// across the road corridor. All three bands reshape the heightfield
// itself — the terrain is regenerated around the music every frame.
fn terrainH(xz: vec2<f32>, sp: SceneParams) -> f32 {
  let m = smoothstep(5.5, 18.0, abs(xz.x));
  // audio-generated shape: bass grows the range, mid sets spacing and
  // ridges, treble adds crisp detail.
  let grow = 0.55 + 0.95 * sp.bassR;
  let spacing = 0.052 + 0.048 * sp.midR;
  let ridges = 0.45 + 1.05 * sp.midR;
  let detail = 0.2 + 1.2 * sp.trebleR;
  let h1 = sin(xz.x * spacing + travelPhase(xz.y, sp)) * sin(xz.y * spacing * 0.76);
  let h2 = sin(xz.x * 0.21 - xz.y * 0.13) * ridges;
  let h3 = sin(xz.x * 0.44 + xz.y * 0.33) * detail;
  return m * sp.amp * grow * (2.4 * h1 + 1.2 * h2 + 0.5 * h3 + 1.4);
}

// ---------------------------------------------------------------------------
// car (rounded-box composition, rear three-quarter view from the camera)
// ---------------------------------------------------------------------------
// materials: 1 body, 2 glass, 3 tail bar, 6 wheel
fn carMap(p: vec3<f32>, sp: SceneParams) -> vec2<f32> {
  // Cull: the car only occupies a small box around CAR_Z.
  if (abs(p.x) > 3.5 || abs(p.z - CAR_Z) > 5.5 || p.y > 3.5 || p.y < -0.5) {
    return vec2<f32>(1e5, 0.0);
  }
  // Audio never moves the car — it stays planted; the glow materials
  // (tail bar, underglow, fresnel rim) carry the reactivity instead.
  let q = p - vec3<f32>(0.0, 0.0, CAR_Z);

  var d = 1e5;
  var m = 0.0;

  // chassis
  let b = sdRoundBox(q - vec3<f32>(0.0, 0.55, 0.0), vec3<f32>(0.92, 0.22, 2.1), 0.14);
  if (b < d) { d = b; m = 1.0; }
  // glass cabin
  let c = sdRoundBox(q - vec3<f32>(0.0, 0.95, -0.35), vec3<f32>(0.74, 0.22, 1.0), 0.12);
  if (c < d) { d = c; m = 2.0; }
  // spoiler wing
  let s = sdBox(q - vec3<f32>(0.0, 1.02, -2.02), vec3<f32>(0.9, 0.03, 0.1));
  if (s < d) { d = s; m = 1.0; }
  // tail-light bar (faces the camera, -z side)
  let t = sdBox(q - vec3<f32>(0.0, 0.68, -2.24), vec3<f32>(0.8, 0.05, 0.02));
  if (t < d) { d = t; m = 3.0; }
  // wheels
  let w1 = sdCylX(q - vec3<f32>(0.92, 0.34, 1.35), 0.34, 0.12);
  let w2 = sdCylX(q - vec3<f32>(-0.92, 0.34, 1.35), 0.34, 0.12);
  let w3 = sdCylX(q - vec3<f32>(0.92, 0.34, -1.35), 0.34, 0.12);
  let w4 = sdCylX(q - vec3<f32>(-0.92, 0.34, -1.35), 0.34, 0.12);
  let w = min(min(w1, w2), min(w3, w4));
  if (w < d) { d = w; m = 6.0; }

  return vec2<f32>(d, m);
}

// ---------------------------------------------------------------------------
// light pylons (repeating along z, scrolling with travel)
// ---------------------------------------------------------------------------
// materials: 4 pole/arm, 5 lamp
fn pylonMap(p: vec3<f32>, sp: SceneParams) -> vec2<f32> {
  var d = 1e5;
  var m = 0.0;
  let zz = p.z + sp.travel;
  let idx = floor(zz / PYLON_SEG);
  for (var k: i32 = -1; k <= 1; k = k + 1) {
    let zi = (idx + f32(k)) * PYLON_SEG;
    if (abs(zi - p.z - sp.travel) > 45.0) { continue; }
    for (var s: i32 = 0; s < 2; s = s + 1) {
      let side = f32(s * 2 - 1);
      let px = side * 5.8;
      // pole
      let pole = sdBox(p - vec3<f32>(px, 3.0, zi - sp.travel), vec3<f32>(0.07, 3.0, 0.07));
      if (pole < d) { d = pole; m = 4.0; }
      // arm reaching toward the road
      let arm = sdBox(p - vec3<f32>(px - side * 0.9, 5.9, zi - sp.travel), vec3<f32>(0.9, 0.05, 0.05));
      if (arm < d) { d = arm; m = 4.0; }
      // lamp head
      let lamp = sdBox(p - vec3<f32>(px - side * 1.7, 5.82, zi - sp.travel), vec3<f32>(0.25, 0.06, 0.12));
      if (lamp < d) { d = lamp; m = 5.0; }
    }
  }
  return vec2<f32>(d, m);
}

// ---------------------------------------------------------------------------
// composite scene
// ---------------------------------------------------------------------------
fn sceneMap(p: vec3<f32>, sp: SceneParams) -> vec2<f32> {
  // ground: road + wireframe terrain (one masked heightfield)
  let gh = p.y - terrainH(vec2<f32>(p.x, p.z + sp.travel), sp);
  var res = vec2<f32>(gh, 0.0);
  let car = carMap(p, sp);
  if (car.x < res.x) { res = car; }
  let pyl = pylonMap(p, sp);
  if (pyl.x < res.x) { res = pyl; }
  return res;
}

fn sceneDist(p: vec3<f32>, sp: SceneParams) -> f32 {
  return sceneMap(p, sp).x;
}

fn calcNormal(p: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  // higher quality → tighter offsets → crisper surface detail
  let h = 0.02 / sp.quality;
  let d1 = sceneDist(p + vec3<f32>(h, h, h), sp);
  let d2 = sceneDist(p + vec3<f32>(-h, -h, h), sp);
  let d3 = sceneDist(p + vec3<f32>(-h, h, -h), sp);
  let d4 = sceneDist(p + vec3<f32>(h, -h, -h), sp);
  return normalize(
    d1 * vec3<f32>(h, h, h) + d2 * vec3<f32>(-h, -h, h) +
    d3 * vec3<f32>(-h, h, -h) + d4 * vec3<f32>(h, -h, -h)
  );
}

// ---------------------------------------------------------------------------
// sky: gradient, sliced sun, stars, parallax city silhouette
// ---------------------------------------------------------------------------
fn sunDir() -> vec3<f32> {
  return normalize(vec3<f32>(0.0, 0.10, 1.0));
}

fn sky(rd: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  let up = clamp(rd.y, 0.0, 1.0);
  var col = mix(vec3<f32>(0.32, 0.05, 0.24), vec3<f32>(0.015, 0.01, 0.07), smoothstep(0.0, 0.55, up));
  col = mix(vec3<f32>(0.85, 0.22, 0.35), col, smoothstep(-0.02, 0.14, rd.y));

  // bass-driven horizon haze: the low end thickens the atmosphere
  col += vec3<f32>(0.85, 0.2, 0.45) * exp(-abs(rd.y) * 7.0) * (0.30 * sp.bassR);

  // sun disc with horizontal slits widening toward the bottom
  let sd = distance(rd, sunDir());
  let sunR = 0.16 + 0.02 * sp.midR;
  if (sd < sunR) {
    let h = clamp((rd.y - (sunDir().y - sunR)) / (2.0 * sunR), 0.0, 1.0);
    let sunCol = mix(vec3<f32>(1.0, 0.12, 0.45), vec3<f32>(1.0, 0.85, 0.3), h);
    let slitBand = fract(rd.y * 110.0);
    let gapW = clamp((0.55 - h) * 1.4, 0.0, 0.5);
    let slit = step(gapW, slitBand);
    col = sunCol * mix(0.12, 1.0, slit) * (1.1 + 0.4 * sp.midR);
  }
  // sun glow
  col += vec3<f32>(1.0, 0.3, 0.5) * exp(-sd * 5.5) * (0.35 + 0.35 * sp.midR) * sp.neon;

  // stars (projected hash grid, treble-driven twinkle)
  if (rd.y > 0.03) {
    let starP = rd.xz / (rd.y + 0.35) * 55.0;
    let cell = floor(starP);
    let hs = hash21(cell);
    if (hs > 0.982) {
      let tw = 0.5 + 0.5 * sin(sp.travel * (2.0 + 7.0 * hs) + hs * 60.0);
      col += vec3<f32>(0.75, 0.85, 1.0) * (0.25 + 0.65 * sp.trebleR) * tw
        * smoothstep(0.03, 0.22, rd.y);
    }
  }

  // city silhouette band just above the horizon
  let ang = atan2(rd.x, rd.z);
  if (rd.y > -0.02 && abs(ang) < 1.25) {
    let scroll = ang * 16.0 + sp.travel * 0.02;
    let bid = floor(scroll);
    let bh = 0.012 + 0.055 * hash11(bid * 3.7 + 11.0);
    if (rd.y < bh) {
      col = vec3<f32>(0.03, 0.012, 0.06);
      // lit windows
      let wy = floor(rd.y * 300.0);
      let wx = floor(scroll * 6.0);
      let lit = step(0.7, hash21(vec2<f32>(bid * 13.0 + f32(wx), f32(wy))));
      let winMask = step(0.2, fract(scroll * 6.0)) * step(fract(scroll * 6.0), 0.8)
        * step(0.25, fract(rd.y * 300.0)) * step(fract(rd.y * 300.0), 0.75);
      col += vec3<f32>(1.0, 0.65, 0.35) * lit * winMask * (0.25 + 0.75 * sp.midR) * sp.neon;
    }
  }
  return col;
}

// ---------------------------------------------------------------------------
// ground shading: road markings + wireframe terrain + underglow spill
// ---------------------------------------------------------------------------
fn shadeGround(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, dist: f32, sp: SceneParams) -> vec3<f32> {
  let ax = abs(p.x);
  let roadMask = 1.0 - smoothstep(ROAD_HALF - 0.15, ROAD_HALF + 0.15, ax);

  var col = vec3<f32>(0.02, 0.018, 0.035); // asphalt base

  // center lane dashes + edge lines (road only)
  let dash = step(fract((p.z + sp.travel) / 7.0), 0.55);
  let lane = (1.0 - smoothstep(0.06, 0.16, ax)) * dash;
  col += vec3<f32>(0.85, 0.85, 0.95) * lane * 0.6 * roadMask;
  let edge = 1.0 - smoothstep(0.05, 0.14, abs(ax - (ROAD_HALF - 0.4)));
  col += vec3<f32>(0.1, 0.9, 1.0) * edge * (0.5 + 0.5 * sp.bassR) * sp.neon * roadMask;

  // wireframe grid on the terrain, footprint anti-aliased (computed
  // everywhere, masked by roadMask). One pixel covers `pxAngle` radians,
  // i.e. a world patch of that size at `dist`, stretched by the slope
  // foreshortening. The stretch is BOUNDED (1.5x): the unbounded 1/|n.r|
  // of a tangent-plane footprint explodes on grazing back-facing slopes
  // and turns ~2px lines into fat stair-stepped ribbons that bead along
  // the hillside; a neon grid keeps a constant line weight instead.
  // Lines crowded tighter than a couple of pixels dissolve
  // into an even haze instead of aliasing into a solid block.
  let cellS = 3.0;
  let dens = 1.0 / cellS;
  let gq = vec2<f32>(p.x, p.z + sp.travel) * dens;
  let ndv = clamp(-dot(n, rd), 0.4, 1.0);
  let g = min(sp.pxAngle * dist * clamp(0.5 / ndv, 1.0, 1.25) * dens, 0.35);
  // Line weight is capped: past this footprint a line stays a thin neon
  // stroke (then dissolves to haze) instead of smearing into a fat band
  // wherever grazing slopes inflate the footprint.
  let gline = min(g, 0.012);
  let fg = fract(gq);
  let dx = min(fg.x, 1.0 - fg.x);
  let dz = min(fg.y, 1.0 - fg.y);
  // core about two pixels wide with a soft anti-aliased edge
  var coreX = 1.0 - smoothstep(gline * 0.25, gline * 1.1, dx);
  var coreZ = 1.0 - smoothstep(gline * 0.25, gline * 1.1, dz);
  // when lines crowd closer than a couple of pixels, dissolve them into a
  // faint even haze instead of a solid block: a brighter floor reads as a
  // fat glowing band wherever the footprint caps out on grazing slopes
  let dissolve = smoothstep(0.18, 0.5, g);
  coreX = mix(coreX, 0.06, dissolve);
  coreZ = mix(coreZ, 0.06, dissolve);
  let core = max(coreX, coreZ);
  // a soft halo hugs each line, measured in pixels; it dies with the core
  // in the dissolve region, where it would smear the haze into a band
  let halo = max(exp(-dx / gline * 0.8), exp(-dz / gline * 0.8)) * (1.0 - dissolve);
  // line crossings are a touch brighter
  let vert = coreX * coreZ;
  let hN = clamp(p.y / 5.0, 0.0, 1.0);
  let wireCol = mix(vec3<f32>(0.0, 0.9, 1.0), vec3<f32>(1.0, 0.1, 0.8), hN);
  let sparkle = hash21(floor(gq) + floor(sp.travel * 5.0));
  let wirePulse = (0.5 + 0.45 * sp.bassR + 0.5 * sp.kickF) * (0.8 + 0.45 * sp.trebleR * sparkle);
  let terrainMask = 1.0 - roadMask;
  col += wireCol * (core + vert * 0.5) * sp.gridGlow * wirePulse * terrainMask;
  col += wireCol * halo * 0.22 * sp.gridGlow * (0.4 + 0.6 * wirePulse) * terrainMask;
  col += wireCol * 0.045 * (1.0 - core) * terrainMask; // faint hill fill

  // neon underglow spill under the car footprint
  let guv = vec2<f32>(p.x / 1.4, (p.z - CAR_Z) / 2.8);
  let glow = exp(-dot(guv, guv) * 1.3);
  col += vec3<f32>(1.0, 0.1, 0.6) * glow * (0.2 + 0.55 * sp.bassR) * sp.neon;

  return col;
}

// ---------------------------------------------------------------------------
// material shading
// ---------------------------------------------------------------------------
fn shadeHit(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, dist: f32, mat: f32, sp: SceneParams) -> vec3<f32> {
  if (mat < 0.5) {
    return shadeGround(p, n, rd, dist, sp);
  }
  let fres = pow(1.0 - clamp(dot(n, -rd), 0.0, 1.0), 3.0);
  let sun = sunDir();
  let spec = pow(clamp(dot(reflect(rd, n), sun), 0.0, 1.0), 40.0);
  if (mat < 1.5) {
    // car body: dark paint + neon fresnel rim
    var col = vec3<f32>(0.02, 0.02, 0.035);
    let rim = mix(vec3<f32>(0.0, 0.85, 1.0), vec3<f32>(1.0, 0.2, 0.9),
      0.5 + 0.5 * sin(p.z * 0.4 + sp.travel * 0.3));
    col += rim * fres * 1.1 * sp.neon;
    col += vec3<f32>(1.0, 0.6, 0.8) * spec * 0.7;
    return col;
  }
  if (mat < 2.5) {
    // glass cabin
    var col = vec3<f32>(0.01, 0.02, 0.05);
    col += vec3<f32>(0.35, 0.55, 1.0) * fres * 0.9 * sp.neon;
    col += vec3<f32>(1.0, 0.7, 0.9) * spec * 1.2;
    return col;
  }
  if (mat < 3.5) {
    // tail-light bar
    return vec3<f32>(1.0, 0.06, 0.28) * (0.7 + 1.5 * sp.bassR + 2.0 * sp.kickF) * sp.neon;
  }
  if (mat < 4.5) {
    // pylon pole/arm
    var col = vec3<f32>(0.03, 0.03, 0.05);
    col += vec3<f32>(0.3, 0.4, 0.7) * fres * 0.5;
    return col;
  }
  if (mat < 5.5) {
    // lamp head, alternating cyan/magenta per segment
    let idx = floor((p.z + sp.travel) / PYLON_SEG);
    let lampCol = mix(vec3<f32>(0.1, 0.9, 1.0), vec3<f32>(1.0, 0.2, 0.9),
      step(0.5, hash11(idx * 7.3)));
    return lampCol * (1.1 + 0.9 * sp.midR) * sp.neon;
  }
  // wheels
  var col = vec3<f32>(0.012, 0.012, 0.016);
  col += vec3<f32>(0.5, 0.6, 0.9) * fres * 0.35;
  return col;
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  // y-up pixel coords
  let pix = vec2<f32>(position.x, u.iResolution.y - position.y);
  let uv = (2.0 * pix - u.iResolution.xy) / u.iResolution.y;

  // audio (AGC-normalised 0..1 bands, thresholded kick), scaled by the prop
  let A = props.u_audioResponse.x;
  let bassR = clamp(u.u_bass * A, 0.0, 2.0);
  let midR = clamp(u.u_mid * A, 0.0, 2.0);
  let trebleR = clamp(u.u_treble * A, 0.0, 2.0);
  let kickF = clamp(f32(u.u_kick) * A, 0.0, 1.5);

  // Stateless travel: the Speed prop alone sets the cruise rate, with a
  // gentle bounded ease so the motion never feels robotic. Audio never
  // touches travel — no surges, no bumps.
  let base = props.u_speed.x;
  let travel = u.iTime * base + 0.5 * sin(u.iTime * 0.6) * base;

  var sp: SceneParams;
  sp.travel = travel;
  sp.amp = props.u_terrainHeight.x;
  sp.bassR = bassR;
  sp.midR = midR;
  sp.trebleR = trebleR;
  sp.kickF = kickF;
  sp.neon = props.u_neon.x;
  sp.gridGlow = props.u_gridGlow.x;
  sp.quality = clamp(props.u_quality.x, 0.25, 2.0);

  // camera: behind and above the car, planted (audio never moves it)
  let camH = props.u_cameraHeight.x;
  let ro = vec3<f32>(0.0, camH, -3.2);
  let fw = normalize(vec3<f32>(0.0, 1.0, CAR_Z + 6.0) - ro);
  let rt = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), fw));
  let up = cross(fw, rt);
  let rd = normalize(uv.x * rt + uv.y * up + 1.7 * fw);

  // the camera basis and the pixel angular size feed the wireframe's
  // ray-footprint line width (see shadeGround)
  sp.pxAngle = 2.0 / (u.iResolution.y * 1.7);

  // sphere-trace the composite scene; the Quality prop trades step count
  // and hit precision for frame rate (and vice versa)
  let q = sp.quality;
  let maxSteps = i32(clamp(70.0 + 70.0 * q, 30.0, 170.0));
  var t = 0.05;
  var hitT = -1.0;
  var hitMat = 0.0;
  for (var i: i32 = 0; i < maxSteps; i = i + 1) {
    let p = ro + rd * t;
    let m = sceneMap(p, sp);
    if (m.x < (0.012 + 0.004 * t) / q) {
      // Bisect back to first contact: the accept tolerance lets p sit
      // above the surface, and on grazing rays that vertical gap maps to
      // whole cells of xz slide (eps / |rd.y|), which breaks the
      // wireframe into dashes and stair-stepped ribbons.
      var lo = t;
      var hi = t + clamp(m.x * 0.65, 0.25, 12.0);
      for (var j: i32 = 0; j < 6; j = j + 1) {
        let mid = 0.5 * (lo + hi);
        if (sceneMap(ro + rd * mid, sp).x < 0.002) {
          hi = mid;
        } else {
          lo = mid;
        }
      }
      hitT = hi;
      hitMat = sceneMap(ro + rd * hi, sp).y;
      break;
    }
    t = t + clamp(m.x * 0.65, 0.25, 12.0);
    if (t > 260.0) { break; }
  }

  var col = vec3<f32>(0.0);
  if (hitT > 0.0) {
    let p = ro + rd * hitT;
    let n = calcNormal(p, sp);
    col = shadeHit(p, n, rd, hitT, hitMat, sp);
    // distance fog toward the horizon glow
    let fogCol = mix(vec3<f32>(0.28, 0.07, 0.24), vec3<f32>(0.5, 0.16, 0.3), 0.5 + 0.3 * midR);
    let fogAmt = 1.0 - exp(-hitT * 0.014);
    col = mix(col, fogCol, fogAmt);
  } else {
    col = sky(rd, sp);
  }

  // soft atmospheric glow lift on the kick (a breath, never a flash)
  col += vec3<f32>(0.5, 0.15, 0.6) * kickF * 0.05;

  // vignette + subtle scanlines
  let c2 = pix / u.iResolution.xy - vec2<f32>(0.5);
  col *= 1.0 - dot(c2, c2) * 0.85;
  col *= 0.965 + 0.035 * sin(position.y * PI);

  // exposure tonemap (near-identity for the dark palette we authored)
  col = 1.0 - exp(-col * 1.6);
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
            max: 12.0,
            step: 0.01,
            default: 4.0,
        },
        ShaderProp {
            name: "u_terrainHeight".into(),
            kind: PropKind::Float,
            label: "Terrain Height".into(),
            min: 0.0,
            max: 2.5,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_gridGlow".into(),
            kind: PropKind::Float,
            label: "Wireframe Glow".into(),
            min: 0.0,
            max: 3.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_neon".into(),
            kind: PropKind::Float,
            label: "Neon Intensity".into(),
            min: 0.0,
            max: 3.0,
            step: 0.01,
            default: 1.2,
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
            name: "u_cameraHeight".into(),
            kind: PropKind::Float,
            label: "Camera Height".into(),
            min: 0.8,
            max: 4.0,
            step: 0.01,
            default: 2.1,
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
        name: "Cyberpunk Highway".into(),
        fragment_wgsl: direct_fragment(&fragment_with_props(BODY, &props)),
        meta_author: "VmodV".into(),
        meta_version: "1.0.0".into(),
        category: None,
        audio: true,
        audio_features: &["bass", "mid", "treble"],
        preview_with_output: true,
        props,
    }
}
