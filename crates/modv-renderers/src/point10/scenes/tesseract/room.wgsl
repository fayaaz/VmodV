// Room shell and ceiling services. Ports the material graphs of
// `08/studio.js` and `08/ceiling.js`, and the tube/spot lighting setup.

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(0) @binding(1) var<uniform> material: MaterialUniform;
@group(0) @binding(2) var concrete_tex: texture_2d<f32>;
@group(0) @binding(3) var grain_tex: texture_2d<f32>;
@group(0) @binding(4) var ltc1_tex: texture_2d<f32>;
@group(0) @binding(5) var ltc2_tex: texture_2d<f32>;
@group(0) @binding(6) var linear_sampler: sampler;
@group(0) @binding(7) var clamp_sampler: sampler;

struct VertexInput {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
};

struct InstanceOffset {
  @location(3) offset: vec3<f32>,
};

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) world_position: vec3<f32>,
  @location(1) world_normal: vec3<f32>,
  @location(2) uv: vec2<f32>,
};

fn vertex_common(position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>) -> VertexOutput {
  var out: VertexOutput;
  out.world_position = position;
  out.world_normal = normal;
  out.uv = uv;
  out.clip_position = scene.view_proj * vec4<f32>(position, 1.0);
  return out;
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
  return vertex_common(input.position, input.normal, input.uv);
}

@vertex
fn vs_instanced(input: VertexInput, instance: InstanceOffset) -> VertexOutput {
  return vertex_common(input.position + instance.offset, input.normal, input.uv);
}

// ---------------------------------------------------------------------------
// Lighting
// ---------------------------------------------------------------------------

fn shade_spots(
  world_position: vec3<f32>,
  normal_world: vec3<f32>,
  albedo: vec3<f32>,
  roughness: f32,
  metalness: f32,
) -> vec3<f32> {
  let N = normalize(normal_world);
  let V = normalize(scene.camera_position.xyz - world_position);
  let specular_color = mix(vec3<f32>(0.04), albedo, metalness);
  let diffuse_contribution = albedo * (1.0 - metalness);
  var diffuse = vec3<f32>(0.0);
  var specular = vec3<f32>(0.0);
  for (var i = 0; i < 3; i++) {
    let position = scene.spot_positions[i].xyz;
    let direction = scene.spot_directions[i].xyz;
    let delta = position - world_position;
    let distance = length(delta);
    let L = delta / max(distance, 1e-4);
    // SpotLight(angle = PI*0.43, penumbra = 0.55, decay = 2, distance = 24).
    let angle = PI * 0.43;
    let cone_cos = cos(angle);
    let penumbra_cos = cos(angle * (1.0 - 0.55));
    let angle_cos = clamp(dot(-L, direction), -1.0, 1.0);
    let cone = smoothstep(cone_cos, penumbra_cos, angle_cos);
    let distance_attenuation = pow(
      clamp(1.0 - pow(distance / 24.0, 4.0), 0.0, 1.0),
      2.0,
    ) / max(distance * distance, 0.01);
    let irradiance = scene.spot_colors[i].rgb * cone * distance_attenuation;
    diffuse += irradiance * diffuse_contribution * RECIPROCAL_PI;
    specular += irradiance * brdf_ggx(N, L, V, roughness, specular_color);
  }
  return diffuse + specular;
}

// ---------------------------------------------------------------------------
// Fragment
// ---------------------------------------------------------------------------

