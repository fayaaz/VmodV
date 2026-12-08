// Spore colony simulation, faithfully translated from repo/16/spores.js.
//
// Uniforms (all passes): @group(0) @binding(0) var<uniform> u: SimUniforms.
// SimUniforms is 672 bytes. Its initial scalar groups occupy 13 sixteen-byte
// slots; each vec3f occupies a sixteen-byte slot. shadow_map_size is followed
// by eight bytes of padding, then colonyMatrix/shadowMatrix/centres at byte
// offsets 496/560/624. All GLSL float controls remain f32 values.
//
// Textures and samplers: @group(1)
//   binding(0)  t_pos        texture_2d<f32>  (update/splats/light tPos)
//   binding(1)  t_vel        texture_2d<f32>
//   binding(2)  t_meta       texture_2d<f32>
//   binding(3)  t_rest       texture_2d<f32>
//   binding(4)  t_bond       texture_2d<f32>
//   binding(5)  t_state      texture_2d<f32>
//   binding(6)  t_field      texture_2d<f32>  (also blur tDensity)
//   binding(7)  t_momentum   texture_2d<f32>
//   binding(8)  t_fine       texture_2d<f32>
//   binding(9)  t_init_pos   texture_2d<f32>
//   binding(10) t_source     texture_2d<f32>  (copy source)
//   binding(11) t_a          texture_2d<f32>  (interpolation source A)
//   binding(12) t_b          texture_2d<f32>  (interpolation source B)
//   binding(13) t_prev       texture_2d<f32>  (previous light values)
//   binding(14) t_shadow_map texture_depth_2d
//   binding(15) atlas_linear sampler           (atlas and raw shadow reads)
//   binding(16) shadow_compare sampler_comparison
//
// Fullscreen passes draw three vertices with vs_fullscreen and fs_init,
// fs_update, fs_blur, fs_copy, fs_lerp, or fs_light. fs_init/fs_update return
// four RGBA MRTs (position, velocity, bond health, state); fs_blur returns two
// RGBA MRTs (density, momentum). The coarse splat uses point-list topology,
// one vertex per spore, additive one/one blending, and vs_splat/fs_splat.
// The fine splat uses triangle-list topology, twelve vertices per spore
// instance (two triangles for each of two z slices), additive one/one
// blending, and vs_fine_splat/fs_fine_splat. The two triangles exactly replace
// each original 2x2 gl_PointSize point, including its trilinear cell weights.
// No pass uses depth testing or depth writes. Explicit level-zero sampling is
// equivalent to the reference's mipless linear textures and avoids requiring
// implicit derivatives in non-uniform control flow.

struct SimUniforms {
    slice_offset: f32,
    weight: f32,
    grain_volume: f32,
    crust: f32,

    viscosity: f32,
    dt: f32,
    time: f32,
    flow_time: f32,

    turbulence: f32,
    scale: f32,
    pressure: f32,
    cohesion: f32,

    bond: f32,
    drag: f32,
    drag_scale: f32,
    centering: f32,

    tear: f32,
    heal: f32,
    rest_density: f32,
    pulse_amp: f32,

    pulse_focus: f32,
    pulse_rate: f32,
    burst_strength: f32,
    burst_radius: f32,

    pointer_radius: f32,
    pointer_force: f32,
    fine_pressure: f32,
    fine_rest: f32,

    spore_cone: f32,
    spore_chance: f32,
    step_id: f32,
    bud_neck: f32,

    bud_grow: f32,
    bud_pinch: f32,
    bud_pull: f32,
    bud_mark: f32,

    bud_clear: f32,
    recall: f32,
    sorting: f32,
    colonies: f32,

    grab_radius: f32,
    grab_mark: f32,
    grab_clear: f32,
    grab_pull: f32,

    attract: f32,
    fling: f32,
    alpha: f32,
    blend: f32,

    shadow_enabled: f32,
    radius: f32,
    translucency: f32,
    first: f32,

    offset: vec3f,
    axis: vec3f,
    pulse_dir: vec3f,
    burst_origin: vec3f,
    burst_dir: vec3f,
    burst_centre: vec3f,
    ray_origin: vec3f,
    ray_dir: vec3f,
    ray_vel: vec3f,
    spore_dir: vec3f,
    bud_dir: vec3f,
    bud_centre: vec3f,
    grab_origin: vec3f,
    grab_dir: vec3f,
    grab_target: vec3f,
    attract_point: vec3f,
    light_direction: vec3f,

    shadow_map_size: vec2f,
    colony_matrix: mat4x4f,
    shadow_matrix: mat4x4f,
    centres: array<vec3f, 3>,
};

@group(0) @binding(0) var<uniform> u: SimUniforms;

@group(1) @binding(0) var t_pos: texture_2d<f32>;
@group(1) @binding(1) var t_vel: texture_2d<f32>;
@group(1) @binding(2) var t_meta: texture_2d<f32>;
@group(1) @binding(3) var t_rest: texture_2d<f32>;
@group(1) @binding(4) var t_bond: texture_2d<f32>;
@group(1) @binding(5) var t_state: texture_2d<f32>;
@group(1) @binding(6) var t_field: texture_2d<f32>;
@group(1) @binding(7) var t_momentum: texture_2d<f32>;
@group(1) @binding(8) var t_fine: texture_2d<f32>;
@group(1) @binding(9) var t_init_pos: texture_2d<f32>;
@group(1) @binding(10) var t_source: texture_2d<f32>;
@group(1) @binding(11) var t_a: texture_2d<f32>;
@group(1) @binding(12) var t_b: texture_2d<f32>;
@group(1) @binding(13) var t_prev: texture_2d<f32>;
@group(1) @binding(14) var t_shadow_map: texture_depth_2d;
@group(1) @binding(15) var atlas_linear: sampler;
@group(1) @binding(16) var shadow_compare: sampler_comparison;

