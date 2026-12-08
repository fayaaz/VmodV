// Spore / Codevember 16 display pipeline.
//
// Direct WGSL translation of the ACTIVE display shaders in
// repo/shaders/pipeline/: dof.js, bloom.js, final.js, fxaa.js and copy.js.
// Nothing here is a stand-in: the DOF is the depth-aware thin-lens gather, the
// tonemap is AgX (not ACES), and the gather keeps the source's 128-sample loop.
//
// Pass order (Rust drives it):
//
//   DOF (only while aperture > 0):
//     fs_dof_prefilter   full-res HDR colour + depth -> half-res colour (rgb) + signed CoC (a)
//     fs_dof_tile        half-res CoC -> per tile: max |CoC| (r), max foreground blur (g)
//     fs_dof_dilate      tiles -> per tile: how far blur can reach (r)
//     fs_dof_gather      half-res colour + reach -> half-res blurred colour (rgb), foreground spread (a)
//     fs_dof_composite   full-res HDR colour + depth + blur -> full-res image
//     fs_dof_accumulate  optional: running mean over lens samples, also the gather/lens crossfade
//   Bloom (only while bloom_strength > 0):
//     fs_bloom_down x N  13-tap downsample; Karis average on the first level only
//     fs_bloom_up   x N  3x3 tent upsample of the lower level, added to the matching down level
//   fs_final             bloom mix, exposure, vignette, tonemap (AgX active), saturation,
//                        contrast, grain, dither, sRGB encode
//   fs_fxaa              FXAA on the display-encoded image (used when MSAA is off)
//   fs_copy              weighted copy (weight 1 is a plain copy; it is also the
//                        additive accumulation pass with one/one blending)
//
// Conventions
// -----------
// * WebGL's vUv is bottom-left; wgpu render targets are top-left. vs_fullscreen
//   therefore flips v, exactly like the other ported scenes. gl_FragCoord-based
//   reads use the same integer pixel in the colour and depth textures and the
//   tile partition is a whole-frame partition, so the flip changes nothing
//   there.
// * Every texture read is an explicit level-0 read (textureLoad or
//   textureSampleLevel). There are no mip chains and no implicit derivatives.
// * fs_final already encodes sRGB, so its target (and FXAA/copy's) is a plain
//   UNORM format (rgba8unorm or bgra8unorm), never a *_srgb format. HDR
//   intermediates are rgba16float.
//
// Scene defaults from 16/main.js (uniform values, not baked in):
//   exposure 0.95, bloom_strength 0.025, bloom_radius 0.85, vignette 0.35,
//   grain 0.025, aberration 0, saturation 1.45, contrast 1.08 (the microscope
//   look blends saturation toward 0 and contrast toward 1.30), tonemapper 0
//   (AgX), display_p3 0. DOF: aperture = 0.05 * focusBlur (default 0.5),
//   maxCoc = max(1, min(aperture * height, 0.02 * height)), density 0.6,
//   tile 8 half-res texels, reach = min(4, ceil(maxCoc / (2 * tile))).
//   max_samples is the gather cap: 128 is the full-quality setting this port
//   documents (the loop bound below); the upstream pass default is 64.
//
// ===========================================================================
// Group 0: uniform buffers. An entry point uses exactly one of them.
// ===========================================================================
// binding  struct                   entry points                    size
//   0      DofUniforms              fs_dof_prefilter, fs_dof_composite  32
//   1      DofTileUniforms          fs_dof_tile                        16
//   2      DofDilateUniforms        fs_dof_dilate                      16
//   3      DofGatherUniforms        fs_dof_gather                      32
//   4      DofAccumulateUniforms    fs_dof_accumulate                  16
//   5      BloomDownUniforms        fs_bloom_down                      16
//   6      BloomUpUniforms          fs_bloom_up                        16
//   7      FinalUniforms            fs_final                           64
//   8      CopyUniforms             fs_copy                            16
//
// DofUniforms (32 bytes):
//    0 camera_near f32   4 camera_far f32   8 focus f32 (world units)
//   12 aperture f32 (full-res pixels)      16 max_coc f32 (full-res pixels)
//   20..31 padding
// DofTileUniforms (16): 0 tile i32 (8), 4..15 padding
// DofDilateUniforms (16): 0 reach i32 (0..4), 4..15 padding
// DofGatherUniforms (32):
//    0 resolution vec2<f32> (FULL-res width, height: radius is in full-res px)
//    8 tile i32   12 max_samples i32   16 density f32   20..31 padding
// DofAccumulateUniforms (16): 0 weight f32, 4..15 padding
// BloomDownUniforms (16): 0 texel vec2<f32> (1/source size), 8 karis f32, 12 clamp_max f32
// BloomUpUniforms (16): 0 texel vec2<f32> (1/lower-level size), 8 radius f32, 12 padding
// CopyUniforms (16): 0 weight f32, 4..15 padding
//
// FinalUniforms (64 bytes):
//    0 exposure f32          4 bloom_strength f32    8 bloom_scale f32
//   12 vignette f32         16 grain f32            20 aberration f32
//   24 saturation f32       28 contrast f32         32 frame f32
//   36 display_p3 f32       40 clip_warning f32     44 camera_near f32
//   48 camera_far f32       52 is_ortho f32         56 tonemapper u32
//   60 debug_view i32
//   tonemapper: 0 AgX (active), 1 ACES, 2 neutral, 3 none.
//   debug_view: 0 beauty, 1 normals, 2 depth, 3 velocity, 4 untonemapped sRGB,
//               5 exposure check.
//
// ===========================================================================
// Group 1: textures and samplers. Fixed roles; a pass binds the ones it uses.
// ===========================================================================
// binding  name                 type               format / filtering
//   0      t_color              texture_2d<f32>    rgba16float, Linear, clamp
//   1      t_depth              texture_depth_2d  depth32float
//   2      t_half               texture_2d<f32>    rgba16float half-res, Linear, clamp
//                                                 rgb colour, a signed CoC in full-res px
//   3      t_tiles              texture_2d<f32>    rgba16float, Nearest, clamp
//                                                 r max |CoC|, g max foreground blur
//   4      t_reach              texture_2d<f32>    rgba16float, Nearest, clamp; r reach
//   5      t_blur               texture_2d<f32>    rgba16float half-res, Linear, clamp
//                                                 rgb gathered colour, a foreground spread
//   6      t_prev               texture_2d<f32>    rgba16float, Linear, clamp
//   7      t_current            texture_2d<f32>    rgba16float, Linear, clamp
//   8      t_input              texture_2d<f32>    bloom: rgba16float HDR;
//                                                 fxaa/copy: the display-encoded UNORM image
//   9      t_low                texture_2d<f32>    rgba16float, Linear, clamp
//  10      t_high               texture_2d<f32>    rgba16float, Linear, clamp
//  11      t_bloom              texture_2d<f32>    rgba16float, Linear, clamp
//  12      t_normal_velocity    texture_2d<f32>    rgba16float: xy octahedral normal, zw velocity
//  13      linear_sampler       sampler            Linear, ClampToEdge
//  14      nearest_sampler      sampler            Nearest, ClampToEdge (non-comparison)
//
// Entry points (all fragments take FullscreenOutput; draw three vertices):
//   vs_fullscreen      vertex, no bindings
//   fs_dof_prefilter    g0b0, g1b0 g1b1
//   fs_dof_tile         g0b1, g1b2
//   fs_dof_dilate       g0b2, g1b3
//   fs_dof_gather       g0b3, g1b2 g1b4 g1b13
//   fs_dof_composite    g0b0, g1b0 g1b1 g1b5 g1b13
//   fs_dof_accumulate   g0b4, g1b6 g1b7 g1b13
//   fs_bloom_down       g0b5, g1b8 g1b13
//   fs_bloom_up         g0b6, g1b9 g1b10 g1b13
//   fs_final            g0b7, g1b0 g1b1 g1b11 g1b12 g1b13 g1b14
//   fs_fxaa             g1b8 g1b13
//   fs_copy             g0b8, g1b8 g1b13

