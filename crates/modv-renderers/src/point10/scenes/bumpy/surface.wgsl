// The surface and background fragment shaders, a direct port of the
// reference's shaders/surfaceFs.js, shaders/common.js and
// shaders/backgroundFs.js (MIT, Jaume Sanchez / thespite).
//
// One difference is forced by the platform: the reference samples a PMREM
// cubeUV atlas with three's textureCubeUV; this port samples a real cube map
// with the same roughness-to-mip intent, so the lookup is one
// textureSampleLevel.

struct SurfaceIn {
  @builtin(position) frag_coord: vec4<f32>,
  @location(0) normal: vec3<f32>,
  @location(1) object_normal: vec3<f32>,
  @location(2) object_position: vec3<f32>,
  @location(3) view_position: vec3<f32>,
  @location(4) world_position: vec3<f32>,
}

struct SurfaceUniforms {
  normal_scale: f32,
  tex_scale: f32,
  tint: f32,
  specular: f32,
  use_sss: f32,
  use_screen: f32,
  term_view: u32,
  transmission: f32,
  roughness: f32,
  metalness: f32,
  resolution_x: f32,
  resolution_y: f32,
  thickness: f32,
  refraction: f32,
  dispersion: f32,
  blur_strength: f32,
  scatter: f32,
  density: f32,
  fresnel: f32,
  gloss: f32,
  backdrop_mix: f32,
  env_intensity: f32,
  camera_near: f32,
  camera_far: f32,
  max_mip: f32,
  blue_noise_size: f32,
  pad0: f32,
  pad1: f32,
  color: vec4<f32>,
  absorption: vec4<f32>,
  sky: vec4<f32>,
  ground: vec4<f32>,
  camera_position: vec4<f32>,
  normal_matrix: mat3x3<f32>,
}

@group(1) @binding(0) var<uniform> u: SurfaceUniforms;
@group(1) @binding(1) var normalMap: texture_2d<f32>;
@group(1) @binding(2) var normalSampler: sampler;
@group(1) @binding(3) var envMap: texture_cube<f32>;
@group(1) @binding(4) var envSampler: sampler;
@group(1) @binding(5) var backdrop: texture_2d<f32>;
@group(1) @binding(6) var backdropSampler: sampler;
@group(1) @binding(7) var blueNoise: texture_2d<f32>;

struct SurfaceOut {
  @location(0) color: vec4<f32>,
  @location(1) position: vec4<f32>,
  @location(2) normal: vec4<f32>,
  @location(3) diffuse: vec4<f32>,
}

// --- shaders/common.js -----------------------------------------------------

// pow() of a negative is NaN, and the shading can go below zero honestly. One
// NaN here spreads: into the copy the glass reads, then the blur smears it
// across the whole shell and the frame goes black. So it is floored.
fn sRGBToLinear(rgb: vec3<f32>) -> vec3<f32> {
  let value = max(rgb, vec3<f32>(0.0));
  return mix(
    pow((value + 0.055) / 1.055, vec3<f32>(2.4)),
    value / 12.92,
    vec3<f32>(value <= vec3<f32>(0.04045))
  );
}

fn viewDepth(dist: f32, near: f32, far: f32) -> f32 {
  return clamp((dist - near) / (far - near), 1e-3, 1.0);
}

// No UVs, so no interpolated tangents. Each projection plane implies one: its
// texture axes are two object space axes, so the sampled normal swizzles
// straight into object space. sign() keeps the detail from mirroring.
fn triplanarNormal(
  position: vec3<f32>,
  geometricNormal: vec3<f32>,
  texScale: f32,
  normalScale: f32
) -> vec3<f32> {
  let n = normalize(geometricNormal);

  var blendWeights = abs(n);
  blendWeights = max((blendWeights - 0.2) * 7.0, vec3<f32>(0.0));
  blendWeights /= blendWeights.x + blendWeights.y + blendWeights.z;

  var sx = textureSample(normalMap, normalSampler, position.yz * texScale).rgb * 2.0 - 1.0;
  var sy = textureSample(normalMap, normalSampler, position.zx * texScale).rgb * 2.0 - 1.0;
  var sz = textureSample(normalMap, normalSampler, position.xy * texScale).rgb * 2.0 - 1.0;

  // WGSL has no swizzle assignment.
  sx = vec3<f32>(sx.x * normalScale, sx.y * normalScale, sx.z);
  sy = vec3<f32>(sy.x * normalScale, sy.y * normalScale, sy.z);
  sz = vec3<f32>(sz.x * normalScale, sz.y * normalScale, sz.z);

  sx = vec3<f32>(sx.x, -sx.y, sx.z);
  sy = vec3<f32>(sy.x, -sy.y, sy.z);
  sz = vec3<f32>(sz.x, -sz.y, sz.z);

  // A perturbation is added rather than whole normals blended: the weights are
  // sharpened and so are not |n|, and blending whole normals therefore snapped
  // towards whichever axis dominated even at zero scale -- the normal mapping
  // never fully switched off. Adding does switch off.
  let ox = vec3<f32>(0.0, sx.x, sx.y); // uv = (y, z), plane normal x
  let oy = vec3<f32>(sy.y, 0.0, sy.x); // uv = (z, x), plane normal y
  let oz = vec3<f32>(sz.x, sz.y, 0.0); // uv = (x, y), plane normal z

  let perturbation = ox * blendWeights.x + oy * blendWeights.y + oz * blendWeights.z;

  return normalize(n + perturbation);
}

