// Shared helpers for the Tesseract port.
//
// The tube area-light maths is a direct WGSL translation of
// `08/tube-area-light.js` (itself adapted from Heitz et al.'s LTC reference,
// MIT): the diffuse cylindrical line integral and the LTC specular integral.
// Column shadows port `08/column-shadows.js`.

const PI: f32 = 3.141592653589793;
const RECIPROCAL_PI: f32 = 0.3183098861837907;

// Room layout, mirrored from data.rs / room-layout.js.
const ROOM_HALF_WIDTH: f32 = 9.5;

struct TubeLight {
  start: vec4<f32>, // xyz start, w radius
  end: vec4<f32>,   // xyz end
  color: vec4<f32>, // rgb linear * intensity
};

struct SceneUniforms {
  view_proj: mat4x4<f32>,
  view: mat4x4<f32>,
  projection: mat4x4<f32>,
  camera_position: vec4<f32>,
  resolution: vec4<f32>,
  time: vec4<f32>, // clock, blink seconds, exposure, aspect
  floor: vec4<f32>, // roughness, roughness max, texture low, texture high
  lighting: vec4<f32>, // ambient, reserved, reserved, air speed
  spot_positions: array<vec4<f32>, 3>,
  spot_directions: array<vec4<f32>, 3>,
  spot_colors: array<vec4<f32>, 3>,
  tube_count: vec4<u32>,
  tubes: array<TubeLight, 32>,
};

struct MaterialUniform {
  base_color: vec4<f32>, // rgb linear, w roughness
  params: vec4<f32>,     // x metalness, y texture mode, z ceiling flag, w emissive
  extra: vec4<f32>,      // x reserved, y reserved, z reserved, w reserved
};

// ---------------------------------------------------------------------------
// LTC table sampling (three's DataTexture is 64x64 RGBA float, linear filter,
// clamp to edge; manual bilinear keeps full float precision).
// ---------------------------------------------------------------------------

