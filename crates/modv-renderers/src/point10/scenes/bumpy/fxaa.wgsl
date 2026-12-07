// --- shaders/fxaa.js -------------------------------------------------------

struct FxaaUniforms {
  fxaa: f32,
  pad0: f32,
  pad1: f32,
  pad2: f32,
}

@group(0) @binding(0) var<uniform> fxaaUniforms: FxaaUniforms;
@group(0) @binding(1) var fxaaInput: texture_2d<f32>;
@group(0) @binding(2) var fxaaSampler: sampler;

const LUMA = vec3<f32>(0.299, 0.587, 0.114);
const SPAN_MAX = 8.0;
const REDUCE_MUL = 0.125;
const REDUCE_MIN = 0.0078125;
const EDGE_THRESHOLD = 0.166;
const EDGE_THRESHOLD_MIN = 0.0833;

@fragment
fn fxaa_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = frag_coord.xy / vec2<f32>(textureDimensions(fxaaInput));
  let middle = textureSampleLevel(fxaaInput, fxaaSampler, uv, 0.0).rgb;

  if (fxaaUniforms.fxaa <= 0.0) {
    return vec4<f32>(middle, 1.0);
  }

  let texel = 1.0 / vec2<f32>(textureDimensions(fxaaInput));
  let nw = textureSampleLevel(fxaaInput, fxaaSampler, uv + vec2<f32>(-1.0, -1.0) * texel, 0.0).rgb;
  let ne = textureSampleLevel(fxaaInput, fxaaSampler, uv + vec2<f32>(1.0, -1.0) * texel, 0.0).rgb;
  let sw = textureSampleLevel(fxaaInput, fxaaSampler, uv + vec2<f32>(-1.0, 1.0) * texel, 0.0).rgb;
  let se = textureSampleLevel(fxaaInput, fxaaSampler, uv + vec2<f32>(1.0, 1.0) * texel, 0.0).rgb;

  let lNW = dot(nw, LUMA);
  let lNE = dot(ne, LUMA);
  let lSW = dot(sw, LUMA);
  let lSE = dot(se, LUMA);
  let lM = dot(middle, LUMA);

  let lMin = min(lM, min(min(lNW, lNE), min(lSW, lSE)));
  let lMax = max(lM, max(max(lNW, lNE), max(lSW, lSE)));
  if (lMax - lMin < max(EDGE_THRESHOLD_MIN, lMax * EDGE_THRESHOLD)) {
    return vec4<f32>(middle, 1.0);
  }

  var dir = vec2<f32>(
    -((lNW + lNE) - (lSW + lSE)),
    (lNW + lSW) - (lNE + lSE)
  );
  let reduce = max((lNW + lNE + lSW + lSE) * 0.25 * REDUCE_MUL, REDUCE_MIN);
  let scale = 1.0 / (min(abs(dir.x), abs(dir.y)) + reduce);
  dir = clamp(dir * scale, vec2<f32>(-SPAN_MAX), vec2<f32>(SPAN_MAX)) * texel;

  let inner = 0.5 * (
    textureSampleLevel(fxaaInput, fxaaSampler, uv + dir * (1.0 / 3.0 - 0.5), 0.0).rgb +
    textureSampleLevel(fxaaInput, fxaaSampler, uv + dir * (2.0 / 3.0 - 0.5), 0.0).rgb
  );
  let outer = inner * 0.5 + 0.25 * (
    textureSampleLevel(fxaaInput, fxaaSampler, uv + dir * -0.5, 0.0).rgb +
    textureSampleLevel(fxaaInput, fxaaSampler, uv + dir * 0.5, 0.0).rgb
  );

  let lOuter = dot(outer, LUMA);
  let aa = select(outer, inner, lOuter < lMin || lOuter > lMax);
  return vec4<f32>(mix(middle, aa, fxaaUniforms.fxaa), 1.0);
}
