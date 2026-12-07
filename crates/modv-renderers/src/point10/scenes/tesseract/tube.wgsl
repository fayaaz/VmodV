// The tesseract's phosphor tubes and machined fittings. Ports the materials of
// `08/sculpture.js` and the per-instance transforms of the same file.

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(0) @binding(1) var<uniform> material: MaterialUniform;
@group(0) @binding(2) var concrete_tex: texture_2d<f32>;
@group(0) @binding(3) var grain_tex: texture_2d<f32>;
@group(0) @binding(4) var ltc1_tex: texture_2d<f32>;
@group(0) @binding(5) var ltc2_tex: texture_2d<f32>;
@group(0) @binding(6) var linear_sampler: sampler;
@group(0) @binding(7) var clamp_sampler: sampler;

const TUBE_TRANSMISSION: f32 = 0.82;

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) world_normal: vec3<f32>,
  @location(2) radiance: vec3<f32>,
};

fn instance_matrix(m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32>, m3: vec4<f32>) -> mat4x4<f32> {
  return mat4x4<f32>(m0, m1, m2, m3);
}

fn emit(
  position: vec3<f32>,
  normal: vec3<f32>,
  model: mat4x4<f32>,
  radiance: vec3<f32>,
) -> VertexOutput {
  var out: VertexOutput;
  let world = model * vec4<f32>(position, 1.0);
  out.world_position = world.xyz;
  out.world_normal = normalize((model * vec4<f32>(normal, 0.0)).xyz);
  out.clip_position = scene.view_proj * world;
  out.radiance = radiance;
  return out;
}

@vertex
fn vs_tube(
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) m0: vec4<f32>,
  @location(4) m1: vec4<f32>,
  @location(5) m2: vec4<f32>,
  @location(6) m3: vec4<f32>,
  @location(7) radiance: vec3<f32>,
) -> VertexOutput {
  return emit(position, normal, instance_matrix(m0, m1, m2, m3), radiance);
}

@vertex
fn vs_fitting(
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
  @location(3) m0: vec4<f32>,
  @location(4) m1: vec4<f32>,
  @location(5) m2: vec4<f32>,
  @location(6) m3: vec4<f32>,
) -> VertexOutput {
  return emit(position, normal, instance_matrix(m0, m1, m2, m3), vec3<f32>(0.0));
}

@fragment
fn fs_sculpture(input: VertexOutput) -> @location(0) vec4<f32> {
  let world = input.world_position;
  let normal_world = normalize(input.world_normal);
  let albedo = material.base_color.rgb;
  let roughness = material.base_color.w;
  let metalness = material.params.x;
  let position_view = (scene.view * vec4<f32>(world, 1.0)).xyz;
  let normal_view = normalize((scene.view * vec4<f32>(normal_world, 0.0)).xyz);
  var color = hemisphere(normal_world);
  color += shade_tubes(
    world,
    normal_view,
    position_view,
    albedo,
    roughness,
    metalness,
  );
  color += input.radiance * TUBE_TRANSMISSION;
  return vec4<f32>(color, 1.0);
}
