// Spore Grove scene shading and post-processing.
//
// Port of mrdoob's MIT-licensed Codevember 2026 / 16 "Spore" material graph
// (materials.js, tissue.js, leaf-material.js, grove-light.js,
// reflection-environment.js, tissue-noise.js, diffusion.js,
// post-processing.js, tone-mapping.js) to WGSL.
//
// The upstream scene is a Three.js WebGPU node-graph; this file keeps the
// same albedo/roughness/transmission/emissive expressions, the analytic tissue
// path lengths, the two-light rig, the baked grove irradiance and the
// diffusion/depth-of-field/tone-mapping chain. Three's PBR BRDF is replaced by
// an explicit GGX + Lambert pair with the same light colours, powers, spot
// cone and inverse-square falloff.

struct SceneUniforms {
  view_proj: mat4x4<f32>,
  view: mat4x4<f32>,
  projection: mat4x4<f32>,
  camera_position: vec4<f32>,
  key_position: vec4<f32>,
  key_direction: vec4<f32>,
  key_color: vec4<f32>,
  blue_position: vec4<f32>,
  blue_color: vec4<f32>,
  time: vec4<f32>,
  grade: vec4<f32>,
  params: vec4<f32>,
  params2: vec4<f32>,
  resolution: vec4<f32>,
  misc: vec4<f32>,
}

@group(0) @binding(0) var<uniform> u: SceneUniforms;
@group(0) @binding(1) var tissue_noise_tex: texture_3d<f32>;
@group(0) @binding(2) var grove_energy_tex: texture_3d<f32>;
@group(0) @binding(3) var grove_direction_tex: texture_3d<f32>;
@group(0) @binding(4) var env_tex: texture_2d<f32>;
@group(0) @binding(5) var linear_sampler: sampler;
@group(0) @binding(6) var clamp_sampler: sampler;

const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

fn srgb(rgb: vec3<f32>) -> vec3<f32> {
  let low = rgb / 12.92;
  let high = pow((rgb + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
  return select(high, low, rgb <= vec3<f32>(0.04045));
}

fn hex(rgb: vec3<f32>) -> vec3<f32> {
  return srgb(rgb / 255.0);
}

fn mix3(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> {
  return a + (b - a) * t;
}

fn saturate(x: f32) -> f32 {
  return clamp(x, 0.0, 1.0);
}

fn smoothstep01(a: f32, b: f32, x: f32) -> f32 {
  let t = saturate((x - a) / (b - a));
  return t * t * (3.0 - 2.0 * t);
}

// tissue-noise.js: continuous fungal tissue grain from the periodic volume.
fn tissue_noise(p: vec3<f32>) -> f32 {
  let coord = fract(p / 32.0);
  return textureSampleLevel(tissue_noise_tex, linear_sampler, coord, 0).r * 2.0 - 1.0;
}

// grove-light.js: baked stem/fin bounce.
fn grove_irradiance(p: vec3<f32>) -> vec3<f32> {
  let coord = (p + vec3<f32>(3.0, 0.2, 3.0)) / vec3<f32>(6.0, 2.4, 6.0);
  // The baked volume stores radiant flux; irradiance is pi times its radiance.
  return textureSampleLevel(grove_energy_tex, clamp_sampler, coord, 0).rgb * u.time.z * 5.0 * (PI * 0.55);
}

fn grove_facing(p: vec3<f32>, n: vec3<f32>) -> f32 {
  let coord = (p + vec3<f32>(3.0, 0.2, 3.0)) / vec3<f32>(6.0, 2.4, 6.0);
  let direction = textureSampleLevel(grove_direction_tex, clamp_sampler, coord, 0).xyz;
  return max(dot(n, direction), 0.0) * 0.65 + 0.35;
}

fn grove_surface(p: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
  return grove_irradiance(p) * grove_facing(p, n);
}

// materials.js: organicBump. Position-based procedural height through the
// screen-space derivatives of the shaded position.
fn organic_bump(height: f32, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
  let sx = dpdx(position);
  let sy = dpdy(position);
  let n = normal;
  let r1 = cross(sy, n);
  let r2 = cross(n, sx);
  let det = dot(sx, r1);
  let gradient = r1 * dpdx(height) + r2 * dpdy(height);
  return normalize(n * abs(det) - gradient * sign(det));
}

// The two real-time lights of main.js: a warm orbiting spot and a blue point.
fn light_radiance(position: vec3<f32>, tint: vec3<f32>, power: f32, light_position: vec3<f32>, spot: bool) -> vec3<f32> {
  let to_light = light_position - position;
  let d2 = max(dot(to_light, to_light), 0.09);
  let direction = normalize(to_light);
  let cone = select(1.0, smoothstep(0.58, 0.94, dot(-direction, u.key_direction.xyz)), spot);
  return tint * (power / d2) * cone;
}

fn ggx(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
  let h = normalize(v + l);
  let ndl = max(dot(n, l), 0.0);
  let ndv = max(dot(n, v), 1e-4);
  let ndh = max(dot(n, h), 0.0);
  let vdh = max(dot(v, h), 0.0);
  let a = roughness * roughness;
  let a2 = a * a;
  let d = a2 / (PI * (ndh * ndh * (a2 - 1.0) + 1.0) * (ndh * ndh * (a2 - 1.0) + 1.0));
  let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
  let g = (ndl / (ndl * (1.0 - k) + k)) * (ndv / (ndv * (1.0 - k) + k));
  let f = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - vdh, 5.0);
  let denominator = max(4.0 * ndl * ndv, 1e-4);
  return vec3<f32>(d * g / denominator) * f * ndl;
}

// Irradiance approximation: the pre-blurred environment mip in the normal
// direction (the PMREM's roughest level in the upstream material).
fn env_irradiance(n: vec3<f32>) -> vec3<f32> {
  let uv = vec2<f32>(atan2(n.z, n.x) / TAU + 0.5, acos(clamp(n.y, -1.0, 1.0)) / PI);
  return textureSampleLevel(env_tex, linear_sampler, uv, 5.0).rgb;
}

fn env_specular(n: vec3<f32>, v: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
  let r = reflect(-v, n);
  let uv = vec2<f32>(atan2(r.z, r.x) / TAU + 0.5, acos(clamp(r.y, -1.0, 1.0)) / PI);
  let level = roughness * 5.0;
  let env = textureSampleLevel(env_tex, linear_sampler, uv, level).rgb;
  return env * (f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - max(dot(n, v), 0.0), 5.0));
}

// ————————————————————————— tissue material (materials.js + tissue.js) —————————————————————————

struct TissueIn {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) tissue: vec3<f32>,
  @location(3) anatomy: vec3<f32>,
  @location(4) optical: vec4<f32>,
  @location(5) axis: vec3<f32>,
  @location(6) soil_contact: f32,
}

