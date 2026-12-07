// Spore Grove particle sprites: the defocused bokeh sample and the tiny point
// cores (spores.js particle optics, spore-raster.js depth-aware composite).
//
// Every particle is drawn; the quads the upstream culling pass would reject
// collapse to a degenerate position, so the accepted set is unchanged. The
// single-pixel compute raster is replaced by additive one-pixel quads, which
// accumulate the same order-independent radiance.

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

struct SporeUniforms {
  clock: f32,
  delta: f32,
  wind: f32,
  diffusion_step: u32,
  count: u32,
  stride: u32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
  focus: f32,
  aperture: f32,
  pixel_world: f32,
  brightness: f32,
  pad0: f32,
  pad1: f32,
  key_position: vec4<f32>,
  blue_position: vec4<f32>,
  key_color: vec4<f32>,
  blue_color: vec4<f32>,
  key_direction: vec4<f32>,
  camera_position: vec4<f32>,
  view_proj: mat4x4<f32>,
  resolution: vec4<f32>,
  near_far: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sp: SporeUniforms;
@group(0) @binding(1) var grove_energy_tex: texture_3d<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;
@group(0) @binding(3) var scene_depth: texture_depth_2d;

fn hash_u32(value: u32) -> u32 {
  var x = value;
  x ^= x >> 16u;
  x *= 0x7feb352du;
  x ^= x >> 15u;
  x *= 0x846ca68bu;
  x ^= x >> 16u;
  return x;
}

fn hash(value: u32) -> f32 {
  return f32(hash_u32(value)) / 4294967296.0;
}

fn grove_emission(p: vec3<f32>) -> vec3<f32> {
  let coord = (p + vec3<f32>(3.0, 0.2, 3.0)) / vec3<f32>(6.0, 2.4, 6.0);
  // grove-light.js: irradiance = energy * glow * 5, where pad0 carries the
  // audio-reactive glow shared with the tissue material.
  return textureSampleLevel(grove_energy_tex, sprite_sampler, coord, 0).rgb * sp.pad0 * 5.0;
}

struct SpriteIn {
  @location(0) state: vec4<f32>,
  @location(1) flux: vec4<f32>,
}

struct SpriteOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) light: vec3<f32>,
  @location(1) alpha: f32,
  @location(2) corner: vec2<f32>,
  @location(3) view_z: f32,
}

struct Optics {
  light: vec3<f32>,
  size: f32,
  pixel: f32,
  blur: f32,
  footprint: f32,
  fade: f32,
  defocus: f32,
}

fn illuminate(center: vec3<f32>, position: vec3<f32>, tint: vec3<f32>, power: f32, spot: bool, view: vec3<f32>) -> vec3<f32> {
  let to_light = position - center;
  let d2 = max(dot(to_light, to_light), 0.12);
  let direction = normalize(to_light);
  let cosine = -dot(direction, view);
  let phase = (1.0 - 0.55 * 0.55) / pow(1.0 + 0.55 * 0.55 - cosine * 1.1, 1.5) * (1.0 / (4.0 * PI));
  var cone = 1.0;
  if (spot) {
    cone = smoothstep(0.58, 0.94, dot(-direction, sp.key_direction.xyz));
  }
  return tint * (power / d2) * phase * cone;
}

fn optics(center: vec3<f32>, seed: f32, age: f32, eye: vec3<f32>) -> Optics {
  let size = seed * seed * seed * 0.0016 + 0.00085;
  let distance = length(center - eye);
  let blur = min(max(abs(distance - sp.focus) - 0.45, 0.0) * sp.aperture, 0.065);
  let pixel = sp.pixel_world * distance / 4.7;
  let footprint = size + pixel + blur;
  let view = normalize(eye - center);
  var incident = illuminate(center, sp.key_position.xyz, sp.key_color.rgb, sp.key_color.w, true, view);
  incident += illuminate(center, sp.blue_position.xyz, sp.blue_color.rgb, sp.blue_color.w, false, view);
  incident += grove_emission(center) * (1.0 / (4.0 * PI));
  let population = min(1.0, 786432.0 / f32(sp.count));
  let light = incident * sp.brightness * population * 1.5;
  let fade = smoothstep(0.0, 0.18, age) * smoothstep(0.02, 0.12, center.y);
  let defocus = smoothstep(0.001, 0.012, blur);
  var out: Optics;
  out.light = light;
  out.size = size;
  out.pixel = pixel;
  out.blur = blur;
  out.footprint = footprint;
  out.fade = fade;
  out.defocus = defocus;
  return out;
}

fn corner_of(vertex: u32) -> vec2<f32> {
  let corners = array<vec2<f32>, 6>(
    vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
    vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5)
  );
  return corners[vertex];
}

