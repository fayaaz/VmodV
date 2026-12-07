struct ResolveUniforms {
  strength: f32,
  depth_sharpness: f32,
  directionality: f32,
  pad: f32,
  light_dir: vec4<f32>,
}

@group(0) @binding(0) var<uniform> resolve: ResolveUniforms;
@group(0) @binding(1) var resolveNormalMap: texture_2d<f32>;
@group(0) @binding(2) var aoMap: texture_2d<f32>;
@group(0) @binding(3) var aoSampler: sampler;


// 25 taps, not 49: the noise removed falls off as the square root of the
// count, so this keeps ~70% of the cut for half the cost.
const RESOLVE_RADIUS = 2;

// strength is an exponent, not a multiplier. clamp(v * strength) plateaus at
// 1 / strength, so at the 7.5 to 9.9 the presets use everything past a tenth of
// occlusion is equally black and the shading reads as an edge, not a gradient.
fn amplify(v: f32, s: f32) -> f32 {
  return 1.0 - pow(max(1.0 - v, 0.0), max(s, 1e-3));
}

// Averaging the neighbourhood is what makes the occlusion pass's 16 taps
// usable, and is the whole reason its kernel is rotated per pixel rather than
// per screen. Weighted by depth so it stops at a silhouette instead of dragging
// a background zero into the surface in front of it.
@fragment
fn resolve_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = frag_coord.xy / vec2<f32>(textureDimensions(aoMap));
  let centre = textureLoad(aoMap, vec2<i32>(frag_coord.xy), 0).rgb;

  // Background carries zero depth; zero factors leave the composite's mix on
  // the unshaded end.
  if (centre.y <= 0.0) {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
  }

  let texel = 1.0 / vec2<f32>(textureDimensions(aoMap));

  var sum = 0.0;
  var weight = 0.0;
  var shadowSum = 0.0;

  for (var y = -RESOLVE_RADIUS; y <= RESOLVE_RADIUS; y++) {
    for (var x = -RESOLVE_RADIUS; x <= RESOLVE_RADIUS; x++) {
      let probe = textureSampleLevel(
        aoMap,
        aoSampler,
        uv + vec2<f32>(f32(x), f32(y)) * texel,
        0.0
      ).rgb;

      var w = exp(-abs(probe.y - centre.y) * resolve.depth_sharpness);
      w *= step(1e-6, probe.y);

      sum += probe.x * w;
      shadowSum += probe.z * w;
      weight += w;
    }
  }

  let occlusion = select(centre.x, sum / weight, weight > 0.0);
  let shadow = select(centre.z, shadowSum / weight, weight > 0.0);

  let normalSample = textureLoad(resolveNormalMap, vec2<i32>(frag_coord.xy), 0);
  let N = normalize(normalSample.xyz);

  // Shadow is caught in proportion to solidity: light through glass came from
  // the backdrop and never travelled the shadow ray.
  let solidity = normalSample.w;

  let ndl = max(dot(N, resolve.light_dir.xyz), 0.0);

  let diffuseShadow = amplify(shadow * ndl * resolve.directionality, resolve.strength);

  // No N dot L: a reflection does not follow the normal. Do not trace this
  // along the reflection direction either -- it answers a better question but
  // turns with the camera, and a shadow that moves with the viewer stops
  // reading as a shadow.
  let specularShadow = amplify(shadow * resolve.directionality * solidity, resolve.strength);

  return vec4<f32>(amplify(occlusion, resolve.strength), diffuseShadow, specularShadow, 1.0);
}

