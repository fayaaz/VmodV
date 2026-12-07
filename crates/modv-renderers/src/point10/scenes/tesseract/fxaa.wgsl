// FXAA on the graded display image (three's FXAANode equivalent).

@group(0) @binding(0) var display: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> post: PostUniforms;

struct PostUniforms {
  resolution: vec4<f32>,
  camera: vec4<f32>,
  grade: vec4<f32>,
  params: vec4<f32>,
};

fn luma(color: vec3<f32>) -> f32 {
  return dot(color, vec3<f32>(0.299, 0.587, 0.114));
}

fn sample_at(uv: vec2<f32>) -> vec3<f32> {
  return textureSample(display, linear_sampler, uv).rgb;
}

@fragment
fn fs_fxaa(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy * post.resolution.zw;
  let texel = post.resolution.zw;

  let rgb_m = sample_at(uv);
  let luma_m = luma(rgb_m);
  let luma_nw = luma(sample_at(uv + texel * vec2<f32>(-1.0, -1.0)));
  let luma_ne = luma(sample_at(uv + texel * vec2<f32>(1.0, -1.0)));
  let luma_sw = luma(sample_at(uv + texel * vec2<f32>(-1.0, 1.0)));
  let luma_se = luma(sample_at(uv + texel * vec2<f32>(1.0, 1.0)));

  let luma_min = min(luma_m, min(min(luma_nw, luma_ne), min(luma_sw, luma_se)));
  let luma_max = max(luma_m, max(max(luma_nw, luma_ne), max(luma_sw, luma_se)));

  var direction = vec2<f32>(
    -((luma_nw + luma_ne) - (luma_sw + luma_se)),
    (luma_nw + luma_sw) - (luma_ne + luma_se),
  );
  let dir_reduce = max((luma_nw + luma_ne + luma_sw + luma_se) * (0.25 * (1.0 / 8.0)), 1.0 / 128.0);
  let rcp_dir_min = 1.0 / (min(abs(direction.x), abs(direction.y)) + dir_reduce);
  direction = clamp(direction * rcp_dir_min, vec2<f32>(-8.0), vec2<f32>(8.0)) * texel;

  let rgb_a = 0.5 * (
    sample_at(uv + direction * (1.0 / 3.0 - 0.5))
      + sample_at(uv + direction * (2.0 / 3.0 - 0.5))
  );
  let rgb_b = rgb_a * 0.5 + 0.25 * (
    sample_at(uv + direction * -0.5) + sample_at(uv + direction * 0.5)
  );
  let luma_b = luma(rgb_b);
  if (luma_b < luma_min || luma_b > luma_max) {
    return vec4<f32>(rgb_a, 1.0);
  }
  return vec4<f32>(rgb_b, 1.0);
}
