// Incompressible airflow solver for the dust. Ports `08/airflow.js`: a small
// MAC-grid flow with semi-Lagrangian advection, external circulation,
// vorticity confinement and a Jacobi pressure projection. Room boundaries and
// columns are fixed obstacles; the tubes are not inputs.

struct AirUniforms {
  step: f32,
  clock: f32,
  turbulence: f32,
  pad: f32,
};

@group(0) @binding(0) var<uniform> air: AirUniforms;
@group(0) @binding(1) var<storage, read_write> velocity: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> advected: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> pressure_a: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> pressure_b: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> divergence: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> curl: array<vec4<f32>>;

const GRID: vec3<u32> = vec3<u32>(32u, 16u, 32u);
const GRID_SIZE: u32 = 32u * 16u * 32u;
const MINIMUM: vec3<f32> = vec3<f32>(-8.5, -2.9, -8.4);
const MAXIMUM: vec3<f32> = vec3<f32>(8.5, 5.15, 9.4);
const EXTENT: vec3<f32> = MAXIMUM - MINIMUM;
const CELL: vec3<f32> = EXTENT / vec3<f32>(GRID);
const INVERSE_CELL: vec3<f32> = vec3<f32>(1.0) / CELL;
const WEIGHTS: vec3<f32> = INVERSE_CELL * INVERSE_CELL;
const DENOMINATOR: f32 = 2.0 * (WEIGHTS.x + WEIGHTS.y + WEIGHTS.z);

fn coord_of(index: u32) -> vec3<u32> {
  return vec3<u32>(index % GRID.x, (index / GRID.x) % GRID.y, index / (GRID.x * GRID.y));
}

fn index_of(c: vec3<i32>) -> u32 {
  let clamped = clamp(c, vec3<i32>(0), vec3<i32>(GRID) - vec3<i32>(1));
  return u32(clamped.x) + u32(clamped.y) * GRID.x + u32(clamped.z) * GRID.x * GRID.y;
}

fn world_of(c: vec3<u32>) -> vec3<f32> {
  return (vec3<f32>(c) + vec3<f32>(0.5)) * CELL + MINIMUM;
}

fn fluid(c: vec3<i32>) -> bool {
  return all(c >= vec3<i32>(0)) && all(c < vec3<i32>(GRID));
}

fn offsets(i: u32) -> vec3<i32> {
  switch i {
    case 0u: { return vec3<i32>(1, 0, 0); }
    case 1u: { return vec3<i32>(0, 1, 0); }
    default: { return vec3<i32>(0, 0, 1); }
  }
}

fn sample_velocity(c: vec3<i32>) -> vec3<f32> {
  if (!fluid(c)) {
    return vec3<f32>(0.0);
  }
  return velocity[index_of(c)].xyz;
}

// Trilinear sample of one velocity component at a UV in [0, 1]^3.
fn velocity_at_uv(uv: vec3<f32>, component: u32) -> f32 {
  let scaled = clamp(uv, vec3<f32>(0.0), vec3<f32>(1.0)) * vec3<f32>(GRID);
  let base = vec3<i32>(floor(scaled - vec3<f32>(0.5)));
  let f = scaled - vec3<f32>(0.5) - vec3<f32>(base);
  var value = 0.0;
  for (var dz = 0; dz < 2; dz++) {
    for (var dy = 0; dy < 2; dy++) {
      for (var dx = 0; dx < 2; dx++) {
        let weight = select(1.0 - f.x, f.x, dx == 1)
          * select(1.0 - f.y, f.y, dy == 1)
          * select(1.0 - f.z, f.z, dz == 1);
        let cell = base + vec3<i32>(dx, dy, dz);
        value += weight * velocity[index_of(cell)][component];
      }
    }
  }
  return value;
}

// The full velocity vector in world space.
fn sample_flow(p: vec3<f32>) -> vec3<f32> {
  let uv = (p - MINIMUM) / EXTENT;
  var result = vec3<f32>(0.0);
  for (var i = 0u; i < 3u; i++) {
    result[i] = velocity_at_uv(uv - vec3<f32>(offsets(i)) / vec3<f32>(GRID) * 0.5, i);
  }
  return result;
}

fn centered_velocity(c: vec3<i32>) -> vec3<f32> {
  var result = vec3<f32>(0.0);
  for (var i = 0u; i < 3u; i++) {
    let d = offsets(i);
    result[i] = (sample_velocity(c)[i] + sample_velocity(c - d)[i]) * 0.5;
  }
  return result;
}

fn boundary(v: vec3<f32>, c: vec3<i32>) -> vec3<f32> {
  var result = v;
  for (var i = 0u; i < 3u; i++) {
    if (!fluid(c + offsets(i))) {
      result[i] = 0.0;
    }
  }
  return result;
}

fn circulation(p: vec3<f32>) -> vec3<f32> {
  let q = p * 0.47;
  let t = air.clock * 0.08;
  let large = vec3<f32>(
    sin(q.z + t) - cos(q.y),
    sin(q.x) - cos(q.z - t * 0.7),
    sin(q.y + t * 0.8) - cos(q.x + t * 0.6),
  );
  let small = vec3<f32>(
    sin(p.z * 1.4 - t),
    sin(p.x * 1.2 + t),
    cos(p.y * 1.6 - t),
  );
  return large * 0.12
    + small * air.turbulence * 0.045
    + vec3<f32>(-p.z, 0.0, p.x) * 0.012;
}

