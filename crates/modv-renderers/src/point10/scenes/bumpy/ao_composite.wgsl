struct CompositeUniforms {
  ao_color: vec4<f32>,
}

@group(0) @binding(0) var<uniform> composite: CompositeUniforms;
@group(0) @binding(1) var colorMap: texture_2d<f32>;
@group(0) @binding(2) var diffuseMap: texture_2d<f32>;
@group(0) @binding(3) var aoFactors: texture_2d<f32>;


// Occlusion and shadow applied at full resolution, from passes that run at
// half. What crosses the boundary is three scalars and never a shaded colour:
// an interpolated colour bleeds one surface's shading across the silhouette
// onto another.
@fragment
fn composite_main(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = frag_coord.xy / vec2<f32>(textureDimensions(colorMap));
  let at = vec2<i32>(frag_coord.xy);

  let color = textureLoad(colorMap, at, 0).rgb;
  let factors = textureLoad(aoFactors, at, 0).rgb;

  let occlusion = factors.x;
  let shadow = factors.y;
  let blocked = factors.z;

  // Union, never a product: two mixes towards the same colour multiplied
  // together reach aoColor squared, darker than any tint that was chosen.
  let lost = clamp(occlusion + shadow - occlusion * shadow, 0.0, 1.0);

  let diffuseTint = mix(vec3<f32>(1.0), composite.ao_color.xyz, lost);

  // Everything that is not diffuse loses only the directional share: a crease
  // nearby does not block a reflection, but a blocked light cannot reflect.
  let restTint = mix(vec3<f32>(1.0), composite.ao_color.xyz, blocked);

  let diffuse = textureLoad(diffuseMap, at, 0).rgb;

  return vec4<f32>((color - diffuse) * restTint + diffuse * diffuseTint, 1.0);
}