@vertex
fn bokeh_vs(@builtin(vertex_index) vertex: u32, in: SpriteIn) -> SpriteOut {
  var out: SpriteOut;
  let id = u32(in.flux.y);
  let o = optics(in.state.xyz, hash(id + 113u), in.state.w, sp.camera_position.xyz);
  let clip = sp.view_proj * vec4<f32>(in.state.xyz, 1.0);
  let corner = corner_of(vertex);
  let offset = corner * o.footprint * vec2<f32>(sp.view_proj[0][0], sp.view_proj[1][1]);
  out.clip = vec4<f32>(clip.xy + offset, clip.z, clip.w);
  out.light = o.light;
  out.corner = corner;
  out.view_z = clip.w;
  let inside = clip.w > 0.0 && abs(clip.x) < clip.w * 1.06 && abs(clip.y) < clip.w * 1.06 && clip.z > 0.0 && clip.z < clip.w;
  let bokeh_sample = id % 16u == u32(hash(id / 16u) * 16.0);
  if (!inside || o.blur <= 0.001 || !bokeh_sample) {
    out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
  }
  // Everything except the disc: the disc depends on the interpolated corner
  // and must be evaluated per fragment (at the corners it is zero, so doing
  // it here would make every bokeh quad vanish).
  out.alpha = pow(o.size / o.footprint, 2.0) * o.fade * o.defocus * 8.0 * in.flux.x * 1.4;
  return out;
}

@vertex
fn point_vs(@builtin(vertex_index) vertex: u32, in: SpriteIn) -> SpriteOut {
  var out: SpriteOut;
  let id = u32(in.flux.y);
  let o = optics(in.state.xyz, hash(id + 113u), in.state.w, sp.camera_position.xyz);
  let clip = sp.view_proj * vec4<f32>(in.state.xyz, 1.0);
  let corner = corner_of(vertex);
  // Exactly one pixel: NDC spans 2 across the resolution, so the clip-space
  // half extent is clip.w / resolution. (Without the w the quad was a
  // fraction of a pixel and most cores missed every pixel centre.)
  let pixel_size = 2.0 * clip.w / sp.resolution.xy;
  out.clip = vec4<f32>(clip.xy + corner * pixel_size, clip.z, clip.w);
  out.light = o.light;
  out.corner = corner;
  out.view_z = clip.w;
  let inside = clip.w > 0.0 && abs(clip.x) < clip.w * 1.06 && abs(clip.y) < clip.w * 1.06 && clip.z > 0.0 && clip.z < clip.w;
  // spore-raster.js keeps a fixed 4,194,304-pixel radiance buffer: when the
  // drawing buffer is larger the raster shrinks and each core carries
  // `area / fullArea` of the flux. At or below that size the factor is one.
  let pixel_flux = min(1.0, 4194304.0 / (sp.resolution.x * sp.resolution.y));
  let alpha = min(pow(o.size / max(o.pixel, 1e-6), 2.0), 1.0) * 0.21 * o.fade * (1.0 - o.defocus) * in.flux.x * pixel_flux;
  let peak = max(max(o.light.r, o.light.g), o.light.b) * alpha;
  if (!inside || o.blur >= 0.012 || peak <= 0.0002) {
    out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    out.alpha = 0.0;
  } else {
    out.alpha = alpha;
  }
  return out;
}

fn view_depth(uv: vec2<f32>) -> f32 {
  let size = vec2<i32>(textureDimensions(scene_depth));
  let at = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(size));
  let d = textureLoad(scene_depth, min(at, size - vec2<i32>(1)), 0);
  return sp.near_far.x * sp.near_far.y / (sp.near_far.y - d * (sp.near_far.y - sp.near_far.x));
}

fn depth_occlusion(uv: vec2<f32>, view_z: f32) -> f32 {
  let surface = view_depth(uv);
  // view_depth and view_z are positive distances from the camera, so a
  // visible spore is in FRONT of the surface: surface - view_z > 0. The
  // background reads as the far plane, which keeps every spore against it.
  return smoothstep(0.0, 0.012, surface - view_z);
}

@fragment
fn bokeh_fs(in: SpriteOut) -> @location(0) vec4<f32> {
  // spores.js: the disc is a function of the sprite uv, i.e. of the
  // interpolated position inside the quad - never of a vertex corner.
  let disc = max(exp(-dot(in.corner, in.corner) * 2.0 * 2.0 * 5.0) - 0.0067, 0.0);
  // In a fragment stage `in.clip` is the framebuffer position in pixels,
  // so this is three.js `screenUV` (the origin is the top-left, matching
  // textureLoad row order).
  let uv = in.clip.xy / sp.resolution.xy;
  let occlusion = depth_occlusion(uv, in.view_z);
  let alpha = disc * in.alpha * occlusion;
  return vec4<f32>(in.light * alpha, alpha);
}

@fragment
fn point_fs(in: SpriteOut) -> @location(0) vec4<f32> {
  // spore-raster.js samples the scene depth at the spore's own pixel.
  let uv = in.clip.xy / sp.resolution.xy;
  let occlusion = depth_occlusion(uv, in.view_z);
  let alpha = in.alpha * occlusion;
  return vec4<f32>(in.light * alpha, alpha);
}