@compute @workgroup_size(64)
fn air_reset(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  var initial = vec3<f32>(0.0);
  for (var i = 0u; i < 3u; i++) {
    initial[i] = circulation(world_of(vec3<u32>(c)) + vec3<f32>(offsets(i)) * CELL * 0.5)[i];
  }
  let v = select(vec3<f32>(0.0), boundary(initial, c), fluid(c));
  velocity[index] = vec4<f32>(v, 1.0);
  advected[index] = vec4<f32>(v, 1.0);
  pressure_a[index] = vec4<f32>(0.0);
  pressure_b[index] = vec4<f32>(0.0);
}

@compute @workgroup_size(64)
fn air_vorticity(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  let dx = (centered_velocity(c + offsets(0)) - centered_velocity(c - offsets(0))) * INVERSE_CELL.x * 0.5;
  let dy = (centered_velocity(c + offsets(1)) - centered_velocity(c - offsets(1))) * INVERSE_CELL.y * 0.5;
  let dz = (centered_velocity(c + offsets(2)) - centered_velocity(c - offsets(2))) * INVERSE_CELL.z * 0.5;
  let omega = select(
    vec3<f32>(0.0),
    vec3<f32>(dy.z - dz.y, dz.x - dx.z, dx.y - dy.x),
    fluid(c),
  );
  curl[index] = vec4<f32>(omega, length(omega));
}

@compute @workgroup_size(64)
fn air_advect(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  var result = vec3<f32>(0.0);
  if (fluid(c)) {
    let current = velocity[index].xyz;
    let p = world_of(vec3<u32>(c));
    var gradient = vec3<f32>(0.0);
    for (var i = 0u; i < 3u; i++) {
      let d = offsets(i);
      gradient[i] = (curl[index_of(c + d)].w - curl[index_of(c - d)].w) * INVERSE_CELL[i] * 0.5;
    }
    let confinement = cross(
      gradient / max(length(gradient), 0.0001),
      curl[index].xyz,
    ) * air.turbulence * 0.12;
    var v = vec3<f32>(0.0);
    for (var i = 0u; i < 3u; i++) {
      let d = offsets(i);
      let face = p + vec3<f32>(d) * CELL * 0.5;
      let back = clamp(
        (face - sample_flow(face) * air.step - MINIMUM) / EXTENT,
        vec3<f32>(0.5) / vec3<f32>(GRID),
        (vec3<f32>(GRID) - vec3<f32>(0.5)) / vec3<f32>(GRID),
      );
      let traced = vec3<i32>(floor(back * vec3<f32>(GRID)));
      let transported = select(
        current[i],
        velocity_at_uv(back - vec3<f32>(d) / vec3<f32>(GRID) * 0.5, i),
        fluid(traced),
      );
      let force = circulation(face)[i] * 0.22 + confinement[i];
      v[i] = transported * exp(-0.22 * air.step) + force * air.step;
    }
    result = boundary(v, c);
  }
  advected[index] = vec4<f32>(result, 1.0);
}

@compute @workgroup_size(64)
fn air_divergence(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  var value = 0.0;
  for (var i = 0u; i < 3u; i++) {
    value += (advected[index_of(c)][i] - advected[index_of(c - offsets(i))][i]) * INVERSE_CELL[i];
  }
  divergence[index] = vec4<f32>(select(0.0, value, fluid(c)), 0.0, 0.0, 0.0);
}

@compute @workgroup_size(64)
fn air_relax_a(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  var sum = 0.0;
  let center = pressure_a[index].x;
  for (var i = 0u; i < 3u; i++) {
    for (var sign = -1; sign <= 1; sign += 2) {
      let n = c + offsets(i) * sign;
      sum += select(center, pressure_a[index_of(n)].x, fluid(n)) * WEIGHTS[i];
    }
  }
  let p = (sum - divergence[index].x) / DENOMINATOR;
  pressure_b[index] = vec4<f32>(select(0.0, p, fluid(c)), 0.0, 0.0, 0.0);
}

@compute @workgroup_size(64)
fn air_relax_b(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  var sum = 0.0;
  let center = pressure_b[index].x;
  for (var i = 0u; i < 3u; i++) {
    for (var sign = -1; sign <= 1; sign += 2) {
      let n = c + offsets(i) * sign;
      sum += select(center, pressure_b[index_of(n)].x, fluid(n)) * WEIGHTS[i];
    }
  }
  let p = (sum - divergence[index].x) / DENOMINATOR;
  pressure_a[index] = vec4<f32>(select(0.0, p, fluid(c)), 0.0, 0.0, 0.0);
}

@compute @workgroup_size(64)
fn air_pressure_clear(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  pressure_a[index] = vec4<f32>(0.0);
  pressure_b[index] = vec4<f32>(0.0);
}

@compute @workgroup_size(64)
fn air_project(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
  if (index >= GRID_SIZE) {
    return;
  }
  let c = vec3<i32>(coord_of(index));
  let center = pressure_a[index].x;
  var gradient = vec3<f32>(0.0);
  for (var i = 0u; i < 3u; i++) {
    let p = c + offsets(i);
    gradient[i] = (select(center, pressure_a[index_of(p)].x, fluid(p)) - center) * INVERSE_CELL[i];
  }
  let corrected = advected[index].xyz - gradient;
  velocity[index] = vec4<f32>(select(vec3<f32>(0.0), boundary(corrected, c), fluid(c)), 1.0);
}
