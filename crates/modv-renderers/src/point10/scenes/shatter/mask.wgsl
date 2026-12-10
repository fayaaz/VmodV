// Screen-space shadow mask, ported from upstream's ShadowMaskPass:
// `shadowMask.js` trace (PCSS `getShadow` at half res with per-frame noise),
// `gi.js` temporal accumulation (8-frame history, variance clamp) and
// a-trous blur (2 passes, PENUMBRA_LIMIT). The half-res geometry (linear
// depth + oct-packed world normal) is built here from the depth prepass
// instead of a normal/velocity prepass; internal geo format matches
// upstream (x = linear depth, y = packed normal, w = history length in the
// temporal output).
//
// Bindings (group 0): 0 MaskU uniform, 1 main depth (texture_depth_2d),
// 2..5 colour inputs (meaning depends on the entry point), 6 shadow-map
// depth texture, 7 comparison sampler. Unused slots take dummy textures.

struct MaskU {
    view_inverse: mat4x4<f32>,
    prev_vp: mat4x4<f32>,
    shadow_matrix: mat4x4<f32>,
    view: mat4x4<f32>,
    proj: vec4<f32>,   // proj00, proj11, near, far
    misc0: vec4<f32>,  // noiseFrame, stepSize, historyValid, maxHistory
    misc1: vec4<f32>,  // depthTolerance, normalThreshold, historyClamp, planeSigma
    res: vec4<f32>,    // fullRes.x, fullRes.y, halfRes.x, halfRes.y
    misc3: vec4<f32>,  // normalPower, lightSize, shadowBias, shadowNormalBias
};

@group(0) @binding(0) var<uniform> u: MaskU;
@group(0) @binding(1) var t_depth: texture_depth_2d;
@group(0) @binding(2) var tex_a: texture_2d<f32>;
@group(0) @binding(3) var tex_b: texture_2d<f32>;
@group(0) @binding(4) var tex_c: texture_2d<f32>;
@group(0) @binding(5) var tex_d: texture_2d<f32>;
@group(0) @binding(6) var shadow_map: texture_depth_2d;
@group(0) @binding(7) var shadow_cmp: sampler_comparison;

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(positions[vertex_index], 0.0, 1.0);
}

fn full_res() -> vec2<f32> { return u.res.xy; }
fn half_res() -> vec2<f32> { return u.res.zw; }

fn linear_depth(d: f32) -> f32 {
    let near = u.proj.z;
    let far = u.proj.w;
    return near * far / (far - d * (far - near));
}

// View-space position at texture uv (top-left origin, like our other post
// passes; upstream's GL uv is y-flipped from this).
fn view_position(uv: vec2<f32>, z: f32) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    return vec3<f32>(ndc.x * z / u.proj.x, ndc.y * z / u.proj.y, -z);
}

fn half_to_uv(h: vec2<i32>) -> vec2<f32> {
    return (vec2<f32>(h) * 2.0 + 0.5) / full_res();
}

fn half_to_full(h: vec2<i32>) -> vec2<i32> {
    return min(h * 2, vec2<i32>(full_res()) - vec2<i32>(1));
}

fn oct_encode(n_in: vec3<f32>) -> vec2<f32> {
    var n = n_in / (abs(n_in.x) + abs(n_in.y) + abs(n_in.z));
    if (n.z < 0.0) {
        let s = vec2<f32>(select(-1.0, 1.0, n.x >= 0.0), select(-1.0, 1.0, n.y >= 0.0));
        let folded = (vec2<f32>(1.0) - abs(n.yx)) * s;
        n.x = folded.x;
        n.y = folded.y;
    }
    return n.xy;
}

fn oct_decode(e_in: vec2<f32>) -> vec3<f32> {
    var e = e_in;
    var n = vec3<f32>(e.x, e.y, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-n.z, 0.0);
    n.x += select(-t, t, e.x >= 0.0);
    n.y += select(-t, t, e.y >= 0.0);
    return normalize(n);
}

fn pack_normal(n: vec3<f32>) -> f32 {
    let q = round(clamp(oct_encode(n) * 0.5 + 0.5, vec2<f32>(0.0), vec2<f32>(1.0)) * 4095.0);
    return q.x * 4096.0 + q.y;
}

