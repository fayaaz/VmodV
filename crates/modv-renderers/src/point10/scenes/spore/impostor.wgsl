// Visible spore impostors, ported from Codevember 16 `spores.js` (987-1250).
//
// This is deliberately an ellipsoid impostor, not a point sprite: every instance
// is a camera-aligned 2x2 quad, shifted one radius toward the camera only for
// the colour pass, with the source's ellipsoid normal and cellular relief. The
// shadow pass uses the identical quad through the grain centre, as upstream.
//
// Entry points
//   vs_main / fs_main       colour pass (front-shifted camera quads)
//   shadow_vs / shadow_fs   depth-only shadow pass (centred light-view quads)
// Draw six vertices per instance; no vertex buffer is required. Instance IDs
// address a 512-wide simulation texture exactly as SIZE = 512 does in spores.js.
//
// Bindings (all in group 0; colour and shadow pipelines can share the layout)
//   0  uniform ImpostorUniforms
//   1  texture_2d<f32> t_pos        rgba: position.xyz
//   2  texture_2d<f32> t_vel        w: shallowness
//   3  texture_2d<f32> t_metadata       x: clump start, z: base dye, w: clump shade
//   4  texture_2d<f32> t_state      y: size scale, w: mixed-dye share
//   5  texture_2d<f32> t_last_frame previous position.xyz
//   6  texture_2d<f32> t_light      r: vLit, g: vThrough (per-grain light pass)
//   7  texture_cube<f32> env_map    prefiltered studio radiance
//   8  sampler env_sampler          filtering for the environment mips
// All simulation textures use texelFetch semantics (textureLoad), not sampling.
//
// Rust mirror: every scalar/vector field below is std140/WGSL aligned and can be
// represented by #[repr(C)] + bytemuck::Pod. Matrices are column-major
// [[f32; 4]; 4]; vec4 fields are [f32; 4]; sh_irradiance is [[f32; 4]; 9].
// The structure is 688 bytes. Palette RGB values are linear, not sRGB.
// env_rotation is a mat4 whose upper-left 3x3 is the source mat3. In particular,
// do not replace the SH/environment fill with a second point or Lambert light.

struct ImpostorUniforms {
  model: mat4x4<f32>,                    // offset   0: colony object -> world
  view: mat4x4<f32>,                     // offset  64: world -> camera
  projection: mat4x4<f32>,               // offset 128: camera -> clip
  env_rotation: mat4x4<f32>,             // offset 192: upper-left 3x3 is used
  camera_position: vec4<f32>,            // offset 256: xyz world eye
  resolution: vec4<f32>,                 // offset 272: xy drawing-buffer size
  size_transition: vec4<f32>,            // offset 288: sporeSize, prevSize, changeAge, colonyAge
  colonies: vec4<f32>,                   // offset 304: crust, prevCrust, colonies, prevColonies
  look: vec4<f32>,                       // offset 320: microscope, ornament, detail, translucency
  motion: vec4<f32>,                     // offset 336: moved, shutter, motionPass, reserved
  roughness: vec4<f32>,                  // offset 352: crustRough, coreRough, reserved, reserved
  light_direction: vec4<f32>,            // offset 368: xyz toward key, w lightAngularSize
  light_color: vec4<f32>,                // offset 384: rgb key irradiance, w lightSpecular
  environment: vec4<f32>,                // offset 400: envMapMaxLod, envIntensity, specularShadow, aoIntensity
  ambient: vec4<f32>,                    // offset 416: aoPower, aoDirect, aoMin, aoMultiBounce
  ao_color: vec4<f32>,                   // offset 432: rgb AO tint, w reserved
  crust_color: vec4<f32>,                // offset 448: linear rgb
  crust_color2: vec4<f32>,               // offset 464: linear rgb
  core_color: vec4<f32>,                 // offset 480: linear rgb
  prev_crust_color: vec4<f32>,           // offset 496: linear rgb
  prev_crust_color2: vec4<f32>,          // offset 512: linear rgb
  prev_core_color: vec4<f32>,            // offset 528: linear rgb
  sh_irradiance: array<vec4<f32>, 9>,    // offset 544: studio.js SH9, cosine-convolved / pi
}