fn ltc_sample(table: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
  let size = vec2<f32>(textureDimensions(table));
  let coord = uv * size - vec2<f32>(0.5);
  let base = floor(coord);
  let frac = coord - base;
  let i = vec2<i32>(base);
  let max_coord = vec2<i32>(size) - vec2<i32>(1);
  let c00 = textureLoad(table, clamp(i, vec2<i32>(0), max_coord), 0);
  let c10 = textureLoad(table, clamp(i + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
  let c01 = textureLoad(table, clamp(i + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
  let c11 = textureLoad(table, clamp(i + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
  return mix(mix(c00, c10, frac.x), mix(c01, c11, frac.x), frac.y);
}

fn ltc_uv(n: vec3<f32>, v: vec3<f32>, roughness: f32) -> vec2<f32> {
  let lut_size = 64.0;
  let lut_scale = (lut_size - 1.0) / lut_size;
  let lut_bias = 0.5 / lut_size;
  let dot_nv = clamp(dot(n, v), 0.0, 1.0);
  // Parameterised by sqrt(GGX alpha) and sqrt(1 - cos(theta)).
  var uv = vec2<f32>(roughness, sqrt(1.0 - dot_nv));
  uv = uv * lut_scale + lut_bias;
  return uv;
}

// ---------------------------------------------------------------------------
// Diffuse cylindrical line integral (tube-area-light.js cosineLine)
// ---------------------------------------------------------------------------

fn primitive_po(d: f32, l: f32) -> f32 {
  return l / (d * (d * d + l * l)) + atan2(l, d) / (d * d);
}

fn primitive_wt(d: f32, l: f32) -> f32 {
  return l * l / (d * (d * d + l * l));
}

fn cosine_line(a: vec3<f32>, b: vec3<f32>) -> f32 {
  var p = a;
  var q = b;
  var result = 0.0;
  if (p.z > 0.0 || q.z > 0.0) {
    let delta = q - p;
    let axis = delta / max(length(delta), 1e-6);
    // Clip against the receiving hemisphere before evaluating the integral.
    if (p.z < 0.0) {
      let denominator = max(q.z - p.z, 1e-6);
      p = (p * q.z - q * p.z) / denominator;
    }
    if (q.z < 0.0) {
      let denominator = max(p.z - q.z, 1e-6);
      q = (q * p.z - p * q.z) / denominator;
    }
    let l1 = dot(p, axis);
    let l2 = dot(q, axis);
    let closest = p - axis * l1;
    let raw_length = length(closest);
    let d = max(raw_length, 0.0001);
    result = (primitive_po(d, l2) - primitive_po(d, l1)) * closest.z
      + (primitive_wt(d, l2) - primitive_wt(d, l1)) * axis.z;
    result = max(result / PI, 0.0) * select(1.0, 0.0, raw_length <= 0.0001);
  }
  return result;
}

// ---------------------------------------------------------------------------
// LTC specular integral (tube-area-light.js tubeIntegral)
// ---------------------------------------------------------------------------

fn tube_integral(
  a: vec3<f32>,
  b: vec3<f32>,
  radius: f32,
  inverse: mat3x3<f32>,
  inverse_transpose: mat3x3<f32>,
) -> f32 {
  var p = a;
  var q = b;
  var result = 0.0;
  if (p.z > 0.0 || q.z > 0.0) {
    // Clip in the original frame as well as the transformed cosine frame.
    if (p.z < 0.0) {
      let denominator = max(q.z - p.z, 1e-6);
      p = (p * q.z - q * p.z) / denominator;
    }
    if (q.z < 0.0) {
      let denominator = max(p.z - q.z, 1e-6);
      q = (q * p.z - p * q.z) / denominator;
    }
    let perpendicular = cross(p, q);
    let width = perpendicular / max(length(perpendicular), 1e-6);
    let correction = 1.0 / max(length(inverse_transpose * width), 0.0001);
    result = clamp(cosine_line(inverse * p, inverse * q) * radius * correction, 0.0, 1.0);
  }
  return result;
}

fn wall_visible(camera_x: f32, world_x: f32) -> bool {
  return world_x * camera_x < 0.0 || abs(camera_x) < ROOM_HALF_WIDTH - 0.6;
}

// ---------------------------------------------------------------------------
// Material shading
// ---------------------------------------------------------------------------

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
  let a = roughness * roughness;
  let a2 = a * a;
  let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
  return a2 / max(PI * d * d, 1e-7);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
  let a = roughness * roughness;
  let k = a * 0.5;
  let gv = n_dot_v / max(n_dot_v * (1.0 - k) + k, 1e-7);
  let gl = n_dot_l / max(n_dot_l * (1.0 - k) + k, 1e-7);
  return gv * gl;
}

fn brdf_ggx(
  n: vec3<f32>,
  l: vec3<f32>,
  v: vec3<f32>,
  roughness: f32,
  f0: vec3<f32>,
) -> vec3<f32> {
  let h = normalize(l + v);
  let n_dot_l = clamp(dot(n, l), 0.0, 1.0);
  let n_dot_v = clamp(dot(n, v), 1e-4, 1.0);
  let n_dot_h = clamp(dot(n, h), 0.0, 1.0);
  let v_dot_h = clamp(dot(v, h), 0.0, 1.0);
  let d = distribution_ggx(n_dot_h, roughness);
  let g = geometry_smith(n_dot_v, n_dot_l, roughness);
  let f = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - v_dot_h, 5.0);
  return d * g * f / max(4.0 * n_dot_v * n_dot_l, 1e-6);
}

// ---------------------------------------------------------------------------
// Procedural textures
// ---------------------------------------------------------------------------

fn texture_repeat(tex: texture_2d<f32>, sampler_: sampler, uv: vec2<f32>) -> vec4<f32> {
  return textureSample(tex, sampler_, uv);
}

fn triplanar(
  tex: texture_2d<f32>,
  sampler_: sampler,
  scale: f32,
  position: vec3<f32>,
  normal: vec3<f32>,
) -> vec4<f32> {
  let weights = pow(abs(normal), vec3<f32>(4.0));
  let weights_sum = max(weights.x + weights.y + weights.z, 1e-5);
  let x = textureSample(tex, sampler_, position.zy * scale);
  let y = textureSample(tex, sampler_, position.xz * scale);
  let z = textureSample(tex, sampler_, position.xy * scale);
  return (x * weights.x + y * weights.y + z * weights.z) / weights_sum;
}

// three's bumpMap: perturb the normal from the height derivatives.
fn perturb_normal(
  surf_pos: vec3<f32>,
  n: vec3<f32>,
  height: f32,
  scale: f32,
) -> vec3<f32> {
  let sigma_x = dpdx(surf_pos);
  let sigma_y = dpdy(surf_pos);
  let r1 = cross(sigma_y, n);
  let r2 = cross(n, sigma_x);
  let det = dot(sigma_x, r1);
  let d_hdxy = vec2<f32>(dpdx(height), dpdy(height)) * scale;
  let grad = sign(det) * (d_hdxy.x * r1 + d_hdxy.y * r2);
  return normalize(abs(det) * n - grad);
}

// ---------------------------------------------------------------------------
// Hemisphere ambient
// ---------------------------------------------------------------------------

fn hemisphere(normal: vec3<f32>) -> vec3<f32> {
  // HemisphereLight("#a8b0c3", "#252a38", 0.055): three multiplies the mixed
  // colour by intensity, then the surface applies BRDF_Lambert.
  let sky = vec3<f32>(0.386, 0.432, 0.564);
  let ground = vec3<f32>(0.019, 0.024, 0.040);
  let weight = normal.y * 0.5 + 0.5;
  return mix(ground, sky, weight) * scene.lighting.x;
}

fn shade_tubes(
  world_position: vec3<f32>,
  normal_view: vec3<f32>,
  position_view: vec3<f32>,
  albedo: vec3<f32>,
  roughness: f32,
  metalness: f32,
) -> vec3<f32> {
  let N = normalize(normal_view);
  let V = normalize(-position_view);
  let specular_color = mix(vec3<f32>(0.04), albedo, metalness);
  let diffuse_contribution = albedo * (1.0 - metalness);

  // Shared per shading point: the tables and tangent frame do not depend on
  // the light. Thirty-two emitters still require only two table samples.
  var tangent = V - N * dot(V, N);
  let fallback = normalize(cross(select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(N.y) < 0.99), N));
  if (length(tangent) <= 1e-5) {
    tangent = fallback;
  }
  let T = normalize(tangent);
  let basis = transpose(mat3x3<f32>(T, cross(N, T), N));
  let uv = ltc_uv(N, V, roughness);
  let t1 = ltc_sample(ltc1_tex, uv);
  let t2 = ltc_sample(ltc2_tex, uv);
  let determinant = max(t1.x * t1.w - t1.y * t1.z, 1e-8);
  let inverse = mat3x3<f32>(
    vec3<f32>(t1.x, 0.0, t1.y),
    vec3<f32>(0.0, 1.0, 0.0),
    vec3<f32>(t1.z, 0.0, t1.w),
  );
  let inverse_transpose = mat3x3<f32>(
    vec3<f32>(t1.w, 0.0, -t1.z) / determinant,
    vec3<f32>(0.0, 1.0, 0.0),
    vec3<f32>(-t1.y, 0.0, t1.x) / determinant,
  );
  let fresnel = specular_color * t2.x + (vec3<f32>(1.0) - specular_color) * t2.y;

  var diffuse = vec3<f32>(0.0);
  var specular = vec3<f32>(0.0);
  let count = scene.tube_count.x;
  for (var i = 0u; i < 32u; i++) {
    if (i >= count) {
      break;
    }
    let light = scene.tubes[i];
    let start_view = (scene.view * vec4<f32>(light.start.xyz, 1.0)).xyz;
    let end_view = (scene.view * vec4<f32>(light.end.xyz, 1.0)).xyz;
    let a = basis * (start_view - position_view);
    let b = basis * (end_view - position_view);
    let diffuse_integral = clamp(cosine_line(a, b) * light.start.w, 0.0, 1.0);
    let specular_integral = tube_integral(a, b, light.start.w, inverse, inverse_transpose);
    diffuse += light.color.rgb * diffuse_contribution * diffuse_integral;
    specular += light.color.rgb * fresnel * specular_integral;
  }
  return diffuse + specular;
}
