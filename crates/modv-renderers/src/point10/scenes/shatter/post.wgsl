// Shatter post chain, ported from the upstream pipeline passes:
//   fs_dof    — `shaders/pipeline/dof.js` thin-lens CoC gather + composite,
//               run at full resolution in one pass (upstream: half-res
//               prefilter/tile/dilate/gather/composite, then a lens-sample
//               average while still; the CoC model and gather weights are
//               upstream's, the tiling is not).
//   fs_bloom_down / fs_bloom_up — `shaders/pipeline/bloom.js` verbatim maths.
//   fs_final  — `shaders/pipeline/final.js` with the AgX tonemapper branch
//               (the pipeline default; `main.js` never changes it).
//   fs_fxaa   — `shaders/pipeline/fxaa.js` verbatim.
// One shared uniform struct (binding 0) serves every pass; each pass binds
// its own buffer of that type with only its fields filled.

struct PostU {
    focus: f32,
    aperture_px: f32,
    max_coc: f32,
    near: f32,
    far: f32,
    density: f32,
    bloom_karis: f32,
    bloom_clamp: f32,
    resolution: vec2<f32>,
    bloom_texel: vec2<f32>,
    bloom_radius: f32,
    frame: f32,
    exposure: f32,
    vignette: f32,
    grain: f32,
    saturation: f32,
    contrast: f32,
    bloom_strength: f32,
    bloom_scale: f32,
    pad: f32,
    proj00: f32,
    proj11: f32,
    ao_radius: f32,
    ao_pad: f32,
};

@group(0) @binding(0) var<uniform> post_u: PostU;
@group(0) @binding(1) var t_color: texture_2d<f32>;
@group(0) @binding(2) var t_depth: texture_depth_2d;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var t_bloom: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(positions[vertex_index], 0.0, 1.0);
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// ------------------------------------------------------------- depth of field

fn linear_depth(d: f32) -> f32 {
    return post_u.near * post_u.far / (post_u.far - d * (post_u.far - post_u.near));
}

fn coc_at(d: f32) -> f32 {
    return clamp(post_u.aperture_px * (1.0 - post_u.focus / linear_depth(d)), -post_u.max_coc, post_u.max_coc);
}

@fragment
fn fs_dof(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_i = vec2<i32>(textureDimensions(t_color));
    let dims = vec2<f32>(dims_i);
    let coord = vec2<i32>(frag.xy);
    let sharp = textureLoad(t_color, coord, 0).rgb;
    let c0 = coc_at(textureLoad(t_depth, coord, 0u));
    // Reach: the largest |CoC| nearby (upstream's dilated tile reach), so
    // foreground blur can spread over what is behind it.
    var reach = abs(c0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(coord + vec2<i32>(x * 16, y * 16), vec2<i32>(0), dims_i - vec2<i32>(1));
            reach = max(reach, abs(coc_at(textureLoad(t_depth, q, 0u))));
        }
    }
    if (reach < 0.5) {
        return vec4<f32>(sharp, 1.0);
    }
    let n = clamp(i32(reach * reach * post_u.density), 8, 64);
    let rotation = ign(frag.xy) * 6.2831853;
    var sum = sharp;
    var total = 1.0;
    var front = 0.0;
    let uv_center = frag.xy / dims;
    for (var i = 0; i < 64; i++) {
        if (i >= n) { break; }
        let r = sqrt((f32(i) + 0.5) / f32(n)) * reach;
        let a = f32(i) * 2.399963229728653 + rotation;
        let uv = uv_center + vec2<f32>(cos(a), sin(a)) * r / dims;
        let s_rgb = textureSampleLevel(t_color, samp, uv, 0.0).rgb;
        let s_coord = clamp(vec2<i32>(uv * dims), vec2<i32>(0), dims_i - vec2<i32>(1));
        let s_coc = coc_at(textureLoad(t_depth, s_coord, 0u));
        let spread = select(min(abs(s_coc), abs(c0)), abs(s_coc), s_coc < c0);
        let w = clamp((spread - r) * 0.5 + 0.5, 0.0, 1.0) * step(0.5, spread);
        sum += s_rgb * w;
        total += w;
        if (s_coc < c0 - 0.5 && abs(s_coc) > abs(c0)) { front += w; }
    }
    let blur = sum / total;
    let front_a = clamp(front / total * 4.0, 0.0, 1.0);
    let amount = max(smoothstep(0.5, 1.5, abs(c0)), front_a);
    return vec4<f32>(mix(sharp, blur, amount), 1.0);
}

// ------------------------------------------------------------------------ ao