@group(0) @binding(0) var<uniform> u: ImpostorUniforms;
@group(0) @binding(1) var t_pos: texture_2d<f32>;
@group(0) @binding(2) var t_vel: texture_2d<f32>;
@group(0) @binding(3) var t_metadata: texture_2d<f32>;
@group(0) @binding(4) var t_state: texture_2d<f32>;
@group(0) @binding(5) var t_last_frame: texture_2d<f32>;
@group(0) @binding(6) var t_light: texture_2d<f32>;
@group(0) @binding(7) var env_map: texture_cube<f32>;
@group(0) @binding(8) var env_sampler: sampler;

const SPORE_TEXTURE_WIDTH: u32 = 512u;
const PIPELINE_PI: f32 = 3.141592653589793;
const PIPELINE_INV_PI: f32 = 0.3183098861837907;

fn quad_corner(vertex: u32) -> vec2<f32> {
  // PlaneGeometry(2, 2), expressed as two triangles without a vertex buffer.
  let corners = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
  );
  return corners[vertex];
}

fn view_right() -> vec3<f32> {
  return vec3<f32>(u.view[0][0], u.view[1][0], u.view[2][0]);
}

fn view_up() -> vec3<f32> {
  return vec3<f32>(u.view[0][1], u.view[1][1], u.view[2][1]);
}

fn view_back() -> vec3<f32> {
  return vec3<f32>(u.view[0][2], u.view[1][2], u.view[2][2]);
}

fn sporeHash(n: f32) -> f32 {
  return fract(sin(n * 78.233) * 43758.5453);
}

fn colony_hash(clump_start: f32) -> f32 {
  return fract(sin((clump_start % 977.0) * 0.1271 + 1.7) * 43758.5453);
}

struct Displacement {
  centre: vec3<f32>,
  geometric_normal: vec3<f32>,
  spore: vec4<f32>,
  quad: vec2<f32>,
  axis: vec3<f32>,
  pix: f32,
  colony: f32,
  lit: f32,
  through: f32,
  change: f32,
  colony_prev: f32,
  colony_change: f32,
}