@fragment
fn fs_room(input: VertexOutput) -> @location(0) vec4<f32> {
  let world = input.world_position;
  let normal_world = normalize(input.world_normal);
  let mode = material.params.y;
  let is_ceiling = material.params.z > 0.5;

  var albedo = material.base_color.rgb;
  var roughness = material.base_color.w;
  var metalness = material.params.x;
  var normal = normal_world;

  if (mode == 1.0) {
    // Floor: narrow expansion cuts across large concrete pours.
    let p = world.xz;
    let tile = p / 4.5;
    let cell = fract(tile);
    let edge = min(cell, vec2<f32>(1.0) - cell);
    let footprint = max(fwidth(tile), vec2<f32>(0.0001));
    let coverage = clamp((edge - vec2<f32>(0.0012)) / footprint + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let seam = coverage.x * coverage.y;
    let surface = textureSample(concrete_tex, linear_sampler, p * 0.045);
    albedo = material.base_color.rgb * (surface.r * 0.08 + 0.96) * (seam * 0.3 + 0.7);
    // Layered fractal wear only changes gloss; the normal stays smooth.
    let wear_noise = textureSample(concrete_tex, linear_sampler, p * 0.0225).a;
    let fine_wear = smoothstep(0.25, 0.75, textureSample(concrete_tex, linear_sampler, p * 0.09 + vec2<f32>(0.37)).a);
    let worn_patches = smoothstep(
      scene.floor.z,
      max(scene.floor.w, scene.floor.z + 0.0001),
      wear_noise * 0.8 + fine_wear * 0.2,
    );
    let patch_weight = worn_patches * (fine_wear * 0.2 + 0.22) / 0.42;
    let upper_roughness = max(scene.floor.y, scene.floor.x);
    roughness = clamp(
      roughness + patch_weight * (upper_roughness - roughness) + (1.0 - seam) * 0.08,
      scene.floor.x,
      upper_roughness,
    );
  } else if (mode == 2.0) {
    // Column: triplanar concrete plus formwork seams.
    let surface = triplanar(concrete_tex, linear_sampler, 0.15, world, normal);
    let formwork = fract(world.y * 0.82);
    let form_seam = smoothstep(0.002, 0.012, min(formwork, 1.0 - formwork));
    albedo = material.base_color.rgb * (surface.r * 0.45 + 0.72) * (form_seam * 0.12 + 0.88);
    roughness = surface.g * 0.22 + 0.62;
    normal = perturb_normal(world, normal, surface.b, 0.035);
  } else if (mode == 3.0) {
    // Wall: hide the wall the camera orbits outside of.
    if (!wall_visible(scene.camera_position.x, world.x)) {
      discard;
    }
    let grain = textureSample(grain_tex, linear_sampler, world.xy * 0.4);
    albedo = material.base_color.rgb * (grain.r * 0.25 + 0.75);
    normal = perturb_normal(world, normal, grain.r, 0.014);
  } else if (mode == 4.0) {
    let surface = textureSample(concrete_tex, linear_sampler, world.xz * 0.12);
    albedo = material.base_color.rgb * (surface.r * 0.4 + 0.75);
    normal = perturb_normal(
      world,
      normal,
      textureSample(concrete_tex, linear_sampler, world.xz * 0.5).b,
      0.4,
    );
  } else if (mode == 5.0) {
    let metal = triplanar(grain_tex, linear_sampler, 1.4, world, normal);
    albedo = material.base_color.rgb * (metal.r * 0.35 + 0.825);
    roughness = metal.r * 0.24 + 0.3;
    normal = perturb_normal(world, normal, metal.r, 0.06);
  } else if (mode == 6.0) {
    let wrapping = triplanar(concrete_tex, linear_sampler, 0.35, world, normal);
    albedo = material.base_color.rgb * (wrapping.r * 0.3 + 0.8);
    normal = perturb_normal(world, normal, wrapping.b, 0.24);
  }

  let position_view = (scene.view * vec4<f32>(world, 1.0)).xyz;
  let normal_view = normalize((scene.view * vec4<f32>(normal, 0.0)).xyz);
  var color = hemisphere(normal);
  if (is_ceiling) {
    color += shade_spots(world, normal, albedo, roughness, metalness);
  } else {
    color += shade_tubes(
      world,
      normal_view,
      position_view,
      albedo,
      roughness,
      metalness,
    );
  }
  return vec4<f32>(color, 1.0);
}
