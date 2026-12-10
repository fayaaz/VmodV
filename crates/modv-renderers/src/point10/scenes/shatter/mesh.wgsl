// Shatter mesh shader: a WGSL port of `2/materials.js` (shell / fill / plain
// surfaces over the shared noise library) lit by the model in
// `modules/pipeline/PipelineMaterial.js` + `shaders/pipeline/brdf.js`:
// direct key light (GGX + Charlie sheen + thin-sheet transmission), SH
// irradiance from the baked studio (key removed), prefiltered-cube specular
// (split-sum fit), the half-res temporal shadow mask (`mask.wgsl`,
// ported from ShadowMaskPass) sampled with the giUpsample weights and the
// per-pixel `getShadow` PCSS fallback, plus the noise-free
// `getShadowFixed` for the transmission back term.
// `vObjectPosition` is the pre-instance position, exactly as upstream.

struct Frame {
    view_proj: mat4x4<f32>,
    shadow_vp: mat4x4<f32>,
    shadow_matrix: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    sh: array<vec4<f32>, 9>,
    misc: vec4<f32>, // x: mode (0 instanced, 1 pieces, 2 identity), y: envMaxLod, z: frame counter
};
struct Mat {
    outer_color: vec4<f32>,
    inner_color: vec4<f32>,
    glow_color: vec4<f32>,
    rim_color: vec4<f32>,
    film: vec4<f32>,
    fill_color: vec4<f32>,
    plain_color: vec4<f32>,
    p1: vec4<f32>, // outer_rough, inner_rough, rim, pattern
    p2: vec4<f32>, // outer_specular, through, outer_metal, glow
    p3: vec4<f32>, // fill_rough, fill_through, sacs, molten
    p4: vec4<f32>, // plain_specular, plain_through, burn, lite
    p5: vec4<f32>, // kind (0 shell, 1 fill, 2 plain), base_roughness, sheen_roughness, frame_pad
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> mat: Mat;
@group(0) @binding(2) var env_map: texture_cube<f32>;
@group(0) @binding(3) var env_sampler: sampler;
@group(0) @binding(4) var shadow_map: texture_depth_2d;
@group(0) @binding(5) var shadow_cmp: sampler_comparison;
@group(0) @binding(6) var<storage, read> pieces: array<mat4x4<f32>>;
@group(0) @binding(7) var shadow_mask: texture_2d<f32>;
@group(0) @binding(8) var shadow_geo: texture_2d<f32>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) shell: f32,
    @location(3) home: vec3<f32>,
    @location(4) piece: f32,
    @location(5) imat0: vec4<f32>,
    @location(6) imat1: vec4<f32>,
    @location(7) imat2: vec4<f32>,
    @location(8) imat3: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) obj_pos: vec3<f32>,
    @location(3) home: vec3<f32>,
    @location(4) shell: f32,
};

fn model_matrix(input: VsIn) -> mat4x4<f32> {
    let mode = frame.misc.x;
    if (mode < 0.5) {
        return mat4x4<f32>(input.imat0, input.imat1, input.imat2, input.imat3);
    }
    if (mode < 1.5) {
        return pieces[u32(input.piece)];
    }
    return mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
}

fn transform_normal(m: mat4x4<f32>, n: vec3<f32>) -> vec3<f32> {
    // PipelineMaterial's instancing correction (van der Meer): scale the
    // normal by the inverse column lengths before the matrix multiply.
    let im = mat3x3<f32>(m[0].xyz, m[1].xyz, m[2].xyz);
    let lens = vec3<f32>(dot(im[0], im[0]), dot(im[1], im[1]), dot(im[2], im[2]));
    return normalize(im * (n / lens));
}

@vertex
fn vs_main(input: VsIn) -> VsOut {
    let m = model_matrix(input);
    let world = m * vec4<f32>(input.pos, 1.0);
    var out: VsOut;
    out.clip = frame.view_proj * world;
    out.world_pos = world.xyz;
    out.world_normal = transform_normal(m, input.norm);
    out.obj_pos = input.pos;
    out.home = input.home;
    out.shell = input.shell;
    return out;
}

@vertex
fn vs_shadow(input: VsIn) -> @builtin(position) vec4<f32> {
    let m = model_matrix(input);
    let world = m * vec4<f32>(input.pos, 1.0);
    return frame.shadow_vp * world;
}

// Depth prepass for the shadow mask trace (upstream's depth prepass).
@vertex
fn vs_depth(input: VsIn) -> @builtin(position) vec4<f32> {
    let m = model_matrix(input);
    let world = m * vec4<f32>(input.pos, 1.0);
    return frame.view_proj * world;
}

// ---------------------------------------------------------------- noise GLSL

fn f_hash(p_in: vec3<f32>) -> f32 {
    var p = fract(p_in * vec3<f32>(443.897, 441.423, 437.195));
    p += vec3<f32>(dot(p, p.yzx + vec3<f32>(19.19)));
    return fract((p.x + p.y) * p.z);
}

fn f_noise(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    return mix(
        mix(mix(f_hash(i), f_hash(i + vec3<f32>(1.0, 0.0, 0.0)), f.x),
            mix(f_hash(i + vec3<f32>(0.0, 1.0, 0.0)), f_hash(i + vec3<f32>(1.0, 1.0, 0.0)), f.x), f.y),
        mix(mix(f_hash(i + vec3<f32>(0.0, 0.0, 1.0)), f_hash(i + vec3<f32>(1.0, 0.0, 1.0)), f.x),
            mix(f_hash(i + vec3<f32>(0.0, 1.0, 1.0)), f_hash(i + vec3<f32>(1.0, 1.0, 1.0)), f.x), f.y),
        f.z);
}

