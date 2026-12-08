// Spore / Codevember 16: atmosphere, halo and airborne dust.
//
// Direct WGSL port of 16/atmosphere.js and the halo in 16/main.js:534-594.
// The source's WebGL clip conventions are adapted exactly to wgpu: texture UVs
// start at the top-left, and clip/depth z is in [0, 1]. All colour targets are
// linear HDR (rgba16float); depth and shadow textures are depth32float.
//
// Fullscreen entry points (three-vertex draw, no vertex buffer):
//   vs_fullscreen + fs_march     48-step half-resolution scattering march.
//   vs_fullscreen + fs_rays      40-sample half-resolution god rays.
//   vs_fullscreen + fs_upsample  3x3 depth-aware scatter upsample/composite.
//   vs_fullscreen + fs_halo      background-only warm colony halo.
//   vs_fullscreen + fs_copy      linear HDR copy used by after-focus dust.
//
// Point sprites are six-vertex instanced quads (wgpu has no gl_PointSize):
//   vs_dust  + fs_dust    30000 instances, seed.xyz in [-4,4], seed.w in [0,1).
//   vs_bokeh + fs_bokeh    1400 instances, seed.xyz in [-7,7], seed.w in [0,1).
// @location(0) is an instance-stepped vec4<f32> seed. The quad expansion is
// exactly the requested point diameter in pixels. Draw dust and bokeh with
// additive one/one colour and alpha blending, no depth test/write; the fragment
// shader performs the source's manual scene-depth rejection.
//
// Bindings (group 0; passes only need the resources they statically use):
//   0 uniform AtmosphereUniforms (432 bytes)
//   1 shadow_map: texture_depth_2d
//   2 shadow_sampler: sampler_comparison, Linear, LessEqual, clamp-to-edge
//   3 scene_depth: texture_depth_2d
//   4 scatter_map: texture_2d<f32>, half-res rgba16float, nearest
//   5 rays_map: texture_2d<f32>, half-res rgba16float, linear
//   6 hdr_map: texture_2d<f32>, full-res rgba16float, linear
//   7 linear_sampler: sampler, Linear, clamp-to-edge
//   8 nearest_sampler: sampler, Nearest, clamp-to-edge

struct AtmosphereUniforms {
  // Inverse camera projection and camera world matrix (column-major).
  projection_inverse: mat4x4<f32>,
  camera_world: mat4x4<f32>,
  // World -> key-light clip, using the same wgpu projection as the shadow pass.
  shadow_matrix: mat4x4<f32>,
  // Camera projection * view for dust vertices.
  view_projection: mat4x4<f32>,

  camera_position: vec4<f32>, // xyz eye, w unused
  light_direction: vec4<f32>, // xyz normalised direction toward key, w shadowEnabled
  centre: vec4<f32>,          // xyz colony centre, w beamRadius (default 1.4)
  beam_centre: vec4<f32>,     // xyz centre + beamOffset, w time in seconds
  beam_color: vec4<f32>,      // rgb linear (default 1,.9,.75), w 1.1 * API beam
  resolution: vec4<f32>,      // full width, height, 1 / width, 1 / height
  lens: vec4<f32>,            // pixelScale, focus, lensBlur, lensFocus
  lighting: vec4<f32>,        // .01 * API haze, sun, ray multiplier, 2.5 * API dust
  sun_uv: vec4<f32>,          // sun UV x/y, full width / height aspect, unused
  halo: vec4<f32>,            // centre UV x/y, screen radius, strength
  halo_color: vec4<f32>,      // rgb = API halo colour * .012, w unused
};

@group(0) @binding(0) var<uniform> u: AtmosphereUniforms;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;
@group(0) @binding(3) var scene_depth: texture_depth_2d;
@group(0) @binding(4) var scatter_map: texture_2d<f32>;
@group(0) @binding(5) var rays_map: texture_2d<f32>;
@group(0) @binding(6) var hdr_map: texture_2d<f32>;
@group(0) @binding(7) var linear_sampler: sampler;
@group(0) @binding(8) var nearest_sampler: sampler;

const DUST_COUNT: u32 = 30000u;
const BOKEH_COUNT: u32 = 1400u;
const DUST_BOX: f32 = 4.0;
const BOKEH_BOX: f32 = 7.0;
const MARCH_STEPS: u32 = 48u;
const RAY_SAMPLES: u32 = 40u;

struct FullscreenOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex: u32) -> FullscreenOutput {
  let positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0),
  );
  let p = positions[vertex];
  var out: FullscreenOutput;
  out.position = vec4<f32>(p, 0.0, 1.0);
  // wgpu samples render targets from their top-left, unlike WebGL's vUv.
  out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return out;
}