struct TissueOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) tissue: vec3<f32>,
  @location(3) anatomy: vec3<f32>,
  @location(4) optical: vec4<f32>,
  @location(5) axis: vec3<f32>,
  @location(6) soil_contact: f32,
}

@vertex
fn tissue_vs(in: TissueIn) -> TissueOut {
  var out: TissueOut;
  out.clip = u.view_proj * vec4<f32>(in.position, 1.0);
  out.position = in.position;
  out.normal = in.normal;
  out.tissue = in.tissue;
  out.anatomy = in.anatomy;
  out.optical = in.optical;
  out.axis = in.axis;
  out.soil_contact = in.soil_contact;
  return out;
}

struct TissueFragment {
  @location(0) color: vec4<f32>,
  @location(1) scatter: vec4<f32>,
  @location(2) tissue: vec4<f32>,
}

// tissue.js: analytic irradiance through the local tissue.
fn tissue_transport(position: vec3<f32>, normal: vec3<f32>, optical: vec4<f32>, axis_in: vec3<f32>, anatomy: vec3<f32>, density: f32, light_position: vec3<f32>, tint: vec3<f32>, power: f32, spotlight: f32, sss: f32) -> vec3<f32> {
  let axis = normalize(axis_in);
  let to_light = light_position - position;
  let distance2 = max(dot(to_light, to_light), 0.09);
  let direction = normalize(to_light);
  let facing = dot(normal, direction);
  let back = max(-facing, 0.0);
  let axial = dot(axis, direction);
  let stem_path = optical.x * 2.0 * back / max(1.0 - axial * axial, 0.06);
  let radial = vec3<f32>(anatomy.x, 0.0, anatomy.z * 0.91) * optical.x;
  let lateral = direction - axis * axial;
  let a = max(dot(lateral, lateral), 0.005);
  let b = dot(radial, lateral);
  let c = dot(radial, radial) - optical.x * optical.x;
  let edge_path = max(-b + sqrt(max(b * b - a * c, 0.0)), 0.0) / a;
  let slab_path = optical.y / max(abs(axial), 0.08);
  let is_gill = optical.z > 0.5 && optical.z < 1.5;
  var path: f32;
  if (optical.z > 1.5) {
    path = stem_path;
  } else if (is_gill) {
    path = slab_path;
  } else {
    path = min(slab_path, max(edge_path, 0.001));
  }
  path = clamp(path, 0.001, 2.0);
  let sigma_a = vec3<f32>(0.25, 2.8, 5.5);
  let sigma_s = vec3<f32>(14.0, 21.0, 28.0);
  let sigma_tr = sqrt(sigma_a * (sigma_a + sigma_s) * 3.0) / (sss * 1.2 + 0.8);
  let transmittance = exp(-path * sigma_tr * density);
  let cone = smoothstep(0.58, 0.94, dot(-direction, u.key_direction.xyz));
  let light = tint * (power / distance2) * mix(1.0, cone, spotlight);
  let cap_entry = abs(axial) * 0.7 + 0.3;
  let stem_entry = smoothstep(0.0, 0.3, back) * (back * 0.5 + 0.5);
  let entry = select(cap_entry, stem_entry, optical.z > 1.5);
  return light * transmittance * entry * (0.55 / PI) * clamp(sss, 0.0, 1.0);
}

