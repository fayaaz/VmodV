// --- shaders/backgroundVs.js + backgroundFs.js -----------------------------

struct BackgroundUniforms {
  sky: vec4<f32>,
  ground: vec4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  tan_half: f32,
  aspect: f32,
  width: f32,
  height: f32,
}

// The background sphere's replacement: one fullscreen triangle whose ray
// matches the reference's inside-out sphere, writing the same four G-buffer
// targets.

struct SurfaceOut {
  @location(0) color: vec4<f32>,
  @location(1) position: vec4<f32>,
  @location(2) normal: vec4<f32>,
  @location(3) diffuse: vec4<f32>,
}

fn sRGBToLinear(rgb: vec3<f32>) -> vec3<f32> {
  let value = max(rgb, vec3<f32>(0.0));
  return mix(
    pow((value + 0.055) / 1.055, vec3<f32>(2.4)),
    value / 12.92,
    vec3<f32>(value <= vec3<f32>(0.04045))
  );
}

@group(0) @binding(0) var<uniform> bg: BackgroundUniforms;

@vertex
fn background_vs(@builtin(vertex_index) vertex_index: u32) -> @builtin(position) vec4<f32> {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)
  );
  return vec4<f32>(positions[vertex_index], 1.0, 1.0);
}

@fragment
fn background_fs(@builtin(position) frag_coord: vec4<f32>) -> SurfaceOut {
  var surface_out: SurfaceOut;

  // The same ray the reference gets from its inside-out sphere: direction from
  // the camera through the fragment.
  let uv = frag_coord.xy / vec2<f32>(bg.width, bg.height);
  // frag_coord.y is top-down in wgpu; clip space has y up.
  let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
  let dir = normalize(
    bg.forward.xyz
      + bg.right.xyz * ndc.x * bg.aspect * bg.tan_half
      + bg.up.xyz * ndc.y * bg.tan_half
  );
  let base = mix(bg.ground.xyz, bg.sky.xyz, dir.y * 0.5 + 0.5);

  surface_out.color = vec4<f32>(sRGBToLinear(base), 1.0);
  // w = 0 marks these fragments as background, so the AO pass leaves them alone
  surface_out.position = vec4<f32>(0.0);
  surface_out.normal = vec4<f32>(0.0);
  // No diffuse light of its own to occlude. Left unwritten the attachment keeps
  // whatever was last in it, and the resolve would subtract that from the sky.
  surface_out.diffuse = vec4<f32>(0.0);
  return surface_out;
}