const SIZE: i32 = 512;
const G: f32 = 64.0;
const TILES: f32 = 8.0;
const ATLAS: f32 = 512.0;
const BOX: f32 = 2.2;
const CELL: f32 = 0.06875;
const GF: f32 = 128.0;
const TFX: f32 = 16.0;
const TFY: f32 = 8.0;
const BOXF: f32 = 1.7;
const CELLF: f32 = 0.0265625;

fn texel_of(i: i32) -> vec2i {
    return vec2i(i % SIZE, i / SIZE);
}

fn tile_of(z: f32) -> vec2f {
    return vec2f(z % TILES, floor(z / TILES));
}

fn fine_tile_of(z: f32) -> vec2f {
    return vec2f(z % TFX, floor(z / TFX));
}

// Which colony a spore belongs to (by its clump, so clumps never straddle two).
fn colony_hash(clump_start: f32) -> f32 {
    return fract(sin((clump_start % 977.0) * 0.1271 + 1.7) * 43758.5453);
}

fn colony_of(clump_start: f32, colonies: f32) -> i32 {
    return i32(min(floor(colony_hash(clump_start) * colonies), colonies - 1.0));
}

// A spore's patch value (every colony has the same mix of dark and crust;
// colonies differ in their crust colour).
fn base_dye(meta_data: vec4f, colonies: f32) -> f32 {
    return meta_data.z;
}

// Dark (0) or crust (1): a spore's own class, from its patch and colony,
// never changing.
fn spore_class(meta_data: vec4f, colonies: f32, crust: f32) -> f32 {
    return smoothstep(-0.08, 0.08, base_dye(meta_data, colonies) - mix(1.05, -0.05, crust));
}

// 3D simplex noise with its analytic gradient (webgl-noise, Ashima /
// Gustavson): xyz = gradient, w = value.
fn mod289_vec3(x: vec3f) -> vec3f {
    return x - floor(x * (1.0 / 289.0)) * 289.0;
}

fn mod289_vec4(x: vec4f) -> vec4f {
    return x - floor(x * (1.0 / 289.0)) * 289.0;
}

fn permute(x: vec4f) -> vec4f {
    return mod289_vec4(((x * 34.0) + 10.0) * x);
}

fn taylor_inv_sqrt(r: vec4f) -> vec4f {
    return vec4f(1.79284291400159) - 0.85373472095314 * r;
}

fn snoise_d(v: vec3f) -> vec4f {
    let C = vec2f(1.0 / 6.0, 1.0 / 3.0);
    let D = vec4f(0.0, 0.5, 1.0, 2.0);
    var i = floor(v + vec3f(dot(v, vec3f(C.y))));
    let x0 = v - i + vec3f(dot(i, vec3f(C.x)));
    let g = step(x0.yzx, x0.xyz);
    let l = vec3f(1.0) - g;
    let i1 = min(g.xyz, l.zxy);
    let i2 = max(g.xyz, l.zxy);
    let x1 = x0 - i1 + C.xxx;
    let x2 = x0 - i2 + C.yyy;
    let x3 = x0 - D.yyy;
    i = mod289_vec3(i);
    let p = permute(permute(permute(i.z + vec4f(0.0, i1.z, i2.z, 1.0)) + i.y + vec4f(0.0, i1.y, i2.y, 1.0)) + i.x + vec4f(0.0, i1.x, i2.x, 1.0));
    let ns = 0.142857142857 * D.wyz - D.xzx;
    let j = p - 49.0 * floor(p * ns.z * ns.z);
    let x_ = floor(j * ns.z);
    let y_ = floor(j - 7.0 * x_);
    let x = x_ * ns.x + ns.yyyy;
    let y = y_ * ns.x + ns.yyyy;
    let h = vec4f(1.0) - abs(x) - abs(y);
    let b0 = vec4f(x.xy, y.xy);
    let b1 = vec4f(x.zw, y.zw);
    let s0 = floor(b0) * 2.0 + 1.0;
    let s1 = floor(b1) * 2.0 + 1.0;
    let sh = -step(h, vec4f(0.0));
    let a0 = b0.xzyw + s0.xzyw * sh.xxyy;
    let a1 = b1.xzyw + s1.xzyw * sh.zzww;
    var p0 = vec3f(a0.xy, h.x);
    var p1 = vec3f(a0.zw, h.y);
    var p2 = vec3f(a1.xy, h.z);
    var p3 = vec3f(a1.zw, h.w);
    let norm = taylor_inv_sqrt(vec4f(dot(p0, p0), dot(p1, p1), dot(p2, p2), dot(p3, p3)));
    p0 *= norm.x;
    p1 *= norm.y;
    p2 *= norm.z;
    p3 *= norm.w;
    let m = max(vec4f(0.5) - vec4f(dot(x0, x0), dot(x1, x1), dot(x2, x2), dot(x3, x3)), vec4f(0.0));
    let m2 = m * m;
    let m4 = m2 * m2;
    let pdotx = vec4f(dot(p0, x0), dot(p1, x1), dot(p2, x2), dot(p3, x3));
    let temp = m2 * m * pdotx;
    var grad = -8.0 * (temp.x * x0 + temp.y * x1 + temp.z * x2 + temp.w * x3);
    grad += m4.x * p0 + m4.y * p1 + m4.z * p2 + m4.w * p3;
    return 105.0 * vec4f(grad, dot(m4, pdotx));
}