@fragment
fn tissue_fs(in: TissueOut) -> TissueFragment {
  let p = in.position;
  let n = normalize(in.normal);
  let tissue = in.tissue;
  let optical = in.optical;
  let anatomy = in.anatomy;
  let sss = u.time.y;
  let glow = u.time.z;
  let id = optical.w;

  let individual = fract(sin(id * 12.9898) * 43758.5453);
  let moisture = fract(sin(id * 78.233) * 19341.37);
  let blush = smoothstep01(0.62, 0.96, sin(id * 2.399963 - 0.2) * 0.5 + 0.5);

  let n5 = tissue_noise(p * 5.5) * 0.5 + 0.5;
  let fine = tissue_noise(p * 185.0) * 0.5 + 0.5;
  let pores = smoothstep01(0.46, 0.78, tissue_noise(p * 75.0) * 0.5 + 0.5);
  let pigment_patch = smoothstep01(-0.5, 0.5, tissue_noise(p * vec3<f32>(6.0, 3.0, 6.0) + individual * 19.0));
  let flesh_tint = mix3(hex(vec3<f32>(0xcb, 0xdb, 0xe0)), hex(vec3<f32>(0xe5, 0xc6, 0xca)), pigment_patch * 0.7 + individual * 0.3);

  let part = optical.z;
  let is_gill = part > 0.5 && part < 1.5;
  let is_stem = part > 1.5;

  var albedo: vec3<f32>;
  var roughness: f32;
  var f0: vec3<f32>;
  var normal = n;
  var transport_density: f32;
  var transport_scale: f32;
  var transport_color: vec3<f32>;
  var emissive: vec3<f32> = vec3<f32>(0.0);

  if (is_stem) {
    let fibre = tissue_noise(p * vec3<f32>(95.0, 4.0, 95.0)) * 0.5 + 0.5;
    let strand = tissue_noise(p * vec3<f32>(28.0, 2.2, 28.0) + n5 * 2.0) * 0.5 + 0.5;
    let fleck = smoothstep01(0.35, 0.72, tissue_noise(p * vec3<f32>(90.0, 170.0, 90.0)) * 0.5 + 0.5);
    let base = smoothstep01(0.0, 0.3, tissue.x);
    let stem_ivory = mix3(hex(vec3<f32>(0xd6, 0xc3, 0xaa)), mix3(hex(vec3<f32>(0xea, 0xdf, 0xd1)), hex(vec3<f32>(0xff, 0xf4, 0xdb)), fibre * 0.25 + 0.5), base);
    let stem_tint = mix3(mix3(hex(vec3<f32>(0xe7, 0xd6, 0xc2)), hex(vec3<f32>(0xf1, 0xcf, 0xac)), individual * 0.8 + strand * 0.2), hex(vec3<f32>(0xdc, 0x8e, 0x91)), blush * 0.78);
    let contact = in.soil_contact;
    let damp = 1.0 - smoothstep01(-0.005, 0.14, contact + n5 * 0.025);
    let dirt = (1.0 - smoothstep01(0.015, 0.10, contact + tissue_noise(p * 90.0) * 0.016)) * (strand * 0.25 + 0.75);
    let ivory = mix3(mix3(stem_ivory, stem_tint, blush * 0.25 + 0.45), flesh_tint, pigment_patch * 0.13) * mix(1.0, 0.94, fleck);
    albedo = mix3(ivory * mix(1.0, 0.76, damp), mix3(hex(vec3<f32>(0x30, 0x29, 0x17)), hex(vec3<f32>(0x81, 0x71, 0x4b)), fine), dirt * 0.88);
    roughness = mix(mix(0.38, 0.52, fleck), 0.86, dirt);
    f0 = vec3<f32>(0.04 * 0.3 * 2.5);
    normal = organic_bump(fibre * 0.00040 + fine * 0.00035 + fine * damp * 0.0012, p, n);
    transport_density = strand * 2.2 + n5 * 0.4 + 0.35;
    transport_scale = (smoothstep01(0.1, 0.9, tissue.x) * 0.65 + 0.35) * 1.6;
    transport_color = albedo;

    // materials.js: internal fibre glow, neck glow and soil-rooted green glow.
    let eye = normalize(u.camera_position.xyz - p);
    let inside = refract(-eye, n, 1.0 / 1.38);
    let internal = p + inside * optical.x * 0.9;
    let warp = tissue_noise(internal * vec3<f32>(9.0, 2.0, 9.0));
    let near = p + inside * optical.x * 0.35;
    let fibres = (tissue_noise(internal * vec3<f32>(72.0, 3.2, 72.0) + warp * 2.0)
      + tissue_noise(near * vec3<f32>(65.0, 2.5, 65.0))) * 0.25 + 0.5;
    let inner_color = mix3(mix3(hex(vec3<f32>(0xff, 0xc3, 0x8b)), hex(vec3<f32>(0xff, 0xf0, 0xc6)), smoothstep01(-0.6, 0.6, anatomy.x)), hex(vec3<f32>(0xff, 0xa0, 0x95)), blush * 0.65);
    emissive += inner_color * pow(fibres, 3.0) * glow * 0.15 * (tissue.x * 0.65 + 0.35);
    let neck_glow = pow(smoothstep01(0.58, 1.0, tissue.x), 1.4);
    let neck_tint = mix3(hex(vec3<f32>(0xff, 0xd2, 0x8a)), hex(vec3<f32>(0xff, 0xae, 0x88)), blush * 0.55);
    emissive += neck_tint * neck_glow * (fibres * 0.3 + 0.7) * glow * 1.8;
    let root_height = mix(0.28, 0.36, moisture);
    let root_glow = pow(1.0 - smoothstep01(0.012, root_height, contact), 1.4);
    let root_tint = mix3(hex(vec3<f32>(0xc5, 0xff, 0x72)), hex(vec3<f32>(0x65, 0xff, 0xc5)), individual);
    emissive += root_tint * root_glow * (fibres * 0.35 + 0.65) * glow * 0.85;
    emissive *= 1.0 - dirt * 0.92;
  } else if (is_gill) {
    let edge = smoothstep01(0.82, 1.0, tissue.x);
    let membrane = mix3(hex(vec3<f32>(0xad, 0x43, 0x10)), hex(vec3<f32>(0xe9, 0x8a, 0x29)), tissue.x);
    let lamella = mix3(membrane, hex(vec3<f32>(0xff, 0xd1, 0x83)), pow(tissue.z, 3.0) * 0.62 + n5 * 0.08);
    let fin_tint = mix3(mix3(hex(vec3<f32>(0xe8, 0x7c, 0x22)), hex(vec3<f32>(0xff, 0xb6, 0x4a)), individual * 0.75 + tissue.x * 0.25), hex(vec3<f32>(0xed, 0x71, 0x3b)), blush * 0.65);
    albedo = mix3(mix3(lamella, fin_tint, 0.30), hex(vec3<f32>(0xf6, 0xb5, 0x5d)), edge * 0.14) * mix(0.88, 1.08, pigment_patch);
    roughness = 0.55;
    f0 = vec3<f32>(0.04 * 0.18 * 2.5);
    normal = organic_bump(fine * 0.0004, p, n);
    transport_density = mix(2.3, 0.40, tissue.z) * mix(0.88, 1.12, moisture);
    transport_scale = mix(0.7, 4.1, pow(tissue.z, 1.5));
    transport_color = albedo;
    let gill_heart = pow(1.0 - smoothstep01(0.16, 0.78, tissue.x), 1.6);
    emissive += mix3(hex(vec3<f32>(0xff, 0xb4, 0x38)), hex(vec3<f32>(0xff, 0x91, 0x3b)), blush * 0.55) * gill_heart * (tissue.z * 0.45 + 0.55) * glow * 7.0;
    // tissue.js: the lamella flesh glow (the cap/rim shape above is for caps).
    let lamella_glow = mix3(hex(vec3<f32>(0xff, 0x98, 0x2b)), hex(vec3<f32>(0xff, 0xcc, 0x78)), smoothstep01(0.12, 0.85, tissue.x));
    let gill_glow_shape = smoothstep01(0.88, 1.0, tissue.z) * 4.0 + 0.10;
    emissive += lamella_glow * glow * gill_glow_shape * 0.22;
  } else {
    let rim = smoothstep01(0.78, 1.0, tissue.x);
    let cap_skin = mix3(hex(vec3<f32>(0x55, 0x22, 0x1e)), hex(vec3<f32>(0xa5, 0x4e, 0x2d)), n5);
    let cap_tint = mix3(mix3(hex(vec3<f32>(0x74, 0x2c, 0x39)), hex(vec3<f32>(0xb2, 0x68, 0x38)), individual), hex(vec3<f32>(0xc2, 0x4e, 0x4a)), blush * 0.72);
    let cap_pigment = mix3(mix3(cap_skin, cap_tint, 0.35), mix3(hex(vec3<f32>(0xd6, 0xa0, 0x6c)), hex(vec3<f32>(0xee, 0x9f, 0x85)), blush), 0.06) * mix(0.72, 1.12, pigment_patch);
    albedo = mix3(cap_pigment, mix3(hex(vec3<f32>(0xad, 0x65, 0x3b)), hex(vec3<f32>(0xdb, 0x9a, 0x56)), individual), pow(rim, 3.0) * 0.55) * mix(1.0, 0.88, pores) * mix(1.0, 0.72, select(0.0, 1.0, tissue.y > 0.5)) * 1.25;
    roughness = mix(0.35, 0.51, moisture * 0.7 + n5 * 0.3);
    f0 = vec3<f32>(0.04 * 0.35 * 2.5);
    let surface_warp = tissue_noise(p * vec3<f32>(11.0, 18.0, 11.0) + n5 * 4.0) * 0.5 + 0.5;
    let surface_grain = tissue_noise(p * vec3<f32>(48.0, 8.0, 48.0) + vec3<f32>(surface_warp * 5.0, n5 * 3.0, surface_warp * 3.0)) * 0.5 + 0.5;
    normal = organic_bump(fine * 0.00065 + tissue_noise(p * vec3<f32>(18.0, 5.0, 18.0)) * 0.0015 + surface_grain * 0.0012, p, n);
    transport_density = n5 * 0.20 + 0.50;
    transport_scale = 3.3;
    transport_color = mix3(mix3(hex(vec3<f32>(0x9b, 0x55, 0x2c)), hex(vec3<f32>(0xbe, 0x66, 0x57)), blush), mix3(hex(vec3<f32>(0xff, 0xd0, 0x87)), hex(vec3<f32>(0xff, 0xb7, 0x97)), blush), rim) * mix(0.18, 0.85, rim);
    let thin_rim = smoothstep01(0.7, 1.0, tissue.x);
    let bioluminescence = mix3(hex(vec3<f32>(0xff, 0x62, 0x6f)), hex(vec3<f32>(0x52, 0xb8, 0xff)), smoothstep01(-0.6, 0.6, anatomy.x));
    let luminous_flesh = mix3(bioluminescence, hex(vec3<f32>(0x64, 0xed, 0xff)), thin_rim * select(0.35, 0.0, part >= 1.5));
    let glow_shape = pow(smoothstep01(0.965, 1.0, tissue.x), 2.0) * 1.2 + 0.035;
    emissive = luminous_flesh * glow * glow_shape * 0.10;
  }

  let v = normalize(u.camera_position.xyz - p);
  let key_light = light_radiance(p, u.key_color.rgb, u.key_color.w, u.key_position.xyz, true);
  let blue_light = light_radiance(p, u.blue_color.rgb, u.blue_position.w, u.blue_position.xyz, false);
  let key_dir = normalize(u.key_position.xyz - p);
  let blue_dir = normalize(u.blue_position.xyz - p);
  var diffuse = vec3<f32>(0.0);
  diffuse += max(dot(normal, key_dir), 0.0) * key_light;
  diffuse += max(dot(normal, blue_dir), 0.0) * blue_light;
  let bounce = grove_surface(p, normal);
  diffuse += bounce;

  let transport = tissue_transport(p, normal, optical, in.axis, anatomy, transport_density, u.key_position.xyz, u.key_color.rgb, u.key_color.w, 1.0, sss)
    + tissue_transport(p, normal, optical, in.axis, anatomy, transport_density, u.blue_position.xyz, u.blue_color.rgb, u.blue_position.w, 0.0, sss);
  let transported = transport * transport_scale * transport_color;

  var specular = ggx(normal, v, key_dir, roughness, f0) * key_light;
  specular += ggx(normal, v, blue_dir, roughness, f0) * blue_light;
  specular += env_specular(normal, v, roughness, f0) * 0.35;

  // materials.js envMapIntensity: cap .22, gills .07, stem .10.
  let env_intensity = select(select(0.07, 0.22, !is_gill), 0.10, is_stem);
  let color = albedo * (diffuse + transported) / PI + specular + emissive + albedo * env_irradiance(normal) * env_intensity;
  let half_albedo = sqrt(max(albedo, vec3<f32>(0.02)));
  var radius: f32;
  if (is_stem) {
    radius = 0.055;
  } else if (is_gill) {
    radius = 0.012;
  } else {
    radius = 0.065;
  }
  var out: TissueFragment;
  out.color = vec4<f32>(color, 1.0);
  out.scatter = vec4<f32>((diffuse + transported) / half_albedo, radius * sqrt(sss));
  out.tissue = vec4<f32>(half_albedo, id / 32.0);
  return out;
}