// Distances to the nearest and second nearest cell points.
fn f_worley(p: vec3<f32>) -> vec2<f32> {
    let i = floor(p);
    let f = fract(p);
    var d1 = 8.0;
    var d2 = 8.0;
    for (var z = -1; z <= 1; z++) {
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let o = vec3<f32>(f32(x), f32(y), f32(z));
                let c = i + o;
                let d = o + vec3<f32>(f_hash(c), f_hash(c + vec3<f32>(17.31)), f_hash(c + vec3<f32>(41.77))) - f;
                let l = dot(d, d);
                if (l < d1) { d2 = d1; d1 = l; } else if (l < d2) { d2 = l; }
            }
        }
    }
    return vec2<f32>(sqrt(d1), sqrt(d2));
}

// Screen-space bump from a height field (Mikkelsen).
fn f_bump(n_in: vec3<f32>, pos: vec3<f32>, h: f32, scale: f32) -> vec3<f32> {
    let dpdx_pos = dpdx(pos);
    let dpdy_pos = dpdy(pos);
    let r1 = cross(dpdy_pos, n_in);
    let r2 = cross(n_in, dpdx_pos);
    let det = dot(dpdx_pos, r1);
    let grad = sign(det) * (dpdx(h) * r1 + dpdy(h) * r2);
    return normalize(abs(det) * n_in - scale * grad);
}

// Chip-lite variants (materials.js `#ifdef CHIP_LITE`): every noise at its
// mean, no bump. `fNoiseExact` (film thickness wander) keeps the real noise.
fn f_n(p: vec3<f32>) -> f32 {
    if (mat.p4.w > 0.5) { return 0.5; }
    return f_noise(p);
}
fn f_w(p: vec3<f32>) -> vec2<f32> {
    if (mat.p4.w > 0.5) { return vec2<f32>(0.45, 0.75); }
    return f_worley(p);
}
fn f_b(n_in: vec3<f32>, pos: vec3<f32>, h: f32, scale: f32) -> vec3<f32> {
    if (mat.p4.w > 0.5) { return n_in; }
    return f_bump(n_in, pos, h, scale);
}

// ------------------------------------------------------------------- surface

struct Surface {
    albedo: vec3<f32>,
    roughness: f32,
    metalness: f32,
    normal: vec3<f32>,
    emissive: vec3<f32>,
    sheen_color: vec3<f32>,
    sheen_roughness: f32,
    transmission: vec3<f32>,
    specular: f32,
};

fn molten_surface(s: ptr<function, Surface>, p: vec3<f32>) {
    let glow_c = mat.glow_color.xyz;
    let glow = mat.p2.w;
    let molten = mat.p3.w;
    let burn = mat.p4.z;
    if (glow <= 0.0) { return; }
    var flame = 1.0;
    var hot = 0.0;
    if (burn > 0.0) {
        let q = p * 3.0 + vec3<f32>(f_n(p * 2.0), f_n(p * 2.0 + vec3<f32>(5.2)), f_n(p * 2.0 + vec3<f32>(9.7))) * 1.5;
        let f = f_n(q) * 0.55 + f_n(q * 2.3) * 0.3 + f_n(q * 5.1) * 0.15;
        hot = smoothstep(0.5, 0.75, f) * burn;
        flame = mix(1.0, 0.3 + 2.0 * f * f, burn);
        s.specular *= 1.0 - burn;
        s.roughness = mix(s.roughness, 1.0, burn);
    }
    let w = f_w(p * 7.0);
    let crack = 1.0 - smoothstep(0.0, 0.1 + 0.08 * f_n(p * 9.0), w.y - w.x);
    let crust = molten * (1.0 - crack);
    s.albedo = mix(s.albedo, vec3<f32>(0.03, 0.025, 0.022), crust);
    s.roughness = mix(s.roughness, 0.85, crust);
    s.transmission *= 1.0 - crust;
    s.normal = f_b(s.normal, world_pos_ofs, crust * w.x * 0.01, 1.0);
    s.emissive = (glow_c * flame + vec3<f32>(1.0, 0.42, 0.08) * hot * 2.5) * glow * mix(1.0, crack * (0.6 + 0.8 * f_n(p * 4.0)), molten);
}

// Filled per fragment before surface() runs (GLSL's vWorldPosition).
var<private> world_pos_ofs: vec3<f32>;

// CIE 1931 colour matching, as sums of Gaussians (Wyman, Sloan & Shirley 2013).
fn cie(nm: f32) -> vec3<f32> {
    let t1 = (nm - 442.0) * select(0.0374, 0.0624, nm < 442.0);
    let t2 = (nm - 599.8) * select(0.0323, 0.0264, nm < 599.8);
    let t3 = (nm - 501.1) * select(0.0382, 0.0490, nm < 501.1);
    let x = 0.362 * exp(-0.5 * t1 * t1) + 1.056 * exp(-0.5 * t2 * t2) - 0.065 * exp(-0.5 * t3 * t3);
    let u1 = (nm - 568.8) * select(0.0247, 0.0213, nm < 568.8);
    let u2 = (nm - 530.9) * select(0.0322, 0.0613, nm < 530.9);
    let y = 0.821 * exp(-0.5 * u1 * u1) + 0.286 * exp(-0.5 * u2 * u2);
    let v1 = (nm - 437.0) * select(0.0278, 0.0845, nm < 437.0);
    let v2 = (nm - 459.0) * select(0.0725, 0.0385, nm < 459.0);
    let z = 1.217 * exp(-0.5 * v1 * v1) + 0.681 * exp(-0.5 * v2 * v2);
    return vec3<f32>(x, y, z);
}

