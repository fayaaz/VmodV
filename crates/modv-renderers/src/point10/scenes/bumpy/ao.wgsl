// Ambient occlusion, its resolve and the composite: a direct port of the
// reference's shaders/ao.js, shaders/aoResolve.js and shaders/aoComposite.js
// (MIT, Jaume Sanchez / thespite).
//
// The field texture is r32float, which WebGPU does not filter, so the
// reference's hardware bilinear taps are reproduced by hand with the identical
// trilinear weights.

struct AoUniforms {
  attenuation: vec2<f32>,
  bias: f32,
  radius: f32,
  resolution: vec2<f32>,
  isolation: f32,
  field_texel: f32,
  light_dir: vec4<f32>,
  shadow_distance: f32,
  shadow_bias: f32,
  shadow_softness: f32,
  field_scale: f32,
  view_to_world: mat4x4<f32>,
  blue_noise_size: f32,
  pad0: f32,
  pad1: f32,
  pad2: f32,
}

@group(0) @binding(0) var<uniform> u: AoUniforms;
@group(0) @binding(1) var positionMap: texture_2d<f32>;
@group(0) @binding(2) var normalMap: texture_2d<f32>;
@group(0) @binding(3) var blueNoise: texture_2d<f32>;
@group(0) @binding(4) var fieldTexture: texture_3d<f32>;
@group(0) @binding(5) var positionSampler: sampler;

// --- shaders/ao.js ---------------------------------------------------------