// spores.js displace(). previous_pose is the GLSL pipelinePrevPose branch; the
// colour and shadow entry points both pass false. Keeping the branch here makes
// the position rule available to a velocity prepass without changing its math.
fn displace(p: vec2<f32>, instance: u32, previous_pose: bool, shadow: bool) -> Displacement {
  let c = vec2<i32>(i32(instance % SPORE_TEXTURE_WIDTH), i32(instance / SPORE_TEXTURE_WIDTH));
  var d = textureLoad(t_pos, c, 0);
  let metadata = textureLoad(t_metadata, c, 0);
  let h = sporeHash(f32(instance) * 0.618);

  // A colony change reaches each grain on its own loosely clumped schedule.
  let delay = 0.8 * fract(sin((metadata.x % 911.0) * 0.731 + 0.4) * 43758.5453)
    + 0.9 * fract(h * 13.7 + 0.3);
  let change_duration = 0.5 + 0.9 * fract(h * 7.9 + 0.6);
  let change = smoothstep(delay, delay + change_duration, u.size_transition.z);
  let th = mix(1.05, -0.05, mix(u.colonies.y, u.colonies.x, change));
  let colony = min(floor(colony_hash(metadata.x) * u.colonies.z), u.colonies.z - 1.0);
  let yellow = smoothstep(-0.08, 0.08, metadata.z - th);
  let state = textureLoad(t_state, c, 0);
  let share = state.w;
  let scl = state.y;
  let s = mix(u.size_transition.y, u.size_transition.x, change)
    * (0.7 + 0.6 * h) * mix(0.95, 1.05, yellow) * scl;

  if (previous_pose) {
    var m = textureLoad(t_last_frame, c, 0).xyz - d.xyz;
    if (u.motion.z > 0.5) {
      m *= clamp(u.motion.y, 0.0, 1.0);
      d = vec4<f32>(d.xyz + m * min(1.0, 2.0 * s / max(length(m), 1e-6)) * 0.5, d.w);
    } else {
      d = vec4<f32>(d.xyz + m * u.motion.x, d.w);
    }
  }

  let shallowness = textureLoad(t_vel, c, 0).w;
  var out: Displacement;
  out.spore = vec4<f32>(
    yellow,
    clamp(0.6 * metadata.w + 0.8 * (1.0 - share) - 0.15, 0.0, 1.0),
    h,
    shallowness,
  );
  out.quad = p;

  // Oval in the view plane. qs is also what fixes the ellipsoid normal below.
  let elong = 1.0 + u.look.z * (0.12 + 0.3 * fract(h * 3.7)) + 0.5 * u.look.x;
  let ang = 6.2831853 * fract(h * 7.31 + metadata.w);
  let ax = vec2<f32>(cos(ang), sin(ang));
  let perp = vec2<f32>(-ax.y, ax.x);
  let qs = ax * dot(p, ax) * elong + perp * dot(p, perp);

  let right = view_right();
  let up = view_up();
  let back = view_back();
  let to_object = transpose(mat3x3<f32>(u.model[0].xyz, u.model[1].xyz, u.model[2].xyz));
  let right_object = to_object * right;
  let up_object = to_object * up;
  let back_object = to_object * back;

  // This bulged geometric normal is intentionally distinct from the fragment's
  // ellipsoid normal: PipelineMaterial uses it to gate the key at the terminator.
  out.geometric_normal = normalize(right * p.x + up * p.y + back * 0.5);

  var centre = d.xyz;
  let view_pos = u.view * u.model * vec4<f32>(d.xyz, 1.0);
  out.pix = s * u.projection[1][1] * u.resolution.y * 0.5 / max(-view_pos.z, 1e-3);
  if (!shadow) {
    // Colour quads sit on the front of the sphere. Shadow quads do not: their
    // centre depth lets each grain shadow its own far side only.
    centre += back_object * s;
  }

  out.axis = vec3<f32>(ax, elong);
  out.colony = select(colony, -1.0, u.colonies.z < 1.5);
  let colony_prev = min(floor(colony_hash(metadata.x) * u.colonies.w), u.colonies.w - 1.0);
  out.colony_prev = select(colony_prev, -1.0, u.colonies.w < 1.5);
  out.colony_change = smoothstep(delay, delay + change_duration, u.size_transition.w);
  out.lit = 1.0;
  out.through = 0.0;
  if (!shadow) {
    let light = textureLoad(t_light, c, 0).rg;
    out.lit = light.r;
    out.through = light.g;
  }
  out.change = change;
  out.centre = centre + (right_object * qs.x + up_object * qs.y) * s;
  return out;
}

struct ImpostorOut {
  @builtin(position) clip: vec4<f32>,
  @location(0) spore: vec4<f32>,
  @location(1) quad: vec2<f32>,
  @location(2) axis: vec3<f32>,
  @location(3) pix: f32,
  @location(4) colony: f32,
  @location(5) lit: f32,
  @location(6) through: f32,
  @location(7) change: f32,
  @location(8) colony_prev: f32,
  @location(9) colony_change: f32,
  @location(10) world_position: vec3<f32>,
  @location(11) geometric_normal: vec3<f32>,
}

