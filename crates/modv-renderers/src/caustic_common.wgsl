// ---------------------------------------------------------------------------
// scene constants (metres; the upstream room is built in the same scale)
// ---------------------------------------------------------------------------
const PI: f32 = 3.14159265358979;
const WATER_Y: f32 = 5.2;
// `motion.js`: the orb floats on a 20 s cycle between 8 cm above the plinth
// (REST_HEIGHT 2.48) and the surface-contact peak (REST_HEIGHT + FLOAT_RANGE).
const BOWL_REST_Y: f32 = 2.48;
const BOWL_FLOAT_RANGE: f32 = 1.07;
const BOWL_PERIOD: f32 = 20.0;
const BOWL_R: f32 = 1.80;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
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

// Smooth value noise: the stone mottling must not read as hash cells.
fn noise21(p: vec2<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  let a = hash21(i);
  let b = hash21(i + vec2<f32>(1.0, 0.0));
  let c = hash21(i + vec2<f32>(0.0, 1.0));
  let d = hash21(i + vec2<f32>(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm21(p: vec2<f32>) -> f32 {
  var v = 0.0;
  var q = p;
  var amp = 0.5;
  for (var i: i32 = 0; i < 3; i = i + 1) {
    v = v + noise21(q) * amp;
    q = q * 2.03 + vec2<f32>(7.3, 3.1);
    amp = amp * 0.5;
  }
  return v;
}

// ---------------------------------------------------------------------------
// `stone-texture.js`: the packed concrete map. The upstream bakes a 2048^2
// DataTexture (mottling in R, wear in G, aggregate height in B, six-octave
// fractal wear in A); here the same hashes, octaves and seeds are evaluated
// procedurally at the sample point. The integer hash is the upstream one.
// ---------------------------------------------------------------------------
fn stoneHash(x: i32, y: i32, seed: i32) -> f32 {
  var n: u32 = (bitcast<u32>(x + seed * 17) * 374761393u)
    ^ (bitcast<u32>(y + seed * 31) * 668265263u);
  n = (n ^ (n >> 13u)) * 1274126177u;
  return f32(n ^ (n >> 16u)) / 4294967296.0;
}

fn stoneSmooth(x: f32) -> f32 {
  return x * x * (3.0 - 2.0 * x);
}

fn stoneNoise(u: f32, v: f32, cells: i32, seed: i32) -> f32 {
  let x = u * f32(cells);
  let y = v * f32(cells);
  let ix = i32(floor(x));
  let iy = i32(floor(y));
  let fx = stoneSmooth(x - f32(ix));
  let fy = stoneSmooth(y - f32(iy));
  let a = stoneHash(ix % cells, iy % cells, seed);
  let b = stoneHash((ix + 1) % cells, iy % cells, seed);
  let c = stoneHash(ix % cells, (iy + 1) % cells, seed);
  let d = stoneHash((ix + 1) % cells, (iy + 1) % cells, seed);
  return (a + (b - a) * fx) * (1.0 - fy) + (c + (d - c) * fx) * fy;
}

// The texture is mipped upstream; fading each octave once its cell size drops
// below the pixel footprint reproduces that filtering without a texture.
fn stoneOctave(value: f32, cells: i32, lod: f32) -> f32 {
  return mix(0.5, value, 1.0 - smoothstep(0.35, 0.75, f32(cells) * lod));
}

fn fractalWear(u: f32, v: f32, lod: f32) -> f32 {
  var value = 0.0;
  var weight = 0.0;
  var amplitude = 1.0;
  var cells = 6;
  for (var octave: i32 = 0; octave < 6; octave = octave + 1) {
    value = value
      + stoneOctave(stoneNoise(u, v, cells, 53 + octave * 19), cells, lod)
        * amplitude;
    weight = weight + amplitude;
    amplitude = amplitude * 0.6;
    cells = cells * 2;
  }
  return value / weight;
}

fn stonePacked(uv: vec2<f32>, lod: f32) -> vec4<f32> {
  // RepeatWrapping, as the upstream texture.
  let u = fract(uv.x);
  let v = fract(uv.y);
  let cloud = stoneOctave(stoneNoise(u, v, 4, 11), 4, lod) * 0.55
    + stoneOctave(stoneNoise(u, v, 9, 13), 9, lod) * 0.3
    + stoneOctave(stoneNoise(u, v, 21, 17), 21, lod) * 0.15;
  let wear = stoneOctave(stoneNoise(u, v, 6, 23), 6, lod) * 0.65
    + stoneOctave(stoneNoise(u, v, 17, 29), 17, lod) * 0.35;
  let aggregate = stoneOctave(stoneNoise(u, v, 55, 31), 55, lod);
  let fine = stoneOctave(stoneNoise(u, v, 143, 37), 143, lod);
  let pores = stoneSmooth(clamp(
    (stoneOctave(stoneNoise(u, v, 353, 41), 353, lod) - 0.58) / 0.3,
    0.0,
    1.0,
  ));
  return vec4<f32>(
    clamp(0.56 + (cloud - 0.5) * 0.7 + (aggregate - 0.5) * 0.22 - pores * 0.3, 0.0, 1.0),
    clamp(0.5 + (wear - 0.5) * 2.0, 0.0, 1.0),
    clamp(0.5 + (aggregate - 0.5) * 0.42 + (fine - 0.5) * 0.2 - pores * 0.22, 0.0, 1.0),
    fractalWear(u, v, lod),
  );
}

// `room.js`: the map is sampled triplanar at world * 0.85, weighted by the
// absolute normal on each axis.
fn stoneField(p: vec3<f32>, n: vec3<f32>, lod: f32) -> vec4<f32> {
  let q = p * 0.85;
  let w = abs(n);
  let sum = max(w.x + w.y + w.z, 0.0001);
  return (stonePacked(q.xz, lod) * w.y
    + stonePacked(q.xy, lod) * w.z
    + stonePacked(q.zy, lod) * w.x) / sum;
}

// The material's bumpMap(field.b, 0.016..0.024). Sampling the two offsets in
// the dominant projection keeps the relief without a second full triplanar
// evaluation.
fn stoneBumpGradient(p: vec3<f32>, n: vec3<f32>, lod: f32) -> vec2<f32> {
  let q = p * 0.85;
  var uv = q.xz;
  if (abs(n.x) > abs(n.y) && abs(n.x) > abs(n.z)) {
    uv = q.zy;
  } else if (abs(n.z) > abs(n.y)) {
    uv = q.xy;
  }
  let e = 0.008;
  let h0 = stonePacked(uv, lod).b;
  let hx = stonePacked(uv + vec2<f32>(e, 0.0), lod).b;
  let hy = stonePacked(uv + vec2<f32>(0.0, e), lod).b;
  return vec2<f32>(hx - h0, hy - h0) / e;
}

// ---------------------------------------------------------------------------
// `mx_noise_float` from three's MaterialX node library (Perlin noise with the
// Bob Jenkins integer hash and quintic fade), ported to WGSL. The stone uses it
// for the broad mottling and for the moss patch field.
// ---------------------------------------------------------------------------
fn mxRotl32(x: u32, k: u32) -> u32 {
  return (x << k) | (x >> (32u - k));
}

fn mxBjmix(aIn: u32, bIn: u32, cIn: u32) -> vec3<u32> {
  var a = aIn;
  var b = bIn;
  var c = cIn;
  a = a - c;
  a = a ^ mxRotl32(c, 4u);
  c = c + b;
  b = b - a;
  b = b ^ mxRotl32(a, 6u);
  a = a + c;
  c = c - b;
  c = c ^ mxRotl32(b, 8u);
  b = b + a;
  a = a - c;
  a = a ^ mxRotl32(c, 16u);
  c = c + b;
  b = b - a;
  b = b ^ mxRotl32(a, 19u);
  a = a + c;
  c = c - b;
  c = c ^ mxRotl32(b, 4u);
  b = b + a;
  return vec3<u32>(a, b, c);
}

fn mxBjfinal(aIn: u32, bIn: u32, cIn: u32) -> u32 {
  var a = aIn;
  var b = bIn;
  var c = cIn;
  c = c ^ b;
  c = c - mxRotl32(b, 14u);
  a = a ^ c;
  a = a - mxRotl32(c, 11u);
  b = b ^ a;
  b = b - mxRotl32(a, 25u);
  c = c ^ b;
  c = c - mxRotl32(b, 16u);
  a = a ^ c;
  a = a - mxRotl32(c, 4u);
  b = b ^ a;
  b = b - mxRotl32(a, 14u);
  c = c ^ b;
  c = c - mxRotl32(b, 24u);
  return c;
}

fn mxHashInt3(x: i32, y: i32, z: i32) -> u32 {
  let seed = 0xdeadbeefu + (3u << 2u) + 13u;
  return mxBjfinal(seed + bitcast<u32>(x), seed + bitcast<u32>(y), seed + bitcast<u32>(z));
}

fn mxFade(t: f32) -> f32 {
  return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn mxGradient3(hash: u32, x: f32, y: f32, z: f32) -> f32 {
  let h = hash & 15u;
  let u = select(y, x, h < 8u);
  let inner = select(z, x, h == 12u || h == 14u);
  let v = select(inner, y, h < 4u);
  let negU = select(u, -u, (h & 1u) != 0u);
  let negV = select(v, -v, (h & 2u) != 0u);
  return negU + negV;
}

fn mxTrilerp(
  v0: f32, v1: f32, v2: f32, v3: f32,
  v4: f32, v5: f32, v6: f32, v7: f32,
  s: f32, t: f32, r: f32,
) -> f32 {
  let s1 = 1.0 - s;
  let t1 = 1.0 - t;
  let r1 = 1.0 - r;
  return r1 * (t1 * (v0 * s1 + v1 * s) + t * (v2 * s1 + v3 * s))
    + r * (t1 * (v4 * s1 + v5 * s) + t * (v6 * s1 + v7 * s));
}

fn mxPerlin3(p: vec3<f32>) -> f32 {
  let X = i32(floor(p.x));
  let Y = i32(floor(p.y));
  let Z = i32(floor(p.z));
  let fx = p.x - f32(X);
  let fy = p.y - f32(Y);
  let fz = p.z - f32(Z);
  let u = mxFade(fx);
  let v = mxFade(fy);
  let w = mxFade(fz);
  let n = mxTrilerp(
    mxGradient3(mxHashInt3(X, Y, Z), fx, fy, fz),
    mxGradient3(mxHashInt3(X + 1, Y, Z), fx - 1.0, fy, fz),
    mxGradient3(mxHashInt3(X, Y + 1, Z), fx, fy - 1.0, fz),
    mxGradient3(mxHashInt3(X + 1, Y + 1, Z), fx - 1.0, fy - 1.0, fz),
    mxGradient3(mxHashInt3(X, Y, Z + 1), fx, fy, fz - 1.0),
    mxGradient3(mxHashInt3(X + 1, Y, Z + 1), fx - 1.0, fy, fz - 1.0),
    mxGradient3(mxHashInt3(X, Y + 1, Z + 1), fx, fy - 1.0, fz - 1.0),
    mxGradient3(mxHashInt3(X + 1, Y + 1, Z + 1), fx - 1.0, fy - 1.0, fz - 1.0),
    u, v, w,
  );
  return n * 0.9820;
}

fn mxNoiseFloat(p: vec3<f32>, amplitude: f32, pivot: f32) -> f32 {
  return mxPerlin3(p) * amplitude + pivot;
}

// `architecture.js: floorHeight`, the exact upstream terrace heights (the
// moss mask measures feet and seams against them).
fn terraceFloorHeight(radius: f32) -> f32 {
  if (radius >= TER_START) {
    return min(floor((radius - TER_START) / TER_STEP) + 1.0, 16.0) * TER_RISE;
  }
  if (radius < 3.55) {
    return 0.2;
  }
  if (radius < 3.8) {
    return 0.12;
  }
  if (radius < 4.05) {
    return 0.06;
  }
  return 0.0;
}

// `moss.js: createRootCover`, grown from the algae sites. The upstream map is
// built from randomised instance positions; this uses the deterministic site
// layout the algae field plants at.
fn mossRoots(xz: vec2<f32>) -> f32 {
  var cover = 0.0;
  for (var i: i32 = 0; i < 12; i = i + 1) {
    let angle = PI * 0.25 + f32(i % 4) * PI * 0.5;
    let d = length(xz - vec2<f32>(sin(angle), cos(angle)) * RING_R) / 0.28;
    cover = max(cover, pow(max(0.0, 1.0 - d * d), 2.0));
  }
  for (var i: i32 = 0; i < 16; i = i + 1) {
    var angle = f32(i) * 2.399963;
    let radius = 6.25 + f32(i % 4) * 1.3;
    if (cos(angle) > 0.65) {
      angle = angle + PI * 0.5;
    }
    let d = length(xz - vec2<f32>(sin(angle), cos(angle)) * radius) / 0.20;
    cover = max(cover, pow(max(0.0, 1.0 - d * d), 2.0));
  }
  return cover;
}

struct Moss {
  mask: f32,
  grain: f32,
  patchAmt: f32,
}

// `moss.js: createMoss`: seams between treads, feet at the base of uprights,
// roots around the plants, all modulated by the packed wear fields.
fn stoneMoss(p: vec3<f32>, n: vec3<f32>, field: vec4<f32>) -> Moss {
  let radius = length(p.xz);
  let terrace = (radius - TER_START) / TER_STEP;
  let fraction = fract(terrace);
  let stairEdge = max(min(fraction, 1.0 - fraction), max(terrace - 15.0, 0.0))
    * TER_STEP;
  let platformEdge = min(
    min(abs(radius - 3.55), abs(radius - 3.8)),
    min(abs(radius - 4.05), abs(radius - PLINTH_R)),
  );
  let edge = select(platformEdge, stairEdge, radius > TER_START);
  let patchAmt = mxNoiseFloat(p * 0.9, 0.5, 0.5) * 0.65 + field.a * 0.35;
  let grain = field.b * 0.65 + field.g * 0.35;
  let width = patchAmt * 0.14 + 0.015;
  let seam = 1.0 - smoothstep(0.004, width, edge);
  let floorY = terraceFloorHeight(radius);
  let upright = 1.0 - smoothstep(0.35, 0.8, abs(n.y));
  let foot = (1.0 - smoothstep(0.015, 0.34, max(p.y - floorY, 0.0))) * upright;
  let rooted = mossRoots(p.xz)
    * (1.0 - smoothstep(0.06, 0.32, abs(p.y - floorY)));
  let mask = clamp(
    max(
      max(seam * (1.0 - upright), foot) * smoothstep(0.43, 0.61, patchAmt),
      rooted * smoothstep(0.25, 0.6, patchAmt),
    ) * smoothstep(0.2, 0.63, grain),
    0.0,
    1.0,
  );
  return Moss(mask, grain, patchAmt);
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
  // Raw seconds since start; the camera, algae and the float cycle read
  // this clock directly.
  clock: f32,
  // Animation clock for the water/caustics (`Speed` and the mid band scale it).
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
  // Camera view index (0 Observatory, 1-4 the schools, 5-7 the room views).
  view: i32,
  // Focal zoom about the view's focus (look) point: 1.0 is the upstream
  // framing, 2.0 doubles the subject size, 0.5 halves it.
  lens: f32,
  orbitSpeed: f32,
  // Beat sync (0/1): when set, the observatory orbit ignores `orbitSpeed` and
  // turns half a column per beat from `beatPhase` (12 columns → 24 beats).
  syncBpm: f32,
  beatPhase: f32,
  // Effect amounts (0..1): the upstream `algae` and `particles` settings.
  algae: f32,
  particles: f32,
  // Display grading (`color-grading.js` defaults).
  exposure: f32,
  temperature: f32,
  tint: f32,
  saturation: f32,
  contrast: f32,
  vignette: f32,
  // Height of the floating orb's centre, from the 20 s float cycle.
  orbY: f32,
}

// `motion.js: orbHeight` - the sphere rises into the water surface and settles
// back to 8 cm above the plinth, once every 20 s.
fn orbHeight(clock: f32) -> f32 {
  return BOWL_REST_Y + BOWL_FLOAT_RANGE
    * (0.5 - 0.5 * cos(clock * 6.2831853 / BOWL_PERIOD));
}

// First upward surface contact of the float cycle, in seconds.
fn firstSurfaceContact() -> f32 {
  let phase = acos(
    1.0 - 2.0 * (WATER_Y - BOWL_R - BOWL_REST_Y) / BOWL_FLOAT_RANGE
  );
  return phase / 6.2831853 * BOWL_PERIOD;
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

fn sceneMap(p: vec3<f32>, orbY: f32) -> vec2<f32> {
  var res = stoneMap(p);
  let bowl = length(p - vec3<f32>(0.0, orbY, 0.0)) - (BOWL_R + 0.012);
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
// The upstream `baseWaves` + `rippleSample` (`optics.js`): ten waves on a
// periodic grid whose directions and frequencies tile a 3 m water patch, plus
// the orb's radial ripple packets. The gradient is what the surface normal and
// the caustics read.
// ---------------------------------------------------------------------------
fn baseWaveField(p: vec2<f32>, sp: SceneParams) -> vec3<f32> {
  // xy is the slope, z the surface height above still water.
  var field = vec3<f32>(0.0);
  let waterExtent = 3.0;
  let tau = 6.2831853;
  for (var i: i32 = 0; i < 10; i = i + 1) {
    let fi = f32(i);
    let angle = fi * 2.399963 + 0.3;
    let frequency = 4.3 * pow(1.22, fi) * waterExtent / tau;
    let a = 0.01 * pow(0.79, fi);
    let x = round(cos(angle) * frequency) * tau / waterExtent;
    let z = round(sin(angle) * frequency) * tau / waterExtent;
    let k = sqrt(x * x + z * z);
    let dir = vec2<f32>(x / k, z / k);
    let phase = dot(p, dir) * k + sp.time * sqrt(9.8 * k) * 0.32 + fi * 7.13;
    field = field + vec3<f32>(dir * (cos(phase) * a * k), sin(phase) * a) * sp.waves;
  }
  return field;
}

fn rippleSample(p: vec2<f32>, sp: SceneParams) -> vec4<f32> {
  // xy slope, z height, w radial curvature. The orb's surface-contact
  // packets are spawned once per float cycle; three overlap at a time.
  var field = vec4<f32>(0.0);
  let contact = firstSurfaceContact();
  let cycles = floor((sp.clock - contact) / BOWL_PERIOD);
  let distance = sqrt(dot(p, p) + 0.01);
  for (var n: i32 = 0; n < 3; n = n + 1) {
    let age = sp.clock - (contact + (cycles - f32(n)) * BOWL_PERIOD);
    if (age >= 0.0 && age < 14.0) {
      let front = distance - age * 0.85;
      let widthSquared = pow(age * 0.1 + 0.48, 2.0);
      let envelope = exp(-front * front / widthSquared - age * 0.17)
        * (0.20 + 0.20 * sp.kick) * 0.45 / sqrt(distance * 0.35 + 1.0);
      let phase = (distance - age * 1.1) * 16.0;
      let decay = -2.0 * front / widthSquared - 0.175 / (distance * 0.35 + 1.0);
      let derivative = (cos(phase) * 16.0 + decay * sin(phase)) * envelope;
      let decayDerivative = -2.0 / widthSquared
        + 0.06125 / pow(distance * 0.35 + 1.0, 2.0);
      let secondDerivative = ((decay * decay + decayDerivative - 256.0)
        * sin(phase) + decay * 32.0 * cos(phase)) * envelope;
      let radial = dot(p, p) / (distance * distance);
      field = field + vec4<f32>(
        p / distance * derivative,
        sin(phase) * envelope,
        secondDerivative * radial + derivative * (2.0 - radial) / distance,
      );
    }
  }
  return field;
}

// `optics.js: render` - bound the inverse-lookup warp by the strongest
// curvature of the active ripple packets.
fn rippleProjection(sp: SceneParams) -> f32 {
  var curvature = 0.0;
  let contact = firstSurfaceContact();
  let cycles = floor((sp.clock - contact) / BOWL_PERIOD);
  for (var n: i32 = 0; n < 3; n = n + 1) {
    let age = sp.clock - (contact + (cycles - f32(n)) * BOWL_PERIOD);
    if (age < 0.0 || age >= 14.0) {
      continue;
    }
    let width = 0.48 + age * 0.1;
    let height = abs(0.20 + 0.20 * sp.kick) * 0.45 * exp(-age * 0.17);
    curvature = curvature + height * (256.0
      + 32.0 * (1.41421356 / width + 0.175)
      + 2.0 / (width * width) + 0.5 / width + 0.1);
  }
  return 1.25 / (1.0 + curvature * 1.25 / 0.45);
}

fn waveGrad(p: vec2<f32>, sp: SceneParams) -> vec2<f32> {
  return baseWaveField(p, sp).xy + rippleSample(p, sp).xy;
}

// `optics.js` SPECTRUM: seven quadrature samples from red to violet. Each
// channel's weights sum to one, so white light keeps its energy.
fn spectrumColor(band: i32) -> vec3<f32> {
  switch (band) {
    case 0: { return vec3<f32>(0.40, 0.00, 0.00); }
    case 1: { return vec3<f32>(0.32, 0.09, 0.00); }
    case 2: { return vec3<f32>(0.20, 0.36, 0.00); }
    case 3: { return vec3<f32>(0.00, 0.40, 0.03); }
    case 4: { return vec3<f32>(0.00, 0.15, 0.32); }
    case 5: { return vec3<f32>(0.00, 0.00, 0.40); }
    default: { return vec3<f32>(0.08, 0.00, 0.25); }
  }
}

// Where a photon leaving `source` on the water surface lands on the floor.
fn causticTarget(wave: vec3<f32>, source: vec2<f32>, eta: f32) -> vec3<f32> {
  let normal = normalize(vec3<f32>(-wave.x, 1.0, -wave.y));
  let origin = vec3<f32>(source.x, WATER_Y + wave.z, source.y);
  let ray = refract(vec3<f32>(0.0, -1.0, 0.0), normal, 1.0 / eta);
  // The photon sheet projects onto the floor plane y = 0.
  return origin + ray * ((0.0 - origin.y) / min(ray.y, -0.01));
}

// The full water surface the visible caustics read: the base waves plus the
// orb's ripple packets, so a contact ring refracts onto the floor as it passes.
fn causticWaveField(p: vec2<f32>, sp: SceneParams) -> vec3<f32> {
  return baseWaveField(p, sp) + rippleSample(p, sp).xyz;
}

// The caustic irradiance the upstream photon map stores: the ratio between the
// source patch area and the refracted target area (its Jacobian determinant),
// accumulated over the seven spectral bands. Flat water gives the unit
// irradiance because every band's weights sum to one.
fn causticIrradiance(p: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  let toLight = normalize(p - vec3<f32>(0.0, 8.5, 0.0));
  let meanRay = refract(toLight, vec3<f32>(0.0, 1.0, 0.0), 1.0 / 1.333);
  let ripple = rippleSample(p.xz, sp);
  // Inverse lookup into the target-space map, including the ripple warp.
  let q = p.xz - meanRay.xz / meanRay.y * p.y
    - ripple.xy * rippleProjection(sp);

  // Wave height and slope are shared by every spectral ray.
  let eps = 0.02;
  let w0 = causticWaveField(q, sp);
  let wx = causticWaveField(q + vec2<f32>(eps, 0.0), sp);
  let wz = causticWaveField(q + vec2<f32>(0.0, eps), sp);

  var irradiance = vec3<f32>(0.0);
  for (var band: i32 = 0; band < 7; band = band + 1) {
    let spectralOffset = (f32(band) - 3.0) / 3.0;
    // Exaggerated spectral spread survives the reconstruction footprint and
    // leaves coloured fringes around otherwise white caustic cores.
    let waterIOR = 1.333 + sp.dispersion * spectralOffset * 0.055;
    let t0 = causticTarget(w0, q, waterIOR);
    let tx = causticTarget(wx, q + vec2<f32>(eps, 0.0), waterIOR);
    let tz = causticTarget(wz, q + vec2<f32>(0.0, eps), waterIOR);
    let jx = (tx - t0).xz / eps;
    let jz = (tz - t0).xz / eps;
    let area = abs(jx.x * jz.y - jx.y * jz.x);
    // `energy = before / after` clamped to 28, the upstream reconstruction.
    let energy = min(1.0 / max(area, 1e-4), 28.0);
    irradiance = irradiance + spectrumColor(band) * energy;
  }
  // Curvature focuses or spreads the light as the ripple passes.
  let convergence = ripple.w * max(WATER_Y - p.y, 0.0) * -0.12;
  let focusing = convergence / (abs(convergence) + 1.0) * 0.85 + 1.0;
  return max(irradiance * focusing, vec3<f32>(0.0));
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

fn traceScene(ro: vec3<f32>, rd: vec3<f32>, tMax: f32, quality: f32, withBowl: bool, orbY: f32) -> March {
  var t = 0.02;
  var mat = 0.0;
  var hit = false;
  let steps = i32(clamp(44.0 + 48.0 * quality, 26.0, 140.0));
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let p = ro + rd * t;
    var s: vec2<f32>;
    if (withBowl) {
      s = sceneMap(p, orbY);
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
fn sphereShadow(p: vec3<f32>, L: vec3<f32>, orbY: f32) -> f32 {
  let oc = vec3<f32>(0.0, orbY, 0.0) - p;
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
// `environment.js`: the baked PMREM radiance of the underwater room - broad
// canopy light above, limestone bounce below and the bright opening lobe.
fn envRadiance(d: vec3<f32>) -> vec3<f32> {
  let above = max(d.y, 0.0);
  let below = max(-d.y, 0.0);
  return vec3<f32>(0.025, 0.05, 0.06)
    + vec3<f32>(0.34, 0.46, 0.48) * pow(above, 1.6)
    + vec3<f32>(0.24, 0.20, 0.14) * pow(below, 0.7)
    + vec3<f32>(1.8, 1.75, 1.5) * exp((d.y - 1.0) * 18.0);
}

// Cosine-weighted diffuse irradiance of the same environment for a surface
// normal. The narrow opening lobe is averaged down instead of taken at peak.
fn envDiffuse(n: vec3<f32>) -> vec3<f32> {
  let above = max(n.y, 0.0);
  let below = max(-n.y, 0.0);
  return vec3<f32>(0.025, 0.05, 0.06)
    + vec3<f32>(0.34, 0.46, 0.48) * pow(above, 1.6)
    + vec3<f32>(0.24, 0.20, 0.14) * pow(below, 0.7)
    + vec3<f32>(1.8, 1.75, 1.5) * exp((n.y - 1.0) * 18.0) * 0.35;
}

fn skyAbove(d: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  // Audio lifts the opening lobe; the geometry of the light stays upstream.
  return envRadiance(d)
    + vec3<f32>(0.16, 0.52, 0.60) * exp((d.y - 1.0) * 18.0)
      * (0.15 * sp.mid + 0.15 * sp.kick);
}

fn applyFog(col: vec3<f32>, dist: f32) -> vec3<f32> {
  // `post-processing.js`: water absorption along the sightline, then an
  // exponential-squared blend to the fog colour (haze 1.5, start 4.5).
  let haze = 1.5;
  let fogColor = vec3<f32>(0.161, 0.337, 0.380); // #295661
  let absorb = exp(-vec3<f32>(0.018, 0.008, 0.004) * dist * haze);
  let transmission = exp(-pow(max(dist - 4.5, 0.0) * haze * 0.06, 2.0));
  return mix(fogColor, col * absorb, transmission);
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
  // `room.js`: the triplanar packed concrete field plus the MaterialX
  // mottling, over the upstream warm stone colour.
  let lod = max(dist, 0.0) * 0.0012;
  let field = stoneField(p, n, lod);
  let mottling = mxNoiseFloat(p * 0.55, 0.12, 0.54);
  var alb = vec3<f32>(0.941, 0.875, 0.773) * (field.r * 0.4 + mottling);

  // The polished floor material covers the horizontal caps only; risers and
  // columns keep the diffuse limestone. It lays 1.5 m tiles with a thin seam.
  let polished = abs(n.y) > 0.7 && (mat < 0.5 || mat > 2.5);
  if (polished) {
    let tiles = p.xz / 1.5;
    let parity = floor(tiles.y) - 2.0 * floor(floor(tiles.y) * 0.5);
    let edge = abs(vec2<f32>(fract(tiles.x + parity * 0.5), fract(tiles.y))
      - vec2<f32>(0.5));
    alb = alb * (1.0 - smoothstep(0.493, 0.499, max(edge.x, edge.y)) * 0.2);
  }

  // `moss.js`: seams, feet and roots, mixed over the stone by the moss mask.
  let moss = stoneMoss(p, n, field);
  let mossColor = mix(
    vec3<f32>(0.137, 0.278, 0.102),
    vec3<f32>(0.482, 0.529, 0.231),
    moss.grain * 0.7 + moss.patchAmt * 0.3,
  );
  alb = mix(alb, mossColor, moss.mask);

  // Roughness only drives the specular lobe here: polished caps are wetter,
  // moss is matte, the limestone in between follows the packed wear.
  var roughness = 0.6 + field.g * 0.16;
  if (polished) {
    roughness = clamp(
      mxNoiseFloat(p * 0.7, 0.08, 0.34)
        + mxNoiseFloat(p * 3.1, 0.025, 0.0),
      0.22,
      0.46,
    );
  }
  roughness = mix(roughness, 0.94, moss.mask);

  // The packed aggregate height as the material's bump map. It only bends the
  // shading normal; the moss mask and the geometry keep the true normal.
  let bump = stoneBumpGradient(p, n, lod);
  var shadingNormal = n;
  if (abs(n.y) >= abs(n.x) && abs(n.y) >= abs(n.z)) {
    shadingNormal = normalize(n - vec3<f32>(bump.x, 0.0, bump.y) * 0.024);
  } else if (abs(n.x) > abs(n.z)) {
    shadingNormal = normalize(n - vec3<f32>(0.0, bump.y, bump.x) * 0.024);
  } else {
    shadingNormal = normalize(n - vec3<f32>(bump.x, bump.y, 0.0) * 0.024);
  }

  let toLight = vec3<f32>(0.0, 8.5, 0.0) - p;
  let d2 = dot(toLight, toLight);
  let L = toLight * inverseSqrt(d2);
  let ndl = max(dot(shadingNormal, L), 0.0);
  let shadow = sphereShadow(p, L, sp.orbY);
  // The upstream overhead point light: #fff0db at intensity 260, decay 2.
  let sun = vec3<f32>(1.0, 0.941, 0.859) * (260.0 / max(d2, 1.0)) * ndl * shadow;

  // PMREM environment (`environment.js`) instead of a hand-tuned ambient.
  let ambient = envDiffuse(n);

  // `caustic-lighting.js`: the photon-map irradiance modulates the direct
  // sunlight (`mix(vec3(1), irradiance, strength)`), it is not added on top.
  let irradiance = causticIrradiance(p, sp);
  let direct = sun
    * max(mix(vec3<f32>(1.0), irradiance, sp.caustics), vec3<f32>(0.0));
  var col = alb * (ambient + direct);

  // The orb redirects the light entering it into its own receiver map; its
  // focused ring still lifts the plinth under the sphere.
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
  let shininess = mix(140.0, 10.0, roughness);
  let spec = pow(max(dot(shadingNormal, H), 0.0), shininess) * (0.4 + 0.6 * sp.mid) * shadow;
  col = col + vec3<f32>(1.0, 0.9, 0.75) * spec * mix(0.7, 0.2, roughness);

  let sheen = smoothstep(4.4, 5.2, p.y) * pow(1.0 - clamp(dot(n, V), 0.0, 1.0), 3.0);
  col = col + vec3<f32>(0.25, 0.55, 0.60) * sheen * 0.35;
  // Polished-stone sheen. A cheap Fresnel environment reflection (no second
  // trace, so it cannot recurse) gives the treads the wet, mirror-like finish.
  let fresStone = 0.04 + 0.96 * pow(1.0 - clamp(dot(shadingNormal, V), 0.0, 1.0), 5.0);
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
  let m = traceScene(p + rd * 0.03, rd, 30.0, clamp(sp.quality * 0.55, 0.4, 2.0), false, sp.orbY);
  if (m.hit) {
    let hp = p + rd * m.t;
    let c = shadeStone(hp, calcStoneNormal(hp), rd, m.t, m.mat, sp);
    // `water.js` WATER_ABSORPTION: red is absorbed fastest, so the mirrored
    // room turns saturated teal with distance, and the scatter fills the rest.
    let extinction = exp(-m.t * vec3<f32>(0.30, 0.08, 0.05));
    return c * extinction
      + vec3<f32>(0.005, 0.105, 0.170) * (vec3<f32>(1.0) - extinction);
  }
  return vec3<f32>(0.005, 0.105, 0.170);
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
  // The mirror shows the lit room: the underside of the rippling surface is
  // mostly the room reflected back, with a teal bias of its own.
  let reflected = mix(vec3<f32>(0.030, 0.16, 0.19), reflectedUnder(p, refl, sp), 0.50);
  var outDir = refl;
  if (!tir) {
    let refr = refract(rd, -nUp, eta);
    if (dot(refr, refr) > 0.000001) {
      outDir = normalize(refr);
    }
  }
  var sky = skyAbove(outDir, sp);
  // `optics.js`: the water IOR is dispersed across the spectral bands
  // (1.333 +/- 0.055 * dispersion); the RGB quadrature keeps the fringe.
  let etaR = 1.333 - 0.055 * sp.dispersion;
  let etaB = 1.333 + 0.055 * sp.dispersion;
  let refrR = refract(rd, -nUp, etaR);
  let refrB = refract(rd, -nUp, etaB);
  if (dot(refrR, refrR) > 0.000001 && dot(refrB, refrB) > 0.000001) {
    sky = vec3<f32>(skyAbove(normalize(refrR), sp).r, sky.g, skyAbove(normalize(refrB), sp).b);
  }
  var col = mix(sky, reflected, fres);

  // The canopy opening (`water.js`): exp(-1.6 r²) over a 3.6 m square, a cyan
  // shoulder with a narrow white core (the upstream aperture to the eighth).
  let aperture = p.xz / 3.6;
  let ap = exp(-dot(aperture, aperture) * 1.6);
  let core = pow(ap, 8.0);
  let glow = (0.90 + 0.40 * sp.mid + 0.45 * sp.kick) * sp.glow;
  col = col + vec3<f32>(0.15, 0.81, 0.93) * ap * glow;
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

fn glassExit(entry: vec3<f32>, incident: vec3<f32>, ior: f32, thickness: f32, center: vec3<f32>) -> GlassRay {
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
  let g = glassExit(entry, incident, ior, sp.thickness, vec3<f32>(0.0, sp.orbY, 0.0));
  let m = traceScene(
    g.origin + g.dir * 0.04,
    g.dir,
    28.0,
    clamp(sp.quality * 0.55, 0.4, 1.5),
    false,
    sp.orbY,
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
fn shadeBowl(p: vec3<f32>, n: vec3<f32>, rd: vec3<f32>, dist: f32, sp: SceneParams, image: vec4<f32>) -> vec3<f32> {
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
    let spread = 0.006 * sp.dispersion;
    let red = glassTransmission(p, rd, ior - spread, sp);
    let green = glassTransmission(p, rd, ior, sp);
    let blue = glassTransmission(p, rd, ior + spread, sp);
    inner = vec3<f32>(red.r, green.g, blue.b);
  } else {
    inner = glassTransmission(p, rd, ior, sp);
  }

  // The selected sample (the Group canvas by default) is seen through the
  // bowl, in front of the room traced behind the glass. The sample carries
  // premultiplied alpha, so this is a source-over: a transparent inherited
  // canvas leaves the room untouched.
  inner = image.rgb + inner * (1.0 - image.a);

  // A water-filled glass globe is a lens: light crossing it is never a flat
  // dark void. Fold a slow, local caustic into the transmitted image so the
  // bowl carries the same light language as the room.
  let local = (p - vec3<f32>(0.0, sp.orbY, 0.0)) / BOWL_R;
  let swirl = sin(local.y * 4.0 + sp.time * 0.62) * 1.6;
  let lens = 0.5 + 0.5 * sin(local.x * 5.2 + swirl + sp.time * 0.45)
    * sin(local.z * 4.8 + sin(local.x * 3.4 - sp.time * 0.37) * 1.5 - sp.time * 0.30);
  inner = inner + mix(vec3<f32>(0.30, 0.72, 0.82), vec3<f32>(1.0, 0.80, 0.50), 0.30)
    * pow(lens, 1.8) * (0.30 + 0.75 * sp.bass + 0.45 * sp.kick) * sp.glow * 0.95;
  let fill = exp(-pow(length(p - vec3<f32>(0.0, sp.orbY + 0.15, 0.0)) * 0.95, 2.0));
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
  let crown = exp(-pow(length(p - vec3<f32>(0.0, sp.orbY + 0.55, 0.0)) * 1.45, 2.0));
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
// camera views (`camera-views.js`): the observatory orbit plus the four
// school-following cuts and the three room views. The fov is baked into the
// ray scale (the upstream camera is a perspective camera with a vertical fov).
// ---------------------------------------------------------------------------
struct CameraRay {
  ro: vec3<f32>,
  rd: vec3<f32>,
  fw: vec3<f32>,
  rt: vec3<f32>,
  up: vec3<f32>,
  focal: f32,
}

// ---------------------------------------------------------------------------
// the bowl as a viewer-facing lens for the Sample input
// ---------------------------------------------------------------------------
// The sample is a camera-facing card: its orientation comes from the current
// camera basis, so the image stays upright and readable while the observatory
// orbit turns. The glass sphere's front normal is the lens coordinate; the
// radial magnification compresses the rim, and the dispersion fringe makes the
// image read as being seen through the glass rather than pasted on it.
//
// `uv01` maps a point on the unit lens disc to the sample. `cover` keeps the
// sample's aspect: a wide image fills the disc vertically and crops its long
// axis, exactly what looking through a round lens does.
fn causticLensUv(q: vec2<f32>, aspect: f32) -> vec2<f32> {
  if (aspect >= 1.0) {
    return vec2<f32>(0.5 + q.x / (2.0 * aspect), 0.5 - q.y * 0.5);
  }
  return vec2<f32>(0.5 + q.x * 0.5, 0.5 - q.y * aspect * 0.5);
}

fn causticLensImage(n: vec3<f32>, cam: CameraRay, sp: SceneParams) -> vec4<f32> {
  if (!causticSampleEnabled()) {
    return vec4<f32>(0.0);
  }
  let size = causticSampleSize();
  let aspect = max(size.x, 1.0) / max(size.y, 1.0);
  // The front-hemisphere normal projected on the camera's right/up axes runs
  // over the unit disc and always faces the viewer.
  let q = vec2<f32>(dot(n, cam.rt), dot(n, cam.up));
  let r = min(length(q), 1.0);
  let magnify = 1.0 + 0.28 * r * r;
  let fringe = 0.012 * clamp(sp.dispersion, 0.0, 2.0) * r * r;
  let red = causticSampleImage(causticLensUv(q * (magnify + fringe), aspect));
  let green = causticSampleImage(causticLensUv(q * magnify, aspect));
  let blue = causticSampleImage(causticLensUv(q * (magnify - fringe), aspect));
  return vec4<f32>(red.r, green.g, blue.b, clamp(green.a, 0.0, 1.0));
}

// `fish-schools.js`: each school keeps its own orbit direction, phase and
// diving phase.
fn schoolSpeed(s: i32) -> f32 {
  if (s == 0) { return -0.055; }
  if (s == 1) { return 0.064; }
  if (s == 2) { return -0.073; }
  return 0.082;
}

fn schoolPhase(s: i32) -> f32 {
  if (s == 0) { return 1.05; }
  if (s == 1) { return 2.24; }
  if (s == 2) { return -2.24; }
  return 0.9;
}

fn schoolDepthPhase(s: i32) -> f32 {
  if (s == 0) { return 1.1; }
  if (s == 1) { return 1.7; }
  if (s == 2) { return 4.1; }
  return 5.2;
}

// `fish-simulation.js: fishFloor` - the continuous upper envelope of the
// terraces the underwater life stays above.
fn schoolFloor(x: f32, z: f32) -> f32 {
  let r = length(vec2<f32>(x, z));
  return max(0.2, TER_RISE * (1.0 + (r - TER_START) / TER_STEP));
}

// `fish-simulation.js: guide` without the steering solve: the school's loose
// orbit path. The fish themselves are not rendered; the four school camera
// cuts still follow this path through the room.
fn schoolGuide(s: i32, phase: f32, lane: f32, height: f32, seed: f32, t: f32) -> vec3<f32> {
  let a = t * schoolSpeed(s) + schoolPhase(s) + phase;
  let r = 7.1 + lane + sin(t * 0.23 + seed) * 0.18;
  let x = sin(a) * r;
  let z = cos(a) * r * 0.88;
  let bottom = schoolFloor(x, z) + 0.55;
  let depth = 0.5 + 0.5 * sin(t * 0.11 + schoolDepthPhase(s) + phase * 0.45);
  let y = bottom + (WATER_Y - 0.65 - bottom) * depth + height;
  return vec3<f32>(x, y, z);
}

fn schoolCenter(s: i32, t: f32) -> vec3<f32> {
  return schoolGuide(s, 0.0, 0.0, 0.0, 0.0, t);
}

fn cameraFor(uv: vec2<f32>, sp: SceneParams) -> CameraRay {
  var ro = vec3<f32>(0.0, 3.0, 8.0);
  var look = vec3<f32>(0.0, 3.0, 0.0);
  var fov = 48.0;
  if (sp.view == 0) {
    // The opening orbit: the upstream Observatory cut with the prop-driven
    // auto orbit the controls provide.
    var orbit = sp.clock * sp.orbitSpeed;
    if (sp.syncBpm > 0.5) {
      // Beat sync: half a column per beat, so a column passes the middle on
      // every other beat (odd beats centred, even beats between columns) and
      // one revolution takes 24 beats. At beat 1 the camera sits opposite
      // column 0 (`orbit = PI`).
      orbit = PI - PI / 12.0 + sp.beatPhase * (PI / 12.0);
    }
    ro = vec3<f32>(sin(orbit) * 6.6, 3.15, cos(orbit) * 6.6);
    look = vec3<f32>(0.0, sp.orbY - 0.03, 0.0);
    fov = 48.0;
  } else if (sp.view >= 1 && sp.view <= 4) {
    let s = sp.view - 1;
    let center = schoolCenter(s, sp.clock);
    let ahead = schoolCenter(s, sp.clock + 0.2);
    var heading = vec3<f32>(1.0, 0.0, 0.0);
    if (dot(ahead - center, ahead - center) > 1e-8) {
      heading = normalize(ahead - center);
    }
    let radial = normalize(vec3<f32>(center.x, 0.0, center.z));
    var outward = -2.3;
    var behind = 2.5;
    if (s == 1 || s == 3) {
      outward = -2.5;
      behind = -1.6;
    }
    ro = center + radial * outward - heading * behind + vec3<f32>(0.0, 0.35, 0.0);
    look = center + heading * 0.35;
    fov = 58.0;
  } else if (sp.view == 5) {
    ro = vec3<f32>(4.7, 1.6, 3.3);
    look = vec3<f32>(0.0, 2.0, 0.0);
    fov = 62.0;
  } else if (sp.view == 6) {
    ro = vec3<f32>(-4.2, 1.65, 7.6);
    look = vec3<f32>(0.15, 2.95, 0.0);
    fov = 46.0;
  } else {
    ro = vec3<f32>(-4.8, 3.2, -4.8);
    look = vec3<f32>(0.0, 2.15, 0.0);
    fov = 56.0;
  }
  // `camera-views.js: constrain` keeps the eye above the floor and under the
  // water surface.
  ro.y = clamp(ro.y, floorH(length(ro.xz)) + 0.45, WATER_Y - 0.35);
  let fw = normalize(look - ro);
  let rt = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), fw));
  let up = cross(fw, rt);
  // Lens: scale the focal length about the focus point instead of dollying
  // the eye toward it, so zooming never pushes the camera into the bowl,
  // the columns or out of the room. A missing/non-positive value is identity.
  let lens = select(clamp(sp.lens, 0.25, 4.0), 1.0, !(sp.lens > 0.0));
  let focal = lens / tan(radians(fov) * 0.5);
  let rd = normalize(uv.x * rt + uv.y * up + focal * fw);
  return CameraRay(ro, rd, fw, rt, up, focal);
}

// Screen position (in the ray's uv units) and view depth of a world point.
fn projectPoint(p: vec3<f32>, cam: CameraRay) -> vec3<f32> {
  let d = p - cam.ro;
  let depth = dot(d, cam.fw);
  if (depth < 0.15) {
    return vec3<f32>(0.0, 0.0, -1.0);
  }
  return vec3<f32>(
    dot(d, cam.rt) * cam.focal / depth,
    dot(d, cam.up) * cam.focal / depth,
    depth,
  );
}

// A premultiplied sprite layer composited over the scene.
struct Layer {
  color: vec3<f32>,
  alpha: f32,
}

fn algaeLayer(camUv: vec2<f32>, cam: CameraRay, sceneDist: f32, sp: SceneParams) -> Layer {
  var acc = vec3<f32>(0.0);
  var alpha = 0.0;
  if (sp.algae <= 0.001) {
    return Layer(acc, alpha);
  }
  for (var c: i32 = 0; c < 28; c = c + 1) {
    let fc = f32(c);
    let column = c < 12;
    var angle = fc * 2.399963;
    var radius = 6.25 + f32(c % 4) * 1.3;
    if (column) {
      angle = PI * 0.25 + f32(c % 4) * PI * 0.5;
      radius = 6.15;
    } else if (cos(angle) > 0.65) {
      angle = angle + PI * 0.5;
    }
    let root = vec3<f32>(sin(angle) * radius, floorH(radius) + 0.005, cos(angle) * radius);
    let screen = projectPoint(root, cam);
    if (screen.z < 0.3) {
      continue;
    }
    let rayT = screen.z / max(dot(cam.rd, cam.fw), 0.05);
    if (rayT > sceneDist) {
      continue;
    }
    for (var b: i32 = 0; b < 4; b = b + 1) {
      let fb = f32(b);
      let height = (0.7 + hash11(fc * 3.1 + fb * 7.7) * 1.5) * cam.focal / screen.z;
      let width = 0.034 * cam.focal / screen.z;
      let dx = camUv.x - screen.x;
      let dy = camUv.y - screen.y;
      if (dy < 0.0 || dy > height) {
        continue;
      }
      let t = dy / height;
      let sway = sin(sp.clock * 0.85 + angle * 3.0 + t * 2.8 + fb * 1.7) * 0.32 * t * t * height;
      let bladeWidth = width * (1.0 - t) * (0.7 + 0.3 * sin(t * 9.0 + fb));
      let shape = 1.0 - smoothstep(bladeWidth * 0.2, bladeWidth, abs(dx - sway));
      let tip = (1.0 - smoothstep(0.85, 1.0, t)) * smoothstep(0.0, 0.06, t);
      var col = mix(vec3<f32>(0.09, 0.26, 0.12), vec3<f32>(0.26, 0.56, 0.27), t);
      col = col * (0.55 + 0.65 * clamp(causticField(root.xz + vec2<f32>(dx, dy), sp), 0.0, 1.3));
      let m = shape * tip * sp.algae * 0.85 * (1.0 - alpha);
      acc = acc + applyFog(col, rayT) * m;
      alpha = alpha + m;
    }
  }
  return Layer(acc, alpha);
}

// ---------------------------------------------------------------------------
// suspended particles (`particles.js` + `particle-light-field.js`): a 3D hash
// lattice marched along the view ray, so the grains sit in the water volume
// with real parallax and occlusion. Each sampled cell's grain is splatted by
// its perpendicular distance from the ray and lit by the light field there.
// ---------------------------------------------------------------------------
fn hash31(p: vec3<f32>) -> f32 {
  return fract(sin(dot(p, vec3<f32>(127.1, 311.7, 74.7))) * 43758.5453);
}

fn particleField(ro: vec3<f32>, rd: vec3<f32>, sceneDist: f32, sp: SceneParams) -> vec3<f32> {
  if (sp.particles <= 0.001) {
    return vec3<f32>(0.0);
  }
  let cell = 0.55;
  let steps = 18;
  let end = min(sceneDist, 14.0);
  let step = end / f32(steps);
  let drift = vec3<f32>(0.0, sp.clock * 0.04, 0.0);
  var sum = vec3<f32>(0.0);
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let t = (f32(i) + 0.5) * step;
    let p = ro + rd * t + drift;
    let c = floor(p / cell);
    let h = hash31(c);
    if (h > 0.62) {
      let jitter = vec3<f32>(hash11(h * 91.7), hash11(h * 37.3), hash11(h * 13.1));
      let center = (c + jitter) * cell - drift;
      let oc = center - ro;
      let along = dot(oc, rd);
      if (along > 0.2) {
        let perp = length(oc - rd * along);
        // `particleSize` is 0.012 m upstream: small, bright grains.
        let size = 0.009 + 0.009 * hash11(h * 7.7);
        let light = (shaftGlow(center, sp) * 2.0
          + envDiffuse(vec3<f32>(0.0, 1.0, 0.0)) * 0.35) * 1.1;
        let fog = exp(-pow(max(along - 4.5, 0.0) * 0.09, 2.0));
        let tw = 0.6 + 0.4 * sin(sp.clock * 1.4 + h * 40.0);
        sum = sum + light * tw * exp(-perp * perp / (size * size)) * fog;
      }
    }
  }
  return sum * sp.particles * (0.7 + 0.3 * sp.treble);
}

// ---------------------------------------------------------------------------
// volumetric light shafts (`light-shafts.js`): midpoint integration of the
// same beam below the canopy opening, in front of the scene depth.
// ---------------------------------------------------------------------------
fn shaftVolume(ro: vec3<f32>, rd: vec3<f32>, sceneDist: f32, sp: SceneParams) -> vec3<f32> {
  if (sp.shafts <= 0.001) {
    return vec3<f32>(0.0);
  }
  // `light-shafts.js`: a directly lit water volume under the aperture.
  // Strength 0.64, width 4 and haze 1.5 are the upstream defaults.
  let width = 4.0;
  let haze = 1.5;
  let tint = vec3<f32>(0.396, 0.867, 0.922); // #65ddeb
  let sunColor = vec3<f32>(1.0, 0.941, 0.859); // #fff0db
  // The scatter takes the sun's luminance through the shaft tint.
  let scatteredColor = tint * dot(sunColor, LUMA) / max(dot(tint, LUMA), 0.0001);

  // Intersect the volume box: xz in +/-4.5*width, y in [0.6, WATER_Y].
  let clampedDir = max(abs(rd), vec3<f32>(0.00001));
  let safe = select(-clampedDir, clampedDir, rd >= vec3<f32>(0.0));
  let low = (vec3<f32>(-4.5 * width, 0.6, -4.5 * width) - ro) / safe;
  let high = (vec3<f32>(4.5 * width, WATER_Y, 4.5 * width) - ro) / safe;
  let entry = min(low, high);
  let exit = max(low, high);
  let start = max(max(entry.x, entry.y), max(entry.z, 0.0));
  let finish = min(min(exit.x, exit.y), min(exit.z, min(sceneDist, 30.0)));
  let steps = 32;
  let step = max(finish - start, 0.0) / f32(steps);
  if (step <= 0.0) {
    return vec3<f32>(0.0);
  }
  var sum = vec3<f32>(0.0);
  for (var i: i32 = 0; i < steps; i = i + 1) {
    let travel = start + (f32(i) + 0.5) * step;
    let p = ro + rd * travel;
    let below = WATER_Y - p.y;
    let spread = (below * 0.3 + 1.0) * width;
    let aperture = p.xz / spread;
    let envelope = exp(-dot(aperture, aperture) * 1.6);
    // The water photon map lookup, in cone space (the mip-6 caustic cell).
    let pattern = clamp(
      (causticField(aperture * 3.9, sp) - 0.17) * 5.0,
      0.0,
      2.5,
    ) + 0.08;
    let fromLight = p - vec3<f32>(0.0, 8.5, 0.0);
    let lightDistance = length(fromLight);
    let L = -fromLight / max(lightDistance, 0.0001);
    let visibility = sphereShadow(p, L, sp.orbY);
    let cosine = dot(rd, L);
    let phase = pow(1.2025 - cosine * 0.9, -1.5) * 0.8;
    let extinction = exp(-vec3<f32>(0.08, 0.025, 0.015) * below * haze);
    let cameraTransmission = exp(-pow(max(travel - 4.5, 0.0) * haze * 0.06, 2.0));
    let irradiance = 260.0 / max(lightDistance * lightDistance * 12.566, 1.0);
    sum = sum + extinction * scatteredColor * irradiance * envelope * pattern
      * visibility * phase * cameraTransmission * haze * 0.18 * step;
  }
  return sum * 0.64 * sp.shafts;
}

// ---------------------------------------------------------------------------
// color grading (`color-grading.js`): white balance on HDR light, then
// saturation / contrast / vignette after the tone map.
// ---------------------------------------------------------------------------
fn whiteBalance(sp: SceneParams) -> vec3<f32> {
  let red = pow(2.0, sp.temperature * 0.35 + sp.tint * 0.125);
  let green = pow(2.0, -sp.tint * 0.25);
  let blue = pow(2.0, -sp.temperature * 0.35 + sp.tint * 0.125);
  let lum = dot(vec3<f32>(red, green, blue), LUMA);
  return vec3<f32>(red, green, blue) / max(lum, 0.0001);
}

fn gradeTonal(col: vec3<f32>, uv01: vec2<f32>, sp: SceneParams) -> vec3<f32> {
  var rgb = col;
  rgb = mix(vec3<f32>(dot(rgb, LUMA)), rgb, sp.saturation);
  rgb = (rgb - vec3<f32>(0.5)) * sp.contrast + vec3<f32>(0.5);
  let c = uv01 - vec2<f32>(0.5);
  rgb = rgb * (1.0 - dot(c, c) * sp.vignette);
  return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap(col: vec3<f32>, sp: SceneParams) -> vec3<f32> {
  // Calibrated against the upstream NeutralToneMapping at exposure 1.5: the
  // exponential knee keeps the canopy's structure instead of clipping it.
  return 1.0 - exp(-max(col, vec3<f32>(0.0)) * sp.exposure * 0.6);
}

// ---------------------------------------------------------------------------
// the scene: one ray through the room, the water, the orb and the marine life
// ---------------------------------------------------------------------------
fn causticRender(pix: vec2<f32>, res: vec2<f32>, sp: SceneParams) -> vec3<f32> {
  let uv = (2.0 * pix - res) / res.y;
  let cam = cameraFor(uv, sp);
  let ro = cam.ro;
  let rd = cam.rd;
  let fw = cam.fw;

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

  let m = traceScene(ro, rd, tMax, sp.quality, true, sp.orbY);
  var col = vec3<f32>(0.0);
  var dist = 60.0;
  if (m.hit) {
    let p = ro + rd * m.t;
    if (m.mat < 0.5) {
      col = shadeStone(p, calcStoneNormal(p), rd, m.t, m.mat, sp);
    } else if (m.mat < 1.5) {
      let n = normalize(p - vec3<f32>(0.0, sp.orbY, 0.0));
      col = shadeBowl(p, n, rd, m.t, sp, causticLensImage(n, cam, sp));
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

  let algae = algaeLayer(uv, cam, dist, sp);
  col = col * (1.0 - algae.alpha) + algae.color;

  col = col + shaftVolume(ro, rd, dist, sp);

  // A soft atmospheric halo around the projected canopy opening (a bloom
  // stand-in for the single-pass path; the Point10 scene adds real bloom).
  let toOpening = vec3<f32>(0.0, WATER_Y, 0.0) - ro;
  let openDepth = max(dot(toOpening, fw), 0.1);
  let openUv = vec2<f32>(dot(toOpening, cam.rt), dot(toOpening, cam.up)) * cam.focal / openDepth;
  let halo = exp(-dot(uv - openUv, uv - openUv) * 3.0);
  col = col + vec3<f32>(0.12, 0.34, 0.38) * halo
    * (0.10 + 0.20 * sp.mid + 0.20 * sp.kick) * sp.glow;

  col = col + particleField(ro, rd, dist, sp);
  let grain = (hash21(pix + floor(sp.time * 60.0)) - 0.5) * 0.012;
  return col + vec3<f32>(grain);
}
