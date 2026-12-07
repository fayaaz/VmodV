// The scalar field, a direct port of the reference's shaders/field.js and
// shaders/shapes.js (MIT, Jaume Sanchez / thespite).
//
// The reference draws one quad per volume slice with a fragment shader; here
// the same per-voxel function runs as a compute shader over a 3D storage
// texture. The second entry point is Volume's blurField pass, ported term for
// term.

struct FieldUniforms {
  size: f32,
  isolation: f32,
  num_blobs: f32,
  blobs_on: f32,
  shape: u32,
  shape_size: f32,
  shape_thickness: f32,
  shape_rounding: f32,
  shape_height: f32,
  shape_width: f32,
  shape_angle: f32,
  model_ready: f32,
  model_margin: f32,
  twist_strength: f32,
  twist_radius: f32,
  smoothing: f32,
  twist_center: vec4<f32>,
  twist_axis: vec4<f32>,
  axis_twist: vec4<f32>,
  spin: mat3x3<f32>,
  blobs: array<vec4<f32>, 64>,
}

@group(0) @binding(0) var<uniform> u: FieldUniforms;
@group(0) @binding(1) var output: texture_storage_3d<r32float, write>;
@group(0) @binding(2) var modelSDF: texture_3d<f32>;
@group(0) @binding(3) var source: texture_3d<f32>;
@group(0) @binding(4) var blurred: texture_storage_3d<r32float, write>;

const FIELD_SUBTRACT: f32 = 12.0;
const FIELD_EPSILON: f32 = 0.000001;