fn impostor_vertex(vertex: u32, instance: u32, shadow: bool) -> ImpostorOut {
  let d = displace(quad_corner(vertex), instance, false, shadow);
  let world = (u.model * vec4<f32>(d.centre, 1.0)).xyz;
  var out: ImpostorOut;
  out.clip = u.projection * u.view * vec4<f32>(world, 1.0);
  out.spore = d.spore;
  out.quad = d.quad;
  out.axis = d.axis;
  out.pix = d.pix;
  out.colony = d.colony;
  out.lit = d.lit;
  out.through = d.through;
  out.change = d.change;
  out.colony_prev = d.colony_prev;
  out.colony_change = d.colony_change;
  out.world_position = world;
  out.geometric_normal = d.geometric_normal;
  return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> ImpostorOut {
  return impostor_vertex(vertex, instance, false);
}

@vertex
fn shadow_vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> ImpostorOut {
  return impostor_vertex(vertex, instance, true);
}

// A crust grain's colour by colony (-1: one colony, shading between c1 and c2).
fn colonyCrust(colony: f32, c1: vec3<f32>, c2: vec3<f32>, shade: f32) -> vec3<f32> {
  if (colony < -0.5) {
    return mix(c1, c2, shade);
  }
  // Third colony: halfway between the crust colours, pushed more saturated.
  let mid = mix(c1, c2, 0.5);
  var own: vec3<f32>;
  if (colony < 0.5) {
    own = c1;
  } else if (colony < 1.5) {
    own = c2;
  } else {
    own = mix(vec3<f32>(dot(mid, vec3<f32>(0.2126, 0.7152, 0.0722))), mid, 1.5);
  }
  return mix(own, own * 0.6, shade);
}

fn sporeHash33(p_in: vec3<f32>) -> vec3<f32> {
  var p = fract(p_in * vec3<f32>(0.1031, 0.1030, 0.0973));
  p += vec3<f32>(dot(p, p.yxz + vec3<f32>(33.33)));
  return fract((p.xxy + p.yxx) * p.zyx);
}

// Cellular F1/F2 over all 27 neighbouring cells. F2-F1 gives reticulate cell
// borders; F1 gives domes/spines. Do not reduce this to a 2D cellular pattern.
fn sporeCells(p: vec3<f32>) -> vec2<f32> {
  let i = floor(p);
  let f = p - i;
  var f1 = 9.0;
  var f2 = 9.0;
  for (var z = -1; z <= 1; z++) {
    for (var y = -1; y <= 1; y++) {
      for (var x = -1; x <= 1; x++) {
        let o = vec3<f32>(f32(x), f32(y), f32(z));
        let r = o + sporeHash33(i + o) - f;
        let d = dot(r, r);
        if (d < f1) {
          f2 = f1;
          f1 = d;
        } else if (d < f2) {
          f2 = d;
        }
      }
    }
  }
  return sqrt(vec2<f32>(f1, f2));
}

struct Surface {
  albedo: vec3<f32>,
  roughness: f32,
  normal: vec3<f32>,
  emissive: vec3<f32>,
  occlusion: f32,
  transmission: vec3<f32>,
  specular: f32,
  shadow: f32,
}

// spores.js surface(). All palette, ornament, furrow, AO and transmission
// constants are source values; only GLSL syntax has been changed to WGSL.
fn surface(v: ImpostorOut) -> Surface {
  let r2 = dot(v.quad, v.quad);
  if (r2 > 1.0) {
    discard;
  }
  let right = view_right();
  let up = view_up();
  let back = view_back();

  // Sphere normal squashed along the grain's long axis: an ellipsoid, including
  // the source's use of r2 (not dot(n2,n2)) for nz.
  let ax = v.axis.xy;
  let perp = vec2<f32>(-ax.y, ax.x);
  let n2 = ax * (dot(v.quad, ax) / v.axis.z) + perp * dot(v.quad, perp);
  let nz = sqrt(1.0 - r2);

  var s: Surface;
  s.normal = normalize(right * n2.x + up * n2.y + back * nz);
  s.emissive = vec3<f32>(0.0);
  let c = v.spore.x;

  var relief = 0.0;
  var furrow = 0.0;
  let bump = max(u.look.x, 0.8 * u.look.z) * u.look.y * smoothstep(4.0, 9.0, v.pix);
  if (bump > 0.02) {
    let a = 6.2831853 * v.spore.z;
    let local = vec3<f32>(
      n2.x * cos(a) - n2.y * sin(a),
      n2.x * sin(a) + n2.y * cos(a),
      nz,
    );
    let cells = sporeCells(local * 3.2 + v.spore.zyx * 17.0);
    let net = 1.0 - smoothstep(0.02, 0.12, cells.y - cells.x);
    let spines = 1.0 - smoothstep(0.0, 0.22, cells.x);
    relief = select(spines, net, v.spore.y > 0.5);
    furrow = c * (1.0 - smoothstep(0.03, 0.14, abs(dot(n2, perp)))) * smoothstep(0.0, 0.3, nz);
    let height = relief - 1.5 * furrow;
    let dh = vec2<f32>(dpdx(height), dpdy(height));
    s.normal = normalize(s.normal - (right * dh.x + up * dh.y) * 0.5 * bump);
  }

  let c_crust = mix(u.prev_crust_color.rgb, u.crust_color.rgb, v.change);
  let c_crust2 = mix(u.prev_crust_color2.rgb, u.crust_color2.rgb, v.change);
  let c_core = mix(u.prev_core_color.rgb, u.core_color.rgb, v.change);
  let shade = v.spore.y * v.spore.y;
  var crust_albedo = mix(
    colonyCrust(v.colony_prev, c_crust, c_crust2, shade),
    colonyCrust(v.colony, c_crust, c_crust2, shade),
    v.colony_change,
  );
  let luma = dot(crust_albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
  crust_albedo = max(mix(vec3<f32>(luma), crust_albedo, 1.0 + 0.35 * shade), vec3<f32>(0.0));
  s.albedo = mix(c_core * (0.7 + 0.6 * v.spore.y), crust_albedo, c);
  s.roughness = mix(u.roughness.y, u.roughness.x, c);
  s.specular = mix(0.35, 0.6, c);

  // Depth in the mass plus neighbour occlusion at a packed grain's silhouette.
  s.occlusion = mix(0.3, 1.0, v.spore.w);
  s.occlusion *= mix(0.15, 1.0, smoothstep(0.05, 0.6, dot(s.normal, back)));
  s.occlusion *= 1.0 - 0.5 * furrow * bump;

  let tr = u.look.w * mix(0.15, 1.0, c);
  s.transmission = vec3<f32>(0.7 * tr);

  // vLit gates the key at the lit side; vThrough is light scattered through the
  // mass. This saturated deep emission is separate from PipelineMaterial's
  // ordinary back-side transmission lobe below.
  let ndl = dot(s.normal, u.light_direction.xyz);
  let wrap = max((ndl + 0.5) / 1.5, 0.0) - max(ndl, 0.0);
  let rim = 1.0 - max(dot(s.normal, back), 0.0);
  let forward = pow(max(dot(-back, u.light_direction.xyz), 0.0), 2.0) * (0.5 + 0.5 * rim);
  let deep = s.albedo * s.albedo * 2.2;
  s.emissive += u.light_color.rgb * tr * deep
    * (0.5 * wrap * v.lit + v.through * (0.08 * (1.0 - 0.85 * v.lit) + 2.5 * forward))
    / 3.14159;
  s.shadow = v.lit;

  // Electron microscope: grey, matte, bright at grazing edges and on relief.
  if (u.look.x > 0.0) {
    let m = u.look.x;
    let edge = pow(1.0 - max(dot(s.normal, back), 0.0), 2.0);
    s.albedo = mix(s.albedo, vec3<f32>(mix(0.12, 0.18, c)), m);
    s.roughness = mix(s.roughness, 0.9, m);
    s.specular = mix(s.specular, 0.3, m);
    s.emissive = mix(s.emissive, vec3<f32>(0.45 * edge + 0.12 * relief * bump), m);
  }
  return s;
}

// ——— Active PipelineMaterial BRDF helpers (shaders/pipeline/brdf.js) ———

fn pipelineMax3(v: vec3<f32>) -> f32 {
  return max(v.x, max(v.y, v.z));
}

fn F_Schlick(cosine: f32, f0: vec3<f32>) -> vec3<f32> {
  let f = pow(1.0 - cosine, 5.0);
  return f0 + (vec3<f32>(1.0) - f0) * f;
}

fn D_GGX(n_dot_h: f32, alpha: f32) -> f32 {
  let a2 = alpha * alpha;
  let f = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
  return a2 / (PIPELINE_PI * f * f);
}

// Height-correlated Smith, already divided by 4 NdotL NdotV.
fn V_SmithGGXCorrelated(alpha: f32, n_dot_v: f32, n_dot_l: f32) -> f32 {
  let a2 = alpha * alpha;
  let gv = n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2);
  let gl = n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2);
  return 0.5 / max(gv + gl, 1e-6);
}