// Bent-cone screen-space AO (McGuire-style SAO) standing in for the
// pipeline's temporal GTAO (`gi.a`, with `aoMin = 0.2` set in `2/main.js`
// and `aoPower = 1`): twelve hemisphere samples around the normal with a
// smooth range check, which is ring-free where a horizon march contours.
// Applied to the whole HDR colour (upstream applies it mainly to the
// indirect terms, with direct light already shadowed here).
fn ao_view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let z = linear_depth(d);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    return vec3<f32>(ndc.x * z / post_u.proj00, ndc.y * z / post_u.proj11, -z);
}

@fragment
fn fs_ssao(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_i = vec2<i32>(textureDimensions(t_color));
    let dims = vec2<f32>(dims_i);
    let coord = vec2<i32>(frag.xy);
    let color = textureLoad(t_color, coord, 0).rgb;
    let d0 = textureLoad(t_depth, coord, 0u);
    if (d0 >= 1.0) {
        return vec4<f32>(color, 1.0);
    }
    let uv = frag.xy / dims;
    let p = ao_view_pos(uv, d0);
    let px = clamp(coord + vec2<i32>(1, 0), vec2<i32>(0), dims_i - vec2<i32>(1));
    let py = clamp(coord + vec2<i32>(0, 1), vec2<i32>(0), dims_i - vec2<i32>(1));
    let depth_x = textureLoad(t_depth, px, 0u);
    let depth_y = textureLoad(t_depth, py, 0u);
    // At silhouettes the depth neighbours are background; the reconstructed
    // normal would be garbage, so leave those pixels unoccluded.
    if (depth_x >= 1.0 || depth_y >= 1.0) {
        return vec4<f32>(color, 1.0);
    }
    let dx = ao_view_pos(vec2<f32>(px) / dims, depth_x) - p;
    let dy = ao_view_pos(vec2<f32>(py) / dims, depth_y) - p;
    var n = cross(dy, dx);
    if (length(n) < 1e-8) {
        return vec4<f32>(color, 1.0);
    }
    n = normalize(n);
    if (n.z < 0.0) { n = -n; }
    // Tangent basis (view space, camera looks down -z, so n.z >= 0 here).
    // Pick an axis that is never near-parallel to n (the naive
    // (-n.y, n.x, 0) degenerates for camera-facing normals).
    let up_ref = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.y) < 0.9);
    let tangent = normalize(cross(up_ref, n));
    let bitangent = cross(n, tangent);
    // Hemisphere samples (golden-angle disc, rotated per pixel by a hash so
    // the sampling pattern dithers instead of ringing).
    let rotation = fract(52.9829189 * fract(dot(frag.xy, vec2<f32>(0.06711056, 0.00583715)))) * 6.2831853;
    let p_depth = -p.z;
    var occlusion = 0.0;
    let samples = 12;
    for (var k = 0; k < samples; k++) {
        let r_frac = sqrt((f32(k) + 0.5) / f32(samples));
        let a = f32(k) * 2.399963229728653 + rotation;
        let dir = tangent * (cos(a) * r_frac)
            + bitangent * (sin(a) * r_frac)
            + n * sqrt(max(1.0 - r_frac * r_frac, 0.0));
        let sp = p + dir * post_u.ao_radius;
        if (sp.z >= -0.01) { continue; }
        let ndc = vec2<f32>(sp.x * post_u.proj00 / (-sp.z), sp.y * post_u.proj11 / (-sp.z));
        let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0) { continue; }
        let scoord = clamp(vec2<i32>(suv * dims), vec2<i32>(0), dims_i - vec2<i32>(1));
        let surf_depth = linear_depth(textureLoad(t_depth, scoord, 0u));
        // Occluded when the surface at the sample's screen position is in
        // front of the sample point; the range check fades occluders whose
        // depth differs from this pixel's by more than the AO radius.
        let diff = (-sp.z) - surf_depth;
        let occ = smoothstep(0.0, post_u.ao_radius * 0.15, diff + 0.01);
        let range_check = smoothstep(0.0, 1.0, post_u.ao_radius / max(abs(p_depth - surf_depth), 1e-4));
        // smoothstep(0,1,x) caps at 1; values above 1 mean "near in depth".
        occlusion += occ * min(range_check * 1.0, 1.0);
    }
    var ao = 1.0 - occlusion / f32(samples);
    ao = clamp(ao, 0.2, 1.0);
    return vec4<f32>(color * ao, 1.0);
}

// --------------------------------------------------------------------- bloom

fn bloom_tap(uv: vec2<f32>, o: vec2<f32>) -> vec3<f32> {
    let c = max(textureSampleLevel(t_color, samp, uv + o * post_u.bloom_texel, 0.0).rgb, vec3<f32>(0.0));
    return min(c, vec3<f32>(post_u.bloom_clamp));
}

