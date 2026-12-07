// --- shaders/marchVs.js -----------------------------------------------------

struct MarchUniforms {
  model: mat4x4<f32>,
  model_view: mat4x4<f32>,
  projection: mat4x4<f32>,
  normal_matrix: mat3x3<f32>,
  grid_size: f32,
  isolation: f32,
  pyramid_levels: u32,
  pyramid_width: u32,
  level_offsets: array<vec4<u32>, 12>,
}

@group(0) @binding(0) var<uniform> m: MarchUniforms;
@group(0) @binding(1) var<storage, read> pyramid: array<u32>;
@group(0) @binding(2) var<storage, read> marchingTable: array<u32>;
@group(0) @binding(3) var fieldTexture: texture_3d<f32>;

const VERTICES_PER_INSTANCE = 96;

const edgeCorners = array<vec2<i32>, 12>(
  vec2<i32>(0, 1), vec2<i32>(1, 2), vec2<i32>(2, 3), vec2<i32>(3, 0),
  vec2<i32>(4, 5), vec2<i32>(5, 6), vec2<i32>(6, 7), vec2<i32>(7, 4),
  vec2<i32>(0, 4), vec2<i32>(1, 5), vec2<i32>(2, 6), vec2<i32>(3, 7)
);

fn cornerOffset(i: i32) -> vec3<f32> {
  var corners = array<vec3<f32>, 8>(
    vec3<f32>(0.0, 0.0, 0.0), vec3<f32>(1.0, 0.0, 0.0),
    vec3<f32>(1.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, 0.0),
    vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 1.0),
    vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(0.0, 1.0, 1.0)
  );
  return corners[i];
}

fn sampleField(voxel: vec3<f32>) -> f32 {
  let dims = vec3<i32>(textureDimensions(fieldTexture));
  return textureLoad(fieldTexture, clamp(vec3<i32>(voxel), vec3<i32>(0), dims - 1), 0).r;
}

// Trilinear fetch: r32float is not filterable on the WebGPU baseline, so the
// reference's LinearFilter is applied by hand (the same weights).
fn sampleFieldLinear(voxel: vec3<f32>) -> f32 {
  let dims = vec3<i32>(textureDimensions(fieldTexture));
  let texel = clamp(voxel, vec3<f32>(0.0), vec3<f32>(dims - 1));
  let base = vec3<i32>(floor(texel));
  let frac = texel - floor(texel);
  var value = 0.0;
  for (var corner = 0; corner < 8; corner++) {
    let bit = vec3<i32>(corner & 1, (corner >> 1) & 1, (corner >> 2) & 1);
    let at = clamp(base + bit, vec3<i32>(0), dims - 1);
    let w = select(1.0 - frac, frac, bit == vec3<i32>(1));
    value += textureLoad(fieldTexture, at, 0).r * w.x * w.y * w.z;
  }
  return value;
}

// The field rises towards the inside, so the normal points down it. The CPU
// takes the same difference in the same direction.
fn fieldNormal(voxel: vec3<f32>) -> vec3<f32> {
  let d = vec3<f32>(1.0, 0.0, 0.0);
  let nx = sampleFieldLinear(voxel - d.xyy) - sampleFieldLinear(voxel + d.xyy);
  let ny = sampleFieldLinear(voxel - d.yxy) - sampleFieldLinear(voxel + d.yxy);
  let nz = sampleFieldLinear(voxel - d.yyx) - sampleFieldLinear(voxel + d.yyx);
  let n = vec3<f32>(nx, ny, nz);
  let len = length(n);
  // The reference normalizes unguarded; a flat corner would be NaN and spread
  // through the G-buffer. Fall back to up instead.
  return select(vec3<f32>(0.0, 1.0, 0.0), n / len, len > 1e-12);
}

struct Located {
  ok: bool,
  voxel: vec3<i32>,
  cube: i32,
  slot: i32,
}

fn levelCell(level: u32, texel: vec2<i32>) -> vec4<u32> {
  let width = m.pyramid_width >> level;
  let at = m.level_offsets[level].x + (u32(texel.y) * width + u32(texel.x)) * 4u;
  return vec4<u32>(pyramid[at], pyramid[at + 1u], pyramid[at + 2u], pyramid[at + 3u]);
}

fn locate(vertex: i32) -> Located {
  var texel = vec2<i32>(0, 0);
  var slot = vertex;

  var level = m.pyramid_levels;
  loop {
    if (level == 0u) { break; }
    let n = vec4<i32>(levelCell(level, texel));
    if (slot >= n.x + n.y + n.z + n.w) {
      return Located(false, vec3<i32>(0), 0, 0);
    }
    texel *= 2;
    if (slot < n.x) {
      // stay in the first quadrant
    } else {
      slot -= n.x;
      if (slot < n.y) {
        texel.x += 1;
      } else {
        slot -= n.y;
        if (slot < n.z) {
          texel.y += 1;
        } else {
          slot -= n.z;
          texel += 1;
        }
      }
    }
    level -= 1u;
  }

  let base = levelCell(0u, texel);
  let cube = i32(base.x);

  let n = i32(m.grid_size);
  let i = texel.y * i32(m.pyramid_width) + texel.x;
  let z = i / (n * n);
  let rest = i - z * n * n;
  return Located(true, vec3<i32>(rest - (rest / n) * n, rest / n, z), cube, slot);
}

struct MarchOut {
  @builtin(position) position: vec4<f32>,
  @location(0) normal: vec3<f32>,
  @location(1) object_normal: vec3<f32>,
  @location(2) object_position: vec3<f32>,
  @location(3) view_position: vec3<f32>,
  @location(4) world_position: vec3<f32>,
}

@vertex
fn march_main(
  @builtin(vertex_index) vertex_index: u32,
  @builtin(instance_index) instance_index: u32
) -> MarchOut {
  var result: MarchOut;
  let located = locate(i32(instance_index * VERTICES_PER_INSTANCE + vertex_index));
  if (!located.ok) {
    result.position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    result.normal = vec3<f32>(0.0, 1.0, 0.0);
    result.object_normal = vec3<f32>(0.0, 1.0, 0.0);
    result.object_position = vec3<f32>(0.0);
    result.view_position = vec3<f32>(0.0);
    result.world_position = vec3<f32>(0.0);
    return result;
  }

  let voxel = located.voxel;
  let cube = located.cube;
  let slot = located.slot;

  let base = vec3<f32>(voxel);
  let edge = i32(marchingTable[u32(cube) * 16u + u32(slot)]);

  let a = edgeCorners[edge].x;
  let b = edgeCorners[edge].y;

  let va = sampleField(base + cornerOffset(a));
  let vb = sampleField(base + cornerOffset(b));

  // The guard is for an edge whose ends read the same value, which the divide
  // would turn into a vertex at infinity.
  let denominator = vb - va;
  let t = select(
    clamp((m.isolation - va) / denominator, 0.0, 1.0),
    0.5,
    abs(denominator) < 1e-9
  );

  let voxelPos = mix(base + cornerOffset(a), base + cornerOffset(b), t);

  // -1..1 in object space, the same extent the CPU geometry has.
  let objectPosition = voxelPos / m.grid_size * 2.0 - 1.0;
  let objectNormal = fieldNormal(voxelPos);

  let viewPosition = m.model_view * vec4<f32>(objectPosition, 1.0);

  result.position = m.projection * viewPosition;
  result.normal = m.normal_matrix * objectNormal;
  result.object_normal = objectNormal;
  result.object_position = objectPosition;
  result.view_position = viewPosition.xyz;
  result.world_position = (m.model * vec4<f32>(objectPosition, 1.0)).xyz;
  return result;
}