fn thin_film(cos1_in: f32, n2: f32, n3: f32, d: f32) -> vec3<f32> {
    let cos1 = cos1_in;
    let sin1 = sqrt(max(1.0 - cos1 * cos1, 0.0));
    let cos2 = sqrt(max(1.0 - sin1 * sin1 / (n2 * n2), 0.0));
    let cos3 = sqrt(max(1.0 - sin1 * sin1 / (n3 * n3), 0.0));
    let rs12 = (cos1 - n2 * cos2) / (cos1 + n2 * cos2);
    let rp12 = (n2 * cos1 - cos2) / (n2 * cos1 + cos2);
    let rs23 = (n2 * cos2 - n3 * cos3) / (n2 * cos2 + n3 * cos3);
    let rp23 = (n3 * cos2 - n2 * cos3) / (n3 * cos2 + n2 * cos3);
    var xyz = vec3<f32>(0.0);
    var white = 0.0;
    for (var i = 0; i < 16; i++) {
        let nm = 400.0 + 20.0 * f32(i);
        let c = cos(4.0 * 3.14159265 * n2 * d * cos2 / nm);
        let rs = (rs12 * rs12 + rs23 * rs23 + 2.0 * rs12 * rs23 * c) / (1.0 + rs12 * rs12 * rs23 * rs23 + 2.0 * rs12 * rs23 * c);
        let rp = (rp12 * rp12 + rp23 * rp23 + 2.0 * rp12 * rp23 * c) / (1.0 + rp12 * rp12 * rp23 * rp23 + 2.0 * rp12 * rp23 * c);
        let m = cie(nm);
        xyz += m * 0.5 * (rs + rp);
        white += m.y;
    }
    xyz /= white;
    let to_srgb = mat3x3<f32>(
        vec3<f32>(3.2406, -0.9689, 0.0557),
        vec3<f32>(-1.5372, 1.8758, -0.2040),
        vec3<f32>(-0.4986, 0.0415, 1.0570),
    );
    return max(to_srgb * xyz, vec3<f32>(0.0));
}

fn film_surface(s: ptr<function, Surface>, o: f32, n: vec3<f32>, home: vec3<f32>) {
    let v = normalize(frame.camera_pos.xyz - world_pos_ofs);
    let cos_v = clamp(dot(s.normal, v), 0.0, 1.0);
    let wander = f_noise(home * 1.2 + vec3<f32>(2.0)) * 0.7 + f_noise(home * 3.1) * 0.3;
    let d = mix(mat.film.z, mat.film.w, wander);
    let r = thin_film(cos_v, mat.film.x, mat.film.y, d);
    s.albedo = mix(mat.inner_color.xyz, r, o);
    s.metalness = o;
    s.roughness = mix(mat.p1.y, mat.p1.x, o);
    s.specular = mix(1.0, mat.p2.x, o);
    _ = n;
}