// Bloom passes render at a different size than they sample, so their UV
// comes from the output resolution uniform, not the input texture size
// (upstream's fullscreen-triangle vUv).
fn bloom_uv(frag: vec4<f32>) -> vec2<f32> {
    return frag.xy / post_u.resolution;
}

fn karis_weight(c: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)));
}

@fragment
fn fs_bloom_down(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = bloom_uv(frag);
    let a = bloom_tap(uv, vec2<f32>(-2.0, 2.0));
    let b = bloom_tap(uv, vec2<f32>(0.0, 2.0));
    let c = bloom_tap(uv, vec2<f32>(2.0, 2.0));
    let d = bloom_tap(uv, vec2<f32>(-2.0, 0.0));
    let e = bloom_tap(uv, vec2<f32>(0.0, 0.0));
    let f = bloom_tap(uv, vec2<f32>(2.0, 0.0));
    let g = bloom_tap(uv, vec2<f32>(-2.0, -2.0));
    let h = bloom_tap(uv, vec2<f32>(0.0, -2.0));
    let i2 = bloom_tap(uv, vec2<f32>(2.0, -2.0));
    let j = bloom_tap(uv, vec2<f32>(-1.0, 1.0));
    let k = bloom_tap(uv, vec2<f32>(1.0, 1.0));
    let l = bloom_tap(uv, vec2<f32>(-1.0, -1.0));
    let m = bloom_tap(uv, vec2<f32>(1.0, -1.0));
    let g0 = (j + k + l + m) * 0.25;
    let g1 = (a + b + d + e) * 0.25;
    let g2 = (b + c + e + f) * 0.25;
    let g3 = (d + e + g + h) * 0.25;
    let g4 = (e + f + h + i2) * 0.25;
    if (post_u.bloom_karis > 0.5) {
        let k0 = karis_weight(g0);
        let k1 = karis_weight(g1);
        let k2 = karis_weight(g2);
        let k3 = karis_weight(g3);
        let k4 = karis_weight(g4);
        let sum = g0 * k0 * 0.5 + (g1 * k1 + g2 * k2 + g3 * k3 + g4 * k4) * 0.125;
        let wsum = k0 * 0.5 + (k1 + k2 + k3 + k4) * 0.125;
        return vec4<f32>(sum / wsum, 1.0);
    }
    return vec4<f32>(g0 * 0.5 + (g1 + g2 + g3 + g4) * 0.125, 1.0);
}

@fragment
fn fs_bloom_up(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = bloom_uv(frag);
    let texel = post_u.bloom_texel;
    var s = textureSampleLevel(t_color, samp, uv + vec2<f32>(-1.0, -1.0) * texel, 0.0).rgb;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(0.0, -1.0) * texel, 0.0).rgb * 2.0;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(1.0, -1.0) * texel, 0.0).rgb;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(-1.0, 0.0) * texel, 0.0).rgb * 2.0;
    s += textureSampleLevel(t_color, samp, uv, 0.0).rgb * 4.0;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(1.0, 0.0) * texel, 0.0).rgb * 2.0;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(-1.0, 1.0) * texel, 0.0).rgb;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(0.0, 1.0) * texel, 0.0).rgb * 2.0;
    s += textureSampleLevel(t_color, samp, uv + vec2<f32>(1.0, 1.0) * texel, 0.0).rgb;
    let high = textureSampleLevel(t_bloom, samp, uv, 0.0).rgb;
    return vec4<f32>(high + s / 16.0 * post_u.bloom_radius, 1.0);
}

// --------------------------------------------------------------------- final

const LINEAR_SRGB_TO_LINEAR_REC2020: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(0.6274, 0.0691, 0.0164),
    vec3<f32>(0.3293, 0.9195, 0.0880),
    vec3<f32>(0.0433, 0.0113, 0.8956),
);
const LINEAR_REC2020_TO_LINEAR_SRGB: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(1.6605, -0.1246, -0.0182),
    vec3<f32>(-0.5876, 1.1329, -0.1006),
    vec3<f32>(-0.0728, -0.0083, 1.1187),
);

fn agx_contrast(x: vec3<f32>) -> vec3<f32> {
    let x2 = x * x;
    let x4 = x2 * x2;
    return 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
}

