// HDR environment prefiltering: the reference gets this from three's
// PMREMGenerator (a GGX importance-sampled cube map packed into a cubeUV
// atlas). This port renders the same GGX convolution into a real cube map with
// a full mip chain, one mip per roughness step, so the surface shader can keep
// the same roughness-driven lookup.
//
// The source is the decoded equirectangular Radiance image, uploaded with its
// rows flipped (v = 0 is the bottom row) so the usual direction mapping matches
// three's flipped texture uploads.

struct EnvUniforms {
  face: u32,
  roughness: f32,
  size: f32,
  samples: u32,
}

@group(0) @binding(0) var<uniform> env: EnvUniforms;
@group(0) @binding(1) var equirect: texture_2d<f32>;
@group(0) @binding(2) var equirectSampler: sampler;

const PI = 3.141592653589793;

// The same mapping three uses for equirectangular textures.
fn equirectUv(direction: vec3<f32>) -> vec2<f32> {
  let d = normalize(direction);
  return vec2<f32>(
    atan2(d.z, d.x) / (2.0 * PI) + 0.5,
    asin(clamp(d.y, -1.0, 1.0)) / PI + 0.5
  );
}

// Direction of a cube face texel. `uv` is 0..1 with v down the face image,
// which is the WebGPU cube convention: +Y is the top of the +X face.
fn faceDirection(face: u32, uv: vec2<f32>) -> vec3<f32> {
  let u = uv.x * 2.0 - 1.0;
  // WebGPU's cube lookup puts v = 0 at the top row of a face, and its face
  // coordinates are (from the +X face) tc = -y, so v runs downwards.
  let v = uv.y * 2.0 - 1.0;
  var dir: vec3<f32>;
  switch face {
    case 0u: { dir = vec3<f32>(1.0, -v, -u); }
    case 1u: { dir = vec3<f32>(-1.0, -v, u); }
    case 2u: { dir = vec3<f32>(u, 1.0, v); }
    case 3u: { dir = vec3<f32>(u, -1.0, -v); }
    case 4u: { dir = vec3<f32>(u, -v, 1.0); }
    default: { dir = vec3<f32>(-u, -v, -1.0); }
  }
  return normalize(dir);
}

fn radicalInverse(bitsIn: u32) -> f32 {
  var bits = bitsIn;
  bits = (bits << 16u) | (bits >> 16u);
  bits = ((bits & 0x55555555u) << 1u) | ((bits & 0xAAAAAAAAu) >> 1u);
  bits = ((bits & 0x33333333u) << 2u) | ((bits & 0xCCCCCCCCu) >> 2u);
  bits = ((bits & 0x0F0F0F0Fu) << 4u) | ((bits & 0xF0F0F0F0u) >> 4u);
  bits = ((bits & 0x00FF00FFu) << 8u) | ((bits & 0xFF00FF00u) >> 8u);
  return f32(bits) * 2.3283064365386963e-10;
}

fn hammersley(i: u32, n: u32) -> vec2<f32> {
  return vec2<f32>(f32(i) / f32(n), radicalInverse(i));
}

fn importanceSampleGgx(xi: vec2<f32>, n: vec3<f32>, roughness: f32) -> vec3<f32> {
  let a = roughness * roughness;
  let phi = 2.0 * PI * xi.x;
  let cosTheta = sqrt((1.0 - xi.y) / (1.0 + (a * a - 1.0) * xi.y));
  let sinTheta = sqrt(max(1.0 - cosTheta * cosTheta, 0.0));
  let h = vec3<f32>(sinTheta * cos(phi), sinTheta * sin(phi), cosTheta);

  var up = vec3<f32>(0.0, 0.0, 1.0);
  if (abs(n.z) > 0.999) {
    up = vec3<f32>(1.0, 0.0, 0.0);
  }
  let tangent = normalize(cross(up, n));
  let bitangent = cross(n, tangent);

  return normalize(tangent * h.x + bitangent * h.y + n * h.z);
}

@fragment
fn prefilter_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = frag_coord.xy / env.size;
  let n = faceDirection(env.face, uv);

  if (env.roughness <= 0.0 || env.samples <= 1u) {
    return vec4<f32>(textureSampleLevel(equirect, equirectSampler, equirectUv(n), 0.0).rgb, 1.0);
  }

  let v = n; // the reflection direction equals the normal for the prefilter
  var prefiltered = vec3<f32>(0.0);
  var totalWeight = 0.0;

  for (var i = 0u; i < env.samples; i++) {
    let h = importanceSampleGgx(hammersley(i, env.samples), n, env.roughness);
    let l = normalize(2.0 * dot(v, h) * h - v);
    let ndotl = max(dot(n, l), 0.0);
    if (ndotl > 0.0) {
      prefiltered += textureSampleLevel(equirect, equirectSampler, equirectUv(l), 0.0).rgb * ndotl;
      totalWeight += ndotl;
    }
  }

  if (totalWeight <= 0.0) {
    return vec4<f32>(textureSampleLevel(equirect, equirectSampler, equirectUv(n), 0.0).rgb, 1.0);
  }
  return vec4<f32>(prefiltered / totalWeight, 1.0);
}
