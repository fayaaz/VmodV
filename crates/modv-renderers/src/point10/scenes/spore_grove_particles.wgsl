// Spore Grove particle simulation.
//
// Port of mrdoob's MIT-licensed Codevember 2026 / 16 "Spore" GPU spores
// (spores.js, air-field.js, canopy-surface.js, spatial-grid.js) to WGSL
// compute. The TSL `hash(uint)` is replaced by a PCG-style 32-bit hash with
// the same uniform distribution and stable per-particle seeds.
// Audio is additive: the shared speed field gains a bass pressure wave from
// the grove centre, a mid vertical wave and treble swirl.

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;
const CAP_WAVE_SCALE: f32 = 0.42;
const CANOPY_EXTENT: f32 = 2.4;
const GRID_SIZE: u32 = 12u;
const GRID_CELL: f32 = 0.55;
const GRID_ORIGIN: f32 = -3.3;
const AIR_NX: u32 = 96u;
const AIR_NY: u32 = 56u;
const AIR_NZ: u32 = 96u;
const AIR_ORIGIN: vec3<f32> = vec3<f32>(-5.0, -0.2, -5.0);
const AIR_EXTENT: vec3<f32> = vec3<f32>(10.0, 5.6, 10.0);

struct SporeUniforms {
  clock: f32,
  delta: f32,
  wind: f32,
  diffusion_step: u32,
  count: u32,
  stride: u32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
  focus: f32,
  aperture: f32,
  pixel_world: f32,
  brightness: f32,
  pad0: f32,
  pad1: f32,
  key_position: vec4<f32>,
  blue_position: vec4<f32>,
  key_color: vec4<f32>,
  blue_color: vec4<f32>,
  key_direction: vec4<f32>,
  camera_position: vec4<f32>,
  view_proj: mat4x4<f32>,
  resolution: vec4<f32>,
  near_far: vec4<f32>,
}

@group(0) @binding(0) var<uniform> sp: SporeUniforms;
@group(0) @binding(1) var<storage, read> world: WorldData;
@group(0) @binding(2) var<storage, read_write> air: array<vec4<f32>>;
@group(0) @binding(3) var canopy_tex: texture_2d_array<f32>;
@group(0) @binding(4) var canopy_sampler: sampler;
@group(0) @binding(5) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> velocities: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> instances: array<vec4<f32>>;

fn hash_u32(value: u32) -> u32 {
  var x = value;
  x ^= x >> 16u;
  x *= 0x7feb352du;
  x ^= x >> 15u;
  x *= 0x846ca68bu;
  x ^= x >> 16u;
  return x;
}

fn hash(value: u32) -> f32 {
  return f32(hash_u32(value)) / 4294967296.0;
}

fn hash3(value: u32) -> vec3<f32> {
  return vec3<f32>(hash(value), hash(value ^ 3812015801u), hash(value ^ 958282119u));
}

// One vec4-padded block for the static grove data. Array indices are packed
// four to a vec4 so the Rust upload and the shader agree on 16-byte elements.
struct WorldData {
  counts: array<vec4<u32>, 36>,
  indices: array<vec4<u32>, 576>,
  obstacles: array<vec4<f32>, 25>,
  stipes: array<vec4<f32>, 25>,
  sources: array<vec4<f32>, 256>,
  seeds: array<vec4<f32>, 64>,
  emitters: array<vec4<u32>, 64>,
}

fn cell_count(cell: u32) -> u32 {
  var packed = world.counts[cell / 4u];
  return packed[cell % 4u];
}

fn cell_index(cell: u32, slot: u32) -> u32 {
  let at = cell * sp.stride + slot;
  var packed = world.indices[at / 4u];
  return packed[at % 4u];
}

fn emitter_id(slot: u32) -> u32 {
  var packed = world.emitters[slot / 4u];
  return packed[slot % 4u];
}

fn emitter_seed(slot: u32) -> f32 {
  var packed = world.seeds[slot / 4u];
  return packed[slot % 4u];
}

