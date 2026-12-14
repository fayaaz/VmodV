// Text Cube — a dark rounded cube raymarched from an SDF, its faces
// carrying emissive glyphs from the CPU atlas. Energy fissures are ridged
// fbm crawling over the local surface; seams leak glow; the kick envelope
// swells every emissive term so the light escapes harder on the beat. The
// previous orientation is marched again as a faint trail ghost. Linear HDR
// goes to the Composer (Unreal bloom + ACES + grade).

struct TextCubeUniforms {
  resolution: vec2<f32>,
  time: f32,
  size: f32,
  glow: f32,
  trail: f32,
  energy: f32,
  hue: f32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
  lens: f32,
  dust: f32,
  smoke: f32,
  spin_yaw: f32,
  inv_rot: array<vec4<f32>, 3>,
  ghost_inv_rot: array<vec4<f32>, 3>,
  face_cells: array<vec4<u32>, 6>,
  face_counts_a: vec4<u32>,
  face_counts_b: vec4<u32>,
}

@group(0) @binding(0) var<uniform> u: TextCubeUniforms;
@group(0) @binding(1) var glyph_atlas: texture_2d<f32>;
@group(0) @binding(2) var glyph_sampler: sampler;

const CAM_DIST: f32 = 6.5;
const TAN_HALF_FOV: f32 = 0.42;

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

fn rot_apply(m: array<vec4<f32>, 3>, v: vec3<f32>) -> vec3<f32> {
  return vec3<f32>(dot(m[0].xyz, v), dot(m[1].xyz, v), dot(m[2].xyz, v));
}

fn rot_apply_t(m: array<vec4<f32>, 3>, v: vec3<f32>) -> vec3<f32> {
  // Rows of the inverse rotation are the forward rotation's columns.
  return m[0].xyz * v.x + m[1].xyz * v.y + m[2].xyz * v.z;
}

fn hue_shift(c: vec3<f32>, turns: f32) -> vec3<f32> {
  if (turns == 0.0) {
    return c;
  }
  let a = turns * 6.2831853;
  let ca = cos(a);
  let sa = sin(a);
  // YIQ rotation of the chroma plane (cheap hue wheel).
  let yiq = mat3x3<f32>(
    vec3<f32>(0.299, 0.587, 0.114),
    vec3<f32>(0.596, -0.274, -0.322),
    vec3<f32>(0.211, -0.523, 0.312),
  );
  let inv = mat3x3<f32>(
    vec3<f32>(1.0, 0.956, 0.621),
    vec3<f32>(1.0, -0.272, -0.647),
    vec3<f32>(1.0, -1.106, 1.703),
  );
  var v = yiq * c;
  let rot = mat2x2<f32>(vec2<f32>(ca, sa), vec2<f32>(-sa, ca));
  let spun = rot * v.yz;
  v = vec3<f32>(v.x, spun.x, spun.y);
  return inv * v;
}

fn hash3(p: vec3<f32>) -> f32 {
  return fract(sin(dot(p, vec3<f32>(127.1, 311.7, 74.7))) * 43758.5453);
}

fn vnoise(p_in: vec3<f32>) -> f32 {
  let p = floor(p_in);
  let f = fract(p_in);
  let t = f * f * (3.0 - 2.0 * f);
  let n000 = hash3(p);
  let n100 = hash3(p + vec3<f32>(1.0, 0.0, 0.0));
  let n010 = hash3(p + vec3<f32>(0.0, 1.0, 0.0));
  let n110 = hash3(p + vec3<f32>(1.0, 1.0, 0.0));
  let n001 = hash3(p + vec3<f32>(0.0, 0.0, 1.0));
  let n101 = hash3(p + vec3<f32>(1.0, 0.0, 1.0));
  let n011 = hash3(p + vec3<f32>(0.0, 1.0, 1.0));
  let n111 = hash3(p + vec3<f32>(1.0, 1.0, 1.0));
  return mix(
    mix(mix(n000, n100, t.x), mix(n010, n110, t.x), t.y),
    mix(mix(n001, n101, t.x), mix(n011, n111, t.x), t.y),
    t.z,
  );
}