// Karis' analytic fit of the split-sum DFG (not a Lambert/Fresnel shortcut).
fn EnvBRDFApprox(roughness: f32, n_dot_v: f32) -> vec2<f32> {
  let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
  let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
  let r = roughness * c0 + c1;
  let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
  return vec2<f32>(-1.04, 1.04) * a004 + r.zw;
}

// Lagarde's specular occlusion from ambient occlusion.
fn specularOcclusion(n_dot_v: f32, ao: f32, roughness: f32) -> f32 {
  return clamp(pow(n_dot_v + ao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ao, 0.0, 1.0);
}

fn env_rotate(direction: vec3<f32>) -> vec3<f32> {
  let rotation = mat3x3<f32>(u.env_rotation[0].xyz, u.env_rotation[1].xyz, u.env_rotation[2].xyz);
  return rotation * direction;
}

// modules/pipeline/studio.js evalSH. Coefficients already include the clamped-
// cosine convolution divided by pi, so this irradiance multiplies albedo/kD
// directly. The fill panel is in this SH and env_map; the key panel is only in
// env_map and its direct irradiance is light_color.
fn evalSH(n: vec3<f32>) -> vec3<f32> {
  return u.sh_irradiance[0].rgb * 0.282095
    + u.sh_irradiance[1].rgb * (0.488603 * n.y)
    + u.sh_irradiance[2].rgb * (0.488603 * n.z)
    + u.sh_irradiance[3].rgb * (0.488603 * n.x)
    + u.sh_irradiance[4].rgb * (1.092548 * n.x * n.y)
    + u.sh_irradiance[5].rgb * (1.092548 * n.y * n.z)
    + u.sh_irradiance[6].rgb * (0.315392 * (3.0 * n.z * n.z - 1.0))
    + u.sh_irradiance[7].rgb * (1.092548 * n.x * n.z)
    + u.sh_irradiance[8].rgb * (0.546274 * (n.x * n.x - n.y * n.y));
}

@fragment
fn fs_main(v: ImpostorOut) -> @location(0) vec4<f32> {
  let s = surface(v);
  let p = v.world_position;
  let geometric_n = normalize(v.geometric_normal);
  let n = normalize(s.normal);
  let view = normalize(u.camera_position.xyz - p);
  let rough = clamp(s.roughness, 0.03, 1.0);
  let alpha = rough * rough;
  let diffuse_color = s.albedo; // metadatalness is the PipelineMaterial default, 0
  let f0 = vec3<f32>(0.04 * s.specular);
  let n_dot_v = clamp(dot(n, view), 1e-4, 1.0);

  // Direct studio key. The short geometric-normal terminator band is the active
  // non-thin-sheet, non-soft-terminator PipelineMaterial branch.
  let l = normalize(u.light_direction.xyz);
  let h = normalize(l + view);
  let n_dot_l = clamp(dot(n, l), 0.0, 1.0) * smoothstep(-0.2, 0.0, dot(geometric_n, l));
  let n_dot_h = clamp(dot(n, h), 0.0, 1.0);
  let v_dot_h = clamp(dot(view, h), 0.0, 1.0);
  let shadow = s.shadow;
  let e = u.light_color.rgb * n_dot_l * shadow;
  let a_key = select(alpha, clamp(alpha + 0.5 * u.light_direction.w, 0.0, 1.0), u.light_direction.w > 0.0);
  let direct_specular = e * F_Schlick(v_dot_h, f0) * D_GGX(n_dot_h, a_key)
    * V_SmithGGXCorrelated(alpha, n_dot_v, n_dot_l) * u.light_color.w;
  var direct_diffuse = e * diffuse_color * PIPELINE_INV_PI;

  // Ordinary thin-sheet transmission is NOT enabled for spores. This is the
  // active back-side transmission branch, with vLit also used as backShadow.
  let back_n_dot_l = clamp(-dot(n, l), 0.0, 1.0);
  var direct_transmission = vec3<f32>(0.0);
  if (back_n_dot_l > 0.0) {
    direct_transmission = u.light_color.rgb * back_n_dot_l * shadow
      * s.transmission * diffuse_color * PIPELINE_INV_PI;
  }

  // Indirect studio fill/environment. With no screen-space GI contribution the
  // source's sampleGI value is (0,0,0,1): AO still follows every active surface,
  // power, direct, minimum, tint and multibounce term rather than being dropped.
  var gi_a = pow(1.0, u.ambient.x);
  if (u.ambient.w > 0.0) {
    let rho = clamp(dot(diffuse_color * (vec3<f32>(1.0) + s.transmission), vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0, 0.95);
    let ma = 2.0404 * rho - 0.3324;
    let mb = -4.7951 * rho + 0.6417;
    let mc = 2.7552 * rho + 0.6903;
    let x = gi_a;
    gi_a = mix(x, max(x, ((x * ma + mb) * x + mc) * x), u.ambient.w);
  }
  let ao = max(mix(1.0, gi_a, u.environment.w) * s.occlusion, u.ambient.z);
  let ao_tint = max(
    mix(vec3<f32>(1.0), mix(u.ao_color.rgb, vec3<f32>(1.0), gi_a), u.environment.w) * s.occlusion,
    vec3<f32>(u.ambient.z),
  );
  direct_diffuse *= mix(1.0, ao, u.ambient.y);

  let irradiance = max(evalSH(env_rotate(n)), vec3<f32>(0.0)) * u.environment.y;
  let dfg = EnvBRDFApprox(rough, n_dot_v);
  let fss_ess = f0 * dfg.x + vec3<f32>(dfg.y);
  let ems = 1.0 - (dfg.x + dfg.y);
  let f_avg = f0 + (vec3<f32>(1.0) - f0) * 0.047619;
  let multi_scatter = fss_ess * f_avg / (vec3<f32>(1.0) - ems * f_avg) * ems;
  let k_d = diffuse_color * (1.0 - pipelineMax3(fss_ess + multi_scatter));

  var r = reflect(-view, n);
  r = normalize(mix(r, n, alpha * alpha));
  let radiance = textureSampleLevel(
    env_map,
    env_sampler,
    env_rotate(r),
    u.environment.x * rough * (2.0 - rough),
  ).rgb * u.environment.y;
  let so = specularOcclusion(n_dot_v, ao, alpha);
  let indirect_diffuse = k_d * irradiance * ao_tint;
  var indirect_specular = (radiance * fss_ess + multi_scatter * irradiance) * so;
  indirect_specular *= mix(1.0, shadow, u.environment.z);

  let color = direct_diffuse + direct_specular + indirect_diffuse
    + indirect_specular + direct_transmission + s.emissive;
  // Opaque PipelineMaterial output, still linear HDR: tone mapping is downstream.
  return vec4<f32>(color, 1.0);
}

@fragment
fn shadow_fs(v: ImpostorOut) {
  // The shadow variant has no colour target. Its alpha is one except for the
  // same circular impostor cutout, so hardware depth is the source shadow depth.
  if (dot(v.quad, v.quad) > 1.0) {
    discard;
  }
}