fn bounds_at(cap: vec4<f32>, offset: vec2<f32>, layer: u32) -> vec4<f32> {
  let uv = offset / vec2<f32>(cap.w, cap.w * 0.91) / CANOPY_EXTENT + 0.5;
  return textureSampleLevel(canopy_tex, canopy_sampler, uv, i32(layer), 0.0);
}

// air-field.js: ambientAir — the curl of an analytic multiscale potential.
fn ambient_air(p: vec3<f32>, t: f32, wind: f32) -> vec3<f32> {
  let q = p * 2.8 + vec3<f32>(t * 0.10, t * -0.045, t * 0.06);
  let b = vec3<f32>(
    cos(q.y + cos(q.x)) + sin(q.z) * cos(q.x + cos(q.z)),
    cos(q.z + cos(q.y)) + sin(q.x) * cos(q.y + cos(q.x)),
    cos(q.x + cos(q.z)) + sin(q.y) * cos(q.z + cos(q.y))
  );
  let k = p * 9.0 + vec3<f32>(t * 0.31, t * -0.23, t * 0.17);
  let small = vec3<f32>(cos(k.y) * sin(k.z), cos(k.z) * sin(k.x), cos(k.x) * sin(k.y));
  let drift = vec3<f32>(0.035 + 0.022 * sin(t * 0.17), 0.008 + 0.018 * sin(t * 0.13 + p.x * 1.5), 0.025 * sin(t * 0.11));
  // Audio perturbs the wind itself, not just one particle's path: a bass
  // pressure wave radiates from the grove centre, a mid wave rolls
  // vertically and treble adds a small rotational turbulence. Every spore
  // samples this shared field, so the whole cloud moves coherently.
  let radial = p.xz;
  let radial_dir = radial / max(length(radial), 0.001);
  let pressure = sin(length(radial) * 9.0 - t * 6.0) * sp.bass * 0.06;
  let vertical_wave = sin(p.y * 7.0 - t * 4.0) * sp.mid * 0.03;
  let swirl = vec3<f32>(-radial_dir.y, 0.0, radial_dir.x) * sp.treble * 0.025;
  let audio = vec3<f32>(radial_dir.x, 0.0, radial_dir.y) * pressure
    + vec3<f32>(0.0, vertical_wave, 0.0) + swirl;
  return (drift + b * 0.085 + small * 0.043 + audio) * wind;
}