fn fbm(p_in: vec3<f32>) -> f32 {
  var acc = 0.0;
  var amp = 0.55;
  var p = p_in;
  for (var i = 0; i < 4; i++) {
    acc += amp * vnoise(p);
    p = p * 2.13 + vec3<f32>(7.3, 3.1, 5.7);
    amp *= 0.5;
  }
  return acc;
}

// ---------------------------------------------------------------------------
// rounded box
// ---------------------------------------------------------------------------

fn sd_round_box(p: vec3<f32>, half: f32) -> f32 {
  let r = half * 0.07;
  let q = abs(p) - vec3<f32>(half - r);
  return length(max(q, vec3<f32>(0.0))) + min(max(q.x, max(q.y, q.z)), 0.0) - r;
}

fn march_box(ro: vec3<f32>, rd: vec3<f32>, inv_rot: array<vec4<f32>, 3>, half: f32) -> f32 {
  let ro_l = rot_apply(inv_rot, ro);
  let rd_l = rot_apply(inv_rot, rd);
  var t = 0.0;
  for (var i = 0; i < 40; i++) {
    let d = sd_round_box(ro_l + rd_l * t, half);
    if (d < 0.0012 * max(t, 1.0)) {
      return t;
    }
    t += d * 0.92;
    if (t > 20.0) {
      break;
    }
  }
  return -1.0;
}

fn box_normal_local(p: vec3<f32>, half: f32) -> vec3<f32> {
  let e = 0.0022 * half;
  let k1 = vec3<f32>(1.0, -1.0, -1.0);
  let k2 = vec3<f32>(-1.0, -1.0, 1.0);
  let k3 = vec3<f32>(-1.0, 1.0, -1.0);
  let k4 = vec3<f32>(1.0, 1.0, 1.0);
  let grad = k1 * sd_round_box(p + k1 * e, half)
    + k2 * sd_round_box(p + k2 * e, half)
    + k3 * sd_round_box(p + k3 * e, half)
    + k4 * sd_round_box(p + k4 * e, half);
  return normalize(grad);
}

fn face_count(face: u32) -> u32 {
  if (face < 4u) {
    return u.face_counts_a[face];
  }
  return u.face_counts_b[face - 4u];
}

fn face_cell(face: u32, slot: u32) -> u32 {
  let cells = u.face_cells[face];
  switch slot {
    case 0u: { return cells.x; }
    case 1u: { return cells.y; }
    case 2u: { return cells.z; }
    default: { return cells.w; }
  }
}

/// (face id, uv in [-half, half]^2, v up) for a local hit point + normal.
/// Face order matches the CPU reading order: +z, +x, -z, -x, +y, -y.
fn face_uv(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
  let an = abs(n);
  if (an.z >= an.x && an.z >= an.y) {
    if (n.z > 0.0) {
      return vec3<f32>(0.0, p.x, p.y);
    }
    return vec3<f32>(2.0, -p.x, p.y);
  }
  if (an.x >= an.y) {
    if (n.x > 0.0) {
      return vec3<f32>(1.0, -p.z, p.y);
    }
    return vec3<f32>(3.0, p.z, p.y);
  }
  if (n.y > 0.0) {
    // Top face presents via pitch +90, which turns local +z screen-down,
    // so glyph-up on this face is -p.z.
    return vec3<f32>(4.0, p.x, -p.z);
  }
  return vec3<f32>(5.0, p.x, p.z);
}