fn rock_or_metal(s: ptr<function, Surface>, p: vec3<f32>, v_shell: f32, home: vec3<f32>) {
    let rim = mat.p1.z;
    let pattern = mat.p1.w;
    let o = smoothstep(1.0 - rim, 1.0 - rim * 0.6, v_shell);
    let inside = 1.0 - v_shell;
    if (pattern > 6.5) {
        film_surface(s, o, (*s).normal, home);
    } else if (pattern > 5.5) {
        // Obsidian: black glass outside, burning inside.
        let q = p * 3.0 + vec3<f32>(f_n(p * 2.0), f_n(p * 2.0 + vec3<f32>(5.2)), f_n(p * 2.0 + vec3<f32>(9.7))) * 1.5;
        let f = f_n(q) * 0.55 + f_n(q * 2.3) * 0.3 + f_n(q * 5.1) * 0.15;
        let hot = smoothstep(0.5, 0.75, f);
        let fire = (mat.glow_color.xyz * (0.3 + 2.0 * f * f) + vec3<f32>(1.0, 0.6, 0.25) * hot * 1.5) * mat.p2.w;
        let wp = p + vec3<f32>(f_n(p * 4.0), f_n(p * 4.0 + vec3<f32>(3.3)), f_n(p * 4.0 + vec3<f32>(6.1))) * 0.12;
        let w = f_w(wp * 5.0);
        let line = (1.0 - smoothstep(0.0, 0.04, w.y - w.x)) * smoothstep(0.3, 0.6, f_n(p * 2.0 + vec3<f32>(11.0)));
        let wall = step(1e-5, fwidth(v_shell));
        let v = normalize(frame.camera_pos.xyz - world_pos_ofs);
        let rim_light = pow(1.0 - max(dot(s.normal, v), 0.0), 6.0);
        let white = vec3<f32>(1.0, 0.8, 0.5);
        s.albedo = mix(vec3<f32>(0.08, 0.01, 0.0), mat.outer_color.xyz, o) * (1.0 - line * o);
        s.roughness = mix(1.0, mat.p1.x * (0.8 + 0.4 * f_n(p * 8.0)), o);
        s.specular = mix(0.0, mat.p2.x, o);
        s.emissive = fire * (1.0 - o) * mix(0.25, 1.0, wall) + (mat.glow_color.xyz + white) * mat.p2.w * wall * (1.0 - o) * 0.8;
        s.emissive += ((mat.glow_color.xyz + white * line) * mat.p2.w * line + mat.rim_color.xyz * rim_light) * o;
    } else if (pattern < 4.5) {
        // Lava rock: plaster outside over faceted hot rock.
        let tooth = f_n(p * 45.0) * 0.5 + f_n(p * 110.0) * 0.3 + f_n(p * 260.0) * 0.2;
        let w = f_w(p * 9.0);
        let facet = w.x * 0.7 + f_w(p * 23.0).x * 0.3;
        let seam = 1.0 - smoothstep(0.0, 0.1, w.y - w.x);
        let plaster = mat.outer_color.xyz * (0.86 + 0.14 * tooth);
        let rock = mat.inner_color.xyz * (0.7 + 0.6 * f_n(p * 5.0)) * (1.0 - 0.6 * seam);
        s.albedo = mix(rock, plaster, o);
        s.roughness = mix(mat.p1.y, mat.p1.x, o);
        s.specular = mix(1.0, mat.p2.x, o);
        let h = mix(facet * 1.8, tooth * 0.6, o);
        s.normal = f_b(s.normal, world_pos_ofs, h * 0.01, 1.0);
        let ridge = 1.0 - abs(2.0 * f_n(p * 4.0 + f_n(p * 9.0)) - 1.0);
        let crack = smoothstep(0.88, 0.985, ridge) * (0.5 + 0.5 * seam);
        let deep = pow(inside, 3.0);
        let heat = mat.p2.w * (1.0 - o) * deep * (crack + 0.025 + 0.04 * f_n(p * 2.0));
        s.emissive = mat.glow_color.xyz * heat;
    } else {
        // Bronze over verdigris.
        let mottle = f_n(p * 6.0) * 0.6 + f_n(p * 19.0) * 0.4;
        let pits = smoothstep(0.08, 0.3, f_w(p * 30.0).x);
        let bronze = mat.outer_color.xyz * mix(0.45, 1.1, mottle * mottle) * mix(0.55, 1.0, pits);
        let green = f_n(p * 5.0) * 0.6 + f_n(p * 14.0) * 0.4;
        let spots = smoothstep(0.45, 0.62, green + 0.25 * (1.0 - o) - 0.15);
        let corroded = mat.outer_color.xyz * 0.35 * (0.75 + 0.5 * f_n(p * 18.0));
        let verdigris = mat.inner_color.xyz * (0.65 + 0.5 * f_n(p * 22.0));
        let inner = mix(corroded, verdigris, spots);
        s.albedo = mix(inner, bronze, o);
        s.metalness = mix(1.0 - spots, mat.p2.z, o);
        s.roughness = mix(mix(0.6, mat.p1.y, spots), mix(0.28, mat.p1.x + 0.2, mottle * (1.0 - 0.5 * pits)), o);
        let h = mix(green * 1.2 + f_w(p * 20.0).x * 0.6, pits * 0.3 + mottle * 0.15, o);
        s.normal = f_b(s.normal, world_pos_ofs, h * 0.006, 1.0);
    }
}

fn shell_surface(s: ptr<function, Surface>, p: vec3<f32>, v_shell: f32, home: vec3<f32>) {
    let pattern = mat.p1.w;
    if (pattern > 3.5) {
        rock_or_metal(s, p, v_shell, home);
        return;
    }
    let rim = mat.p1.z;
    let o = smoothstep(1.0 - rim, 1.0 - rim * 0.6, v_shell);
    var h = 0.0;
    var outer = mat.outer_color.xyz;
    var rough = mat.p1.x;
    if (pattern > 0.5 && pattern < 1.5) {
        let gland = smoothstep(0.05, 0.55, f_w(p * 42.0).x);
        outer *= (0.8 + 0.2 * gland) * (0.92 + 0.16 * f_n(p * 7.0));
        rough += 0.2 * (1.0 - gland);
        h = gland * 0.7;
    } else if (pattern > 1.5 && pattern < 2.5) {
        let spot = smoothstep(0.62, 0.75, f_n(p * 22.0)) * 0.5 + smoothstep(0.7, 0.8, f_n(p * 60.0)) * 0.3;
        outer *= (1.0 - spot) * (0.94 + 0.12 * f_n(p * 5.0));
        h = f_n(p * 120.0) * 0.3;
    } else if (pattern > 2.5) {
        h = f_n(p * 6.0) * 0.6;
    }
    let grain = f_n(p * 34.0) * 0.6 + f_n(p * 90.0) * 0.4;
    let inner = mat.inner_color.xyz * (0.9 + 0.1 * grain);
    s.albedo = mix(inner, outer, o);
    s.roughness = mix(mat.p1.y, rough, o);
    s.specular = mix(1.0, mat.p2.x, o);
    s.sheen_color = vec3<f32>(0.1) * (1.0 - o);
    s.transmission = mat.inner_color.xyz * mat.p2.y * (1.0 - o);
    h = mix(grain * 0.5, h, o);
    s.normal = f_b(s.normal, world_pos_ofs, h * 0.004, 1.0);
}