// The mesh's scale, so a ray in world space still lands in the field. The
// field value for voxel v was written at v / size, but a 3D texture holds it
// at the texel centre, (v + 0.5) / size.
fn fieldValue(p: vec3<f32>) -> f32 {
  let dims = vec3<i32>(textureDimensions(fieldTexture));
  let texel = clamp((p + 0.5 * u.field_texel) * vec3<f32>(dims) - 0.5, vec3<f32>(0.0), vec3<f32>(dims - 1));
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

// The kernel rotation's noise is not meant to be looked at: aoResolve
// averages it away. Applied straight to the image it is visible stipple.
fn sampleBuffer(position: vec3<f32>, normal: vec3<f32>, uv: vec2<f32>) -> f32 {
  let probe = textureSampleLevel(positionMap, positionSampler, uv, 0.0);
  if (probe.w <= 0.0) { return 0.0; }

  let dir = probe.xyz - position;
  let dist = length(dir);

  // A tap can land on the fragment's own texel, making dir zero and normalize
  // 0/0. A driver that lets the NaN through feeds it to the blur chain, where
  // it spreads a little further at every mip level.
  if (dist < 1e-6) { return 0.0; }

  let intensity = max(dot(dir / dist, normal) - u.bias, 0.0);
  let factor = 1.0 / (u.attenuation.x + u.attenuation.y * dist);

  return intensity * factor;
}

// Traced through the field, not the position buffer: a buffer march only
// finds occluders that are themselves on screen, which on separated convex
// blobs found one on 0.00% of the surface under a side light.
const SHADOW_STEPS = 24;

fn traceRay(worldPos: vec3<f32>, worldNormal: vec3<f32>, direction: vec3<f32>) -> f32 {
  // A ramp, not a step, or the terminator draws a hard line across every blob.
  // Both exits below carry it: the solid hit is the path most shadowed pixels
  // take, so scaling only the falloff does nothing.
  let facing = smoothstep(0.0, 0.7, dot(worldNormal, direction));
  if (facing <= 0.0) { return 0.0; }

  let stepLength = u.shadow_distance / f32(SHADOW_STEPS);

  var p = (worldPos + worldNormal * u.shadow_bias) / u.field_scale * 0.5 + 0.5 + 0.5 * u.field_texel;
  let step = direction * stepLength * 0.5 / u.field_scale;

  // Closest approach over distance travelled, from one fixed ray. A sampled
  // cone was tried instead and left blotches, and crawled whenever its jitter
  // was keyed to anything that moves.
  var visibility = 1.0;
  var travelled = u.shadow_bias;

  for (var i = 0; i < SHADOW_STEPS; i++) {
    p += step;
    travelled += stepLength;

    // Outside the cube the field is undefined, and the clamped edge texel would
    // smear the boundary along the rest of the ray.
    if (any(p < vec3<f32>(0.0)) || any(p > vec3<f32>(1.0))) { break; }

    let f = fieldValue(p);

    if (f > u.isolation) { return facing; }

    // The field is a sum of falloffs, not a distance. (isolation - f) alone sits
    // near 1 across the whole cube and plunges at the blobs, so it has no dynamic
    // range; dividing by the gradient makes it a Newton step towards the
    // isosurface, which is a length. Empty space falls out for free.
    if (f > u.isolation * 0.05) {
      let d = vec2<f32>(u.field_texel, 0.0);
      let gradient = vec3<f32>(
        fieldValue(p + d.xyy) - fieldValue(p - d.xyy),
        fieldValue(p + d.yxy) - fieldValue(p - d.yxy),
        fieldValue(p + d.yyx) - fieldValue(p - d.yyx)
      ) / (2.0 * u.field_texel);

      // Field space is the unit cube, the world is that cube at -1..1.
      let distance = 2.0 * u.field_scale * (u.isolation - f) / max(length(gradient), 1e-4);

      visibility = min(visibility, u.shadow_softness * distance / travelled);
    }
  }

  return facing * (1.0 - clamp(visibility, 0.0, 1.0));
}

fn blueNoiseAt(p: vec2<f32>) -> f32 {
  // mod rather than %: the offset can push p negative, and % keeps the sign of
  // the dividend, which would index outside the texture and read back zero
  let wrapped = p - u.blue_noise_size * floor(p / u.blue_noise_size);
  return textureLoad(blueNoise, vec2<u32>(wrapped), 0).r;
}

@fragment
fn ao_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = frag_coord.xy / u.resolution;
  let posDepth = textureLoad(positionMap, vec2<i32>(frag_coord.xy), 0);

  // The zero depth going out here tells the resolve not to average across the
  // silhouette.
  if (posDepth.w <= 0.0) {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
  }

  let inc = 1.0 / vec2<f32>(textureDimensions(positionMap));
  let position = posDepth.xyz;
  let normal = normalize(textureLoad(normalMap, vec2<i32>(frag_coord.xy), 0).xyz);

  let aoAngle = blueNoiseAt(frag_coord.xy + vec2<f32>(23.0, 29.0)) * 6.2831853;
  let randVec = vec2<f32>(cos(aoAngle), sin(aoAngle));

  let kRadius = u.radius * (1.0 - abs(posDepth.w));

  var k: array<vec2<f32>, 4>;
  k[0] = vec2<f32>(0.0, 1.0);
  k[1] = vec2<f32>(1.0, 0.0);
  k[2] = vec2<f32>(0.0, -1.0);
  k[3] = vec2<f32>(-1.0, 0.0);

  let v = 3.1415926535897932384626433832795 / 4.0;
  var occlusion = 0.0;

  for (var i = 0; i < 4; i++) {
    var k1 = reflect(k[i], randVec);
    var k2 = vec2<f32>(k1.x * v - k1.y * v, k1.x * v + k1.y * v);
    k1 *= inc;
    k2 *= inc;

    occlusion += sampleBuffer(position, normal, uv + k1 * kRadius);
    occlusion += sampleBuffer(position, normal, uv + k2 * kRadius * 0.75);
    occlusion += sampleBuffer(position, normal, uv + k1 * kRadius * 0.5);
    occlusion += sampleBuffer(position, normal, uv + k2 * kRadius * 0.25);
  }

  occlusion = clamp(occlusion / 16.0, 0.0, 1.0);

  // No dither on the shadow ray: the falloff is already a gradient from one
  // fixed ray, so an offset only adds something that resamples when the camera
  // moves.
  let worldPos = (u.view_to_world * vec4<f32>(position, 1.0)).xyz;
  // WGSL cannot cast a mat4x4 down to mat3x3: take the rotation columns.
  let rotation = mat3x3<f32>(u.view_to_world[0].xyz, u.view_to_world[1].xyz, u.view_to_world[2].xyz);
  let worldNormal = normalize(rotation * normal);

  let shadow = traceRay(worldPos, worldNormal, u.light_dir.xyz);

  return vec4<f32>(occlusion, posDepth.w, shadow, 1.0);
}