/// Glyph coverage for a face-local point as (coreR, coreG, coreB, halo):
/// the R/B lanes are sampled a hair either side along the face-u axis so
/// glyph edges carry a fluorescent chromatic fringe.
fn glyph_at(p: vec3<f32>, n: vec3<f32>, half: f32) -> vec4<f32> {
  let fuv = face_uv(p, n);
  let face = u32(fuv.x + 0.5);
  let count = face_count(face);
  if (count == 0u) {
    return vec4<f32>(0.0);
  }
  var gu = clamp(fuv.y / (2.0 * half) + 0.5, 0.0, 0.9999);
  let gv = clamp(fuv.z / (2.0 * half) + 0.5, 0.0, 1.0);
  let n_f = f32(count);
  let slot_f = floor(gu * n_f);
  let slot = min(u32(slot_f), count - 1u);
  gu = fract(gu * n_f);
  // Inset into the cell so letters keep a margin from the face edges.
  let cell_uv = vec2<f32>(mix(0.13, 0.87, gu), mix(0.10, 0.90, gv));
  let cell = face_cell(face, slot);
  let grid = vec2<f32>(f32(cell % 8u), f32(cell / 8u));
  let atlas_uv = (grid + vec2<f32>(cell_uv.x, 1.0 - cell_uv.y)) / 8.0;
  let fringe = vec2<f32>(0.0025, 0.0);
  let core_r = textureSampleLevel(glyph_atlas, glyph_sampler, atlas_uv + fringe, 0.0).r;
  let core_g = textureSampleLevel(glyph_atlas, glyph_sampler, atlas_uv, 0.0).r;
  let core_b = textureSampleLevel(glyph_atlas, glyph_sampler, atlas_uv - fringe, 0.0).r;
  let halo = textureSampleLevel(glyph_atlas, glyph_sampler, atlas_uv, 2.2).r;
  return vec4<f32>(core_r, core_g, core_b, halo);
}

/// Airborne dust motes, Tesseract-style: small hashed points on a fine 3D
/// grid along the view ray. Near the cube they are carried around by its
/// rotation (the sample position is counter-rotated by the cumulative yaw,
/// fading out with axis distance), so the motes visibly swirl with the
/// cube's motion while far dust hangs still.
fn dust_at(ro: vec3<f32>, rd: vec3<f32>) -> f32 {
  var glow = 0.0;
  for (var i = 0; i < 7; i++) {
    let t = 1.2 + f32(i) * 0.9;
    var p = ro + rd * t;
    let axis_dist = length(p.xz);
    let swirl = -u.spin_yaw * exp(-axis_dist * 0.45);
    let s = sin(swirl);
    let c = cos(swirl);
    let rotated = mat2x2<f32>(vec2<f32>(c, -s), vec2<f32>(s, c)) * p.xz;
    p.x = rotated.x;
    p.z = rotated.y;
    p.y += u.time * 0.02;
    p.x += sin(u.time * 0.11 + f32(i) * 1.7) * 0.04;
    let cell = floor(p * 5.0);
    let h = hash3(cell);
    let centre = (cell + vec3<f32>(
      0.5 + 0.38 * sin(u.time * 0.31 + h * 40.0),
      0.5 + 0.38 * sin(u.time * 0.27 + h * 31.0),
      0.5 + 0.38 * sin(u.time * 0.23 + h * 47.0),
    )) / 5.0;
    let d = length(p - centre);
    let prox = exp(-axis_dist * 0.35);
    glow += smoothstep(0.035, 0.0, d) * (0.3 + 0.7 * h) * (1.0 - t / 8.0) * (0.55 + 0.45 * prox);
  }
  return glow;
}

/// Fluorescent tube area light (segment): diffuse from the closest point
/// on the tube plus a specular streak — the cheap cousin of Tesseract's
/// LTC tube integrals, enough for long highlights sweeping the faces.
fn tube_light(
  p: vec3<f32>,
  n: vec3<f32>,
  view: vec3<f32>,
  a: vec3<f32>,
  b: vec3<f32>,
  col: vec3<f32>,
) -> vec3<f32> {
  let ab = b - a;
  let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-5), 0.0, 1.0);
  let lv = (a + ab * t) - p;
  let d2 = dot(lv, lv);
  let ldir = lv / max(sqrt(d2), 1e-4);
  let diff = max(dot(n, ldir), 0.0);
  let h = normalize(ldir + view);
  let spec = pow(max(dot(n, h), 0.0), 56.0);
  let atten = 1.0 / (1.0 + d2 * 0.30);
  return col * atten * (diff * 0.9 + spec * 0.8);
}