// ————————————————————————— plants, ground and wood (leaf-material.js) —————————————————————————

struct PlantIn {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec4<f32>,
  @location(3) plant: vec3<f32>,
  @location(4) uv: vec2<f32>,
}

struct PlantInstanceIn {
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec4<f32>,
  @location(3) plant: vec3<f32>,
  @location(4) uv: vec2<f32>,
  @location(5) instance_0: vec4<f32>,
  @location(6) instance_1: vec4<f32>,
  @location(7) instance_2: vec4<f32>,
  @location(8) instance_3: vec4<f32>,
}

struct PlantOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) position: vec3<f32>,
  @location(1) normal: vec3<f32>,
  @location(2) color: vec4<f32>,
  @location(3) plant: vec3<f32>,
  @location(4) uv: vec2<f32>,
}

@vertex
fn plant_vs(in: PlantInstanceIn) -> PlantOut {
  let instance = mat4x4<f32>(in.instance_0, in.instance_1, in.instance_2, in.instance_3);
  let world = (instance * vec4<f32>(in.position, 1.0)).xyz;
  let normal = (instance * vec4<f32>(in.normal, 0.0)).xyz;
  var out: PlantOut;
  out.clip = u.view_proj * vec4<f32>(world, 1.0);
  out.position = world;
  out.normal = normal;
  out.color = in.color;
  out.plant = in.plant;
  out.uv = in.uv;
  return out;
}