fn rotate2(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
  return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

// --- shaders/shapes.js --------------------------------------------------

//@POLYHEDRA@

fn trefoilAt(t: f32) -> vec3<f32> {
  return vec3<f32>(
    sin(t) + 2.0 * sin(2.0 * t),
    cos(t) - 2.0 * cos(2.0 * t),
    -sin(3.0 * t)
  );
}

fn trefoilVelocity(t: f32) -> vec3<f32> {
  return vec3<f32>(cos(t) + 4.0 * cos(2.0 * t), -sin(t) + 4.0 * sin(2.0 * t), -3.0 * cos(3.0 * t));
}

fn trefoilAcceleration(t: f32) -> vec3<f32> {
  return vec3<f32>(-sin(t) - 8.0 * sin(2.0 * t), -cos(t) + 8.0 * cos(2.0 * t), 9.0 * sin(3.0 * t));
}

// Every knot here lies inside the torus of ring 2 around its axis: the torus
// knots on its tube of 1, the trefoil out to 1.0804. Past reach the field is
// zero and this bound stands in for the search.
fn knotBound(q: vec3<f32>) -> f32 {
  return length(vec2<f32>(length(q.xy) - 2.0, q.z)) - 1.09;
}

fn torusKnotAt(t: f32, P: f32, Q: f32) -> vec3<f32> {
  let r = cos(Q * t) + 2.0;
  return vec3<f32>(r * cos(P * t), r * sin(P * t), -sin(Q * t));
}

fn torusKnotVelocity(t: f32, P: f32, Q: f32) -> vec3<f32> {
  let r = cos(Q * t) + 2.0;
  let dr = -Q * sin(Q * t);
  return vec3<f32>(
    dr * cos(P * t) - P * r * sin(P * t),
    dr * sin(P * t) + P * r * cos(P * t),
    -Q * cos(Q * t)
  );
}

fn torusKnotAcceleration(t: f32, P: f32, Q: f32) -> vec3<f32> {
  let r = cos(Q * t) + 2.0;
  let dr = -Q * sin(Q * t);
  let ddr = -Q * Q * cos(Q * t);
  return vec3<f32>(
    ddr * cos(P * t) - 2.0 * P * dr * sin(P * t) - P * P * r * cos(P * t),
    ddr * sin(P * t) + 2.0 * P * dr * cos(P * t) - P * P * r * sin(P * t),
    Q * Q * sin(Q * t)
  );
}

fn knotAt(curve: i32, t: f32, P: f32, Q: f32) -> vec3<f32> {
  if (curve == 0) { return trefoilAt(t); }
  return torusKnotAt(t, P, Q);
}

fn knotVelocity(curve: i32, t: f32, P: f32, Q: f32) -> vec3<f32> {
  if (curve == 0) { return trefoilVelocity(t); }
  return torusKnotVelocity(t, P, Q);
}

fn knotAcceleration(curve: i32, t: f32, P: f32, Q: f32) -> vec3<f32> {
  if (curve == 0) { return trefoilAcceleration(t); }
  return torusKnotAcceleration(t, P, Q);
}

// Samples stepped by turning cos and sin of each multiple of t rather than
// calling them: the trefoil needs t, 2t and 3t, a torus knot Pt and Qt.
fn knotSample(curve: i32, a1: vec2<f32>, a2: vec2<f32>, a3: vec2<f32>) -> vec3<f32> {
  if (curve == 0) { return vec3<f32>(a1.y + 2.0 * a2.y, a1.x - 2.0 * a2.x, -a3.y); }
  let r = a2.x + 2.0;
  return vec3<f32>(r * a1.x, r * a1.y, -a2.y);
}

// Newton, not bracket halving: halving leaves an error that repeats along the
// knot and shows as rings at high resolution. Curve 0 is the trefoil; 1 is the
// (P, Q) torus knot, about twice as long, so twice the samples.
fn sdKnot(p: vec3<f32>, size: f32, thickness: f32, reach: f32, curve: i32, P: f32, Q: f32) -> f32 {
  let k = 3.0 / max(size, 1e-4);
  let q = p * k;
  let bound = knotBound(q) / k - thickness;
  if (bound >= reach) { return bound; }

  let samples = select(64, 32, curve == 0);
  let dt = 6.2831853 / f32(samples);
  let m = select(vec3<f32>(P, Q, 0.0), vec3<f32>(1.0, 2.0, 3.0), curve == 0);
  let turn1 = vec2<f32>(cos(m.x * dt), sin(m.x * dt));
  let turn2 = vec2<f32>(cos(m.y * dt), sin(m.y * dt));
  let turn3 = vec2<f32>(cos(m.z * dt), sin(m.z * dt));

  var a1 = vec2<f32>(1.0, 0.0);
  var a2 = vec2<f32>(1.0, 0.0);
  var a3 = vec2<f32>(1.0, 0.0);
  var best = 1e9;
  var bestI = 0;
  for (var i = 0; i < 64; i++) {
    if (i >= samples) { break; }
    let d = q - knotSample(curve, a1, a2, a3);
    let d2 = dot(d, d);
    if (d2 < best) { best = d2; bestI = i; }
    a1 = rotate2(a1, turn1);
    a2 = rotate2(a2, turn2);
    a3 = rotate2(a3, turn3);
  }

  // Where strands pass close the nearest sample can be on the wrong one.
  a1 = vec2<f32>(1.0, 0.0);
  a2 = vec2<f32>(1.0, 0.0);
  a3 = vec2<f32>(1.0, 0.0);
  var other = 1e9;
  var otherI = 0;
  for (var i = 0; i < 64; i++) {
    if (i >= samples) { break; }
    let gap = abs(i - bestI);
    if (min(gap, samples - gap) > 3) {
      let d = q - knotSample(curve, a1, a2, a3);
      let d2 = dot(d, d);
      if (d2 < other) { other = d2; otherI = i; }
    }
    a1 = rotate2(a1, turn1);
    a2 = rotate2(a2, turn2);
    a3 = rotate2(a3, turn3);
  }

  var nearest = min(best, other);
  for (var c = 0; c < 2; c++) {
    var t = f32(select(otherI, bestI, c == 0)) * dt;
    for (var i = 0; i < 3; i++) {
      let r = knotAt(curve, t, P, Q) - q;
      let v = knotVelocity(curve, t, P, Q);
      let bend = dot(v, v) + dot(r, knotAcceleration(curve, t, P, Q));
      if (bend > 0.0) { t -= clamp(dot(r, v) / bend, -dt, dt); }
    }
    let r = knotAt(curve, t, P, Q) - q;
    nearest = min(nearest, dot(r, r));
  }

  return (sqrt(nearest) - thickness * k) / k;
}

// The 0.8 corrects for the twisting frame not being a rigid motion, so the box
// distance measured in it overstates the real one.
fn sdMobius(p: vec3<f32>, size: f32, thickness: f32, width: f32) -> f32 {
  let radius = size;
  let rounding = min(thickness, width);

  let angle = atan2(p.y, p.x);
  let twist = 0.5 * angle;
  let tc = cos(twist);
  let ts = sin(twist);

  let qx = length(p.xy) - radius;
  let qy = p.z;

  let rx = tc * qx - ts * qy;
  let ry = ts * qx + tc * qy;

  let d = vec2<f32>(abs(rx) - width, abs(ry) - thickness) + rounding;
  return (length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - rounding) * 0.8;
}

// Squareness 0 is a sphere and 1 the cube it is bounded by.
fn sdSphube(p: vec3<f32>, radius: f32, squareness: f32) -> f32 {
  let q = p / max(radius, 1e-4);
  let q2 = q * q;
  let s2 = squareness * squareness;
  let potential = dot(q2, vec3<f32>(1.0))
    - s2 * (q2.x * q2.y + q2.y * q2.z + q2.z * q2.x)
    + s2 * s2 * q2.x * q2.y * q2.z - 1.0;
  let grad = 2.0 * q * (vec3<f32>(1.0) - s2 * (q2.yxx + q2.zzy) + s2 * s2 * q2.yxx * q2.zzy);
  let d = potential / max(length(grad), 1e-3) * radius;

  let b = abs(p) - radius;
  let box = length(max(b, vec3<f32>(0.0))) + min(max(b.x, max(b.y, b.z)), 0.0);
  return max(d, box);
}

struct ValueAndGradient {
  value: f32,
  gradient: vec3<f32>,
}

fn goursat(q: vec3<f32>) -> ValueAndGradient {
  let q2 = q * q;
  let grad = 4.0 * q * q2 - 10.0 * q;
  return ValueAndGradient(dot(q2, q2) - 5.0 * dot(q2, vec3<f32>(1.0)) + 11.8, grad);
}

// Value over gradient alone is only first order, and the quartic bends enough
// that it bulges and pinches the surface; near it, Newton steps onto it give a
// real distance.
fn sdGoursat(p: vec3<f32>, size: f32) -> f32 {
  let k = 2.0 / max(size, 1e-4);
  let q = p * k;
  let first = goursat(q);
  var d = first.value / max(length(first.gradient), 1e-3);

  if (abs(d) < 1.0) {
    var x = q;
    for (var i = 0; i < 6; i++) {
      let sample = goursat(x);
      let g2 = dot(sample.gradient, sample.gradient);
      if (g2 < 1e-6) { break; }
      let offset = sample.gradient * (sample.value / g2);
      let len = length(offset);
      x -= select(offset, offset * (0.3 / len), len > 0.3);
    }
    if (abs(goursat(x).value) < 0.05) { d = sign(first.value) * length(q - x); }
  }
  return d / k;
}

fn sdGyroid(p: vec3<f32>, radius: f32, thickness: f32) -> f32 {
  let w = 6.0 / max(radius, 1e-4);
  let q = p * w;
  let g = dot(sin(q), cos(q.yzx));
  let grad = cos(q) * cos(q.yzx) - sin(q) * sin(q.zxy);
  let sheet = abs(g) / max(length(grad) * w, 1e-4) - thickness;
  let ball = length(p) - radius;
  let k = 0.25 * radius;
  let h = clamp(0.5 - 0.5 * (ball - sheet) / k, 0.0, 1.0);
  return mix(ball, sheet, h) + k * h * (1.0 - h);
}

// span is how much of the ring is kept, in radians.
fn sdArc(p: vec3<f32>, radius: f32, thickness: f32, span: f32) -> f32 {
  let opening = vec2<f32>(sin(0.5 * span), cos(0.5 * span));
  let px = abs(p.x);
  let k = select(length(p.xy), dot(p.xy, opening), opening.y * px > opening.x * p.y);
  return sqrt(dot(p, p) + radius * radius - 2.0 * radius * k) - thickness;
}

fn sdRoundCone(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>, r1: f32, r2: f32) -> f32 {
  let ba = b - a;
  let l2 = dot(ba, ba);
  let rr = r1 - r2;
  let a2 = l2 - rr * rr;
  let il2 = 1.0 / l2;
  let pa = p - a;
  let y = dot(pa, ba);
  let z = y - l2;
  let xv = pa * l2 - ba * y;
  let x2 = dot(xv, xv);
  let y2 = y * y * l2;
  let z2 = z * z * l2;
  let k = sign(rr) * rr * rr * x2;
  if (sign(z) * a2 * z2 > k) { return sqrt(x2 + z2) * il2 - r2; }
  if (sign(y) * a2 * y2 < k) { return sqrt(x2 + y2) * il2 - r1; }
  return (sqrt(x2 * a2 * il2) + y * rr) * il2 - r1;
}

fn smoothUnion(a: f32, b: f32, k: f32) -> f32 {
  let h = clamp(0.5 + 0.5 * (b - a) / k, 0.0, 1.0);
  return mix(b, a, h) - k * h * (1.0 - h);
}

// Spikes on a spherical Fibonacci lattice, each direction the last one turned
// by the golden angle.
fn sdSpikeBall(p: vec3<f32>, size: f32, thickness: f32, reach: f32) -> f32 {
  let bound = length(p) - size - thickness;
  if (bound >= reach) { return bound; }

  let SPIKES = 40;
  let golden = vec2<f32>(-0.7373688, 0.6754903);
  let core = 0.6 * size;
  var turn = vec2<f32>(1.0, 0.0);
  var spikes = 1e9;
  for (var i = 0; i < SPIKES; i++) {
    let z = 1.0 - (2.0 * f32(i) + 1.0) / f32(SPIKES);
    let r = sqrt(1.0 - z * z);
    let dir = vec3<f32>(r * turn.x, r * turn.y, z);
    spikes = min(spikes, sdRoundCone(p, dir * core * 0.5, dir * size, thickness, thickness * 0.2));
    turn = rotate2(turn, golden);
  }
  return smoothUnion(length(p) - core, spikes, 0.5 * thickness);
}

fn sdRoundStar(p: vec3<f32>, size: f32) -> f32 {
  let a = abs(p);
  let arm = 0.26 * size;
  let tip = 0.05 * size;
  var arms = sdRoundCone(a, vec3<f32>(0.0), vec3<f32>(size, 0.0, 0.0), arm, tip);
  arms = min(arms, sdRoundCone(a, vec3<f32>(0.0), vec3<f32>(0.0, size, 0.0), arm, tip));
  arms = min(arms, sdRoundCone(a, vec3<f32>(0.0), vec3<f32>(0.0, 0.0, size), arm, tip));
  return smoothUnion(length(p) - 0.42 * size, arms, 0.12 * size);
}

fn pretzel(q: vec3<f32>) -> f32 {
  let q2 = q * q;
  let a = q2.x * (1.0 - q2.x) - q2.y;
  return a * a + 0.5 * q2.z - 0.01 * (1.0 + 2.0 * dot(q2, vec3<f32>(1.0)));
}

fn pretzelGradient(q: vec3<f32>) -> vec3<f32> {
  let e = vec2<f32>(1e-3, 0.0);
  return vec3<f32>(
    pretzel(q + e.xyy) - pretzel(q - e.xyy),
    pretzel(q + e.yxy) - pretzel(q - e.yxy),
    pretzel(q + e.yyx) - pretzel(q - e.yyx)
  ) / (2.0 * e.x);
}

// Same approach as the Goursat: value over gradient far out, Newton onto the
// surface near it.
fn sdPretzel(p: vec3<f32>, size: f32) -> f32 {
  let k = 1.1 / max(size, 1e-4);
  let q = p * k;
  let f = pretzel(q);
  var d = f / max(length(pretzelGradient(q)), 1e-3);

  if (abs(d) < 0.5) {
    var x = q;
    for (var i = 0; i < 6; i++) {
      let fi = pretzel(x);
      let gi = pretzelGradient(x);
      let g2 = dot(gi, gi);
      if (g2 < 1e-8) { break; }
      let offset = gi * (fi / g2);
      let len = length(offset);
      x -= select(offset, offset * (0.2 / len), len > 0.2);
    }
    if (abs(pretzel(x)) < 0.02) { d = sign(f) * length(q - x); }
  }
  return d / k;
}

// Trilinear fetch of the model SDF. The texture is r32float, which WebGPU does
// not filter, so the weights are applied by hand; the reference gets this from
// three's LinearFilter.
fn sampleModel(uv: vec3<f32>) -> f32 {
  let dims = vec3<i32>(textureDimensions(modelSDF));
  let texel = clamp(uv, vec3<f32>(0.0), vec3<f32>(1.0)) * vec3<f32>(dims) - 0.5;
  let base = vec3<i32>(floor(texel));
  let frac = texel - floor(texel);
  var value = 0.0;
  for (var corner = 0; corner < 8; corner++) {
    let bit = vec3<i32>(corner & 1, (corner >> 1) & 1, (corner >> 2) & 1);
    let at = clamp(base + bit, vec3<i32>(0), dims - 1);
    let w = select(1.0 - frac, frac, bit == vec3<i32>(1));
    value += textureLoad(modelSDF, at, 0).r * w.x * w.y * w.z;
  }
  return value;
}

fn sdModel(p: vec3<f32>, size: f32, offset: f32) -> f32 {
  // Sampling an unbound sampler3D returns 0, which reads as on the surface and
  // fills the grid solid until the bake lands.
  if (u.model_ready < 0.5) { return 1e9; }

  // Added, not cancelled by shrinking size the way the other shapes do: scaling
  // a model down does not erode it, so without this the field's dilation rounds
  // every feature away.
  let fullSize = size + offset;
  let k = 1.0 / max(fullSize, 1e-4);
  let q = p.yxz * k;

  // Must agree with the sampled value at the wall, or the mesher finds a
  // surface there.
  let inside = clamp(q, vec3<f32>(-u.model_margin), vec3<f32>(u.model_margin));
  let beyond = length(q - inside);

  // Texel centres, not edges: the bake put sample i at (i + 0.5) / N.
  let n = f32(textureDimensions(modelSDF).x);
  let t = (inside + u.model_margin) / (2.0 * u.model_margin);
  let uv = (t * (n - 1.0) + 0.5) / n;

  return (sampleModel(uv) + beyond) / k + offset;
}

// Rounding is applied to the finished surface, not the core: from the core,
// the surface offset alone rounds every edge and zero cannot be sharp.
fn shapeDistance(p: vec3<f32>, size: f32, thickness: f32, offset: f32) -> f32 {
  // Where strength / d^2 falls to the subtracted constant, less the offset the
  // literal shapes add back.
  let reach = offset * sqrt((u.isolation + FIELD_SUBTRACT) / FIELD_SUBTRACT) - offset;

  if (u.shape == @SPHERE@u) { return length(p) - size; }

  if (u.shape == @BOX@u) {
    let r = min(u.shape_rounding, size + offset);
    let s = size + offset - r;
    let q = max(abs(p) - s, vec3<f32>(0.0));
    let inside = min(max(abs(p.x) - s, max(abs(p.y) - s, abs(p.z) - s)), 0.0);
    return length(q) + inside - r + offset;
  }

  if (u.shape == @TORUS@u) { return length(vec2<f32>(length(p.xy) - (size + offset), p.z)) - thickness + offset; }

  if (u.shape == @CYLINDER@u) {
    let halfHeight = 0.5 * u.shape_height;
    let r = min(u.shape_rounding, min(size + offset, halfHeight));
    let d = length(p.xy) - (size + offset - r);
    let h = abs(p.z) - (halfHeight - r);
    return min(max(d, h), 0.0) + length(max(vec2<f32>(d, h), vec2<f32>(0.0))) - r + offset;
  }

  let r = min(u.shape_rounding, size + offset);
  let inner = size + offset - r;
  // Where strength / d^2 falls to the subtracted constant.
  let far = offset * sqrt((u.isolation + FIELD_SUBTRACT) / FIELD_SUBTRACT) + r - offset;
  if (u.shape == @OCTAHEDRON@u) { return sdPolyhedron0(p, inner, far) - r + offset; }
  if (u.shape == @ICOSAHEDRON@u) { return sdPolyhedron1(p, inner, far) - r + offset; }
  if (u.shape == @DODECAHEDRON@u) { return sdPolyhedron2(p, inner, far) - r + offset; }
  if (u.shape == @TETRAHEDRON@u) {
    let faces = (size + offset) / 1.7320508;
    let rt = min(u.shape_rounding, faces);
    return sdPolyhedron3(p, faces - rt, far - r + rt) - rt + offset;
  }

  if (u.shape == @TREFOIL@u) { return sdKnot(p, size + offset, thickness, reach, 0, 0.0, 0.0) + offset; }
  if (u.shape == @MOBIUS@u) { return sdMobius(p, size + offset, thickness, u.shape_width) + offset; }
  if (u.shape == @SUZANNE@u) { return sdModel(p, size, offset); }

  let full = size + offset;
  if (u.shape == @SPHUBE@u) { return sdSphube(p, full, 1.0 - clamp(u.shape_rounding / full, 0.0, 1.0)) + offset; }
  if (u.shape == @GOURSAT@u) { return sdGoursat(p, full) + offset; }
  if (u.shape == @GYROID@u) { return sdGyroid(p, full, thickness) + offset; }
  if (u.shape == @CINQUEFOIL@u) { return sdKnot(p, full, thickness, reach, 1, 2.0, 5.0) + offset; }
  if (u.shape == @TORUS_KNOT@u) { return sdKnot(p, full, thickness, reach, 1, 3.0, 4.0) + offset; }
  if (u.shape == @ARC@u) { return sdArc(p, full, thickness, radians(u.shape_angle)) + offset; }
  if (u.shape == @SPIKE_BALL@u) { return sdSpikeBall(p, full, thickness, reach) + offset; }
  if (u.shape == @PRETZEL@u) { return sdPretzel(p, full) + offset; }
  if (u.shape == @STAR@u) { return sdRoundStar(p, full) + offset; }
  if (u.shape == @STELLA@u) {
    let faces = full / 3.0;
    let rs = min(u.shape_rounding, faces);
    let d = min(sdPolyhedron3(p, faces - rs, reach + rs), sdPolyhedron3(-p, faces - rs, reach + rs));
    return d - rs + offset;
  }

  return 1e9;
}

// --- shaders/field.js --------------------------------------------------

// The field is queried at the rotated point rather than built and then bent,
// so the marching cubes, the core and the shadow ray all read through this
// and agree about where the surface is.
//
// Gaussian falloff, not a clamped radius: the angle has to reach zero
// smoothly or the edge of the twisted region is a visible seam.
fn twistPoint(p: vec3<f32>) -> vec3<f32> {
  if (u.twist_strength == 0.0) { return p; }

  let rel = p - u.twist_center.xyz;
  let d = length(rel) / max(u.twist_radius, 1e-4);
  let angle = u.twist_strength * exp(-d * d);

  let a = normalize(u.twist_axis.xyz);
  let s = sin(angle);
  let c = cos(angle);
  return u.twist_center.xyz + rel * c + cross(a, rel) * s + a * dot(a, rel) * (1.0 - c);
}

// Each axis turns the plane across it by an angle that grows along it, from
// minus half the setting at one wall to plus half at the other.
fn twistAxes(p: vec3<f32>) -> vec3<f32> {
  var c = p - 0.5;
  // WGSL has no swizzle assignment, so each rotated pair is written back as a
  // whole vector in the same component order.
  if (u.axis_twist.x != 0.0) {
    let r = rotate2(c.yz, vec2<f32>(cos(u.axis_twist.x * c.x), sin(u.axis_twist.x * c.x)));
    c = vec3<f32>(c.x, r.x, r.y);
  }
  if (u.axis_twist.y != 0.0) {
    let r = rotate2(c.zx, vec2<f32>(cos(u.axis_twist.y * c.y), sin(u.axis_twist.y * c.y)));
    c = vec3<f32>(r.y, c.y, r.x);
  }
  if (u.axis_twist.z != 0.0) {
    let r = rotate2(c.xy, vec2<f32>(cos(u.axis_twist.z * c.z), sin(u.axis_twist.z * c.z)));
    c = vec3<f32>(r.x, r.y, c.z);
  }
  return c + 0.5;
}

// Each contribution is clamped above zero on its own, not summed and clamped
// at the end: that is what gives a ball a finite extent instead of a tail
// across the whole grid.
fn fieldAt(pIn: vec3<f32>) -> f32 {
  let p = twistPoint(twistAxes(u.spin * (pIn - 0.5) + 0.5));

  let strength = 1.2 / ((sqrt(u.num_blobs) - 1.0) / 4.0 + 1.0);
  var value = 0.0;

  if (u.shape != 0u) {
    // The falloff puts the isosurface a little outside what it is measured from,
    // so the size asked for is reduced by that much first.
    let surfaceOffset = sqrt(strength / (u.isolation + FIELD_SUBTRACT));
    let core = max(u.shape_size - surfaceOffset, 0.0);

    // Changing this swizzle turns every shape onto a different axis.
    let d3 = (p - 0.5).yzx;
    let d = max(shapeDistance(d3, core, u.shape_thickness, surfaceOffset), 0.0);
    let v = strength / (FIELD_EPSILON + d * d) - FIELD_SUBTRACT;
    if (v > 0.0) { value += v; }
  }

  if (u.blobs_on > 0.5) {
    let count = u32(u.num_blobs);
    for (var i = 0u; i < 64u; i++) {
      if (i >= count) { break; }
      let delta = p - u.blobs[i].xyz;
      let v = strength / (FIELD_EPSILON + dot(delta, delta)) - FIELD_SUBTRACT;
      if (v > 0.0) { value += v; }
    }
  }

  return value;
}

@compute @workgroup_size(4, 4, 4)
fn field_main(@builtin(global_invocation_id) id: vec3<u32>) {
  let size = u32(u.size);
  if (any(id >= vec3<u32>(size))) { return; }

  // Emptied on purpose: marching cubes only builds a face where the field
  // crosses the level inside a cube, so without this a surface running past the
  // wall is left open.
  let edge = min(id, vec3<u32>(size - 1u) - id);
  if (min(edge.x, min(edge.y, edge.z)) < 1u) {
    textureStore(output, id, vec4<f32>(0.0));
    return;
  }

  // x / size, no half texel: half a voxel of disagreement here is half a voxel
  // of shadow offset.
  textureStore(output, id, vec4<f32>(fieldAt(vec3<f32>(id) / u.size)));
}

// Ported from blurField in legacy/metaballs.js, term for term. Not a box
// blur, and the shape is not incidental: only the eight DIAGONAL neighbours
// are read, folded in with a running mean whose divisor climbs as it goes, so
// the first neighbour moves the value further than the last. An out of range
// neighbour is skipped without advancing the divisor, which makes the edges
// of the grid blur less than the middle.
@compute @workgroup_size(4, 4, 4)
fn blur_main(@builtin(global_invocation_id) id: vec3<u32>) {
  let size_u = u32(u.size);
  let size = i32(size_u);
  if (any(id >= vec3<u32>(size_u))) { return; }
  let voxel = vec3<i32>(id);

  var value = textureLoad(source, voxel, 0).r;
  var count = 1.0;

  for (var dx = -1; dx <= 1; dx += 2) {
    let x2 = voxel.x + dx;
    if (x2 < 0 || x2 >= size) { continue; }

    for (var dy = -1; dy <= 1; dy += 2) {
      let y2 = voxel.y + dy;
      if (y2 < 0 || y2 >= size) { continue; }

      for (var dz = -1; dz <= 1; dz += 2) {
        let z2 = voxel.z + dz;
        if (z2 < 0 || z2 >= size) { continue; }

        count += 1.0;
        value += u.smoothing * (textureLoad(source, vec3<i32>(x2, y2, z2), 0).r - value) / count;
      }
    }
  }

  textureStore(blurred, id, vec4<f32>(value));
}