fn agx_rec2020(color_in: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.856627153315983, 0.137318972929847, 0.11189821299995),
        vec3<f32>(0.0951212405381588, 0.761241990602591, 0.0767994186031903),
        vec3<f32>(0.0482516061458583, 0.101439036467562, 0.811302368396859),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.1271005818144368, -0.1413297634984383, -0.14132976349843826),
        vec3<f32>(-0.11060664309660323, 1.157823702216272, -0.11060664309660294),
        vec3<f32>(-0.016493938717834573, -0.016493938717834257, 1.2519364065950405),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var color = inset * (LINEAR_SRGB_TO_LINEAR_REC2020 * color_in);
    color = clamp((log2(max(color, vec3<f32>(1e-10))) - min_ev) / (max_ev - min_ev), vec3<f32>(0.0), vec3<f32>(1.0));
    color = outset * agx_contrast(color);
    return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn agx(color: vec3<f32>) -> vec3<f32> {
    return clamp(LINEAR_REC2020_TO_LINEAR_SRGB * agx_rec2020(color), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linear_to_srgb(c_in: vec3<f32>) -> vec3<f32> {
    let c = clamp(c_in, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow(c, vec3<f32>(1.0 / 2.4)) * 1.055 - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

fn hash12(p_in: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p_in.xyx) * 0.1031);
    p3 += vec3<f32>(dot(p3, p3.yzx + vec3<f32>(33.33)));
    return fract((p3.x + p3.y) * p3.z);
}

fn smoothstep_reversed(edge0: f32, edge1: f32, x: f32) -> f32 {
    // WGSL smoothstep requires edge0 < edge1 (GLSL allows the reversed form).
    let t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

@fragment
fn fs_final(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t_color));
    let uv = frag.xy / dims;
    let centred = uv - 0.5;
    var color = max(textureSampleLevel(t_color, samp, uv, 0.0).rgb, vec3<f32>(0.0));
    if (post_u.bloom_strength > 0.0) {
        color = mix(color, textureSampleLevel(t_bloom, samp, uv, 0.0).rgb * post_u.bloom_scale, post_u.bloom_strength);
    }
    color *= post_u.exposure;
    if (post_u.vignette > 0.0) {
        let edge = length(centred) * 2.0;
        color *= mix(1.0, smoothstep_reversed(1.6, 0.3, edge), post_u.vignette);
    }
    color = agx(color);
    var c = linear_to_srgb(color);
    let luma = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = mix(vec3<f32>(luma), c, post_u.saturation);
    c = (c - 0.5) * post_u.contrast + 0.5;
    if (post_u.grain > 0.0) {
        let n = hash12(frag.xy + vec2<f32>((post_u.frame % 512.0) * 17.31, (post_u.frame % 509.0) * 7.77)) - 0.5;
        c += n * post_u.grain * (1.0 - 0.6 * abs(luma * 2.0 - 1.0));
    }
    c += (ign(frag.xy + vec2<f32>(5.588238 * (post_u.frame % 64.0))) - 0.5) / 255.0;
    return vec4<f32>(clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

// ---------------------------------------------------------------------- fxaa

fn fxaa_sample(uv: vec2<f32>, o: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(t_color, samp, uv + o, 0.0).rgb;
}

@fragment
fn fs_fxaa(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t_color));
    let uv = frag.xy / dims;
    let texel = 1.0 / dims;
    let luma3 = vec3<f32>(0.299, 0.587, 0.114);
    let middle = fxaa_sample(uv, vec2<f32>(0.0));
    let nw = fxaa_sample(uv, vec2<f32>(-1.0, -1.0) * texel);
    let ne = fxaa_sample(uv, vec2<f32>(1.0, -1.0) * texel);
    let sw = fxaa_sample(uv, vec2<f32>(-1.0, 1.0) * texel);
    let se = fxaa_sample(uv, vec2<f32>(1.0, 1.0) * texel);
    let l_nw = dot(nw, luma3);
    let l_ne = dot(ne, luma3);
    let l_sw = dot(sw, luma3);
    let l_se = dot(se, luma3);
    let l_m = dot(middle, luma3);
    let l_min = min(l_m, min(min(l_nw, l_ne), min(l_sw, l_se)));
    let l_max = max(l_m, max(max(l_nw, l_ne), max(l_sw, l_se)));
    if (l_max - l_min < max(0.0833, l_max * 0.166)) {
        return vec4<f32>(middle, 1.0);
    }
    var dir = vec2<f32>(-((l_nw + l_ne) - (l_sw + l_se)), (l_nw + l_sw) - (l_ne + l_se));
    let reduce = max((l_nw + l_ne + l_sw + l_se) * 0.25 * 0.125, 0.0078125);
    let scale = 1.0 / (min(abs(dir.x), abs(dir.y)) + reduce);
    dir = clamp(dir * scale, vec2<f32>(-8.0), vec2<f32>(8.0)) * texel;
    let inner = 0.5 * (fxaa_sample(uv, dir * (1.0 / 3.0 - 0.5)) + fxaa_sample(uv, dir * (2.0 / 3.0 - 0.5)));
    let outer = inner * 0.5 + 0.25 * (fxaa_sample(uv, -dir * 0.5) + fxaa_sample(uv, dir * 0.5));
    let l_outer = dot(outer, luma3);
    let result = select(outer, inner, l_outer < l_min || l_outer > l_max);
    return vec4<f32>(result, 1.0);
}