// The reference's textureCubeUV, on a real cube map: the prefilter assigned
// roughness to mips linearly, so the lookup is roughness times the top mip.
fn sampleEnvironment(direction: vec3<f32>, roughness: f32) -> vec3<f32> {
  let mip = clamp(roughness, 0.0, 1.0) * u.max_mip;
  return textureSampleLevel(envMap, envSampler, direction, mip).rgb;
}

// mod rather than %: % keeps the sign of the dividend, which would index
// outside the texture and read back zero.
fn blueNoiseAt(p: vec2<f32>) -> vec2<f32> {
  let size = u.blue_noise_size;
  let wrapped = p - size * floor(p / size);
  return textureLoad(blueNoise, vec2<u32>(wrapped), 0).rg;
}

fn clampUv(uv: vec2<f32>) -> vec2<f32> {
  return clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999));
}

// Screen is a display space operation: 1 - (1 - c)^2 only behaves for c in 0
// to 1. Handed an HDR value it inverts, the brightest channel goes negative
// and clamps, and red vanishes out of warm highlights leaving cyan.
//
// Kept last and called twice, for the pixel and the pixel-without-diffuse, so
// both go through identical arithmetic -- see fragDiffuse below.
fn stylise(value: vec3<f32>, glow: vec3<f32>) -> vec3<f32> {
  let styled = value + glow;

  let inRange = min(styled, vec3<f32>(1.0));
  let excess = styled - inRange;
  let screened = vec3<f32>(1.0) - (vec3<f32>(1.0) - inRange) * (vec3<f32>(1.0) - inRange) + excess;

  return mix(styled, screened, u.use_screen);
}

