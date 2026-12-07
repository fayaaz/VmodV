// Display grade: bloom add, vignette, ACES filmic tone map, sRGB transfer,
// contrast and saturation. Ports the `graded` chain in
// `08/post-processing.js`.

@group(0) @binding(0) var beauty: texture_2d<f32>;
@group(0) @binding(1) var glow: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> post: PostUniforms;

struct PostUniforms {
  resolution: vec4<f32>,
  camera: vec4<f32>,
  grade: vec4<f32>,
  params: vec4<f32>,
};

@fragment
fn fs_final(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy * post.resolution.zw;
  let base = textureSample(beauty, linear_sampler, uv).rgb;
  let bloom = textureSample(glow, linear_sampler, uv).rgb;
  var color = base + bloom;
  let vignette = 1.0
    - smoothstep(0.22, 0.75, length(uv - vec2<f32>(0.58, 0.48))) * post.grade.z;
  color *= vignette;
  color = aces_fitted(color * post.camera.z);
  color = linear_to_srgb(color);
  color = (color - vec3<f32>(0.16)) * post.grade.x + vec3<f32>(0.16);
  let l = luminance(color);
  color = mix(vec3<f32>(l), color, post.grade.y);
  return vec4<f32>(max(color, vec3<f32>(0.0)), 1.0);
}