fn interleaved_gradient(p: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

fn depth_at(uv: vec2<f32>) -> f32 {
  let texel = vec2i(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * u.resolution.xy);
  return textureLoad(scene_depth, min(texel, vec2i(u.resolution.xy) - vec2i(1)), 0);
}

fn world_at(uv: vec2<f32>, depth: f32) -> vec3<f32> {
  let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
  let v = u.projection_inverse * vec4<f32>(ndc, 1.0);
  return (u.camera_world * vec4<f32>(v.xyz / v.w, 1.0)).xyz;
}

// shadowGLSL: one is lit, zero is in the key light's shadow. Past the shadow
// far plane the reference clamps to the far plane; outside its xy footprint
// nothing casts. wgpu already supplies z in [0,1], so only xy need remapping.
fn key_light(p: vec3<f32>) -> f32 {
  if (u.light_direction.w < 0.5) {
    return 1.0;
  }
  let sc = u.shadow_matrix * vec4<f32>(p, 1.0);
  let ndc = sc.xyz / sc.w;
  let c = vec3<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5, ndc.z);
  if (c.z < 0.0 || any(c.xy < vec2<f32>(0.0)) || any(c.xy > vec2<f32>(1.0))) {
    return 1.0;
  }
  return textureSampleCompareLevel(
    shadow_map,
    shadow_sampler,
    c.xy,
    min(c.z, 1.0) - 0.002,
  );
}

// beamGLSL: soft Gaussian cylinder, downstream fade and two axial streak terms.
fn beam_weight(q: vec3<f32>, light: vec3<f32>, radius: f32) -> f32 {
  let along = dot(q, light);
  let across = q - along * light;
  let d2 = dot(across, across) / (radius * radius);
  let axis = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(light.y) < 0.95);
  let e1 = normalize(cross(light, axis));
  let e2 = cross(light, e1);
  let across_u = dot(across, e1);
  let across_v = dot(across, e2);
  let streaks = 0.75
    + 0.25 * sin(across_u * 3.7 + 1.3) * sin(across_v * 2.9 + 0.4)
    + 0.12 * sin(across_u * 9.1 + across_v * 4.3);
  return exp(-d2 * 1.6)
    * (0.08 + 0.92 * smoothstep(-3.5, 3.0, along))
    * streaks;
}

// marchFragment. High quality is exactly 48 jittered steps. The beam and haze
// uniform values already carry the source CPU-side 1.1 and .01 multipliers.
@fragment
fn fs_march(input: FullscreenOutput) -> @location(0) vec4<f32> {
  let depth = depth_at(input.uv);
  let far = world_at(input.uv, min(depth, 0.9999));
  let rd = normalize(far - u.camera_position.xyz);
  let scene_dist = distance(far, u.camera_position.xyz);
  let tc = dot(u.centre.xyz - u.camera_position.xyz, rd);
  let t0 = max(0.0, tc - 9.0);
  let t1 = min(scene_dist, max(tc, 0.0) + 9.0);
  let dt = max(t1 - t0, 0.0) / f32(MARCH_STEPS);
  let jitter = interleaved_gradient(input.position.xy);
  var lit = vec2<f32>(0.0);

  for (var i = 0u; i < MARCH_STEPS; i++) {
    let p = u.camera_position.xyz + rd * (t0 + (f32(i) + jitter) * dt);
    let q = p - u.centre.xyz;
    let density = vec2<f32>(
      u.beam_color.w * beam_weight(p - u.beam_centre.xyz, u.light_direction.xyz, u.centre.w),
      u.lighting.x * exp(-dot(q, q) / 30.0),
    );
    if (density.x + density.y > 0.002) {
      lit += density * key_light(p);
    }
  }
  lit *= dt;

  let g = 0.75;
  let mu = dot(rd, u.light_direction.xyz);
  let hg = (1.0 - g * g)
    / pow(1.0 + g * g - 2.0 * g * mu, 1.5)
    / (4.0 * 3.14159);
  return vec4<f32>(
    lit.x * (0.08 + 0.45 * hg) + lit.y * (0.08 + 0.12 * hg),
    min(scene_dist, 100.0),
    0.0,
    1.0,
  );
}

fn ray_source(uv: vec2<f32>) -> f32 {
  if (depth_at(uv) < 0.9999) {
    return 0.0;
  }
  let d = (uv - u.sun_uv.xy) * vec2<f32>(u.sun_uv.z, 1.0);
  return exp(-dot(d, d) * 3.0);
}

