// --- shaders/final.js + aberration.js ---------------------------------------

struct FinalUniforms {
  resolution_x: f32,
  resolution_y: f32,
  aberration: f32,
  bloom_strength: f32,
  bloom_radius: f32,
  vignette: f32,
  grain: f32,
  dither: f32,
  grain_frame: f32,
  tone_mapping: f32,
  exposure: f32,
  srgb_encode: u32,
}

@group(0) @binding(0) var<uniform> grade: FinalUniforms;
@group(0) @binding(1) var sceneMap: texture_2d<f32>;
@group(0) @binding(2) var bloom0: texture_2d<f32>;
@group(0) @binding(3) var bloom1: texture_2d<f32>;
@group(0) @binding(4) var bloom2: texture_2d<f32>;
@group(0) @binding(5) var bloom3: texture_2d<f32>;
@group(0) @binding(6) var bloom4: texture_2d<f32>;
@group(0) @binding(7) var gradeSampler: sampler;

fn RRTAndODTFit(v: vec3<f32>) -> vec3<f32> {
  let a = v * (v + 0.0245786) - 0.000090537;
  let b = v * (0.983729 * v + 0.4329510) + 0.238081;
  return a / b;
}

fn ACESFilmicToneMapping(colorIn: vec3<f32>) -> vec3<f32> {
  let ACESInputMat = mat3x3<f32>(
    vec3<f32>(0.59719, 0.07600, 0.02840),
    vec3<f32>(0.35458, 0.90834, 0.13383),
    vec3<f32>(0.04823, 0.01566, 0.83777)
  );
  let ACESOutputMat = mat3x3<f32>(
    vec3<f32>(1.60475, -0.10208, -0.00327),
    vec3<f32>(-0.53108, 1.10813, -0.07276),
    vec3<f32>(-0.07367, -0.00605, 1.07602)
  );
  var color = colorIn * grade.exposure / 0.6;
  color = ACESInputMat * color;
  color = RRTAndODTFit(color);
  color = ACESOutputMat * color;
  return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linearToSRGB(rgb: vec3<f32>) -> vec3<f32> {
  // Floored for the same reason the surface shaders floor theirs: pow() of a
  // negative is NaN, and the shading can legitimately go below zero.
  let value = max(rgb, vec3<f32>(0.0));
  return mix(
    pow(value, vec3<f32>(0.41666)) * 1.055 - vec3<f32>(0.055),
    value * 12.92,
    vec3<f32>(value <= vec3<f32>(0.0031308))
  );
}

fn interleavedGradient(p: vec2<f32>) -> f32 {
  return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// Grain must not come from the blue noise texture: it is a 64 pixel tile, and
// offsetting it a pixel a frame translates the field rigidly, so it reads as
// a fixed pattern sliding diagonally. Measured on a flat backdrop it
// correlated +0.32 with itself 64 pixels away. A hash of pixel and frame has
// no tile and no direction to travel in.
fn grainHash(vIn: vec3<u32>) -> u32 {
  var v = vIn * 1664525u + 1013904223u;
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  v ^= v >> vec3<u32>(16u);
  v.x += v.y * v.z;
  v.y += v.z * v.x;
  v.z += v.x * v.y;
  return v.x;
}

fn grainAt(p: vec2<f32>, frame: f32) -> f32 {
  let bits = grainHash(vec3<u32>(vec2<u32>(p), u32(frame)));
  return f32(bits & 0xFFFFFFu) / f32(0xFFFFFFu);
}

fn hash12(p: vec2<f32>) -> f32 {
  var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

fn brownConradyDistortion(uvIn: vec2<f32>, px: f32) -> vec2<f32> {
  var uv = uvIn * 2.0 - 1.0;
  let r2 = dot(uv, uv);
  let k = px * 2.0 / grade.resolution_y;
  uv *= 1.0 + k * r2 - 0.25 * k * r2 * r2;
  return uv * 0.5 + 0.5;
}

fn spectrumOffset(t: f32) -> vec3<f32> {
  let t0 = 3.0 * t - 1.5;
  return clamp(vec3<f32>(-t0, 1.0 - abs(t0), t0), vec3<f32>(0.0), vec3<f32>(1.0));
}

const ABERRATION_SAMPLES = 12;

fn aberrate(uv: vec2<f32>, frag: vec2<f32>) -> vec3<f32> {
  let stepsiz = 1.0 / f32(ABERRATION_SAMPLES - 1);
  var t = hash12(frag) * stepsiz;

  var sumcol = vec3<f32>(0.0);
  var sumw = vec3<f32>(0.0);

  for (var i = 0; i < ABERRATION_SAMPLES; i++) {
    let w = spectrumOffset(t);
    sumw += w;
    let px = mix(-grade.aberration, grade.aberration, t);
    let duv = clamp(brownConradyDistortion(uv, px), vec2<f32>(0.0), vec2<f32>(1.0));
    sumcol += w * textureSampleLevel(sceneMap, gradeSampler, duv, 0.0).rgb;
    t += stepsiz;
  }

  return sumcol / sumw;
}

fn bloomFactor(factor: f32) -> f32 {
  return mix(factor, 1.2 - factor, grade.bloom_radius);
}

@fragment
fn final_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let resolution = vec2<f32>(grade.resolution_x, grade.resolution_y);
  let uv = frag_coord.xy / resolution;

  var color = textureSampleLevel(sceneMap, gradeSampler, uv, 0.0).rgb;
  if (grade.aberration > 0.0) {
    color = aberrate(uv, frag_coord.xy);
  }

  if (grade.bloom_strength > 0.0) {
    var b = bloomFactor(1.0) * textureSampleLevel(bloom0, gradeSampler, uv, 0.0).rgb;
    b += bloomFactor(0.8) * textureSampleLevel(bloom1, gradeSampler, uv, 0.0).rgb;
    b += bloomFactor(0.6) * textureSampleLevel(bloom2, gradeSampler, uv, 0.0).rgb;
    b += bloomFactor(0.4) * textureSampleLevel(bloom3, gradeSampler, uv, 0.0).rgb;
    b += bloomFactor(0.2) * textureSampleLevel(bloom4, gradeSampler, uv, 0.0).rgb;
    color += (b / 3.0) * grade.bloom_strength;
  }

  // the vignette the original demo drew into its background sphere, except it
  // now covers the whole frame and is resolution independent
  if (grade.vignette > 0.0) {
    let edge = length(uv - 0.5) * 2.0;
    color *= mix(1.0, smoothstep(1.5, 0.35, edge), grade.vignette);
  }

  var graded = select(
    clamp(color * grade.exposure, vec3<f32>(0.0), vec3<f32>(1.0)),
    ACESFilmicToneMapping(color),
    grade.tone_mapping > 0.0
  );

  if (grade.srgb_encode != 0u) {
    graded = linearToSRGB(graded);
  }

  // film grain, then a dither to keep the gradient off the 8 bit banding
  graded += grade.grain * (grainAt(frag_coord.xy, grade.grain_frame) - 0.5);
  graded += (interleavedGradient(frag_coord.xy) - 0.5) * grade.dither / 255.0;

  return vec4<f32>(graded, 1.0);
}