fn curl(p: vec3f) -> vec3f {
    let a = snoise_d(p);
    let b = snoise_d(p + vec3f(31.416, 17.32, -9.17));
    let c = snoise_d(p + vec3f(-23.71, 41.13, 7.77));
    return vec3f(c.y - b.z, a.z - c.x, b.x - a.y);
}

// Local fullscreen triangle, equivalent to the reference's [-1,-1], [3,-1],
// [-1,3] geometry.
@vertex
fn vs_fullscreen(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4f {
    var positions = array<vec2f, 3>(
        vec2f(-1.0, -1.0),
        vec2f(3.0, -1.0),
        vec2f(-1.0, 3.0),
    );
    return vec4f(positions[vertex_index], 0.0, 1.0);
}

struct FullscreenInput {
    @builtin(position) position: vec4f,
};

struct SimOutputs {
    @location(0) position: vec4f,
    @location(1) velocity: vec4f,
    @location(2) bond: vec4f,
    @location(3) state: vec4f,
};

// Copies the initial state into a simulation target.
fn init_texel(texel: vec2i) -> SimOutputs {
    var out: SimOutputs;
    out.position = textureLoad(t_init_pos, texel, 0);
    out.velocity = vec4f(0.0);
    out.bond = vec4f(1.0);
    // Sporulation age (0 attached, >0 ripening then released, <0 regrowing),
    // render scale, bud flag.
    out.state = vec4f(0.0, 1.0, 0.0, 0.5);
    return out;
}

// WebGPU's baseline maxColorAttachmentBytesPerSample is 32 bytes, so four
// RGBA32F outputs (64 bytes) cannot share a pipeline. The same computation is
// split into two two-target passes; both evaluate this identical body.
struct MainOutputs {
    @location(0) position: vec4f,
    @location(1) velocity: vec4f,
};

struct AuxOutputs {
    @location(0) bond: vec4f,
    @location(1) state: vec4f,
};

@fragment
fn fs_init(input: FullscreenInput) -> SimOutputs {
    return init_texel(vec2i(input.position.xy));
}

@fragment
fn fs_init_main(input: FullscreenInput) -> MainOutputs {
    let out = init_texel(vec2i(input.position.xy));
    return MainOutputs(out.position, out.velocity);
}

@fragment
fn fs_init_aux(input: FullscreenInput) -> AuxOutputs {
    let out = init_texel(vec2i(input.position.xy));
    return AuxOutputs(out.bond, out.state);
}

struct SplatVertexOutput {
    @builtin(position) position: vec4f,
    @location(0) v_weight: f32,
    @location(1) v_vel: vec3f,
};

// One point per spore into the coarse grid, split between the two nearest
// slices. A one-pixel point-list draw supplies the original gl_PointSize = 1.
@vertex
fn vs_splat(@builtin(vertex_index) vertex_index: u32) -> SplatVertexOutput {
    var out: SplatVertexOutput;
    let texel = texel_of(i32(vertex_index));
    let p = textureLoad(t_pos, texel, 0).xyz;
    out.v_vel = textureLoad(t_vel, texel, 0).xyz;
    let g = (p + vec3f(BOX)) / (2.0 * BOX) * G - 0.5;
    let z0 = floor(g.z);
    let fz = g.z - z0;
    let z = z0 + u.slice_offset;
    let xy = floor(g.xy + vec2f(0.5));
    out.v_weight = u.weight * select(fz, 1.0 - fz, u.slice_offset < 0.5);
    if (min(min(xy.x, xy.y), z) < 0.0 || max(max(xy.x, xy.y), z) > G - 1.0) {
        out.position = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    let px = tile_of(z) * G + xy + 0.5;
    out.position = vec4f(px / ATLAS * 2.0 - vec2f(1.0), 0.0, 1.0);
    return out;
}

@fragment
fn fs_splat(input: SplatVertexOutput) -> @location(0) vec4f {
    return vec4f(input.v_weight, input.v_weight * input.v_vel);
}

struct FineSplatVertexOutput {
    @builtin(position) position: vec4f,
    @location(0) v_weight: f32,
    @location(1) v_dye: f32,
    @location(2) v_frac: vec2f,
    @location(3) @interpolate(flat) v_base: vec2f,
};

// Fine grid: each spore spreads its grain volume trilinearly over its eight
// cells. Six vertices form a 2x2-cell quad for z slice zero and six more form
// the quad for z slice one. The corner is the original gl_PointCoord-derived
// corner: x is 0/1 from left/right and y is 0/1 from bottom/top.
@vertex
fn vs_fine_splat(
    @builtin(vertex_index) vertex_index: u32,
    @builtin(instance_index) instance_index: u32,
) -> FineSplatVertexOutput {
    var out: FineSplatVertexOutput;
    let texel = texel_of(i32(instance_index));
    let p = textureLoad(t_pos, texel, 0).xyz;
    let st = textureLoad(t_state, texel, 0);
    let scl = st.y;
    out.v_dye = spore_class(textureLoad(t_meta, texel, 0), u.colonies, u.crust);
    let g = (p + vec3f(BOXF)) / (2.0 * BOXF) * GF - 0.5;
    let base = floor(g);
    let f = g - base;
    let cz = f32(vertex_index / 6u);
    let z = base.z + cz;
    out.v_weight = u.grain_volume * scl * scl * scl * mix(1.0 - f.z, f.z, cz);
    out.v_frac = f.xy;
    out.v_base = base.xy;

    var corners = array<vec2f, 6>(
        vec2f(0.0, 0.0),
        vec2f(1.0, 0.0),
        vec2f(0.0, 1.0),
        vec2f(0.0, 1.0),
        vec2f(1.0, 0.0),
        vec2f(1.0, 1.0),
    );
    let corner = corners[vertex_index % 6u];

    if (z < 0.0 || z > GF - 1.0 || min(base.x, base.y) < -1.0 || max(base.x, base.y) > GF - 1.0) {
        out.position = vec4f(2.0, 2.0, 2.0, 1.0);
        return out;
    }

    // Original point centre = base + 1 and size = two pixels, so its quad
    // boundaries are base and base + 2 in atlas pixel coordinates.
    let px = fine_tile_of(z) * GF + base.xy + 2.0 * corner;
    out.position = vec4f(px / vec2f(GF * TFX, GF * TFY) * 2.0 - vec2f(1.0), 0.0, 1.0);
    return out;
}

// A fine quad's fragment is one of its four cells: its corner's share, nothing
// past the grid's edge (that is another tile). The original read that corner
// from gl_PointCoord; a triangle's corner cannot be a flat varying (it would be
// the provoking vertex's for the whole triangle), so it comes from the
// fragment's own place in the 2x2 quad.
@fragment
fn fs_fine_splat(input: FineSplatVertexOutput) -> @location(0) vec4f {
    let corner = floor(input.position.xy) - input.v_base;
    let cell = input.v_base + corner;
    if (min(cell.x, cell.y) < 0.0 || max(cell.x, cell.y) > GF - 1.0) {
        discard;
    }
    let w = mix(vec2f(1.0) - input.v_frac, input.v_frac, corner);
    let weight = input.v_weight * w.x * w.y;
    return vec4f(weight, weight * input.v_dye, 0.0, 0.0);
}

struct BlurOutputs {
    @location(0) density: vec4f,
    @location(1) momentum: vec4f,
};

struct CellValue {
    rho: vec2f,
    mom: vec3f,
};

fn cell_value(c: vec3f) -> CellValue {
    var value = CellValue(vec2f(0.0), vec3f(0.0));
    if (min(min(c.x, c.y), c.z) < 0.0 || max(max(c.x, c.y), c.z) > G - 1.0) {
        return value;
    }
    let t = vec2i(tile_of(c.z) * G + c.xy);
    let a = textureLoad(t_field, t, 0);
    if (u.first > 0.5) {
        value.rho = a.rr;
        value.mom = a.gba;
    } else {
        value.rho = a.rg;
        value.mom = textureLoad(t_momentum, t, 0).rgb;
    }
    return value;
}

// Separable 3D blur over the atlas, into two outputs: density (r = fine,
// gaussian sigma 1 cell, for pressure; g = wide, sigma 2.5 cells, for
// cohesion) and fine momentum (rgb, for viscosity).
@fragment
fn fs_blur(input: FullscreenInput) -> BlurOutputs {
    let px = floor(input.position.xy);
    let tile = floor(px / G);
    let c = vec3f(px - tile * G, tile.x + tile.y * TILES);
    var sum = vec2f(0.0);
    var msum = vec3f(0.0);
    var norm = vec2f(0.0);
    for (var k = -6; k <= 6; k += 1) {
        let value = cell_value(c + u.axis * f32(k));
        let fk = f32(k);
        let w = vec2f(select(0.0, exp(-fk * fk / 2.0), abs(k) <= 3), exp(-fk * fk / 12.5));
        sum += value.rho * w;
        msum += value.mom * w.x;
        norm += w;
    }
    var out: BlurOutputs;
    out.density = vec4f(sum / norm, 0.0, 0.0);
    out.momentum = vec4f(msum / norm.x, 0.0);
    return out;
}

fn hash1(n: f32) -> f32 {
    return fract(sin(n * 12.9898) * 43758.5453);
}

// Integer hash (PCG) for rare per-step events: the sin hash collapses to a few
// values for large arguments on GPUs.
fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

fn random01(index: i32, step_value: f32) -> f32 {
    return f32(pcg(u32(index) ^ pcg(u32(step_value)))) * (1.0 / 4294967296.0);
}

fn sample_atlas(t: texture_2d<f32>, p: vec3f) -> vec4f {
    let g = (p + vec3f(BOX)) / (2.0 * BOX) * G - 0.5;
    if (min(min(g.x, g.y), g.z) < -0.5 || max(max(g.x, g.y), g.z) > G - 0.5) {
        return vec4f(0.0);
    }
    let z0 = clamp(floor(g.z), 0.0, G - 1.0);
    let z1 = min(z0 + 1.0, G - 1.0);
    let fz = clamp(g.z - z0, 0.0, 1.0);
    let xy = clamp(g.xy, vec2f(0.0), vec2f(G - 1.0)) + 0.5;
    let a = textureSampleLevel(t, atlas_linear, (tile_of(z0) * G + xy) / ATLAS, 0.0);
    let b = textureSampleLevel(t, atlas_linear, (tile_of(z1) * G + xy) / ATLAS, 0.0);
    return mix(a, b, fz);
}

fn field(p: vec3f) -> vec2f {
    return sample_atlas(t_field, p).rg;
}

// Packing over the fine grid's rest packing (zero outside its box).
fn packing(p: vec3f) -> f32 {
    let g = (p + vec3f(BOXF)) / (2.0 * BOXF) * GF - 0.5;
    if (min(min(g.x, g.y), g.z) < -0.5 || max(max(g.x, g.y), g.z) > GF - 0.5) {
        return 0.0;
    }
    let z0 = clamp(floor(g.z), 0.0, GF - 1.0);
    let z1 = min(z0 + 1.0, GF - 1.0);
    let fz = clamp(g.z - z0, 0.0, 1.0);
    let xy = clamp(g.xy, vec2f(0.0), vec2f(GF - 1.0)) + 0.5;
    let size = vec2f(GF * TFX, GF * TFY);
    let a = textureSampleLevel(t_fine, atlas_linear, (fine_tile_of(z0) * GF + xy) / size, 0.0).r;
    let b = textureSampleLevel(t_fine, atlas_linear, (fine_tile_of(z1) * GF + xy) / size, 0.0).r;
    return max(mix(a, b, fz) - u.fine_rest, 0.0);
}

// The dye of the spores round p (packing-weighted), or -1 where there are none.
fn dye_around(p: vec3f) -> f32 {
    let g = (p + vec3f(BOXF)) / (2.0 * BOXF) * GF - 0.5;
    if (min(min(g.x, g.y), g.z) < -0.5 || max(max(g.x, g.y), g.z) > GF - 0.5) {
        return -1.0;
    }
    let z0 = clamp(floor(g.z), 0.0, GF - 1.0);
    let z1 = min(z0 + 1.0, GF - 1.0);
    let fz = clamp(g.z - z0, 0.0, 1.0);
    let xy = clamp(g.xy, vec2f(0.0), vec2f(GF - 1.0)) + 0.5;
    let size = vec2f(GF * TFX, GF * TFY);
    let v = mix(
        textureSampleLevel(t_fine, atlas_linear, (fine_tile_of(z0) * GF + xy) / size, 0.0).rg,
        textureSampleLevel(t_fine, atlas_linear, (fine_tile_of(z1) * GF + xy) / size, 0.0).rg,
        fz,
    );
    if (v.x > 1e-3) {
        return v.y / v.x;
    }
    return -1.0;
}

// Pressure only where the grid is over-packed; the wide density as it is.
// Engorgement: the density the mass settles to drops for a moment (it swells),
// more on the pulse's side of the colony when the pulse is lopsided.
var<private> g_centre: vec3f;

fn rest_at(p: vec3f) -> f32 {
    let q = p - g_centre;
    let side = smoothstep(-0.4, 0.9, dot(q, u.pulse_dir) / max(length(q), 1e-4));
    return u.rest_density / (1.0 + u.pulse_amp * mix(1.0, side, u.pulse_focus));
}

fn pulse_side(p: vec3f) -> f32 {
    let q = p - g_centre;
    return mix(1.0, smoothstep(-0.4, 0.9, dot(q, u.pulse_dir) / max(length(q), 1e-4)), u.pulse_focus);
}

fn state_at(p: vec3f) -> vec2f {
    let f = field(p);
    return vec2f(max(f.x - rest_at(p), 0.0), f.y);
}

fn update_texel(texel: vec2i) -> SimOutputs {
    let index = texel.x + texel.y * SIZE;
    let P = textureLoad(t_pos, texel, 0);
    let V = textureLoad(t_vel, texel, 0);
    var p = P.xyz;
    var v = V.xyz;
    let meta_data = textureLoad(t_meta, texel, 0);
    g_centre = u.centres[colony_of(meta_data.x, u.colonies)];

    let h = vec3f(CELL, 0.0, 0.0);
    let sx = state_at(p + h.xyy) - state_at(p - h.xyy);
    let sy = state_at(p + h.yxy) - state_at(p - h.yxy);
    let sz = state_at(p + h.yyx) - state_at(p - h.yyx);
    let grad_p = vec3f(sx.x, sy.x, sz.x) / (2.0 * CELL);
    let grad_w = vec3f(sx.y, sy.y, sz.y) / (2.0 * CELL);
    let here = field(p);
    let wide = here.y;

    let rest = textureLoad(t_rest, texel, 0);
    var health = textureLoad(t_bond, texel, 0);
    let st = textureLoad(t_state, texel, 0);
    var age = st.x;
    var scl = st.y;
    var bud = st.z % 2.0;
    var grab = floor(st.z / 2.0);
    var share = st.w;
    let colony_centre = u.centres[colony_of(meta_data.x, u.colonies)];
    let sd = P.w;
    let shallow = 1.0 - smoothstep(0.3, 0.85, wide);
    let outward = -grad_w / max(length(grad_w), 1e-4);
    let yellow = spore_class(meta_data, u.colonies, u.crust);
    let is_free = age >= 0.6;

    // Budding: membership is decided once, when the neck forms; cleared when
    // the bud has come back.
    if (u.bud_mark > 0.5) {
        if (!is_free && dot(p, u.bud_dir) > u.bud_neck) {
            bud = 1.0;
        } else {
            bud = 0.0;
        }
    }
    if (u.bud_clear > 0.5) {
        bud = 0.0;
    }
    // Grabbing: the spores near the pointer's ray, on the near side, when the
    // drag starts.
    if (u.grab_mark > 0.5) {
        let tg = p - u.grab_origin;
        let ag = dot(tg, u.grab_dir);
        let rg = tg - ag * u.grab_dir;
        let along_g = ag - dot(colony_centre - u.grab_origin, u.grab_dir);
        if (!is_free && dot(rg, rg) < u.grab_radius * u.grab_radius && along_g < 0.1) {
            grab = 1.0;
        } else {
            grab = 0.0;
        }
    }
    if (u.grab_clear > 0.5) {
        grab = 0.0;
    }

    // A spore far from its own colony is in transit: it ignores the mass round
    // it (cohesion, viscosity) and heads home harder, so colonies sort out.
    let colony_r = pow(1.0 / u.colonies, 1.0 / 3.0);
    var transit = 0.0;
    if (u.colonies > 1.5) {
        transit = smoothstep(colony_r * 0.9, colony_r * 1.5, length(colony_centre - p));
    }
    // Cohesion acts at the surface (inside, the wide density's ripples would
    // only stir it up).
    let skin = 1.0 - smoothstep(0.55, 0.9, wide);
    var force = -u.pressure * grad_p + u.cohesion * skin * (1.0 - transit) * grad_w;
    // Collisions: spores packed tighter than grains allow push apart, from the
    // fine grid.
    let hf = vec3f(CELLF, 0.0, 0.0);
    let grad_f = vec3f(
        packing(p + hf.xyy) - packing(p - hf.xyy),
        packing(p + hf.yxy) - packing(p - hf.yxy),
        packing(p + hf.yyx) - packing(p - hf.yyx),
    ) / (2.0 * CELLF);
    force -= u.fine_pressure * grad_f;
    // Sorting: a gentle push toward more of its own kind (crust up the crust
    // share, dark down it), so colours gather into patches and streams.
    let hs = vec3f(CELLF * 1.5, 0.0, 0.0);
    let sx0 = dye_around(p - hs.xyy);
    let sx1 = dye_around(p + hs.xyy);
    let sy0 = dye_around(p - hs.yxy);
    let sy1 = dye_around(p + hs.yxy);
    let sz0 = dye_around(p - hs.yyx);
    let sz1 = dye_around(p + hs.yyx);
    if (min(min(min(sx0, sx1), min(sy0, sy1)), min(sz0, sz1)) >= 0.0) {
        let grad_s = vec3f(sx1 - sx0, sy1 - sy0, sz1 - sz0) / (2.0 * hs.x);
        force += u.sorting * (2.0 * yellow - 1.0) * grad_s;
    }
    // Held near its colony's centre; a bud's spores near the bud's centre;
    // grabbed ones pulled to the pointer.
    if (grab > 0.5) {
        let tgt = u.grab_target - p;
        let tl = length(tgt);
        force += u.grab_pull * tgt * min(1.0, 0.6 / max(tl, 1e-4));
    } else if (bud > 0.5) {
        force += u.bud_pull * (u.bud_centre - p);
    } else {
        force += u.centering * select(1.0, 2.5 + 4.0 * transit, u.colonies > 1.5) * (colony_centre - p);
    }
    // The attractor: spores within reach are drawn in, swirling round the
    // pointer's ray.
    if (u.attract > 0.0) {
        let ta = u.attract_point - p;
        let la = length(ta);
        let wa = exp(-la * la / 0.8);
        force += u.attract * wa * (ta / max(la, 1e-3) + 0.6 * cross(u.ray_dir, ta) / max(la, 1e-3));
    }

    // A growing bud: the colony bulges out along budDir, then a neck squeezes
    // in round the axis.
    let cone = smoothstep(0.55, 0.95, dot(p, u.bud_dir) / max(length(p), 1e-4));
    force += u.bud_grow * cone * u.bud_dir;
    let along = dot(p, u.bud_dir);
    let neck = exp(-pow((along - u.bud_neck) / 0.18, 2.0));
    force -= u.bud_pinch * neck * (p - along * u.bud_dir);

    // Bonds to clump-mates, at the distances they started at.
    let start = i32(meta_data.x);
    let size = i32(meta_data.y);
    let local = index - start;
    if (size > 1) {
        var offs = array<i32, 4>(1, size - 1, 2, size - 2);
        for (var k = 0; k < 4; k += 1) {
            let j = start + (local + offs[k]) % size;
            let d = textureLoad(t_pos, texel_of(j), 0).xyz - p;
            let L = length(d);
            let r = rest[k];
            // A bond snaps when stretched past its rest length by more than
            // tear, and grows back (with the same mate) while near again.
            var hk = health[k];
            if (L - r > u.tear || is_free) {
                hk = 0.0;
            } else if (L < r + 0.25 * u.tear) {
                hk = min(1.0, hk + u.heal * u.dt);
            }
            health[k] = hk;
            force += u.bond * hk * clamp(L - r, -0.05, 0.05) * d / max(L, 1e-5);
        }
    }

    // The current: a slowly changing divergence-free stir.
    let current = u.turbulence * curl(p * u.scale + u.offset + vec3f(0.0, 0.0, u.flow_time));
    // The current stirs the mass; a spore that has strayed feels it much less
    // and is drawn back home.
    let in_mass = smoothstep(0.15, 0.55, wide);
    force += current * mix(0.2, 1.0, in_mass);
    let home = select(colony_centre, u.bud_centre, bud > 0.5) - p;
    if (grab < 0.5) {
        force += u.recall * (1.0 - in_mass) * home / max(length(home), 1e-4);
    }

    // The pointer: a soft tube along its ray drags spores along with its motion
    // and parts them round it. Only the near side is affected.
    let to_p = p - u.ray_origin;
    let radial = to_p - dot(to_p, u.ray_dir) * u.ray_dir;
    let dr = length(radial);
    let along_p = dot(to_p, u.ray_dir) - dot(-u.ray_origin, u.ray_dir);
    let w = exp(-dr * dr / (u.pointer_radius * u.pointer_radius)) * (1.0 - smoothstep(-0.3, 0.2, along_p));
    let push = u.pointer_force * w * (u.ray_vel * 3.0 + radial / max(dr, 1e-4));
    force += push;

    // Released spores feel only the current and the pointer, and float off.
    if (is_free) {
        force = current * 0.6 + push;
    }

    let fl = length(force);
    if (fl > 30.0) {
        force *= 30.0 / fl;
    }
    v += force * u.dt;

    // A puff: spores round the clicked spot, on the near side, are blown
    // outward in a spray (an impulse, one substep).
    if (u.burst_strength > 0.0) {
        let tb = p - u.burst_origin;
        let along_b = dot(tb, u.burst_dir);
        let rb = tb - along_b * u.burst_dir;
        let front = 1.0 - smoothstep(-0.15, 0.25, along_b - dot(u.burst_centre - u.burst_origin, u.burst_dir) + 0.6);
        let wb = exp(-dot(rb, rb) / (u.burst_radius * u.burst_radius)) * front;
        let jitter = vec3f(hash1(sd), hash1(sd + 1.7), hash1(sd + 3.1)) - 0.5;
        let dir_b = normalize(normalize(p - u.burst_centre) - 1.2 * u.burst_dir + 1.1 * jitter);
        v += dir_b * u.burst_strength * wb * (0.5 + hash1(sd + 5.3));
    }

    // Fling: releasing the attractor throws what it gathered back out.
    if (u.fling > 0.0) {
        let tf = p - u.attract_point;
        let lf = length(tf);
        v += u.fling * exp(-lf * lf / 0.5) * normalize(tf + 0.3 * (vec3f(hash1(sd + 12.1), hash1(sd + 13.3), hash1(sd + 14.7)) - 0.5));
    }

    // The crust share round the spore (eased), for its shade: crust among dark
    // grains deepens.
    let around = dye_around(p);
    if (around >= 0.0) {
        share += (around - share) * (1.0 - exp(-3.0 * u.dt));
    }

    // Sporulation: now and then a patch of crust round sporeDir ripens together
    // (swells), bursts as a puff, drifts away and shrinks to nothing; then each
    // grows back beside a clump-mate. Triggered for a single substep.
    if (u.spore_chance > 0.0 && age == 0.0 && bud < 0.5 && yellow > 0.5 && shallow > 0.6 && dot(p, u.spore_dir) > u.spore_cone * length(p) && random01(index, u.step_id) < u.spore_chance) {
        age = 1e-4;
    }
    if (age > 0.0) {
        let was = age;
        age += u.dt;
        if (age < 0.6) {
            scl = 1.0 + 0.45 * age / 0.6;
        }
        if (was < 0.6 && age >= 0.6) {
            v += normalize(outward + 0.4 * (vec3f(hash1(sd + 2.1), hash1(sd + 4.3), hash1(sd + 6.5)) - 0.5)) * (0.7 + 0.8 * hash1(sd + 8.7));
        }
        if (age >= 0.6) {
            scl = mix(1.45, 1.0, smoothstep(0.6, 1.2, age)) * (1.0 - smoothstep(2.5, 4.5, age));
        }
        if (age > 4.5) {
            let j = start + (local + 1) % max(size, 1);
            let jitter = vec3f(hash1(sd + 9.1), hash1(sd + 10.3), hash1(sd + 11.7)) - 0.5;
            p = textureLoad(t_pos, texel_of(j), 0).xyz + jitter * 0.02;
            v = vec3f(0.0);
            age = -1.2;
            scl = 0.0;
        }
    } else if (age < 0.0) {
        age = min(age + u.dt, 0.0);
        scl = 1.0 + age / 1.2;
    }

    // Viscosity: each spore eases toward its neighbourhood's velocity, so the
    // mass moves as one goo (XSPH).
    if (age < 0.6) {
        let v_avg = sample_atlas(t_momentum, p).rgb / max(here.x, 0.05);
        v = mix(v, v_avg, (1.0 - exp(-u.viscosity * u.dt)) * smoothstep(0.05, 0.3, here.x) * (1.0 - transit));
    }
    v *= exp(-select(u.drag * u.drag_scale, 0.5, age >= 0.6) * u.dt);
    p += v * u.dt;
    // The swell itself: while a pulse fills, the mass expands from its colony's
    // centre (more on the pulse's side), and shrinks back as it sags.
    if (age < 0.6) {
        p += (p - g_centre) * (0.15 * u.pulse_rate * u.dt * pulse_side(p));
    }

    var out: SimOutputs;
    out.position = vec4f(p, P.w);
    // Surface proximity for ambient occlusion; released spores are in the open.
    out.velocity = vec4f(v, select(shallow, 1.0, age >= 0.6));
    out.bond = health;
    out.state = vec4f(age, scl, bud + 2.0 * grab, share);
    return out;
}

@fragment
fn fs_update(input: FullscreenInput) -> SimOutputs {
    return update_texel(vec2i(input.position.xy));
}

@fragment
fn fs_update_main(input: FullscreenInput) -> MainOutputs {
    let out = update_texel(vec2i(input.position.xy));
    return MainOutputs(out.position, out.velocity);
}

@fragment
fn fs_update_aux(input: FullscreenInput) -> AuxOutputs {
    let out = update_texel(vec2i(input.position.xy));
    return AuxOutputs(out.bond, out.state);
}

// Drawn positions sit between the last two simulation steps. b.w is retained.
@fragment
fn fs_lerp(input: FullscreenInput) -> @location(0) vec4f {
    let c = vec2i(input.position.xy);
    let b = textureLoad(t_b, c, 0);
    return vec4f(mix(textureLoad(t_a, c, 0).xyz, b.xyz, u.alpha), b.w);
}

@fragment
fn fs_copy(input: FullscreenInput) -> @location(0) vec4f {
    return textureLoad(t_source, vec2i(input.position.xy), 0);
}

// Lighting per grain, once a frame, eased over a few frames so grains near a
// shadow's edge do not flicker as they jostle. r: key light; g: scattered
// light through the mass.
fn spore_lit(centre: vec3f) -> f32 {
    let sc = u.shadow_matrix * vec4f(centre + normalize(u.light_direction) * u.radius * 1.5, 1.0);
    let q = sc.xyz / sc.w * 0.5 + vec3f(0.5);
    if (any(q < vec3f(0.0)) || any(q > vec3f(1.0))) {
        return 1.0;
    }
    let texel = 0.75 / u.shadow_map_size;
    return 0.25 * (
        textureSampleCompareLevel(t_shadow_map, shadow_compare, q.xy + vec2f(-texel.x, -texel.y), q.z - 0.0015)
        + textureSampleCompareLevel(t_shadow_map, shadow_compare, q.xy + vec2f(texel.x, -texel.y), q.z - 0.0015)
        + textureSampleCompareLevel(t_shadow_map, shadow_compare, q.xy + vec2f(-texel.x, texel.y), q.z - 0.0015)
        + textureSampleCompareLevel(t_shadow_map, shadow_compare, q.xy + vec2f(texel.x, texel.y), q.z - 0.0015)
    );
}

fn spore_through(centre: vec3f, mfp: f32) -> f32 {
    let sc = u.shadow_matrix * vec4f(centre, 1.0);
    let q = sc.xyz / sc.w * 0.5 + vec3f(0.5);
    if (any(q.xy < vec2f(0.0)) || any(q.xy > vec2f(1.0))) {
        return 1.0;
    }
    let uv_per_world = 0.5 * length(vec3f(u.shadow_matrix[0][0], u.shadow_matrix[1][0], u.shadow_matrix[2][0]));
    let world_per_depth = 2.0 / length(vec3f(u.shadow_matrix[0][2], u.shadow_matrix[1][2], u.shadow_matrix[2][2]));
    let spread = 1.5 * mfp * uv_per_world;
    var t = 0.0;
    for (var i = 0; i < 5; i += 1) {
        let a = f32(i) * 1.5707963 + 0.4;
        let o = select(vec2f(cos(a), sin(a)) * spread, vec2f(0.0), i == 0);
        let stexel = vec2i(clamp(q.xy + o, vec2f(0.0), vec2f(1.0)) * u.shadow_map_size);
        let shadow_depth = textureLoad(t_shadow_map, min(stexel, vec2i(u.shadow_map_size) - vec2i(1)), 0);
        let thick = max(min(q.z, 1.0) - shadow_depth, 0.0) * world_per_depth;
        t += exp(-thick / mfp);
    }
    return t * 0.2;
}

@fragment
fn fs_light(input: FullscreenInput) -> @location(0) vec4f {
    let c = vec2i(input.position.xy);
    var light = vec2f(1.0, select(0.0, 1.0, u.translucency > 0.0));
    if (u.shadow_enabled > 0.5) {
        let centre = (u.colony_matrix * vec4f(textureLoad(t_pos, c, 0).xyz, 1.0)).xyz;
        light.r = spore_lit(centre);
        if (u.translucency > 0.0) {
            light.g = spore_through(centre, mix(0.01, 0.08, u.translucency));
        } else {
            light.g = 0.0;
        }
    }
    return vec4f(mix(textureLoad(t_prev, c, 0).rg, light, u.blend), 0.0, 1.0);
}