fn fill_surface(s: ptr<function, Surface>, p: vec3<f32>) {
    let w = f_w(vec3<f32>(p.x * 1.6, p.y * 6.0, p.z * 6.0));
    let sac = mix(1.0, smoothstep(0.02, 0.35, w.y - w.x), mat.p3.z);
    let glow_n = f_n(p * 4.0);
    s.albedo = mat.fill_color.xyz * mix(0.6, 1.1, sac) * (0.92 + 0.16 * glow_n);
    s.roughness = mix(0.35, mat.p3.x, sac);
    s.transmission = mat.fill_color.xyz * mat.p3.y;
    s.sheen_color = vec3<f32>(0.14) * sac;
    s.specular = 1.4;
    molten_surface(s, p);
}

fn plain_surface(s: ptr<function, Surface>, p: vec3<f32>) {
    s.albedo = mat.plain_color.xyz * (0.94 + 0.12 * f_n(p * 30.0));
    s.transmission = mat.plain_color.xyz * mat.p4.y;
    s.specular = mat.p4.x;
    molten_surface(s, p);
}

// --------------------------------------------------------------------- BRDF

const PI: f32 = 3.141592653589793;
const INV_PI: f32 = 0.3183098861837907;

fn max3(v: vec3<f32>) -> f32 { return max(v.x, max(v.y, v.z)); }

fn f_schlick(u: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - u, 5.0);
}

fn d_ggx(ndh: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let f = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / (PI * f * f);
}

fn v_smith(alpha: f32, ndv: f32, ndl: f32) -> f32 {
    let a2 = alpha * alpha;
    let gv = ndl * sqrt(ndv * ndv * (1.0 - a2) + a2);
    let gl = ndv * sqrt(ndl * ndl * (1.0 - a2) + a2);
    return 0.5 / max(gv + gl, 1e-6);
}

fn d_charlie(rough: f32, ndh: f32) -> f32 {
    let alpha = rough * rough;
    let inv_alpha = 1.0 / alpha;
    let sin2h = max(1.0 - ndh * ndh, 0.0078125);
    return (2.0 + inv_alpha) * pow(sin2h, inv_alpha * 0.5) / (2.0 * PI);
}

fn v_neubelt(ndv: f32, ndl: f32) -> f32 {
    return clamp(1.0 / (4.0 * (ndv + ndl - ndv * ndl)), 0.0, 1.0);
}

fn env_brdf_approx(rough: f32, ndv: f32) -> vec2<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = rough * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * ndv)) * r.x + r.y;
    return vec2<f32>(-1.04, 1.04) * a004 + r.zw;
}

fn ibl_sheen_brdf(ndv: f32, rough: f32) -> f32 {
    let r2 = rough * rough;
    let r_inv = 1.0 / (rough + 0.1);
    let a = -1.9362 + 1.0678 * rough + 0.4573 * r2 - 0.8469 * r_inv;
    let b = -0.6014 + 0.5538 * rough - 0.4670 * r2 - 0.1255 * r_inv;
    return clamp(exp(a * ndv + b), 0.0, 1.0);
}

fn specular_occlusion(ndv: f32, ao: f32, rough: f32) -> f32 {
    return clamp(pow(ndv + ao, exp2(-16.0 * rough - 1.0)) - 1.0 + ao, 0.0, 1.0);
}

fn eval_sh(n: vec3<f32>) -> vec3<f32> {
    return frame.sh[0].xyz * 0.282095
        + frame.sh[1].xyz * (0.488603 * n.y)
        + frame.sh[2].xyz * (0.488603 * n.z)
        + frame.sh[3].xyz * (0.488603 * n.x)
        + frame.sh[4].xyz * (1.092548 * n.x * n.y)
        + frame.sh[5].xyz * (1.092548 * n.y * n.z)
        + frame.sh[6].xyz * (0.315392 * (3.0 * n.z * n.z - 1.0))
        + frame.sh[7].xyz * (1.092548 * n.x * n.z)
        + frame.sh[8].xyz * (0.546274 * (n.x * n.x - n.y * n.y));
}

// ------------------------------------------------- shadow (getShadowFixed)

fn shadow_vogel(i: i32, n: i32, phi: f32, jitter: f32) -> vec2<f32> {
    let r = sqrt((f32(i) + jitter) / f32(n));
    let a = f32(i) * 2.399963229728653 + phi;
    return r * vec2<f32>(cos(a), sin(a));
}

fn shadow_noise(p: vec2<f32>) -> vec2<f32> {
    // Screen-space hash pair (upstream rotates the kernel by this per pixel;
    // ours is static per pixel instead of rotating by frame, since there is
    // no temporal denoise accumulation).
    let h1 = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
    let h2 = fract(52.9829189 * fract(dot(p + vec2<f32>(17.31, 9.77), vec2<f32>(0.06711056, 0.00583715))));
    return vec2<f32>(h1, h2);
}

fn shadow_raw_depth(uv: vec2<f32>) -> f32 {
    let c = clamp(vec2<i32>(uv * 2048.0), vec2<i32>(0), vec2<i32>(2047));
    return textureLoad(shadow_map, c, 0u);
}

fn shadow_plane_gradient(n: vec3<f32>, ndl: f32, world_per_uv: f32, world_per_depth: f32) -> vec2<f32> {
    let m = frame.shadow_matrix;
    let x_axis = normalize(vec3<f32>(m[0][0], m[1][0], m[2][0]));
    let y_axis = normalize(vec3<f32>(m[0][1], m[1][1], m[2][1]));
    return vec2<f32>(dot(n, x_axis), dot(n, y_axis)) / max(ndl, 0.125) * (world_per_uv / world_per_depth);
}

