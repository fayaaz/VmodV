// Composite the half-resolution room, the full-resolution neon sculpture and
// the transparent dust. Ports the depth-aware composition in
// `08/post-processing.js`.

@group(0) @binding(0) var room_color: texture_2d<f32>;
@group(0) @binding(1) var room_depth: texture_depth_2d;
@group(0) @binding(2) var neon_color: texture_2d<f32>;
@group(0) @binding(3) var neon_depth: texture_depth_2d;
@group(0) @binding(4) var particle_color: texture_2d<f32>;
@group(0) @binding(5) var linear_sampler: sampler;
@group(0) @binding(6) var<uniform> post: PostUniforms;

struct PostUniforms {
  resolution: vec4<f32>, // width, height, 1/width, 1/height
  camera: vec4<f32>,     // near, far, exposure, aspect
  grade: vec4<f32>,      // contrast, saturation, vignette, bloom
  params: vec4<f32>,     // time, reserved
};

fn perspective_depth_to_view_z(depth: f32, near: f32, far: f32) -> f32 {
  return -near * far / (far - depth * (far - near));
}

@fragment
fn fs_composite(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = position.xy * post.resolution.zw;
  let room = textureSample(room_color, linear_sampler, uv);
  let neon = textureSample(neon_color, linear_sampler, uv);
  let particles = textureSample(particle_color, linear_sampler, uv);
  if (post.params.y > 0.5) {
    return vec4<f32>(neon.rgb, 1.0);
  }

  let room_size = vec2<f32>(textureDimensions(room_depth));
  let neon_size = vec2<f32>(textureDimensions(neon_depth));
  let room_pixel = vec2<i32>(clamp(uv * room_size, vec2<f32>(0.0), room_size - vec2<f32>(1.0)));
  let neon_pixel = vec2<i32>(clamp(uv * neon_size, vec2<f32>(0.0), neon_size - vec2<f32>(1.0)));
  let room_z = perspective_depth_to_view_z(
    textureLoad(room_depth, room_pixel, 0),
    post.camera.x,
    post.camera.y,
  );
  let neon_z = perspective_depth_to_view_z(
    textureLoad(neon_depth, neon_pixel, 0),
    post.camera.x,
    post.camera.y,
  );

  // Room columns can cross the sculpture in an orbit view: compare depths so
  // the full-resolution neon does not draw over architecture in front of it.
  let visible = neon_z >= room_z - 0.015;
  var color = room.rgb;
  if (visible) {
    color = neon.rgb + room.rgb * (1.0 - neon.a);
  }
  color += particles.rgb;
  return vec4<f32>(color, 1.0);
}
