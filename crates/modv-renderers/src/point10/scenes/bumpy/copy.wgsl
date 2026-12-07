// The backdrop copy and its mip chain, a port of shaders/copy.js (MIT, Jaume
// Sanchez / thespite).
//
// The reference samples with the ortho quad's uv, which spans the *target*
// (0..1) whatever the source size. `frag_coord / textureDimensions(input)`
// would only span the top-left corner when downsampling, so the uv comes from
// the fullscreen triangle instead. wgpu's framebuffer row 0 is the top row and
// a texture's v = 0 is also its first row, so the clip-space y is flipped to
// keep the copy upright.

struct CopyOut {
  @builtin(position) position: vec4<f32>,
  @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> CopyOut {
  var positions = array<vec2<f32>, 3>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)
  );
  let p = positions[vertex_index];
  return CopyOut(vec4<f32>(p, 0.0, 1.0), vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5));
}

@group(0) @binding(0) var copyInput: texture_2d<f32>;
@group(0) @binding(1) var copySampler: sampler;

@fragment
fn copy_main(in: CopyOut) -> @location(0) vec4<f32> {
  return textureSampleLevel(copyInput, copySampler, in.uv, 0.0);
}
