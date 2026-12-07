// The marching-cubes histopyramid: base counts, the 2x2 reduce chain and the
// indirect draw budget. Port of the reference's modules/HistoPyramid.js (MIT,
// Jaume Sanchez / thespite).
//
// The reference stores the pyramid in two float atlases and reads the top count
// back to the CPU to size the draw. The algorithm is the same here, but the
// levels live in one storage buffer (u32 counts instead of float RGBA texels)
// and the top count becomes an indirect draw argument, so no readback and no
// frame-late vertex budget are needed.

struct PyramidUniforms {
  grid: u32,
  width: u32,
  isolation: f32,
  pad: f32,
}

struct ReduceUniforms {
  source_offset: u32,
  target_offset: u32,
  source_width: u32,
  target_width: u32,
  from_base: u32,
  pad0: u32,
  pad1: u32,
  pad2: u32,
}



@group(0) @binding(0) var<uniform> p: PyramidUniforms;
@group(0) @binding(1) var fieldSource: texture_3d<f32>;
@group(0) @binding(2) var<storage, read> triTable: array<u32>;
@group(0) @binding(3) var<storage, read_write> levels: array<u32>;
@group(0) @binding(4) var<uniform> reduce: ReduceUniforms;
@group(0) @binding(5) var<storage, read> finalLevel: array<u32>;
@group(0) @binding(6) var<storage, read_write> args: array<u32>;

// --- modules/HistoPyramid.js: base pass ------------------------------------

fn corner(x: i32, y: i32, z: i32) -> f32 {
  let dims = vec3<i32>(textureDimensions(fieldSource));
  return textureLoad(fieldSource, clamp(vec3<i32>(x, y, z), vec3<i32>(0), dims - 1), 0).r;
}

@compute @workgroup_size(8, 8, 1)
fn base_main(@builtin(global_invocation_id) id: vec3<u32>) {
  if (id.x >= p.width || id.y >= p.width) { return; }
  let texel = vec2<i32>(id.xy);
  let n = i32(p.grid);
  let i = texel.y * i32(p.width) + texel.x;
  let z = i / (n * n);
  let rest = i - z * n * n;
  let y = rest / n;
  let x = rest - y * n;

  // Level 0 starts at offset 0 (the reference's base is its own texture).
  if (x >= n - 1 || y >= n - 1 || z >= n - 1) {
    let at = u32(i) * 4u;
    levels[at] = 0u;
    levels[at + 1u] = 0u;
    levels[at + 2u] = 0u;
    levels[at + 3u] = 0u;
    return;
  }

  var cube = 0;
  if (corner(x, y, z) < p.isolation) { cube |= 1; }
  if (corner(x + 1, y, z) < p.isolation) { cube |= 2; }
  if (corner(x + 1, y + 1, z) < p.isolation) { cube |= 4; }
  if (corner(x, y + 1, z) < p.isolation) { cube |= 8; }
  if (corner(x, y, z + 1) < p.isolation) { cube |= 16; }
  if (corner(x + 1, y, z + 1) < p.isolation) { cube |= 32; }
  if (corner(x + 1, y + 1, z + 1) < p.isolation) { cube |= 64; }
  if (corner(x, y + 1, z + 1) < p.isolation) { cube |= 128; }

  let count = triTable[u32(cube) * 16u + 15u];
  let at = u32(i) * 4u;
  levels[at] = u32(cube);
  levels[at + 1u] = count;
  levels[at + 2u] = 0u;
  levels[at + 3u] = 0u;
}

// --- modules/HistoPyramid.js: reduce pass ----------------------------------

fn total(at: u32) -> u32 {
  if (reduce.from_base != 0u) {
    return levels[at + 1u];
  }
  return levels[at] + levels[at + 1u] + levels[at + 2u] + levels[at + 3u];
}

@compute @workgroup_size(8, 8, 1)
fn reduce_main(@builtin(global_invocation_id) id: vec3<u32>) {
  if (id.x >= reduce.target_width || id.y >= reduce.target_width) { return; }
  let cell = vec2<i32>(id.xy) * 2;
  let source = reduce.source_offset
    + (u32(cell.y) * reduce.source_width + u32(cell.x)) * 4u;
  let destination = reduce.target_offset + (id.y * reduce.target_width + id.x) * 4u;

  levels[destination] = total(source);
  levels[destination + 1u] = total(source + 4u);
  levels[destination + 2u] = total(source + reduce.source_width * 4u);
  levels[destination + 3u] = total(source + reduce.source_width * 4u + 4u);
}

// --- the vertex budget, written as an indirect draw argument ----------------
//
// `finalLevel` is the levels buffer bound starting at the top level's first
// cell (a 1x1 RGBA cell holding the whole surface's vertex count in four
// quadrant sums), so this is the reference's `vertexBudget` without the
// readback latency: the reference multiplies the count by 1.25 and adds 1536
// because it is six frames old, and the traversal discards anything past the
// real total; an exact count needs neither.

@compute @workgroup_size(1, 1, 1)
fn budget_main() {
  let total = finalLevel[0] + finalLevel[1] + finalLevel[2] + finalLevel[3];
  args[0] = 96u;
  args[1] = (total + 95u) / 96u;
  args[2] = 0u;
  args[3] = 0u;
}

