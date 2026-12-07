// Dust billboards. Ports the render half of `08/particles.js`: soft additive
// quads whose size, opacity and light come from the simulated state and the
// cached tube irradiance, depth-tested against both opaque passes.

struct TubeLight {
  start: vec4<f32>,
  end: vec4<f32>,
  color: vec4<f32>,
};

struct SceneUniforms {
  view_proj: mat4x4<f32>,
  view: mat4x4<f32>,
  projection: mat4x4<f32>,
  camera_position: vec4<f32>,
  resolution: vec4<f32>,
  time: vec4<f32>,
  floor: vec4<f32>,
  lighting: vec4<f32>,
  spot_positions: array<vec4<f32>, 3>,
  spot_directions: array<vec4<f32>, 3>,
  spot_colors: array<vec4<f32>, 3>,
  tube_count: vec4<u32>,
  tubes: array<TubeLight, 32>,
};

struct DustUniforms {
  brightness: f32,
  size: f32,
  near: f32,
  far: f32,
};

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(0) @binding(1) var<uniform> dust: DustUniforms;
@group(0) @binding(2) var<storage, read> state: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> light_field: array<f32>;
@group(0) @binding(4) var<storage, read> air_velocity: array<vec4<f32>>;
@group(0) @binding(5) var room_depth: texture_depth_2d;
@group(0) @binding(6) var neon_depth: texture_depth_2d;

const LIGHT_GRID: vec3<u32> = vec3<u32>(48u, 24u, 48u);
const LIGHT_MIN: vec3<f32> = vec3<f32>(-8.5, -3.0, -8.5);
const LIGHT_MAX: vec3<f32> = vec3<f32>(8.5, 5.25, 9.5);

fn light_sample(p: vec3<f32>) -> vec3<f32> {
  let scaled = clamp((p - LIGHT_MIN) / (LIGHT_MAX - LIGHT_MIN), vec3<f32>(0.0), vec3<f32>(1.0))
    * vec3<f32>(LIGHT_GRID);
  let base = vec3<i32>(floor(scaled - vec3<f32>(0.5)));
  let f = scaled - vec3<f32>(0.5) - vec3<f32>(base);
  var value = vec3<f32>(0.0);
  for (var dz = 0; dz < 2; dz++) {
    for (var dy = 0; dy < 2; dy++) {
      for (var dx = 0; dx < 2; dx++) {
        let weight = select(1.0 - f.x, f.x, dx == 1)
          * select(1.0 - f.y, f.y, dy == 1)
          * select(1.0 - f.z, f.z, dz == 1);
        let cell = clamp(base + vec3<i32>(dx, dy, dz), vec3<i32>(0), vec3<i32>(LIGHT_GRID) - vec3<i32>(1));
        let index = u32(cell.x) + u32(cell.y) * LIGHT_GRID.x + u32(cell.z) * LIGHT_GRID.x * LIGHT_GRID.y;
        value += weight * vec3<f32>(
          light_field[index * 3u],
          light_field[index * 3u + 1u],
          light_field[index * 3u + 2u],
        );
      }
    }
  }
  return value;
}

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) uv: vec2<f32>,
  @location(1) illumination: vec3<f32>,
  @location(2) view_z: f32,
  @location(3) coverage: f32,
};

@vertex
fn vs_dust(
  @location(0) corner: vec2<f32>,
  @location(1) uv: vec2<f32>,
  @builtin(instance_index) instance: u32,
) -> VertexOutput {
  var out: VertexOutput;
  let particle = state[instance];
  let center = particle.xyz;
  let view_center = (scene.view * vec4<f32>(center, 1.0)).xyz;
  let depth = max(-view_center.z, 0.1);
  let pixel_world = depth * 2.0
    / (scene.projection[1][1] * max(scene.resolution.y, 1.0));
  let diameter = (particle.w * 0.7 + 0.3) * dust.size;
  let rendered = max(diameter, pixel_world * 1.5);
  let illumination = light_sample(center);
  // Collapse unlit billboards before rasterisation.
  let scale = select(0.0, rendered, dot(illumination, vec3<f32>(1.0)) > 0.0);
  var view_position = view_center;
  view_position.x += corner.x * scale;
  view_position.y += corner.y * scale;
  out.clip_position = scene.projection * vec4<f32>(view_position, 1.0);
  out.uv = uv;
  out.illumination = illumination;
  out.view_z = view_position.z;
  out.coverage = (diameter / rendered) * (diameter / rendered);
  return out;
}

fn perspective_depth_to_view_z(depth: f32, near: f32, far: f32) -> f32 {
  return -near * far / (far - depth * (far - near));
}

@fragment
fn fs_dust(input: VertexOutput) -> @location(0) vec4<f32> {
  let r2 = pow(length(input.uv - vec2<f32>(0.5)) * 2.0, 2.0);
  let disc = exp(-3.0 * r2) * (1.0 - smoothstep(0.7, 1.0, r2));
  let screen_uv = input.clip_position.xy * scene.resolution.zw;
  let room_size = vec2<f32>(textureDimensions(room_depth));
  let neon_size = vec2<f32>(textureDimensions(neon_depth));
  let room = textureLoad(
    room_depth,
    vec2<i32>(clamp(screen_uv * room_size, vec2<f32>(0.0), room_size - vec2<f32>(1.0))),
    0,
  );
  let neon = textureLoad(
    neon_depth,
    vec2<i32>(clamp(screen_uv * neon_size, vec2<f32>(0.0), neon_size - vec2<f32>(1.0))),
    0,
  );
  let opaque_z = perspective_depth_to_view_z(min(room, neon), dust.near, dust.far);
  let visible = input.view_z >= opaque_z - 0.02;
  let opacity = input.coverage * disc * select(0.0, 1.0, visible);
  let color = input.illumination * dust.brightness;
  return vec4<f32>(color * opacity, opacity);
}
