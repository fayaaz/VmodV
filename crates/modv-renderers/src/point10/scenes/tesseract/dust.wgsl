// Tube-irradiance cache and the dust particle simulation. Ports
// `08/tube-field.js` and `08/particles.js` (the compute half).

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

struct AirUniforms {
  step: f32,
  clock: f32,
  turbulence: f32,
  particle_count: f32,
};

@group(0) @binding(0) var<uniform> scene: SceneUniforms;
@group(0) @binding(1) var<uniform> air: AirUniforms;
@group(0) @binding(2) var<storage, read> seeds: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> state: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> velocity: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> air_velocity: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> light_field: array<f32>; // rgb per voxel

const FLOOR_Y: f32 = -3.0;
const CEILING_Y: f32 = 6.4;
const CEILING_FIXTURE_DEPTH: f32 = 1.15;
const DUST_HEIGHT: f32 = CEILING_Y - CEILING_FIXTURE_DEPTH - FLOOR_Y - 0.35;

const LIGHT_GRID: vec3<u32> = vec3<u32>(48u, 24u, 48u);
const LIGHT_GRID_SIZE: u32 = 48u * 24u * 48u;
const LIGHT_MIN: vec3<f32> = vec3<f32>(-8.5, -3.0, -8.5);
const LIGHT_MAX: vec3<f32> = vec3<f32>(8.5, 5.25, 9.5);
const DUST_LIGHT_FADE_START: f32 = 0.75;
const DUST_LIGHT_CUTOFF: f32 = 2.5;

const AIR_GRID: vec3<u32> = vec3<u32>(32u, 16u, 32u);
const AIR_MINIMUM: vec3<f32> = vec3<f32>(-8.5, -2.9, -8.4);
const AIR_EXTENT: vec3<f32> = vec3<f32>(17.0, 8.05, 17.8);

// One trilinear sample of the airflow velocity in world space.
fn air_sample(p: vec3<f32>) -> vec3<f32> {
  let scaled = clamp((p - AIR_MINIMUM) / AIR_EXTENT, vec3<f32>(0.0), vec3<f32>(1.0)) * vec3<f32>(AIR_GRID);
  let base = vec3<i32>(floor(scaled - vec3<f32>(0.5)));
  let f = scaled - vec3<f32>(0.5) - vec3<f32>(base);
  var result = vec3<f32>(0.0);
  for (var dz = 0; dz < 2; dz++) {
    for (var dy = 0; dy < 2; dy++) {
      for (var dx = 0; dx < 2; dx++) {
        let weight = select(1.0 - f.x, f.x, dx == 1)
          * select(1.0 - f.y, f.y, dy == 1)
          * select(1.0 - f.z, f.z, dz == 1);
        let cell = clamp(base + vec3<i32>(dx, dy, dz), vec3<i32>(0), vec3<i32>(AIR_GRID) - vec3<i32>(1));
        let index = u32(cell.x) + u32(cell.y) * AIR_GRID.x + u32(cell.z) * AIR_GRID.x * AIR_GRID.y;
        result += weight * air_velocity[index].xyz;
      }
    }
  }
  return result;
}

@compute @workgroup_size(64)
fn tube_irradiance(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= LIGHT_GRID_SIZE) {
    return;
  }
  let coord = vec3<u32>(
    index % LIGHT_GRID.x,
    (index / LIGHT_GRID.x) % LIGHT_GRID.y,
    index / (LIGHT_GRID.x * LIGHT_GRID.y),
  );
  let point = (vec3<f32>(coord) + vec3<f32>(0.5)) / vec3<f32>(LIGHT_GRID)
    * (LIGHT_MAX - LIGHT_MIN) + LIGHT_MIN;
  var result = vec3<f32>(0.0);
  let count = scene.tube_count.x;
  for (var i = 0u; i < 32u; i++) {
    if (i >= count) {
      break;
    }
    let source = scene.tubes[i].start;
    let end = scene.tubes[i].end;
    let energy = scene.tubes[i].color.rgb;
    if (dot(energy, vec3<f32>(1.0)) <= 0.0) {
      continue;
    }
    let segment = end.xyz - source.xyz;
    let segment_length = max(length(segment), 0.001);
    let axis = segment / segment_length;
    let q = point - source.xyz;
    let along = dot(q, axis);
    let remaining = segment_length - along;
    let distance2 = max(dot(q, q) - along * along, 0.0025);
    // Thin-cylinder solid angle, integrated along its complete length.
    let angle = max(
      along / sqrt(distance2 + along * along)
        + remaining / sqrt(distance2 + remaining * remaining),
      0.0,
    );
    let irradiance = source.w * 2.0 / sqrt(distance2) * angle / (4.0 * 3.141592653589793);
    let nearest = max(
      length(q - axis * clamp(along, 0.0, segment_length)) - source.w,
      0.0,
    );
    let local = 1.0 - smoothstep(DUST_LIGHT_FADE_START, DUST_LIGHT_CUTOFF, nearest);
    result += energy * irradiance * local;
  }
  light_field[index * 3u] = result.x;
  light_field[index * 3u + 1u] = result.y;
  light_field[index * 3u + 2u] = result.z;
}

@compute @workgroup_size(64)
fn dust_reset(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= u32(air.particle_count)) {
    return;
  }
  let seed = seeds[index];
  let phase = seed.w * 3.141592653589793 * 2.0;
  let position = vec3<f32>(
    seed.x * 16.0 - 8.0 + sin(air.clock * 0.12 + phase) * 0.3,
    fract(seed.y + air.clock * 0.0025 * (seed.w + 0.3)) * DUST_HEIGHT + FLOOR_Y + 0.18,
    seed.z * 17.0 - 8.0 + cos(air.clock * 0.09 + phase * 2.0) * 0.35,
  );
  state[index] = vec4<f32>(position, seed.w);
  velocity[index] = vec4<f32>(0.0);
}

@compute @workgroup_size(64)
fn dust_advect(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= u32(air.particle_count)) {
    return;
  }
  let particle = state[index];
  var position = particle.xyz;
  let settling = vec3<f32>(0.0, particle.w * -0.004, 0.0);
  let flow_target = air_sample(position) * scene.lighting.w + settling;
  let response = 1.0 - exp(-2.4 * air.step);
  var v = velocity[index].xyz;
  v += (flow_target - v) * response;
  position += v * air.step;
  let low = vec3<f32>(-8.35, FLOOR_Y + 0.12, -8.4);
  let extent = vec3<f32>(16.7, DUST_HEIGHT + 0.11, 17.8);
  position = fract((position - low) / extent) * extent + low;
  state[index] = vec4<f32>(position, particle.w);
  velocity[index] = vec4<f32>(v, 0.0);
}