// raysFragment: exactly 40 decayed, jittered samples toward the projected key.
@fragment
fn fs_rays(input: FullscreenOutput) -> @location(0) vec4<f32> {
  let delta = (u.sun_uv.xy - input.uv) * 0.85 / f32(RAY_SAMPLES);
  let jitter = interleaved_gradient(input.position.xy);
  var uv = input.uv + delta * jitter;
  var sum = 0.0;
  var decay = 1.0;
  for (var i = 0u; i < RAY_SAMPLES; i++) {
    sum += ray_source(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0))) * decay;
    decay *= 0.96;
    uv += delta;
  }
  return vec4<f32>(sum / f32(RAY_SAMPLES), 0.0, 0.0, 1.0);
}

// upsampleFragment: all nine neighbouring half-res texels participate in the
// spatial/depth weights; no bilateral terms are dropped.
@fragment
fn fs_upsample(input: FullscreenOutput) -> @location(0) vec4<f32> {
  let c = textureSampleLevel(hdr_map, linear_sampler, input.uv, 0.0);
  let depth = depth_at(input.uv);
  let far = world_at(input.uv, min(depth, 0.9999));
  let d = min(distance(far, u.camera_position.xyz), 100.0);
  let size = vec2<f32>(textureDimensions(scatter_map));
  let st = input.uv * size - vec2<f32>(0.5);
  let base = floor(input.uv * size);
  var sum = 0.0;
  var weight_sum = 0.0;

  for (var y = -1; y <= 1; y++) {
    for (var x = -1; x <= 1; x++) {
      let o = vec2<f32>(f32(x), f32(y));
      let r = st - base - o;
      let texel = vec2<i32>(clamp(base + o, vec2<f32>(0.0), size - vec2<f32>(1.0)));
      let s = textureLoad(scatter_map, texel, 0).rg;
      let w = exp(-dot(r, r) * 0.9) * exp(-abs(s.g - d) / (0.02 * d + 0.01));
      sum += s.r * w;
      weight_sum += w;
    }
  }

  var scatter = textureSampleLevel(scatter_map, nearest_sampler, input.uv, 0.0).r;
  if (weight_sum > 1e-5) {
    scatter = sum / weight_sum;
  }
  let rd = normalize(far - u.camera_position.xyz);
  let toward_light = max(dot(rd, u.light_direction.xyz), 0.0);
  var glow = 0.0;
  if (depth >= 0.9999) {
    glow = u.lighting.y * (pow(toward_light, 80.0) * 1.2 + pow(toward_light, 8.0) * 0.04);
  }
  let rays = u.lighting.z * textureSampleLevel(rays_map, linear_sampler, input.uv, 0.0).r;
  return vec4<f32>(c.rgb + u.beam_color.rgb * (scatter + glow + rays), c.a);
}

// main.js halo: applied only where nothing was drawn. The host computes centre
// by projecting the colony and radius = 1.15 / (distance * tan(fovY / 2));
// halo_color already includes the source's .012 multiplier.
@fragment
fn fs_halo(input: FullscreenOutput) -> @location(0) vec4<f32> {
  let c = textureSampleLevel(hdr_map, linear_sampler, input.uv, 0.0);
  let bg = step(0.99999, depth_at(input.uv));
  let d = (input.uv - u.halo.xy) * vec2<f32>(u.sun_uv.z, 1.0) / u.halo.z;
  let d2 = dot(d, d);
  let g = exp(-d2 * 0.9) * 0.7 + exp(-d2 * 0.35) * 0.12;
  return vec4<f32>(c.rgb + bg * u.halo_color.rgb * g * u.halo.w, c.a);
}

@fragment
fn fs_copy(input: FullscreenOutput) -> @location(0) vec4<f32> {
  return textureSampleLevel(hdr_map, linear_sampler, input.uv, 0.0);
}

fn quad_corner(vertex: u32) -> vec2<f32> {
  let corners = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(1.0, -1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, 1.0),
  );
  return corners[vertex];
}

fn positive_mod(p: vec3<f32>, divisor: vec3<f32>) -> vec3<f32> {
  return p - divisor * floor(p / divisor);
}

struct DustVertexOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) glow: f32,
  @location(1) soft: f32,
  @location(2) point_coord: vec2<f32>,
};