fn surface_colour(
  ro: vec3<f32>,
  rd: vec3<f32>,
  inv_rot: array<vec4<f32>, 3>,
  t_hit: f32,
  half: f32,
  glow_col: vec3<f32>,
  text_col: vec3<f32>,
  pulse: f32,
  glyphs_on: bool,
) -> vec3<f32> {
  let ro_l = rot_apply(inv_rot, ro);
  let rd_l = rot_apply(inv_rot, rd);
  let p = ro_l + rd_l * t_hit;
  let n_l = box_normal_local(p, half);
  let n = normalize(rot_apply_t(inv_rot, n_l));
  let view = -rd;
  let key = normalize(vec3<f32>(0.45, 0.75, 0.85));

  // Turbulent mottling + ridged energy fissures crawling the local surface.
  let t = u.time;
  let drift = vec3<f32>(0.0, 0.0, t * 0.05) + vec3<f32>(t * 0.013, t * 0.017, 0.0);
  let mottle = fbm(p * 2.6 + drift);
  let ridge_src = fbm(p * 1.7 - drift * 1.7);
  let ridge = 1.0 - abs(ridge_src * 2.0 - 1.0);
  let fissure = smoothstep(0.93, 0.99, ridge) * (0.4 + 0.6 * mottle);
  let fissure2_src = fbm(p * 4.3 + vec3<f32>(9.1, 2.3, 0.0) - drift * 2.6);
  let fissure2 = smoothstep(0.94, 0.995, 1.0 - abs(fissure2_src * 2.0 - 1.0));

  // Light leaking from the seams where two face planes meet.
  let q = abs(p) / half;
  let seam_x = smoothstep(0.955, 1.0, q.x) * smoothstep(0.955, 1.0, q.y);
  let seam_y = smoothstep(0.955, 1.0, q.y) * smoothstep(0.955, 1.0, q.z);
  let seam_z = smoothstep(0.955, 1.0, q.z) * smoothstep(0.955, 1.0, q.x);
  let seam = max(seam_x, max(seam_y, seam_z));

  let diff = max(dot(n, key), 0.0);
  let fres = pow(1.0 - max(dot(n, view), 0.0), 3.0);
  let spec = pow(max(dot(reflect(-key, n), view), 0.0), 42.0);

  var base = vec3<f32>(0.030, 0.034, 0.052);
  base *= 0.35 + 0.75 * diff;
  base *= 0.75 + 0.55 * mottle;
  base += glow_col * fres * 0.10 * (0.5 + u.energy);

  let energy_gain = (0.09 + u.bass * 0.18 + pulse * 0.38) * u.energy;
  var col = base;
  col += glow_col * (fissure * 0.7 + fissure2 * 0.5) * energy_gain * (0.65 + 0.35 * mottle);
  col += glow_col * seam * (0.35 + u.energy * 0.4) * (0.7 + pulse * 0.9);
  col += vec3<f32>(0.9, 0.95, 1.0) * spec * 0.35 * (0.6 + 0.4 * u.treble);
  // Fluorescent tubes in the room: an overhead pair strip and a vertical
  // side tube, Tesseract-style. Their light rakes across the faces as the
  // cube turns through it.
  let wp = ro + rd * t_hit;
  col += tube_light(wp, n, view, vec3<f32>(-2.4, 2.8, 0.9), vec3<f32>(2.4, 2.8, 0.9),
    vec3<f32>(0.85, 0.95, 1.0) * (0.30 + 0.25 * u.treble + pulse * 0.20));
  col += tube_light(wp, n, view, vec3<f32>(-2.8, -1.6, 1.4), vec3<f32>(-2.8, 1.6, 1.4),
    glow_col * 0.30);

  if (glyphs_on) {
    let g = glyph_at(p, n_l, half);
    // Fluorescent tube: white-hot centre bleeding to the glow colour at
    // the edges, chromatic fringe from the offset R/B taps, and a rare
    // per-face mains flicker dip.
    let face = u32(face_uv(p, n_l).x + 0.5);
    let flick = 1.0 - 0.42 * step(0.985, hash3(vec3<f32>(floor(u.time * 18.0), f32(face) * 3.71, 7.3)));
    let core = smoothstep(0.30, 0.66, g.y);
    let tube = mix(glow_col, vec3<f32>(1.0), smoothstep(0.45, 0.92, g.y));
    let letter = (tube * core * (0.55 + pulse * 0.45) + text_col * vec3<f32>(g.x, g.y, g.z) * 0.10) * flick;
    let halo = glow_col * g.w * u.glow * (0.35 + pulse * 0.9) * 0.35 * smoothstep(0.02, 0.35, g.w);
    col = col * (1.0 - core * 0.92) + letter + halo;
  }
  return col;
}