@compute @workgroup_size(64)
fn air_main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let index = gid.x;
  if (index >= AIR_NX * AIR_NY * AIR_NZ) {
    return;
  }
  let x = index % AIR_NX;
  let y = (index / AIR_NX) % AIR_NY;
  let z = index / (AIR_NX * AIR_NY);
  let p = (vec3<f32>(f32(x), f32(y), f32(z)) + 0.5) / vec3<f32>(f32(AIR_NX), f32(AIR_NY), f32(AIR_NZ)) * AIR_EXTENT + AIR_ORIGIN;
  let velocity = ambient_air(p, sp.clock, sp.wind);
  var correction = vec3<f32>(0.0);
  let cell = vec2<u32>(clamp(vec2<i32>(floor((p.xz - vec2<f32>(GRID_ORIGIN)) / GRID_CELL)), vec2<i32>(0), vec2<i32>(i32(GRID_SIZE) - 1)));
  let cell_id = cell.y * GRID_SIZE + cell.x;
  let count = cell_count(cell_id);
  for (var i = 0u; i < count; i++) {
    let id = cell_index(cell_id, i);
    let cap = world.obstacles[id];
    let shape = world.stipes[id].xy;
    let offset = p.xz - cap.xz;
    let bounds = bounds_at(cap, offset, id);
    let middle = cap.y + (bounds.x + bounds.y) * 0.5;
    let half_height = (bounds.x - bounds.y) * 0.5;
    let radial_distance = length(offset / vec2<f32>(1.0, 0.91)) - cap.w * 1.12;
    let dy = p.y - middle;
    let vertical = abs(dy) - half_height;
    let radial = max((bounds.w - 1.0) * cap.w, radial_distance);
    let side = smoothstep(-0.10, 0.10, radial - vertical);
    let radial_normal = offset / max(length(offset), 0.001);
    let cap_normal = mix(vec3<f32>(0.0, select(-1.0, 1.0, dy >= 0.0), 0.0), vec3<f32>(radial_normal.x, 0.0, radial_normal.y), side);
    let normal = cap_normal / max(length(cap_normal), 0.001);
    let influence = pow(1.0 - smoothstep(0.0, 0.20, max(radial, vertical)), 2.0);
    correction += normal * max(-dot(velocity, normal), 0.0) * influence * 0.65;

    let height = clamp((p.y - 0.015) / (cap.y - cap.w * 0.1), 0.0, 1.0);
    let center = vec2<f32>(
      cap.x - shape.y + shape.y * height * height + sin(height * PI) * 0.027,
      cap.z + sin(height * PI) * 0.035
    );
    let radius = cap.w * (0.155 + exp(-height * 9.0) * 0.070 + sin(height * 5.0 + shape.x) * 0.018 + pow(height, 8.0) * 0.080);
    let delta = p.xz - center;
    let distance = length(delta);
    let stem_normal = vec3<f32>(delta.x, 0.0, delta.y) / max(distance, 0.001);
    let end_distance = max(-p.y, p.y - (cap.y - cap.w * 0.18));
    let stem_influence = pow(1.0 - smoothstep(0.0, 0.20, max(distance - radius, end_distance)), 2.0);
    correction += stem_normal * max(-dot(velocity, stem_normal), 0.0) * stem_influence * 0.65;
  }
  correction *= 0.11 / max(length(correction), 0.11);
  air[index] = vec4<f32>(velocity + correction, 1.0);
}

fn air_sample(p: vec3<f32>) -> vec3<f32> {
  let coord = (p - AIR_ORIGIN) / AIR_EXTENT * vec3<f32>(f32(AIR_NX), f32(AIR_NY), f32(AIR_NZ)) - 0.5;
  let base = vec3<i32>(floor(coord));
  let f = fract(coord);
  var sum = vec3<f32>(0.0);
  for (var k = 0; k < 8; k++) {
    let offset = vec3<i32>(k & 1, (k >> 1) & 1, (k >> 2) & 1);
    let at = clamp(base + offset, vec3<i32>(0), vec3<i32>(i32(AIR_NX) - 1, i32(AIR_NY) - 1, i32(AIR_NZ) - 1));
    let weight = select(1.0 - f, f, offset != vec3<i32>(0));
    let w = weight.x * weight.y * weight.z;
    let i = u32(at.z) * AIR_NX * AIR_NY + u32(at.y) * AIR_NX + u32(at.x);
    sum += air[i].xyz * w;
  }
  return sum;
}

fn emit(index: u32, source: vec4<f32>, shape_seed: f32, layer: u32) -> vec3<f32> {
  let birth = index ^ (sp.diffusion_step * 747796405u);
  let r = sqrt(hash(birth) * 0.80 + 0.06);
  let a = hash(birth ^ 2891336453u) * TAU;
  let wave = (sin(a * 5.0 + shape_seed) * 0.065 + sin(a * 9.0 + shape_seed * 0.3) * 0.023 + sin(a * 3.0 + shape_seed * 0.8) * 0.092) * CAP_WAVE_SCALE;
  let radius = source.w * (wave * r * r + 1.0);
  let x = cos(a) * r * radius;
  let z = sin(a) * r * radius * 0.91;
  let bounds = bounds_at(source, vec2<f32>(x, z), layer);
  let y = source.y + bounds.y - 0.004;
  return vec3<f32>(source.x + x, y, source.z + z);
}

fn disperse(index: u32, step: f32, salt: u32) -> vec3<f32> {
  let key = index ^ (salt * 1597334677u);
  let random = hash3(key) - 0.5;
  return random * sqrt(step * 0.00007 * 12.0) * sp.wind;
}