// dustVertex common body. `bokeh` selects the source's #ifdef BOKEH branches;
// the two public entry points below keep both paths explicit for Rust.
fn dust_vertex(seed: vec4<f32>, vertex: u32, box: f32, bokeh: bool) -> DustVertexOutput {
  var p = seed.xyz + vec3<f32>(0.035, 0.012, -0.02) * u.beam_centre.w;
  p += 0.12 * vec3<f32>(
    sin(u.beam_centre.w * 0.31 + seed.w * 6.3),
    sin(u.beam_centre.w * 0.23 + seed.w * 9.1),
    sin(u.beam_centre.w * 0.27 + seed.w * 4.7),
  );
  p = positive_mod(p + vec3<f32>(box), vec3<f32>(2.0 * box)) - vec3<f32>(box) + u.centre.xyz;

  let in_beam = beam_weight(p - u.beam_centre.xyz, u.light_direction.xyz, u.centre.w);
  let lit = key_light(p);
  let glint = 0.35 + 0.65 * pow(
    0.5 + 0.5 * sin(u.beam_centre.w * (1.5 + seed.w * 3.0) + seed.w * 40.0),
    6.0,
  );
  var glow = (0.012 + in_beam * lit * glint) * (0.4 + 0.6 * fract(seed.w * 13.7));
  let clip = u.view_projection * vec4<f32>(p, 1.0);
  let dist = distance(p, u.camera_position.xyz);
  let coc = abs(dist - u.lens.y) / dist * 2.0;
  let lens_coc = 2.0 * u.lens.z * abs(1.0 - u.lens.w / dist);

  var size: f32;
  var point_limit: vec2<f32>;
  var soft: f32;
  if (bokeh) {
    size = (1.5 + 2.0 * fract(seed.w * 7.1)) * u.lens.x / dist
      + coc * u.lens.x * 0.09 + lens_coc;
    point_limit = vec2<f32>(2.0, 140.0);
    soft = 1.0;
    glow *= 2.5 / max(1.0, size * 0.25);
  } else {
    size = (0.6 + 0.8 * fract(seed.w * 7.1)) * u.lens.x / dist
      + coc * u.lens.x * 0.02 + lens_coc;
    point_limit = vec2<f32>(1.0, 64.0);
    soft = clamp(size / 3.0, 0.0, 1.0);
    glow /= max(1.0, size * size / 4.0);
  }

  let point_size = clamp(size, point_limit.x, point_limit.y);
  let corner = quad_corner(vertex);
  var out: DustVertexOutput;
  // A point of diameter S spans S / resolution in NDC half-extents after the
  // usual factor of two cancels; multiply by clip.w to do this before divide.
  out.position = vec4<f32>(
    clip.xy + corner * point_size * clip.w * u.resolution.zw,
    clip.z,
    clip.w,
  );
  out.glow = glow;
  out.soft = soft;
  out.point_coord = corner * 0.5 + vec2<f32>(0.5);
  return out;
}

@vertex
fn vs_dust(
  @location(0) seed: vec4<f32>,
  @builtin(vertex_index) vertex: u32,
) -> DustVertexOutput {
  return dust_vertex(seed, vertex, DUST_BOX, false);
}

@vertex
fn vs_bokeh(
  @location(0) seed: vec4<f32>,
  @builtin(vertex_index) vertex: u32,
) -> DustVertexOutput {
  return dust_vertex(seed, vertex, BOKEH_BOX, true);
}

fn dust_fragment(input: DustVertexOutput, bokeh: bool) -> vec4<f32> {
  let resolution = vec2<i32>(u.resolution.xy);
  let pixel = clamp(vec2<i32>(input.position.xy), vec2<i32>(0), resolution - vec2<i32>(1));
  let scene = textureLoad(scene_depth, pixel, 0);
  if (input.position.z > scene) {
    discard;
  }
  let d = input.point_coord * 2.0 - vec2<f32>(1.0);
  let r2 = dot(d, d);
  if (r2 > 1.0) {
    discard;
  }

  var a: f32;
  if (bokeh) {
    let r = sqrt(r2);
    a = (1.0 - smoothstep(0.82, 1.0, r))
      * (0.75 + 0.25 * smoothstep(0.4, 0.92, r));
  } else {
    a = mix(1.0 - smoothstep(0.3, 1.0, r2), 1.0 - r2, input.soft);
  }
  return vec4<f32>(u.beam_color.rgb * input.glow * a * u.lighting.w, 0.0);
}

@fragment
fn fs_dust(input: DustVertexOutput) -> @location(0) vec4<f32> {
  return dust_fragment(input, false);
}

@fragment
fn fs_bokeh(input: DustVertexOutput) -> @location(0) vec4<f32> {
  return dust_fragment(input, true);
}

// Rust upload reminders for values computed on the CPU in atmosphere.js:
//   lens.x = height * .004 / tan(fovYRadians / 2)
//   lens.y = distance(cameraPosition, colonyCentre)
//   lens.z = dustAfterFocus ? aperture * height : 0
//   lens.w = lens focus distance
//   lighting.z = API rays * API beam * smoothstep(.1,.5,facing)
//                * (1 - smoothstep(1.5,3,max(abs(sunNdc.x),abs(sunNdc.y))))
// Project sun/halo NDC to these top-left UVs as (x*.5+.5, .5-y*.5).