fn shadow_ref(z_r: f32, grad: vec2<f32>, o: vec2<f32>, texel: f32) -> f32 {
    return z_r - 0.0005 + min(dot(grad, o), 0.0) - length(grad) * texel;
}

fn get_shadow_fixed(world_pos: vec3<f32>, world_normal: vec3<f32>, radius_texels: f32) -> f32 {
    let m = frame.shadow_matrix;
    let row0 = vec3<f32>(m[0][0], m[1][0], m[2][0]);
    let row2 = vec3<f32>(m[0][2], m[1][2], m[2][2]);
    let l_dir = -normalize(row2);
    let world_per_uv = 2.0 / length(row0);
    let world_per_depth = 2.0 / length(row2);
    let n = normalize(world_normal);
    let ndl = dot(n, l_dir);
    if (ndl <= 0.0) { return 1.0; }
    let map_size = 2048.0;
    let texel_world = world_per_uv / map_size;
    let offset = n * (0.02 + texel_world * (1.5 + 3.0 * (1.0 - ndl)));
    let sc = m * vec4<f32>(world_pos + offset, 1.0);
    let c = sc.xyz / sc.w * 0.5 + 0.5;
    let edge = min(c.xy, 1.0 - c.xy);
    let fade = smoothstep(0.0, 0.02, min(edge.x, edge.y)) * step(0.0, c.z);
    if (fade <= 0.0) { return 1.0; }
    let z_r = min(c.z, 1.0);
    let grad = shadow_plane_gradient(n, ndl, world_per_uv, world_per_depth);
    let radius = radius_texels / map_size;
    var lit = 0.0;
    for (var i = 0; i < 12; i++) {
        let o = shadow_vogel(i, 12, 0.0, 0.5) * radius;
        lit += textureSampleCompare(shadow_map, shadow_cmp, c.xy + o, shadow_ref(z_r, grad, o, 1.0 / map_size));
    }
    return mix(1.0, lit / 12.0, fade * smoothstep(0.0, 0.12, ndl));
}

// PCSS-style direct shadow (`shadow.js getShadow` without the temporal
// denoised mask): blocker search, penumbra from the blocker depth gap and
// the softbox size (tan(0.45) * 0.8 from the studio bake), PCF taps. The
// kernel rotation is static per pixel (see shadow_noise).
fn get_shadow(world_pos: vec3<f32>, world_normal: vec3<f32>, frag_xy: vec2<f32>) -> f32 {
    let m = frame.shadow_matrix;
    let row0 = vec3<f32>(m[0][0], m[1][0], m[2][0]);
    let row2 = vec3<f32>(m[0][2], m[1][2], m[2][2]);
    let l_dir = -normalize(row2);
    let world_per_uv = 2.0 / length(row0);
    let world_per_depth = 2.0 / length(row2);
    let n = normalize(world_normal);
    let ndl = dot(n, l_dir);
    if (ndl <= 0.0) { return 1.0; }
    let map_size = 2048.0;
    let texel_world = world_per_uv / map_size;
    // 0.06 rather than upstream's shadowNormalBias 0.02: see mod.rs (the
    // missing GI bounce would otherwise leave a hard grazing wedge).
    let offset = n * (0.06 + texel_world * (1.5 + 3.0 * (1.0 - ndl)));
    let sc = m * vec4<f32>(world_pos + offset, 1.0);
    var c = sc.xyz / sc.w * 0.5 + 0.5;
    let edge = min(c.xy, 1.0 - c.xy);
    let fade = smoothstep(0.0, 0.02, min(edge.x, edge.y)) * step(0.0, c.z);
    if (fade <= 0.0) { return 1.0; }
    let z_r = min(c.z, 1.0);
    let grad = shadow_plane_gradient(n, ndl, world_per_uv, world_per_depth);
    // Rotating by frame: successive frames sample different taps, so the
    // eye/display averages the PCF grain (upstream denoises temporally).
    let noise = shadow_noise(frag_xy + vec2<f32>(frame.misc.z * 17.31, frame.misc.z * 9.77));
    let phi = noise.x * 6.283185307179586;
    let texel = 1.0 / map_size;
    let light_size = 0.386; // tan(keySize 0.45) * 0.8, from the studio bake
    let search_radius = clamp(light_size * c.z * world_per_depth / world_per_uv, texel, 0.12);
    let d_c = shadow_raw_depth(c.xy);
    var blockers = select(0.0, 1.0, d_c < shadow_ref(z_r, grad, vec2<f32>(0.0), texel));
    var blocker_sum = d_c * blockers;
    for (var i = 0; i < 24; i++) {
        var o = shadow_vogel(i, 24, phi, noise.y);
        o *= length(o) * search_radius;
        let d = shadow_raw_depth(c.xy + o);
        if (d < shadow_ref(z_r, grad, o, texel)) {
            blocker_sum += d;
            blockers += 1.0;
        }
    }
    if (blockers == 0.0) { return 1.0; }
    let z_b = blocker_sum / blockers;
    let penumbra = (c.z - z_b) * world_per_depth * light_size / world_per_uv;
    // A small floor keeps the contact terminator from going knife-edge
    // (upstream's temporal mask denoise provides the equivalent smoothing).
    let radius = clamp(max(penumbra, 0.015), texel, 0.12);
    var lit = 0.0;
    for (var i = 0; i < 48; i++) {
        let o = shadow_vogel(i, 48, phi, noise.y) * radius;
        lit += textureSampleCompare(shadow_map, shadow_cmp, c.xy + o, shadow_ref(z_r, grad, o, texel));
    }
    let result = mix(1.0, lit / 48.0, fade);
    let self_shadow = 1.0 - smoothstep(2.0, 6.0, (c.z - z_b) * world_per_depth / texel_world);
    return mix(1.0, result, mix(1.0, smoothstep(0.0, 0.12, ndl), self_shadow));
}

