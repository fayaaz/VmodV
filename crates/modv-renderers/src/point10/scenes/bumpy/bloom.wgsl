// --- shaders/bloomBlur.js ---------------------------------------------------

struct BloomUniforms {
  direction: vec2<f32>,
  texel_size: vec2<f32>,
  taps: u32,
  prefilter: f32,
  threshold: f32,
  pad: f32,
}

@group(0) @binding(0) var<uniform> bloom: BloomUniforms;
@group(0) @binding(1) var bloomInput: texture_2d<f32>;
@group(0) @binding(2) var bloomSampler: sampler;

fn gaussianPdf(x: f32, sigma: f32) -> f32 {
  return 0.39894 * exp(-0.5 * x * x / (sigma * sigma)) / sigma;
}

fn fetch(uv: vec2<f32>) -> vec3<f32> {
  var c = textureSampleLevel(bloomInput, bloomSampler, uv, 0.0).rgb;

  // One bad texel anywhere upstream would otherwise be smeared across a wider
  // block at each level of the chain and come back as a saturated rectangle.
  //
  // Written as a magnitude test rather than isnan/isinf on purpose: ANGLE warns
  // that under D3D11 it may treat those as unnecessary and compile them out,
  // which would leave the guard doing nothing on the drivers that need it most.
  // NaN fails every comparison, so it takes the false branch here too.
  c = mix(vec3<f32>(0.0), c, vec3<f32>(abs(c) < vec3<f32>(1e20)));
  if (bloom.prefilter > 0.5 && bloom.threshold > 0.0) {
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c *= smoothstep(bloom.threshold, bloom.threshold + bloom.threshold * 0.5 + 0.05, luma);
  }
  return c;
}

@fragment
fn bloom_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  // The target is half the source, so the uv comes from the target's texel
  // size (the uniform), not from the input's dimensions.
  let uv = frag_coord.xy * bloom.texel_size;
  let sigma = f32(bloom.taps) / 3.0;
  let weight = gaussianPdf(0.0, sigma);
  var sum = fetch(uv) * weight;
  var total = weight;

  for (var i = 1; i < 12; i++) {
    if (u32(i) >= bloom.taps) { break; }
    let x = f32(i);
    let w = gaussianPdf(x, sigma);
    let offset = bloom.direction * bloom.texel_size * x;
    sum += (fetch(uv + offset) + fetch(uv - offset)) * w;
    total += 2.0 * w;
  }

  return vec4<f32>(sum / total, 1.0);
}