// ---------------------------------------------------------------------------
// Shared fullscreen vertex and helpers
// ---------------------------------------------------------------------------

struct FullscreenOutput {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex_index: u32) -> FullscreenOutput {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0),
    vec2<f32>(3.0, -1.0),
    vec2<f32>(-1.0, 3.0),
  );
  let p = positions[vertex_index];
  var result: FullscreenOutput;
  result.position = vec4<f32>(p, 0.0, 1.0);
  // WebGL vUv is bottom-up; wgpu targets are top-down.
  result.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  return result;
}

// GLSL `mod` (floor-based); WGSL `%` is a remainder. The frame counter is
// non-negative, but keeping the exact operation avoids depending on that.
fn glsl_mod(x: f32, y: f32) -> f32 {
  return x - y * floor(x / y);
}

fn interleaved_gradient(p: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

// Octahedral unit-vector decode (same as the GI pass and octahedral.js).
fn oct_decode(e: vec2<f32>) -> vec3<f32> {
  var n = vec3<f32>(e, 1.0 - abs(e.x) - abs(e.y));
  let t = max(-n.z, 0.0);
  n.x += select(t, -t, n.x >= 0.0);
  n.y += select(t, -t, n.y >= 0.0);
  return normalize(n);
}

// GLSL's smoothstep formula, spelled out so reversed edges are exact.
// WGSL's builtin does not define the low > high case that the vignette uses.
fn smoothstep_reversed(edge0: f32, edge1: f32, x: f32) -> f32 {
  let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
  return t * t * (3.0 - 2.0 * t);
}

// ---------------------------------------------------------------------------
// Depth of field (dof.js)
// ---------------------------------------------------------------------------

struct DofUniforms {
  camera_near: f32,
  camera_far: f32,
  focus: f32,
  aperture: f32,
  max_coc: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

struct DofTileUniforms {
  tile: i32,
  _pad0: i32,
  _pad1: i32,
  _pad2: i32,
};

struct DofDilateUniforms {
  reach: i32,
  _pad0: i32,
  _pad1: i32,
  _pad2: i32,
};

struct DofGatherUniforms {
  resolution: vec2<f32>,
  tile: i32,
  max_samples: i32,
  density: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

struct DofAccumulateUniforms {
  weight: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

@group(0) @binding(0) var<uniform> u_dof: DofUniforms;
@group(0) @binding(1) var<uniform> u_dof_tile: DofTileUniforms;
@group(0) @binding(2) var<uniform> u_dof_dilate: DofDilateUniforms;
@group(0) @binding(3) var<uniform> u_dof_gather: DofGatherUniforms;
@group(0) @binding(4) var<uniform> u_dof_accumulate: DofAccumulateUniforms;

@group(1) @binding(0) var t_color: texture_2d<f32>;
@group(1) @binding(1) var t_depth: texture_depth_2d;
@group(1) @binding(2) var t_half: texture_2d<f32>;
@group(1) @binding(3) var t_tiles: texture_2d<f32>;
@group(1) @binding(4) var t_reach: texture_2d<f32>;
@group(1) @binding(5) var t_blur: texture_2d<f32>;
@group(1) @binding(6) var t_prev: texture_2d<f32>;
@group(1) @binding(7) var t_current: texture_2d<f32>;
@group(1) @binding(8) var t_input: texture_2d<f32>;
@group(1) @binding(13) var linear_sampler: sampler;

// Perspective depth [0, 1] -> view-space distance. Same convention as the
// reference: depth 0 is the near plane.
fn dof_linear_depth(d: f32) -> f32 {
  return u_dof.camera_near * u_dof.camera_far
    / (u_dof.camera_far - d * (u_dof.camera_far - u_dof.camera_near));
}

// Signed thin-lens circle of confusion in full-res pixels: negative in front
// of the focus plane, positive behind it.
fn dof_coc_at(d: f32) -> f32 {
  return clamp(
    u_dof.aperture * (1.0 - u_dof.focus / dof_linear_depth(d)),
    -u_dof.max_coc,
    u_dof.max_coc,
  );
}

// Full res -> half res: average colour and the CoC of the nearest of the four
// texels, so a foreground edge keeps its blur.
@fragment
fn fs_dof_prefilter(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let p = vec2<i32>(in.position.xy) * 2;
  let size = vec2<i32>(textureDimensions(t_color)) - vec2<i32>(1);
  var color = vec3<f32>(0.0);
  var nearest = 1.0;
  for (var i = 0; i < 4; i++) {
    let q = min(p + vec2<i32>(i & 1, i >> 1), size);
    color += textureLoad(t_color, q, 0).rgb;
    nearest = min(nearest, textureLoad(t_depth, q, 0));
  }
  return vec4<f32>(color * 0.25, dof_coc_at(nearest));
}

// Half res -> tiles: the largest blur in the tile (r) and the largest
// foreground blur (g). Tiles are `tile` half-res texels square.
@fragment
fn fs_dof_tile(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let tile = u_dof_tile.tile;
  let p = vec2<i32>(in.position.xy) * tile;
  let size = vec2<i32>(textureDimensions(t_half)) - vec2<i32>(1);
  var max_abs = 0.0;
  var max_near = 0.0;
  for (var y = 0; y < 32; y++) {
    if (y >= tile) {
      break;
    }
    for (var x = 0; x < 32; x++) {
      if (x >= tile) {
        break;
      }
      let c = textureLoad(t_half, min(p + vec2<i32>(x, y), size), 0).a;
      max_abs = max(max_abs, abs(c));
      max_near = max(max_near, -c);
    }
  }
  return vec4<f32>(max_abs, max_near, 0.0, 1.0);
}

// How far blur can reach into each tile: its own, or foreground spreading
// from neighbours within `reach` tiles.
@fragment
fn fs_dof_dilate(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let p = vec2<i32>(in.position.xy);
  let size = vec2<i32>(textureDimensions(t_tiles)) - vec2<i32>(1);
  let reach = u_dof_dilate.reach;
  var r = textureLoad(t_tiles, p, 0).r;
  for (var y = -4; y <= 4; y++) {
    if (abs(y) > reach) {
      continue;
    }
    for (var x = -4; x <= 4; x++) {
      if (abs(x) > reach) {
        continue;
      }
      r = max(r, textureLoad(t_tiles, clamp(p + vec2<i32>(x, y), vec2<i32>(0), size), 0).g);
    }
  }
  return vec4<f32>(r, 0.0, 0.0, 1.0);
}

// Scatter-as-gather on a golden-angle disc sized to the tile's reach. A sample
// counts when its blur reaches this pixel; samples behind are limited to this
// pixel's blur, so foreground spreads over what is behind it and not the other
// way round. Alpha is how much foreground spread here.
@fragment
fn fs_dof_gather(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let p = vec2<i32>(in.position.xy);
  let center = textureLoad(t_half, p, 0);
  let c0 = center.a;
  let reach = textureLoad(t_reach, p / u_dof_gather.tile, 0).r;
  if (reach < 0.5) {
    return vec4<f32>(center.rgb, 0.0);
  }
  let n = clamp(i32(reach * reach * u_dof_gather.density), 8, u_dof_gather.max_samples);
  let rotation = fract(
    52.9829189 * fract(dot(in.position.xy, vec2<f32>(0.06711056, 0.00583715)))
  ) * 6.2831853;
  var sum = center.rgb;
  var total = 1.0;
  var front = 0.0;
  // 128 is the source's loop bound; `n` selects how many of them are used.
  for (var i = 0; i < 128; i++) {
    if (i >= n) {
      break;
    }
    let r = sqrt((f32(i) + 0.5) / f32(n)) * reach;
    let a = f32(i) * 2.399963229728653 + rotation;
    let uv = in.uv + vec2<f32>(cos(a), sin(a)) * r / u_dof_gather.resolution;
    let s = textureSampleLevel(t_half, linear_sampler, uv, 0.0);
    let spread = select(min(abs(s.a), abs(c0)), abs(s.a), s.a < c0);
    let w = clamp((spread - r) * 0.5 + 0.5, 0.0, 1.0) * step(0.5, spread);
    sum += s.rgb * w;
    total += w;
    if (s.a < c0 - 0.5 && abs(s.a) > abs(c0)) {
      front += w;
    }
  }
  return vec4<f32>(sum / total, clamp(front / total * 4.0, 0.0, 1.0));
}

// Full res: the sharp image where in focus, the half-res blur where not or
// where foreground spreads over it.
@fragment
fn fs_dof_composite(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let pixel = vec2<i32>(in.position.xy);
  let sharp = textureLoad(t_color, pixel, 0);
  let c0 = dof_coc_at(textureLoad(t_depth, pixel, 0));
  let blur = textureSampleLevel(t_blur, linear_sampler, in.uv, 0.0);
  let amount = max(smoothstep(0.5, 1.5, abs(c0)), blur.a);
  return vec4<f32>(mix(sharp.rgb, blur.rgb, amount), sharp.a);
}

// Running mean of the lens samples: prev + (cur - prev) / n, with weight 1/n.
// Also used as a plain crossfade between two images.
@fragment
fn fs_dof_accumulate(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let prev = textureSampleLevel(t_prev, linear_sampler, in.uv, 0.0);
  let current = textureSampleLevel(t_current, linear_sampler, in.uv, 0.0);
  return mix(prev, current, u_dof_accumulate.weight);
}

// ---------------------------------------------------------------------------
// Bloom (bloom.js): Jimenez-style 13-tap downsample and tent upsample
// ---------------------------------------------------------------------------

struct BloomDownUniforms {
  texel: vec2<f32>,
  karis: f32,
  clamp_max: f32,
};

struct BloomUpUniforms {
  texel: vec2<f32>,
  radius: f32,
  _pad0: f32,
};

@group(0) @binding(5) var<uniform> u_bloom_down: BloomDownUniforms;
@group(0) @binding(6) var<uniform> u_bloom_up: BloomUpUniforms;
@group(1) @binding(9) var t_low: texture_2d<f32>;
@group(1) @binding(10) var t_high: texture_2d<f32>;

fn bloom_tap(uv: vec2<f32>, offset: vec2<f32>, texel: vec2<f32>, clamp_max: f32) -> vec3<f32> {
  var c = textureSampleLevel(t_input, linear_sampler, uv + offset * texel, 0.0).rgb;
  c = max(c, vec3<f32>(0.0));
  return min(c, vec3<f32>(clamp_max));
}

fn karis_weight(c: vec3<f32>) -> f32 {
  return 1.0 / (1.0 + dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

@fragment
fn fs_bloom_down(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let uv = in.uv;
  let texel = u_bloom_down.texel;
  let clamp_max = u_bloom_down.clamp_max;

  let a = bloom_tap(uv, vec2<f32>(-2.0, 2.0), texel, clamp_max);
  let b = bloom_tap(uv, vec2<f32>(0.0, 2.0), texel, clamp_max);
  let c = bloom_tap(uv, vec2<f32>(2.0, 2.0), texel, clamp_max);
  let d = bloom_tap(uv, vec2<f32>(-2.0, 0.0), texel, clamp_max);
  let e = bloom_tap(uv, vec2<f32>(0.0), texel, clamp_max);
  let f = bloom_tap(uv, vec2<f32>(2.0, 0.0), texel, clamp_max);
  let g = bloom_tap(uv, vec2<f32>(-2.0, -2.0), texel, clamp_max);
  let h = bloom_tap(uv, vec2<f32>(0.0, -2.0), texel, clamp_max);
  let i = bloom_tap(uv, vec2<f32>(2.0, -2.0), texel, clamp_max);
  let j = bloom_tap(uv, vec2<f32>(-1.0, 1.0), texel, clamp_max);
  let k = bloom_tap(uv, vec2<f32>(1.0, 1.0), texel, clamp_max);
  let l = bloom_tap(uv, vec2<f32>(-1.0, -1.0), texel, clamp_max);
  let m = bloom_tap(uv, vec2<f32>(1.0, -1.0), texel, clamp_max);

  let g0 = (j + k + l + m) * 0.25;
  let g1 = (a + b + d + e) * 0.25;
  let g2 = (b + c + e + f) * 0.25;
  let g3 = (d + e + g + h) * 0.25;
  let g4 = (e + f + h + i) * 0.25;
  if (u_bloom_down.karis > 0.5) {
    let k0 = karis_weight(g0);
    let k1 = karis_weight(g1);
    let k2 = karis_weight(g2);
    let k3 = karis_weight(g3);
    let k4 = karis_weight(g4);
    let sum = g0 * k0 * 0.5 + (g1 * k1 + g2 * k2 + g3 * k3 + g4 * k4) * 0.125;
    let wsum = k0 * 0.5 + (k1 + k2 + k3 + k4) * 0.125;
    return vec4<f32>(sum / wsum, 1.0);
  }
  return vec4<f32>(g0 * 0.5 + (g1 + g2 + g3 + g4) * 0.125, 1.0);
}

// Adds the tent-filtered lower level (scaled by radius) to this level's
// downsample.
@fragment
fn fs_bloom_up(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let uv = in.uv;
  let texel = u_bloom_up.texel;
  var s = textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(-1.0, -1.0) * texel, 0.0).rgb;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(0.0, -1.0) * texel, 0.0).rgb * 2.0;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(1.0, -1.0) * texel, 0.0).rgb;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(-1.0, 0.0) * texel, 0.0).rgb * 2.0;
  s += textureSampleLevel(t_low, linear_sampler, uv, 0.0).rgb * 4.0;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(1.0, 0.0) * texel, 0.0).rgb * 2.0;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(-1.0, 1.0) * texel, 0.0).rgb;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(0.0, 1.0) * texel, 0.0).rgb * 2.0;
  s += textureSampleLevel(t_low, linear_sampler, uv + vec2<f32>(1.0, 1.0) * texel, 0.0).rgb;
  let high = textureSampleLevel(t_high, linear_sampler, uv, 0.0).rgb;
  return vec4<f32>(high + s / 16.0 * u_bloom_up.radius, 1.0);
}