@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let res = max(u.resolution, vec2<f32>(1.0));
  let uv = position.xy / res;
  let aspect = res.x / res.y;
  let lens = clamp(u.lens, 0.25, 4.0);
  let ndc = vec2<f32>((uv.x * 2.0 - 1.0) * aspect, 1.0 - uv.y * 2.0) * TAN_HALF_FOV / lens;
  let rd = normalize(vec3<f32>(ndc.x, ndc.y, -1.0));
  let ro = vec3<f32>(0.0, 0.0, CAM_DIST);

  let glow_col = hue_shift(vec3<f32>(0.30, 0.80, 1.00), u.hue);
  let text_col = hue_shift(vec3<f32>(1.00, 0.88, 0.68), u.hue);
  let pulse = clamp(u.kick, 0.0, 1.5) * clamp(u.glow, 0.0, 2.0);
  let half = mix(0.8, 1.7, clamp(u.size, 0.0, 1.0));

  // Background: pure black — the cube, smoke and dust carry the frame.
  // (Smoke is the real volumetric sim composited by the VolumeStage.)
  var col = vec3<f32>(0.0);
  if (u.dust > 0.01) {
    col += vec3<f32>(0.55, 0.70, 0.85) * dust_at(ro, rd) * u.dust * (0.16 + 0.22 * u.bass);
  }

  // Trail ghost first (previous orientation), main cube over it.
  let t_ghost = march_box(ro, rd, u.ghost_inv_rot, half);
  if (t_ghost > 0.0 && u.trail > 0.01) {
    let gcol = surface_colour(ro, rd, u.ghost_inv_rot, t_ghost, half, glow_col, text_col, pulse * 0.4, false);
    col += gcol * u.trail * 0.38;
  }

  let t_hit = march_box(ro, rd, u.inv_rot, half);
  if (t_hit > 0.0) {
    var scol = surface_colour(ro, rd, u.inv_rot, t_hit, half, glow_col, text_col, pulse, true);
    // The ghost must not shine through the cube body.
    if (t_ghost > 0.0 && t_ghost < t_hit) {
      let gcol = surface_colour(ro, rd, u.ghost_inv_rot, t_ghost, half, glow_col, text_col, pulse * 0.4, false);
      scol += gcol * u.trail * 0.30;
    }
    col = scol;
  }

  let finite = (col.x == col.x) && (col.y == col.y) && (col.z == col.z);
  let bounded = max(abs(col.x), max(abs(col.y), abs(col.z))) < 64.0;
  if (!finite || !bounded) {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
  }
  return vec4<f32>(col, 1.0);
}