@vertex
fn plant_static_vs(in: PlantIn) -> PlantOut {
  var out: PlantOut;
  out.clip = u.view_proj * vec4<f32>(in.position, 1.0);
  out.position = in.position;
  out.normal = in.normal;
  out.color = in.color;
  out.plant = in.plant;
  out.uv = in.uv;
  return out;
}

fn plant_lighting(p: vec3<f32>, n: vec3<f32>, albedo: vec3<f32>, roughness: f32, f0: vec3<f32>, env_intensity: f32) -> vec3<f32> {
  let v = normalize(u.camera_position.xyz - p);
  let key_light = light_radiance(p, u.key_color.rgb, u.key_color.w, u.key_position.xyz, true);
  let blue_light = light_radiance(p, u.blue_color.rgb, u.blue_position.w, u.blue_position.xyz, false);
  let key_dir = normalize(u.key_position.xyz - p);
  let blue_dir = normalize(u.blue_position.xyz - p);
  var diffuse = vec3<f32>(0.0);
  diffuse += max(dot(n, key_dir), 0.0) * key_light;
  diffuse += max(dot(n, blue_dir), 0.0) * blue_light;
  diffuse += grove_surface(p, n);
  var specular = ggx(n, v, key_dir, roughness, f0) * key_light;
  specular += ggx(n, v, blue_dir, roughness, f0) * blue_light;
  specular += env_specular(n, v, roughness, f0) * 0.25;
  return albedo * diffuse / PI + specular + albedo * env_irradiance(n) * env_intensity;
}