// ---------------------------------------------------------------------------
// Final display grade (final.js)
// ---------------------------------------------------------------------------

struct FinalUniforms {
  exposure: f32,
  bloom_strength: f32,
  bloom_scale: f32,
  vignette: f32,
  grain: f32,
  aberration: f32,
  saturation: f32,
  contrast: f32,
  frame: f32,
  display_p3: f32,
  clip_warning: f32,
  camera_near: f32,
  camera_far: f32,
  is_ortho: f32,
  tonemapper: u32,
  debug_view: i32,
};

@group(0) @binding(7) var<uniform> u_final: FinalUniforms;
@group(1) @binding(11) var t_bloom: texture_2d<f32>;
@group(1) @binding(12) var t_normal_velocity: texture_2d<f32>;
@group(1) @binding(14) var nearest_sampler: sampler;

// Linear sRGB <-> linear Rec.2020 (D65), as in final.js.
const LINEAR_SRGB_TO_LINEAR_REC2020 = mat3x3<f32>(
  vec3<f32>(0.6274, 0.0691, 0.0164),
  vec3<f32>(0.3293, 0.9195, 0.0880),
  vec3<f32>(0.0433, 0.0113, 0.8956),
);
const LINEAR_REC2020_TO_LINEAR_SRGB = mat3x3<f32>(
  vec3<f32>(1.6605, -0.1246, -0.0182),
  vec3<f32>(-0.5876, 1.1329, -0.1006),
  vec3<f32>(-0.0728, -0.0083, 1.1187),
);
// Display P3 output (opt-in): linear Rec.2020 and linear sRGB to linear P3, D65.
const LINEAR_REC2020_TO_LINEAR_P3 = mat3x3<f32>(
  vec3<f32>(1.3435783, -0.0652975, 0.0028218),
  vec3<f32>(-0.2821797, 1.0757879, -0.0195985),
  vec3<f32>(-0.0613986, -0.0104905, 1.0167767),
);
const LINEAR_SRGB_TO_LINEAR_P3 = mat3x3<f32>(
  vec3<f32>(0.8224621, 0.0331941, 0.0170827),
  vec3<f32>(0.1775380, 0.9668058, 0.0723974),
  vec3<f32>(0.0, 0.0, 0.9105199),
);