// ------------------------------------------- shadow mask upsample (gi.js)

fn gi_oct_decode(e_in: vec2<f32>) -> vec3<f32> {
    var e = e_in;
    var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-n.z, 0.0);
    n.x += select(-t, t, e.x >= 0.0);
    n.y += select(-t, t, e.y >= 0.0);
    return normalize(n);
}

fn gi_unpack_normal(v: f32) -> vec3<f32> {
    let a = floor(v / 4096.0);
    return gi_oct_decode(vec2<f32>(a, v - a * 4096.0) / 4095.0 * 2.0 - 1.0);
}

fn gi_linear_depth(d: f32) -> f32 {
    // Camera near/far set in 2/main.js (0.2 / 60).
    return 0.2 * 60.0 / (60.0 - d * (60.0 - 0.2));
}

struct GiU {
    t0: vec2<i32>,
    t1: vec2<i32>,
    t2: vec2<i32>,
    t3: vec2<i32>,
    w: vec4<f32>,
    match_: f32,
}

// giUpsampleWeights from gi.js, against the half-res geo target (binding 8):
// bilinear over the four texels around this pixel, weighted by depth and
// normal similarity; when none match, the best texel of the 3x3.
fn gi_upsample_weights(world_normal: vec3<f32>, frag_z: f32, frag_xy: vec2<f32>) -> GiU {
    var u: GiU;
    u.match_ = 1.0;
    let hs = vec2<i32>(textureDimensions(shadow_geo));
    let z = gi_linear_depth(frag_z);
    let z_tol = 0.02 * z + 2.0 * fwidth(z);
    let use_n = dot(world_normal, world_normal) > 0.0;
    let n = select(vec3<f32>(0.0), normalize(world_normal), use_n);
    let f = (frag_xy - 0.5) * 0.5;
    let b = vec2<i32>(floor(f));
    let fr = f - vec2<f32>(b);
    var ts = array<vec2<i32>, 4>(
        clamp(b, vec2<i32>(0), hs - vec2<i32>(1)),
        clamp(b + vec2<i32>(1, 0), vec2<i32>(0), hs - vec2<i32>(1)),
        clamp(b + vec2<i32>(0, 1), vec2<i32>(0), hs - vec2<i32>(1)),
        clamp(b + vec2<i32>(1, 1), vec2<i32>(0), hs - vec2<i32>(1)),
    );
    var ws = array<f32, 4>(0.0, 0.0, 0.0, 0.0);
    for (var i = 0; i < 4; i++) {
        let o = vec2<i32>(i & 1, i >> 1);
        let g = textureLoad(shadow_geo, ts[i], 0);
        let dz = abs(g.x - z) / z_tol;
        let wn = select(1.0, pow(max(dot(n, gi_unpack_normal(g.y)), 0.0), 8.0), use_n);
        let bw = mix(vec2<f32>(1.0) - fr, fr, vec2<f32>(f32(o.x), f32(o.y)));
        ws[i] = bw.x * bw.y * exp(-dz) * wn;
    }
    u.t0 = ts[0];
    u.t1 = ts[1];
    u.t2 = ts[2];
    u.t3 = ts[3];
    u.w = vec4<f32>(ws[0], ws[1], ws[2], ws[3]);
    let wsum = ws[0] + ws[1] + ws[2] + ws[3];
    if (wsum > 0.02) {
        u.w /= wsum;
    } else {
        var best_w = 0.0;
        var best = u.t0;
        let c = vec2<i32>(round(f));
        for (var yy = -1; yy <= 1; yy++) {
            for (var xx = -1; xx <= 1; xx++) {
                let t = clamp(c + vec2<i32>(xx, yy), vec2<i32>(0), hs - vec2<i32>(1));
                let g = textureLoad(shadow_geo, t, 0);
                let dz = abs(g.x - z) / z_tol;
                let wn = select(1.0, pow(max(dot(n, gi_unpack_normal(g.y)), 0.0), 8.0), use_n);
                let w = exp(-dz) * (0.05 + wn);
                if (w > best_w) {
                    best_w = w;
                    best = t;
                }
            }
        }
        u.t0 = best;
        u.t1 = best;
        u.t2 = best;
        u.t3 = best;
        u.w = vec4<f32>(select(0.0, 1.0, best_w > 0.0), 0.0, 0.0, 0.0);
        u.match_ = best_w;
    }
    return u;
}

fn gi_upsample_apply(u: GiU) -> vec4<f32> {
    var r = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if (u.w.y + u.w.z + u.w.w > 0.0) {
        r = textureLoad(shadow_mask, u.t0, 0) * u.w.x
            + textureLoad(shadow_mask, u.t1, 0) * u.w.y
            + textureLoad(shadow_mask, u.t2, 0) * u.w.z
            + textureLoad(shadow_mask, u.t3, 0) * u.w.w;
    } else if (u.w.x > 0.0) {
        r = textureLoad(shadow_mask, u.t0, 0);
    }
    return r;
}