@compute @workgroup_size(128)
fn spore_main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let index = gid.x;
  if (index >= sp.count) {
    return;
  }
  let p = positions[index];
  let v = velocities[index];
  let seed = hash(index + 113u);
  let source_index = index % 256u;
  let source = world.sources[source_index];
  let shape_seed = emitter_seed(source_index);
  let production = hash(index + 1987u) * 0.35 + 0.65;
  let settle = hash(index + 857u) * 0.042 + 0.028;

  var pp = p;
  var vv = v;
  if (pp.w == 0.0) {
    pp = vec4<f32>(emit(index, source, shape_seed, emitter_id(source_index)), 0.001);
    vv = vec4<f32>(0.0, -settle, 0.0, production);
    let age = hash(index + 671u) * 5.0;
    let step = age / 24.0;
    for (var i = 0u; i < 24u; i++) {
      let air_velocity = air_sample(pp.xyz);
      pp = vec4<f32>(pp.xyz + (air_velocity - vec3<f32>(0.0, settle, 0.0)) * step + disperse(index, step, i + 311u), pp.w);
    }
    pp.w += age;
  }
  let previous = pp.xyz;
  let cell = vec2<u32>(clamp(vec2<i32>(floor((pp.xz - vec2<f32>(GRID_ORIGIN)) / GRID_CELL)), vec2<i32>(0), vec2<i32>(i32(GRID_SIZE) - 1)));
  let cell_id = cell.y * GRID_SIZE + cell.x;
  let cell_count_value = cell_count(cell_id);

  // The shared field already carries the audio perturbation of the wind.
  let flow = air_sample(pp.xyz);
  let desired = flow - vec3<f32>(0.0, settle, 0.0);
  vv = vec4<f32>(vv.xyz + (desired - vv.xyz) * (1.0 - exp(-9.0 * sp.delta)), vv.w);
  pp = vec4<f32>(pp.xyz + vv.xyz * sp.delta + disperse(index, sp.delta, sp.diffusion_step), pp.w + sp.delta);

  var impact = 0.0;
  for (var i = 0u; i < cell_count_value; i++) {
    let cap_index = cell_index(cell_id, i);
    let cap = world.obstacles[cap_index];
    let offset = pp.xz - cap.xz;
    let bounds = bounds_at(cap, offset, cap_index);
    let radial_bounds = bounds.w;
    let stem_shape = world.stipes[cap_index].xy;
    let height = clamp((pp.y - 0.015) / (cap.y - cap.w * 0.1), 0.0, 1.0);
    let stalk = vec2<f32>(
      cap.x - stem_shape.y + stem_shape.y * height * height + sin(height * PI) * 0.027,
      cap.z + sin(height * PI) * 0.035
    );
    let stem_radius = cap.w * (0.155 + exp(-height * 9.0) * 0.070 + sin(height * 5.0 + stem_shape.x) * 0.018 + pow(height, 8.0) * 0.080);
    if (pp.y < cap.y && length(pp.xz - stalk) < stem_radius + 0.002) {
      impact = 1.0;
    }
    if (radial_bounds < 0.99) {
      let local_y = pp.y - cap.y;
      let top = bounds.x;
      let bottom = bounds.y;
      if ((local_y < top && local_y > bottom) || (previous.y - pp.y + local_y > top)) {
        impact = 1.0;
      }
    }
  }
  if (pp.w > seed * 10.0 + 24.0 || pp.y < 0.015 || length(pp.xyz) > 5.0 || impact > 0.0) {
    pp = vec4<f32>(emit(index, source, shape_seed, emitter_id(source_index)), 0.001);
    vv = vec4<f32>(0.0, -settle, 0.0, production);
  }

  positions[index] = pp;
  velocities[index] = vv;
  instances[index * 2u] = pp;
  instances[index * 2u + 1u] = vec4<f32>(vv.w, f32(index), 0.0, 0.0);
}