fn agx_contrast(x: vec3<f32>) -> vec3<f32> {
  let x2 = x * x;
  let x4 = x2 * x2;
  return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x
    + 0.4298 * x2 + 0.1191 * x - vec3<f32>(0.00232);
}

// AgX up to its display-linear Rec.2020 result, before the gamut it is shown in.
fn agx_rec2020(color_in: vec3<f32>) -> vec3<f32> {
  const inset = mat3x3<f32>(
    vec3<f32>(0.856627153315983, 0.137318972929847, 0.11189821299995),
    vec3<f32>(0.0951212405381588, 0.761241990602591, 0.0767994186031903),
    vec3<f32>(0.0482516061458583, 0.101439036467562, 0.811302368396859),
  );
  const outset = mat3x3<f32>(
    vec3<f32>(1.1271005818144368, -0.1413297634984383, -0.14132976349843826),
    vec3<f32>(-0.11060664309660323, 1.157823702216272, -0.11060664309660294),
    vec3<f32>(-0.016493938717834573, -0.016493938717834257, 1.2519364065950405),
  );
  const min_ev: f32 = -12.47393;
  const max_ev: f32 = 4.026069;
  var color = inset * (LINEAR_SRGB_TO_LINEAR_REC2020 * color_in);
  color = clamp(
    (log2(max(color, vec3<f32>(1e-10))) - vec3<f32>(min_ev)) / vec3<f32>(max_ev - min_ev),
    vec3<f32>(0.0),
    vec3<f32>(1.0),
  );
  color = outset * agx_contrast(color);
  return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn agx(color: vec3<f32>) -> vec3<f32> {
  return clamp(LINEAR_REC2020_TO_LINEAR_SRGB * agx_rec2020(color), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn aces(color_in: vec3<f32>) -> vec3<f32> {
  const input_mat = mat3x3<f32>(
    vec3<f32>(0.59719, 0.07600, 0.02840),
    vec3<f32>(0.35458, 0.90834, 0.13383),
    vec3<f32>(0.04823, 0.01566, 0.83777),
  );
  const output_mat = mat3x3<f32>(
    vec3<f32>(1.60475, -0.10208, -0.00327),
    vec3<f32>(-0.53108, 1.10813, -0.07276),
    vec3<f32>(-0.07367, -0.00605, 1.07602),
  );
  let color = input_mat * (color_in / 0.6);
  let a = color * (color + 0.0245786) - 0.000090537;
  let b = color * (0.983729 * color + 0.4329510) + 0.238081;
  return clamp(output_mat * (a / b), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn neutral(color_in: vec3<f32>) -> vec3<f32> {
  const start: f32 = 0.76;
  const desaturation: f32 = 0.15;
  var color = color_in;
  let x = min(color.r, min(color.g, color.b));
  let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
  color -= vec3<f32>(offset);
  let peak = max(color.r, max(color.g, color.b));
  if (peak < start) {
    return color;
  }
  let d = 1.0 - start;
  let new_peak = 1.0 - d * d / (peak + d - start);
  color *= new_peak / peak;
  let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
  return mix(color, vec3<f32>(new_peak), g);
}

fn linear_to_srgb(c_in: vec3<f32>) -> vec3<f32> {
  let c = clamp(c_in, vec3<f32>(0.0), vec3<f32>(1.0));
  let high = pow(c, vec3<f32>(1.0 / 2.4)) * 1.055 - vec3<f32>(0.055);
  let low = c * 12.92;
  return select(high, low, c <= vec3<f32>(0.0031308));
}

fn final_linear_depth(d: f32) -> f32 {
  if (u_final.is_ortho > 0.5) {
    return u_final.camera_near + d * (u_final.camera_far - u_final.camera_near);
  }
  return u_final.camera_near * u_final.camera_far
    / (u_final.camera_far - d * (u_final.camera_far - u_final.camera_near));
}

@fragment
fn fs_final(in: FullscreenOutput) -> @location(0) vec4<f32> {
  if (u_final.debug_view == 1) {
    let nv = textureSampleLevel(t_normal_velocity, linear_sampler, in.uv, 0.0);
    // Depth sample levels are i32; colour textures take the f32 level above.
    let bg = step(1.0, textureSampleLevel(t_depth, nearest_sampler, in.uv, 0));
    return vec4<f32>(mix(oct_decode(nv.xy) * 0.5 + 0.5, vec3<f32>(0.0), vec3<f32>(bg)), 1.0);
  }
  if (u_final.debug_view == 2) {
    let z = final_linear_depth(textureSampleLevel(t_depth, nearest_sampler, in.uv, 0));
    let t = log2(z / u_final.camera_near) / log2(u_final.camera_far / u_final.camera_near);
    return vec4<f32>(vec3<f32>(1.0 - t), 1.0);
  }
  if (u_final.debug_view == 3) {
    let v = textureSampleLevel(t_normal_velocity, linear_sampler, in.uv, 0.0).zw;
    return vec4<f32>(abs(v) * 50.0, 0.0, 1.0);
  }
  if (u_final.debug_view == 4) {
    return vec4<f32>(linear_to_srgb(textureSampleLevel(t_color, linear_sampler, in.uv, 0.0).rgb), 1.0);
  }

  let centred = in.uv - vec2<f32>(0.5);
  var color: vec3<f32>;
  if (u_final.aberration > 0.0) {
    let o = centred * dot(centred, centred) * u_final.aberration * 0.05;
    color = vec3<f32>(
      textureSampleLevel(t_color, linear_sampler, in.uv - o, 0.0).r,
      textureSampleLevel(t_color, linear_sampler, in.uv, 0.0).g,
      textureSampleLevel(t_color, linear_sampler, in.uv + o, 0.0).b,
    );
  } else {
    color = textureSampleLevel(t_color, linear_sampler, in.uv, 0.0).rgb;
  }
  color = max(color, vec3<f32>(0.0));
  if (u_final.bloom_strength > 0.0) {
    color = mix(
      color,
      textureSampleLevel(t_bloom, linear_sampler, in.uv, 0.0).rgb * u_final.bloom_scale,
      u_final.bloom_strength,
    );
  }

  color *= u_final.exposure;
  if (u_final.vignette > 0.0) {
    let edge = length(centred) * 2.0;
    color *= mix(1.0, smoothstep_reversed(1.6, 0.3, edge), u_final.vignette);
  }

  // AgX is the active path; the others are kept as the source's branches.
  if (u_final.display_p3 > 0.5 && u_final.tonemapper == 0u) {
    color = clamp(LINEAR_REC2020_TO_LINEAR_P3 * agx_rec2020(color), vec3<f32>(0.0), vec3<f32>(1.0));
  } else if (u_final.tonemapper == 0u) {
    color = agx(color);
  } else if (u_final.tonemapper == 1u) {
    color = aces(color);
  } else if (u_final.tonemapper == 2u) {
    color = neutral(color);
  } else {
    color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
  }
  // The other tonemappers give sRGB colours: the same colours on a P3 canvas.
  if (u_final.display_p3 > 0.5 && u_final.tonemapper != 0u) {
    color = LINEAR_SRGB_TO_LINEAR_P3 * color;
  }

  var c = linear_to_srgb(color);
  let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
  c = mix(vec3<f32>(luma), c, u_final.saturation);
  c = (c - vec3<f32>(0.5)) * u_final.contrast + vec3<f32>(0.5);

  // Exposure check: red at clipping, yellow in the 0.90-0.96 target band.
  if (u_final.debug_view == 5) {
    let m = max(c.r, max(c.g, c.b));
    var v = vec3<f32>(luma);
    if (m >= 0.96) {
      v = vec3<f32>(1.0, 0.0, 0.0);
    } else if (m >= 0.9) {
      v = vec3<f32>(1.0, 0.85, 0.0);
    }
    return vec4<f32>(v, 1.0);
  }
  // Overlay on the beauty image: tint displayed luminance above 0.97 yellow.
  if (u_final.clip_warning > 0.5
    && dot(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(0.2126, 0.7152, 0.0722)) > 0.97) {
    return vec4<f32>(1.0, 0.85, 0.0, 1.0);
  }
  if (u_final.grain > 0.0) {
    let n = hash12(
      in.position.xy + vec2<f32>(
        glsl_mod(u_final.frame, 512.0) * 17.31,
        glsl_mod(u_final.frame, 509.0) * 7.77,
      )
    ) - 0.5;
    c += n * u_final.grain * (1.0 - 0.6 * abs(luma * 2.0 - 1.0));
  }
  c += vec3<f32>(
    (interleaved_gradient(in.position.xy + vec2<f32>(5.588238 * glsl_mod(u_final.frame, 64.0))) - 0.5)
      / 255.0
  );
  return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// ---------------------------------------------------------------------------
// FXAA (fxaa.js), on the display-encoded image
// ---------------------------------------------------------------------------

const FXAA_LUMA = vec3<f32>(0.299, 0.587, 0.114);
const FXAA_SPAN_MAX = 8.0;
const FXAA_REDUCE_MUL = 0.125;
const FXAA_REDUCE_MIN = 0.0078125;
const FXAA_EDGE_THRESHOLD = 0.166;
const FXAA_EDGE_THRESHOLD_MIN = 0.0833;

@fragment
fn fs_fxaa(in: FullscreenOutput) -> @location(0) vec4<f32> {
  let uv = in.uv;
  let texel = 1.0 / vec2<f32>(textureDimensions(t_input));
  let middle = textureSampleLevel(t_input, linear_sampler, uv, 0.0).rgb;
  let nw = textureSampleLevel(t_input, linear_sampler, uv + vec2<f32>(-1.0, -1.0) * texel, 0.0).rgb;
  let ne = textureSampleLevel(t_input, linear_sampler, uv + vec2<f32>(1.0, -1.0) * texel, 0.0).rgb;
  let sw = textureSampleLevel(t_input, linear_sampler, uv + vec2<f32>(-1.0, 1.0) * texel, 0.0).rgb;
  let se = textureSampleLevel(t_input, linear_sampler, uv + vec2<f32>(1.0, 1.0) * texel, 0.0).rgb;

  let l_nw = dot(nw, FXAA_LUMA);
  let l_ne = dot(ne, FXAA_LUMA);
  let l_sw = dot(sw, FXAA_LUMA);
  let l_se = dot(se, FXAA_LUMA);
  let l_m = dot(middle, FXAA_LUMA);
  let l_min = min(l_m, min(min(l_nw, l_ne), min(l_sw, l_se)));
  let l_max = max(l_m, max(max(l_nw, l_ne), max(l_sw, l_se)));
  if (l_max - l_min < max(FXAA_EDGE_THRESHOLD_MIN, l_max * FXAA_EDGE_THRESHOLD)) {
    return vec4<f32>(middle, 1.0);
  }

  var dir = vec2<f32>(
    -((l_nw + l_ne) - (l_sw + l_se)),
    (l_nw + l_sw) - (l_ne + l_se),
  );
  let reduce = max((l_nw + l_ne + l_sw + l_se) * 0.25 * FXAA_REDUCE_MUL, FXAA_REDUCE_MIN);
  let scale = 1.0 / (min(abs(dir.x), abs(dir.y)) + reduce);
  dir = clamp(dir * scale, vec2<f32>(-FXAA_SPAN_MAX), vec2<f32>(FXAA_SPAN_MAX)) * texel;

  let inner = 0.5 * (
    textureSampleLevel(t_input, linear_sampler, uv + dir * (1.0 / 3.0 - 0.5), 0.0).rgb
      + textureSampleLevel(t_input, linear_sampler, uv + dir * (2.0 / 3.0 - 0.5), 0.0).rgb
  );
  let outer = inner * 0.5 + 0.25 * (
    textureSampleLevel(t_input, linear_sampler, uv - dir * 0.5, 0.0).rgb
      + textureSampleLevel(t_input, linear_sampler, uv + dir * 0.5, 0.0).rgb
  );
  let l_outer = dot(outer, FXAA_LUMA);
  return vec4<f32>(select(outer, inner, l_outer < l_min || l_outer > l_max), 1.0);
}

// ---------------------------------------------------------------------------
// Weighted copy (copy.js): weight 1 is a plain copy; with one/one blending it
// is the additive accumulation pass.
// ---------------------------------------------------------------------------

struct CopyUniforms {
  weight: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
};

@group(0) @binding(8) var<uniform> u_copy: CopyUniforms;

@fragment
fn fs_copy(in: FullscreenOutput) -> @location(0) vec4<f32> {
  return textureSampleLevel(t_input, linear_sampler, in.uv, 0.0) * u_copy.weight;
}