// ---------------------------------------------------------------------- main

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    // input.clip is the fragment position in the fragment shader.
    let frag_coord = input.clip;
    world_pos_ofs = input.world_pos;
    let n_geo = normalize(input.world_normal);
    var s: Surface;
    s.albedo = vec3<f32>(0.9046612, 0.8631572, 0.7912979); // baseColor 0xf4efe6 (linear); every surface path overwrites it
    s.roughness = mat.p5.y;
    s.metalness = 0.0;
    s.normal = n_geo;
    s.emissive = vec3<f32>(0.0);
    s.sheen_color = vec3<f32>(0.0);
    s.sheen_roughness = mat.p5.z;
    s.transmission = vec3<f32>(0.0);
    s.specular = 1.0;

    let kind = mat.p5.x;
    if (kind < 0.5) {
        shell_surface(&s, input.obj_pos, input.shell, input.home);
    } else if (kind < 1.5) {
        fill_surface(&s, input.obj_pos);
    } else {
        plain_surface(&s, input.obj_pos);
    }

    let p_world = input.world_pos;
    let n = normalize(s.normal);
    let v = normalize(frame.camera_pos.xyz - p_world);
    let rough = clamp(s.roughness, 0.03, 1.0);
    let alpha = rough * rough;
    let metal = clamp(s.metalness, 0.0, 1.0);
    let diffuse_color = s.albedo * (1.0 - metal);
    let f0 = mix(vec3<f32>(0.04 * s.specular), s.albedo, metal);
    let ndv = clamp(dot(n, v), 1e-4, 1.0);
    let sheen_scale = 1.0 - 0.157 * max3(s.sheen_color);
    let sheen_rough = clamp(s.sheen_roughness, 0.07, 1.0);

    let l_dir = normalize(frame.light_dir.xyz);
    let h = normalize(l_dir + v);
    let ndl = clamp(dot(n, l_dir), 0.0, 1.0) * smoothstep(-0.2, 0.0, dot(n_geo, l_dir));
    let ndh = clamp(dot(n, h), 0.0, 1.0);
    let vdh = clamp(dot(v, h), 0.0, 1.0);
    // Denoised half-res shadow mask (temporal + blur), with the per-pixel
    // PCSS fallback where the mask has no matching texel (upstream:
    // maskMatch < 0.05 -> getShadow).
    let gi_u = gi_upsample_weights(n_geo, input.clip.z, frag_coord.xy);
    var shadow = gi_upsample_apply(gi_u).a;
    if (gi_u.match_ < 0.05) {
        shadow = get_shadow(p_world, n_geo, frag_coord.xy);
    }
    let e = frame.light_color.xyz * ndl * shadow;
    let direct_specular = e * f_schlick(vdh, f0) * d_ggx(ndh, alpha) * v_smith(alpha, ndv, ndl);
    let direct_diffuse = e * diffuse_color * INV_PI;
    var direct_sheen = vec3<f32>(0.0);
    if (max3(s.sheen_color) > 0.0) {
        direct_sheen = e * s.sheen_color * d_charlie(sheen_rough, ndh) * v_neubelt(ndv, ndl);
    }
    var direct_transmission = vec3<f32>(0.0);
    if (max3(s.transmission) > 0.0) {
        let back_ndl = clamp(-dot(n, l_dir), 0.0, 1.0);
        if (back_ndl > 0.0) {
            let back_shadow = get_shadow_fixed(p_world, -n_geo, 3.0);
            direct_transmission = frame.light_color.xyz * back_ndl * back_shadow * s.transmission * diffuse_color * INV_PI;
        }
    }

    // Indirect (no screen-space GI/AO buffers in this port: ao = 1, gi = 0,
    // with the upstream aoMin floor unavailable — see mod.rs notes).
    let ao = 1.0;
    let irradiance = max(eval_sh(n), vec3<f32>(0.0));
    let dfg = env_brdf_approx(rough, ndv);
    let fss_ess = f0 * dfg.x + vec3<f32>(dfg.y);
    let ems = 1.0 - (dfg.x + dfg.y);
    let favg = f0 + (1.0 - f0) * 0.047619;
    let multi_scatter = fss_ess * favg / (1.0 - ems * favg) * ems;
    let kd = diffuse_color * (1.0 - max3(fss_ess + multi_scatter));
    var refl = reflect(-v, n);
    refl = normalize(mix(refl, n, alpha * alpha));
    let lod = frame.misc.y * rough * (2.0 - rough);
    let radiance = textureSampleLevel(env_map, env_sampler, refl, lod).rgb;
    let so = specular_occlusion(ndv, ao, rough);
    let indirect_diffuse = kd * irradiance * ao;
    let indirect_specular = (radiance * fss_ess + multi_scatter * irradiance) * so;
    var indirect_sheen = vec3<f32>(0.0);
    if (max3(s.sheen_color) > 0.0) {
        indirect_sheen = s.sheen_color * ibl_sheen_brdf(ndv, sheen_rough) * irradiance * ao;
    }

    let color = (direct_diffuse + direct_specular + indirect_diffuse + indirect_specular + direct_transmission) * sheen_scale
        + direct_sheen + indirect_sheen + s.emissive;
    return vec4<f32>(color, 1.0);
}