@fragment
fn surface_main(input: SurfaceIn) -> SurfaceOut {
  var surface_out: SurfaceOut;

  let objectNormal = triplanarNormal(
    input.object_position,
    input.object_normal,
    u.tex_scale,
    u.normal_scale
  );

  let N = normalize(u.normal_matrix * objectNormal);
  let V = normalize(-input.view_position);

  // The model matrix is a uniform scale (the beat bounce), and normalizing
  // cancels it, so this is mat3(modelMatrix) * objectNormal normalized.
  let worldNormal = normalize(objectNormal);
  let worldRay = reflect(normalize(input.world_position - u.camera_position.xyz), worldNormal);

  // --- lighting ---
  //
  // Deliberately not tonemapped here. Rolling the environment off at the sample
  // throws away what a shiny surface is made of: a studio softbox sits 1676x
  // above a mid wall, and c / (c + 1) brings that to 1.50. The grade compresses
  // once, at the end, which makes the tone curve load bearing, not optional.
  let irradiance = sampleEnvironment(worldNormal, 1.0) * u.env_intensity;
  var radiance = sampleEnvironment(worldRay, u.roughness) * u.env_intensity;

  let backdropReflection = sRGBToLinear(mix(u.ground.xyz, u.sky.xyz, worldRay.y * 0.5 + 0.5));
  radiance = mix(radiance, backdropReflection, u.backdrop_mix);

  // --- the surface --- linear from here down.
  let albedo = mix(vec3<f32>(1.0), sRGBToLinear(u.color.xyz), u.tint);
  let NdotV = clamp(abs(dot(N, V)), 0.0, 1.0);

  let F0 = mix(vec3<f32>(0.04 + 0.96 * u.gloss), albedo, u.metalness);
  let F = mix(F0, vec3<f32>(1.0), clamp(u.fresnel * pow(1.0 - NdotV, 5.0), 0.0, 1.0));

  let diffuse = irradiance * albedo * (1.0 - u.metalness);

  // --- what is under the reflection -----------------------------------------
  var transmitted = vec3<f32>(0.0);

  if (u.transmission > 0.0) {
    let path = u.thickness * mix(0.15, 1.0, pow(1.0 - NdotV, 1.5));

    let uv = input.frag_coord.xy / vec2<f32>(u.resolution_x, u.resolution_y);
    let bend = N.xy * u.refraction * path;

    let backdropSize = vec2<f32>(textureDimensions(backdrop));
    let maxLod = floor(log2(max(backdropSize.x, backdropSize.y))) - 2.0;

    let lod = clamp(path * u.blur_strength + u.roughness * 5.0, 0.0, maxLod);

    // A coarse mip interpolated by the hardware shows its texel grid as facets,
    // so the tap is offset within a disc that size: grain instead of structure.
    let texel = exp2(lod) / max(backdropSize.x, backdropSize.y);
    let noise = blueNoiseAt(input.frag_coord.xy);
    let angle = noise.x * 6.2831853;
    let radius = sqrt(noise.y);
    let jitter = vec2<f32>(cos(angle), sin(angle)) * radius * texel * u.scatter;

    transmitted = vec3<f32>(
      textureSampleLevel(backdrop, backdropSampler, clampUv(uv + jitter + bend * (1.0 - u.dispersion)), lod).r,
      textureSampleLevel(backdrop, backdropSampler, clampUv(uv + jitter + bend), lod).g,
      textureSampleLevel(backdrop, backdropSampler, clampUv(uv + jitter + bend * (1.0 + u.dispersion)), lod).b
    );

    // Transmittance is absorption raised to the path length. As a coefficient it
    // drowns every channel at once, because a dark tint is close to no tint.
    let absorbed = max(sRGBToLinear(u.absorption.xyz), vec3<f32>(0.002));
    transmitted *= exp(log(absorbed) * u.density * path);
  }

  let body = mix(diffuse, transmitted, u.transmission);
  let lit = body * (vec3<f32>(1.0) - F) + radiance * F * u.specular;

  // --- stylise ---
  let rim = 1.75 * abs(dot(normalize(input.normal), V));

  // The swatch, not the albedo: the albedo is white wherever Colour strength is
  // 0, which is most presets.
  let glow = u.use_sss * sRGBToLinear(u.color.xyz) * max(1.0 - 0.75 * rim, 0.0);

  let styled = stylise(lit, glow);

  // The image minus the same image without the diffuse. The occlusion pass
  // subtracts this and adds back a darkened copy, which only holds if it is a
  // difference of two *finished* pixels -- the raw diffuse term is wrong
  // wherever the screen blend is on, because that curve is not linear. Anything
  // added to the pixel after the diffuse is computed must go inside stylise().
  let diffuseLit = diffuse * (1.0 - u.transmission) * (vec3<f32>(1.0) - F);
  let withoutDiffuse = stylise(lit - diffuseLit, glow);

  var result = styled;

  if (u.term_view > 0u) {
    if (u.term_view == 1u) { result = irradiance; }
    else if (u.term_view == 2u) { result = radiance; }
    else if (u.term_view == 3u) { result = albedo; }
    else if (u.term_view == 4u) { result = F; }
    else if (u.term_view == 5u) { result = diffuse; }
    else if (u.term_view == 6u) { result = transmitted; }
    else if (u.term_view == 7u) { result = body; }
    else if (u.term_view == 8u) { result = radiance * F * u.specular; }
    else if (u.term_view == 9u) { result = lit; }
    else { result = styled; }
  }

  surface_out.color = vec4<f32>(result, 1.0);

  // The geometric normal, not the bump-perturbed one: per-fragment bump tilt
  // only decorrelates the occlusion test.
  surface_out.position = vec4<f32>(input.view_position, viewDepth(length(input.view_position), u.camera_near, u.camera_far));
  // Solidity: light through glass arrives from the backdrop and never travelled
  // the shadow ray.
  let solidity = 1.0 - u.transmission;

  surface_out.normal = vec4<f32>(normalize(input.normal), solidity);

  surface_out.diffuse = vec4<f32>(styled - withoutDiffuse, 1.0);
  return surface_out;
}