@fragment
fn plant_fs(in: PlantOut) -> TissueFragment {
  let p = in.position;
  let n = normalize(in.normal);
  let id = u32(in.color.w + 0.5);
  let pigment = in.color.rgb;
  let sss = u.time.y;
  let glow = u.time.z;
  let n5 = tissue_noise(p * 5.5) * 0.5 + 0.5;
  let fine = tissue_noise(p * 185.0) * 0.5 + 0.5;
  let grove = grove_surface(p, n);

  if (id == 0u || id == 1u) {
    // Moss and matte foliage.
    let albedo = pigment * 0.95;
    let transmission = pow(max(pigment, vec3<f32>(0.0)), vec3<f32>(0.8)) * in.plant.y * min(sss, 1.0) * 0.65;
    let ao = pow(in.plant.z, 1.1);
    var color = plant_lighting(p, n, albedo, select(0.70, 0.55, id == 0u), vec3<f32>(0.04 * 0.3 * 2.5), 0.35) * ao;
    color += grove * transmission * (0.30 / PI);
    let growing = in.plant.x;
    let emission = grove * hex(vec3<f32>(0xbe, 0xff, 0x8c)) * pow(smoothstep01(0.72, 0.99, growing), 2.0) * 0.82
      + pigment * glow * pow(growing, 4.0) * 1.8;
    return TissueFragment(vec4<f32>(color + emission, 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
  }

  if (id == 2u) {
    // Fallen woodland leaves.
    let midrib = 1.0 - smoothstep01(0.015, 0.05, abs(in.uv.y));
    let veins = 1.0 - smoothstep01(0.1, 0.2, abs(sin((in.uv.x - abs(in.uv.y) * 0.22) * 65.0)));
    let albedo = pigment * (fine * 0.2 + 0.8) * (veins * 0.18 + midrib * 0.3 + 1.0);
    let normal = organic_bump(veins * 0.0007 + midrib * 0.0012 + fine * 0.0003, p, n);
    return TissueFragment(vec4<f32>(plant_lighting(p, normal, albedo, 0.82, vec3<f32>(0.04 * 0.12 * 2.5), 0.10), 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
  }

  if (id == 3u) {
    // Forest floor.
    let carpet = 1.0 - smoothstep01(2.3, 3.0, length(p.xz));
    let albedo = mix3(mix3(hex(vec3<f32>(0x09, 0x06, 0x04)), hex(vec3<f32>(0x21, 0x18, 0x09)), n5), mix3(hex(vec3<f32>(0x06, 0x28, 0x17)), hex(vec3<f32>(0x1c, 0x4b, 0x24)), n5), carpet) * (fine * 0.55 + 0.5);
    let normal = organic_bump(tissue_noise(p * 95.0) * 0.006 + tissue_noise(p * 40.0) * 0.006, p, n);
    return TissueFragment(vec4<f32>(plant_lighting(p, normal, albedo, 0.97, vec3<f32>(0.04 * 0.5 * 2.5), 0.06) + grove * 0.20, 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
  }

  if (id == 4u) {
    // Bark and twigs.
    let wood = tissue_noise(p * vec3<f32>(3.0, 70.0, 70.0)) * 0.5 + 0.5;
    let albedo = mix3(hex(vec3<f32>(0x0d, 0x0a, 0x06)), hex(vec3<f32>(0x6b, 0x47, 0x27)), pow(wood, 1.5)) * (n5 * 0.4 + 0.6);
    let normal = organic_bump(wood * 0.023 + fine * 0.003, p, n);
    return TissueFragment(vec4<f32>(plant_lighting(p, normal, albedo, 0.86, vec3<f32>(0.04 * 0.5 * 2.5), 0.04), 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
  }

  let light_map = select(grove * 0.4, grove * 0.55, id == 5u);
  if (id == 5u) {
    let albedo = pigment * (fine * 0.12 + 0.88);
    return TissueFragment(vec4<f32>(plant_lighting(p, n, albedo, 0.76, vec3<f32>(0.04 * 0.5 * 2.5), 0.16) + light_map, 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
  }
  let albedo = pigment * (fine * 0.35 + 0.65);
  return TissueFragment(vec4<f32>(plant_lighting(p, n, albedo, 0.92, vec3<f32>(0.04 * 0.5 * 2.5), 0.08) + light_map, 1.0), vec4<f32>(0.0), vec4<f32>(0.0));
}

// ————————————————————————— post: diffusion, composite, DOF, tone mapping —————————————————————————

// One shared post layout serves every full-screen pass (see the Rust side):
// 0-3 colour textures (the meaning depends on the pass), 4 depth, 5 sampler,
// 6 the shared uniform block.
@group(0) @binding(0) var tex_a: texture_2d<f32>;
@group(0) @binding(1) var tex_b: texture_2d<f32>;
@group(0) @binding(2) var tex_c: texture_2d<f32>;
@group(0) @binding(3) var tex_d: texture_2d<f32>;
@group(0) @binding(4) var post_depth: texture_depth_2d;
@group(0) @binding(5) var post_sampler: sampler;
@group(0) @binding(6) var<uniform> post: SceneUniforms;

fn view_depth(uv: vec2<f32>) -> f32 {
  let size = vec2<i32>(textureDimensions(post_depth));
  let at = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * vec2<f32>(size));
  let d = textureLoad(post_depth, min(at, size - vec2<i32>(1)), 0);
  let near = post.resolution.w;
  let far = post.misc.x;
  return near * far / (far - d * (far - near));
}

fn half_resolution() -> vec2<f32> {
  return max(vec2<f32>(1.0), floor(post.resolution.xy * 0.5 + 0.5));
}

const DIFFUSION_KERNEL: array<vec3<f32>, 24> = array<vec3<f32>, 24>(
  vec3<f32>(1.0, 0.0, 1.0), vec3<f32>(0.2697, 0.9629, 3.0), vec3<f32>(-0.8384, 0.5451, 3.0), vec3<f32>(-0.4911, -0.8711, 3.0),
  vec3<f32>(0.3655, 0.9308, 1.0), vec3<f32>(-0.7571, 0.6533, 3.0), vec3<f32>(-0.9508, -0.3097, 3.0), vec3<f32>(0.0606, -0.9982, 3.0),
  vec3<f32>(-0.2872, 0.9579, 1.0), vec3<f32>(-0.9911, 0.1334, 3.0), vec3<f32>(-0.5219, -0.8530, 3.0), vec3<f32>(0.5183, -0.8552, 3.0),
  vec3<f32>(-0.7994, 0.6008, 1.0), vec3<f32>(-0.6138, -0.7894, 3.0), vec3<f32>(0.1339, -0.9910, 3.0), vec3<f32>(0.8570, -0.5153, 3.0),
  vec3<f32>(-0.9926, 0.1211, 1.0), vec3<f32>(-0.1493, -0.9888, 3.0), vec3<f32>(0.6863, -0.7273, 3.0), vec3<f32>(0.9883, 0.1526, 3.0),
  vec3<f32>(-0.7209, -0.6930, 1.0), vec3<f32>(0.4355, -0.9002, 3.0), vec3<f32>(0.9672, 0.2540, 3.0), vec3<f32>(0.3091, 0.9510, 3.0)
);

@fragment
fn diffusion_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy / half_resolution();
  let surface = textureSampleLevel(tex_c, post_sampler, uv, 0);
  let center = textureSampleLevel(tex_b, post_sampler, uv, 0);
  var sum = center.rgb;
  var weights = vec3<f32>(1.0);
  if (surface.a > 0.0 && center.a > 0.0001) {
    let z = view_depth(uv);
    let d = center.a;
    let projection = vec2<f32>(post.projection[0][0], post.projection[1][1]) * 0.5;
    for (var i = 0; i < 24; i++) {
      let k = DIFFUSION_KERNEL[i];
      let tap = uv + k.xy * d * projection / z;
      let neighbor = textureSampleLevel(tex_c, post_sampler, tap, 0);
      if (abs(neighbor.a - surface.a) < 0.005) {
        let dz = view_depth(tap) - z;
        let distance = sqrt(dot(k.zz * d, k.zz * d) + dz * dz);
        let mfp = vec3<f32>(1.0, 0.72, 0.48) * d;
        let profile = (exp(-distance / mfp) + exp(-distance / (mfp * 3.0))) / mfp;
        let pdf = (exp(-k.z) + exp(-k.z / 3.0)) / d;
        let weight = profile / max(pdf, 0.0001);
        sum += textureSampleLevel(tex_b, post_sampler, tap, 0).rgb * weight;
        weights += weight;
      }
    }
  }
  return vec4<f32>(sum / weights, surface.a);
}

@fragment
fn composite_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy / post.resolution.xy;
  let beauty = textureSampleLevel(tex_a, post_sampler, uv, 0);
  let diffused = textureSampleLevel(tex_b, post_sampler, uv, 0);
  let tissue = textureSampleLevel(tex_c, post_sampler, uv, 0);
  let scatter = textureSampleLevel(tex_d, post_sampler, uv, 0);
  let valid = select(0.0, 1.0, abs(diffused.a - tissue.a) < 0.005);
  let strength = clamp(post.time.y * 0.85, 0.0, 1.0) * valid;
  let transported = max(beauty.rgb + (diffused.rgb - scatter.rgb) * tissue.rgb * strength, vec3<f32>(0.0));
  return vec4<f32>(transported, 1.0);
}

@fragment
fn dof_gather_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy / half_resolution();
  let focus = post.params2.z;
  let aperture = post.params2.w;
  let z = view_depth(uv);
  let coc = smoothstep01(0.0, 1.3, max(abs(z - focus) - 0.65, 0.0));
  var total = textureSampleLevel(tex_a, post_sampler, uv, 0).rgb;
  var weight = 1.0;
  for (var i = 0; i < 24; i++) {
    let angle = f32(i) * 2.399963;
    let radius = sqrt((f32(i) + 0.5) / 24.0);
    let tap = uv + vec2<f32>(cos(angle), sin(angle)) * radius * coc * aperture / post.resolution.xy;
    let tz = view_depth(tap);
    let w = 1.0 - smoothstep01(0.2, 0.8, abs(tz - z));
    total += textureSampleLevel(tex_a, post_sampler, tap, 0).rgb * w;
    weight += w;
  }
  return vec4<f32>(total / weight, z);
}

@fragment
fn dof_resolve_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let full_size = vec2<f32>(textureDimensions(tex_d));
  let blur_size = vec2<f32>(textureDimensions(tex_a));
  let uv = position.xy / full_size;
  let pixel = uv * blur_size - 0.5;
  let base = floor(pixel);
  let fraction = fract(pixel);
  let z = view_depth(uv);
  let tolerance = max(z * 0.025, 0.025);
  var total = vec3<f32>(0.0);
  var weight = 0.0;
  for (var i = 0; i < 4; i++) {
    let offset = vec2<f32>(f32(i % 2), f32(i / 2));
    let at = (base + offset + 0.5) / blur_size;
    let tap_color = textureSampleLevel(tex_a, post_sampler, at, 0);
    let spatial = mix(vec2<f32>(1.0) - fraction, fraction, offset);
    let w = spatial.x * spatial.y * exp(-abs(tap_color.a - z) / tolerance);
    total += tap_color.rgb * w;
    weight += w;
  }
  let lit = textureSampleLevel(tex_d, post_sampler, uv, 0).rgb;
  let distance = smoothstep01(0.0, 0.9, max(abs(z - post.params2.z) - 0.65, 0.0));
  return vec4<f32>(mix(lit, total + lit * clamp(1.0 - weight, 0.0, 1.0), distance), 1.0);
}

// tone-mapping.js: the ACES fit with the C1-continuous HDR shoulder.
fn aces_hdr(rgb: vec3<f32>, exposure: f32, headroom: f32) -> vec3<f32> {
  let input = mat3x3<f32>(0.59719, 0.35458, 0.04823, 0.07600, 0.90834, 0.01566, 0.02840, 0.13383, 0.83777);
  let output = mat3x3<f32>(1.60475, -0.53108, -0.07367, -0.10208, 1.10813, -0.00605, -0.00327, -0.07276, 1.07602);
  let x = input * (max(rgb, vec3<f32>(0.0)) * exposure / 0.6);
  let numerator = x * (x + vec3<f32>(0.0245786)) - vec3<f32>(0.000090537);
  let denominator = x * (x * 0.983729 + vec3<f32>(0.4329510)) + vec3<f32>(0.238081);
  let shoulder = max(x - vec3<f32>(1.0), vec3<f32>(0.0));
  let extension = pow(shoulder / (shoulder + vec3<f32>(4.0)), vec3<f32>(2.0)) * (headroom - 1.0);
  return clamp(output * (numerator / denominator + extension), vec3<f32>(0.0), vec3<f32>(headroom));
}

fn apply_grade(rgb: vec3<f32>) -> vec3<f32> {
  let saturation = post.grade.x;
  let contrast = post.grade.y;
  let warmth = post.grade.z;
  let tint = post.grade.w;
  let stops = vec3<f32>(warmth * 0.35 + tint * 0.12, tint * -0.20, warmth * -0.35 + tint * 0.12);
  let gains = exp2(stops);
  let luminance = vec3<f32>(0.2126, 0.7152, 0.0722);
  let balanced = max(rgb, vec3<f32>(0.0)) * (gains / dot(gains, luminance));
  let y = dot(balanced, luminance);
  let saturated = max(mix(vec3<f32>(y), balanced, saturation), vec3<f32>(0.0));
  let scale = pow(max(y / 0.18, 0.000001), contrast - 1.0);
  return saturated * scale;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
  let low = c * 12.92;
  let high = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
  return select(high, low, c <= vec3<f32>(0.0031308));
}

@fragment
fn final_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let size = vec2<f32>(textureDimensions(tex_a));
  let uv = position.xy / size;
  let combined = textureSampleLevel(tex_a, post_sampler, uv, 0).rgb;
  let glow = textureSampleLevel(tex_b, post_sampler, uv, 0).rgb;
  let vignette = 1.0 - smoothstep01(0.3, 0.78, length(uv - 0.5)) * 0.30;
  let radiance = (combined + glow) * vignette;
  let graded = apply_grade(radiance);
  let mapped = aces_hdr(graded, post.time.w, post.misc.z);
  let color = select(mapped, linear_to_srgb(mapped), post.misc.w > 0.5);
  return vec4<f32>(color, 1.0);
}