fn unpack_normal(v: f32) -> vec3<f32> {
    let a = floor(v / 4096.0);
    return oct_decode(vec2<f32>(a, v - a * 4096.0) / 4095.0 * 2.0 - 1.0);
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// ------------------------------------------------------------- shadow chunk

fn shadow_vogel(i: i32, n: i32, phi: f32, jitter: f32) -> vec2<f32> {
    let r = sqrt((f32(i) + jitter) / f32(n));
    let a = f32(i) * 2.399963229728653 + phi;
    return r * vec2<f32>(cos(a), sin(a));
}

fn shadow_plane_gradient(n: vec3<f32>, ndl: f32, world_per_uv: f32, world_per_depth: f32) -> vec2<f32> {
    let m = u.shadow_matrix;
    let x_axis = normalize(vec3<f32>(m[0][0], m[1][0], m[2][0]));
    let y_axis = normalize(vec3<f32>(m[0][1], m[1][1], m[2][1]));
    return vec2<f32>(dot(n, x_axis), dot(n, y_axis)) / max(ndl, 0.125) * (world_per_uv / world_per_depth);
}

fn shadow_ref(z_r: f32, grad: vec2<f32>, o: vec2<f32>, texel: f32) -> f32 {
    return z_r - u.misc3.z + min(dot(grad, o), 0.0) - length(grad) * texel;
}

fn shadow_raw_depth(uv: vec2<f32>) -> f32 {
    let c = clamp(vec2<i32>(uv * 2048.0), vec2<i32>(0), vec2<i32>(2047));
    return textureLoad(shadow_map, c, 0u);
}

// `getShadow` from shadow.js: returns (shadow, kernelRadiusUv).
fn get_shadow(world_pos: vec3<f32>, world_normal: vec3<f32>, frag_xy: vec2<f32>) -> vec2<f32> {
    let m = u.shadow_matrix;
    let row0 = vec3<f32>(m[0][0], m[1][0], m[2][0]);
    let row2 = vec3<f32>(m[0][2], m[1][2], m[2][2]);
    let l_dir = -normalize(row2);
    let world_per_uv = 2.0 / length(row0);
    let world_per_depth = 2.0 / length(row2);
    let n = normalize(world_normal);
    let ndl = dot(n, l_dir);
    if (ndl <= 0.0) { return vec2<f32>(1.0, 0.0); }
    let map_size = 2048.0;
    let texel_world = world_per_uv / map_size;
    let offset = n * (u.misc3.w + texel_world * (1.5 + 3.0 * (1.0 - ndl)));
    let sc = m * vec4<f32>(world_pos + offset, 1.0);
    let c = sc.xyz / sc.w * 0.5 + 0.5;
    let edge = min(c.xy, 1.0 - c.xy);
    let fade = smoothstep(0.0, 0.02, min(edge.x, edge.y)) * step(0.0, c.z);
    if (fade <= 0.0) { return vec2<f32>(1.0, 0.0); }
    let z_r = min(c.z, 1.0);
    let grad = shadow_plane_gradient(n, ndl, world_per_uv, world_per_depth);
    let noise_coord = frag_xy + vec2<f32>(5.588238 * (u.misc0.x % 64.0)) + vec2<f32>(13.0, 71.0);
    let phi = ign(noise_coord) * 6.283185307179586;
    let jitter = ign(noise_coord + vec2<f32>(47.0, 17.0));
    let texel = 1.0 / map_size;
    let light_size = u.misc3.y;
    let search_radius = clamp(light_size * c.z * world_per_depth / world_per_uv, texel, 0.12);
    let d_c = shadow_raw_depth(c.xy);
    var blockers = select(0.0, 1.0, d_c < shadow_ref(z_r, grad, vec2<f32>(0.0), texel));
    var blocker_sum = d_c * blockers;
    for (var i = 0; i < 16; i++) {
        var o = shadow_vogel(i, 16, phi, jitter);
        o *= length(o) * search_radius;
        let d = shadow_raw_depth(c.xy + o);
        if (d < shadow_ref(z_r, grad, o, texel)) {
            blocker_sum += d;
            blockers += 1.0;
        }
    }
    if (blockers == 0.0) { return vec2<f32>(1.0, 0.0); }
    let z_b = blocker_sum / blockers;
    let penumbra = (c.z - z_b) * world_per_depth * light_size / world_per_uv;
    let radius = clamp(penumbra, texel, 0.12);
    var lit = 0.0;
    for (var i = 0; i < 16; i++) {
        let o = shadow_vogel(i, 16, phi, jitter) * radius;
        lit += textureSampleCompare(shadow_map, shadow_cmp, c.xy + o, shadow_ref(z_r, grad, o, texel));
    }
    let result = mix(1.0, lit / 16.0, fade);
    let self_shadow = 1.0 - smoothstep(2.0, 6.0, (c.z - z_b) * world_per_depth / texel_world);
    let shadow = mix(1.0, result, mix(1.0, smoothstep(0.0, 0.12, ndl), self_shadow));
    return vec2<f32>(shadow, radius);
}

// --------------------------------------------------------------------- trace

struct TraceOut {
    @location(0) shadow: vec4<f32>,
    @location(1) geo: vec4<f32>,
}

@fragment
fn fs_trace(@builtin(position) frag: vec4<f32>) -> TraceOut {
    var out: TraceOut;
    let h = vec2<i32>(frag.xy);
    let p = half_to_full(h);
    let d = textureLoad(t_depth, p, 0u);
    if (d >= 1.0) {
        out.shadow = vec4<f32>(1.0);
        out.geo = vec4<f32>(0.0);
        return out;
    }
    let z = linear_depth(d);
    let uv_p = (vec2<f32>(p) + 0.5) / full_res();
    let pv = view_position(uv_p, z);
    // View-space normal from full-res depth neighbours (the geometry pass's
    // job upstream, from the normal/velocity prepass).
    let px = min(p + vec2<i32>(1, 0), vec2<i32>(full_res()) - vec2<i32>(1));
    let py = min(p + vec2<i32>(0, 1), vec2<i32>(full_res()) - vec2<i32>(1));
    let dx = view_position((vec2<f32>(px) + 0.5) / full_res(), linear_depth(textureLoad(t_depth, px, 0u))) - pv;
    let dy = view_position((vec2<f32>(py) + 0.5) / full_res(), linear_depth(textureLoad(t_depth, py, 0u))) - pv;
    var nv = cross(dy, dx);
    let nl = length(nv);
    if (nl < 1e-10) {
        out.shadow = vec4<f32>(1.0);
        out.geo = vec4<f32>(z, pack_normal(vec3<f32>(0.0, 0.0, 1.0)), 0.0, 0.0);
        return out;
    }
    nv = nv / nl;
    if (nv.z < 0.0) { nv = -nv; }
    let nw = normalize(mat3x3<f32>(u.view_inverse[0].xyz, u.view_inverse[1].xyz, u.view_inverse[2].xyz) * nv);
    let world_pos = (u.view_inverse * vec4<f32>(pv, 1.0)).xyz;
    let sr = get_shadow(world_pos, nw, frag.xy);
    // Kernel radius in half-res texels at this depth (shadowMask.js).
    let row0 = vec3<f32>(u.shadow_matrix[0][0], u.shadow_matrix[1][0], u.shadow_matrix[2][0]);
    let radius_world = sr.y * 2.0 / length(row0);
    let texel_world = length(view_position(half_to_uv(h + vec2<i32>(0, 1)), z) - pv);
    let kernel_texels = radius_world / max(texel_world, 1e-6);
    out.shadow = vec4<f32>(sr.x, kernel_texels, sr.x, sr.x);
    out.geo = vec4<f32>(z, pack_normal(nw), 0.0, 0.0);
    return out;
}

// ------------------------------------------------------------------ temporal

struct TemporalOut {
    @location(0) accum: vec4<f32>,
    @location(1) geo: vec4<f32>,
}

// tex_a = tCurrent (trace), tex_b = tGeo (current geo), tex_c = tHistory,
// tex_d = tHistoryGeo.
@fragment
fn fs_temporal(@builtin(position) frag: vec4<f32>) -> TemporalOut {
    var out: TemporalOut;
    let h = vec2<i32>(frag.xy);
    let g = textureLoad(tex_b, h, 0);
    let cur = textureLoad(tex_a, h, 0);
    if (g.x <= 0.0) {
        out.accum = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        out.geo = vec4<f32>(0.0);
        return out;
    }
    var hist = vec4<f32>(0.0);
    var len = 0.0;
    if (u.misc0.z > 0.5) {
        let uv = half_to_uv(h);
        let p_view = view_position(uv, g.x);
        let nw = unpack_normal(g.y);
        let v_dir = normalize(-p_view);
        let pc = u.prev_vp * (u.view_inverse * vec4<f32>(p_view, 1.0));
        var expect_z = g.x;
        var puv = uv;
        var valid = false;
        if (pc.w > 0.0) {
            expect_z = pc.w;
            let ndc = pc.xy / pc.w;
            puv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            valid = true;
        }
        let grazing = max(abs(dot(mat3x3<f32>(u.view[0].xyz, u.view[1].xyz, u.view[2].xyz) * nw, v_dir)), 0.05);
        let tol = u.misc1.x / grazing;
        let f = (puv * full_res() - 0.5) * 0.5;
        let b = vec2<i32>(floor(f));
        let fr = f - vec2<f32>(b);
        var wsum = 0.0;
        if (valid) {
            for (var i = 0; i < 4; i++) {
                let o = vec2<i32>(i & 1, i >> 1);
                let t = b + o;
                if (any(t < vec2<i32>(0)) || any(t >= vec2<i32>(half_res()))) { continue; }
                let hg = textureLoad(tex_d, t, 0);
                if (hg.x <= 0.0) { continue; }
                let bw = mix(vec2<f32>(1.0) - fr, fr, vec2<f32>(o));
                let dz = abs(hg.x - expect_z) / expect_z;
                let wd = clamp(1.0 - dz / tol, 0.0, 1.0);
                let wn = select(0.0, 1.0, dot(unpack_normal(hg.y), nw) >= u.misc1.y);
                let w = bw.x * bw.y * wd * wn;
                hist += textureLoad(tex_c, t, 0) * w;
                len += hg.w * w;
                wsum += w;
            }
        }
        if (wsum > 1e-3) {
            hist /= wsum;
            len = len / wsum * clamp(wsum * 2.0, 0.0, 1.0);
        } else {
            len = 0.0;
        }
        // Variance clipping against this frame's 3x3 neighbourhood.
        let history_clamp = u.misc1.z;
        if (history_clamp > 0.0 && len > 0.0) {
            var m1 = vec4<f32>(0.0);
            var m2 = vec4<f32>(0.0);
            var n = 0.0;
            for (var yy = -1; yy <= 1; yy++) {
                for (var xx = -1; xx <= 1; xx++) {
                    let t = clamp(h + vec2<i32>(xx, yy), vec2<i32>(0), vec2<i32>(half_res()) - vec2<i32>(1));
                    if (textureLoad(tex_b, t, 0).x <= 0.0) { continue; }
                    let c = textureLoad(tex_a, t, 0);
                    m1 += c;
                    m2 += c * c;
                    n += 1.0;
                }
            }
            if (n > 0.0) {
                m1 /= n;
                let sigma = sqrt(max(m2 / n - m1 * m1, vec4<f32>(0.0)));
                hist = clamp(hist, m1 - history_clamp * sigma, m1 + history_clamp * sigma);
            }
        }
    }
    len = min(len + 1.0, u.misc0.w);
    out.accum = mix(hist, cur, 1.0 / len);
    out.geo = vec4<f32>(g.x, g.y, 0.0, len);
    return out;
}

// ---------------------------------------------------------------------- blur

// tex_a = tInput, tex_b = tGeo.
@fragment
fn fs_blur(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let h = vec2<i32>(frag.xy);
    let g = textureLoad(tex_b, h, 0);
    if (g.x <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let p_view = view_position(half_to_uv(h), g.x);
    let nw = unpack_normal(g.y);
    let nv = mat3x3<f32>(u.view[0].xyz, u.view[1].xyz, u.view[2].xyz) * nw;
    let k = array<f32, 3>(0.375, 0.25, 0.0625);
    let st = i32(u.misc0.y);
    let sigma = max(u.misc1.w * f32(st) * g.x, 1e-6);
    // PENUMBRA_LIMIT: taps stay within the PCF kernel radius (.g).
    let reach = max(textureLoad(tex_a, h, 0).g, 0.5);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var yy = -2; yy <= 2; yy++) {
        for (var xx = -2; xx <= 2; xx++) {
            let t = h + vec2<i32>(xx, yy) * st;
            if (any(t < vec2<i32>(0)) || any(t >= vec2<i32>(half_res()))) { continue; }
            if (f32(max(abs(xx), abs(yy)) * st) > reach) { continue; }
            let tg = textureLoad(tex_b, t, 0);
            if (tg.x <= 0.0) { continue; }
            let pt = view_position(half_to_uv(t), tg.x);
            let plane = abs(dot(nv, pt - p_view));
            let wd = exp(-plane / sigma);
            let wn = pow(max(dot(nw, unpack_normal(tg.y)), 0.0), u.misc3.x);
            let w = k[u32(abs(xx))] * k[u32(abs(yy))] * wd * wn;
            sum += textureLoad(tex_a, t, 0) * w;
            wsum += w;
        }
    }
    if (wsum > 1e-6) {
        return sum / wsum;
    }
    return textureLoad(tex_a, h, 0);
}
