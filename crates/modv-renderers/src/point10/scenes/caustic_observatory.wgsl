// Caustic Observatory 3D entry point. The scene body is shared with the
// portable `Caustic Observatory` shader (caustic_common.wgsl, concatenated in
// front of this file); this file only declares the scene's own uniform block
// and hands linear HDR to the Composer (UnrealBloom + ACES + sRGB).

struct Point10CausticUniforms {
  resolution: vec2<f32>,
  time: f32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
  speed: f32,
  orbit_speed: f32,
  view: f32,
  waves: f32,
  caustics: f32,
  glow: f32,
  dispersion: f32,
  glass_thickness: f32,
  reflections: f32,
  shafts: f32,
  algae: f32,
  particles: f32,
  exposure: f32,
  temperature: f32,
  tint: f32,
  saturation: f32,
  contrast: f32,
  vignette: f32,
  quality: f32,
  sync_bpm: f32,
  beat_phase: f32,
  lens: f32,
  sample: vec4<f32>,
}

@group(0) @binding(0) var<uniform> pc: Point10CausticUniforms;
@group(0) @binding(1) var sample_texture: texture_2d<f32>;
@group(0) @binding(2) var sample_sampler: sampler;

fn causticSampleEnabled() -> bool {
  return pc.sample.x > 0.5;
}

fn causticSampleSize() -> vec2<f32> {
  return vec2<f32>(textureDimensions(sample_texture));
}

fn causticSampleImage(uv: vec2<f32>) -> vec4<f32> {
  return textureSampleLevel(
    sample_texture,
    sample_sampler,
    clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
    0.0,
  );
}

@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let res = pc.resolution;
  let pix = vec2<f32>(position.x, res.y - position.y);

  let bassR = clamp(pc.bass, 0.0, 2.0);
  let midR = clamp(pc.mid, 0.0, 2.0);
  let trebleR = clamp(pc.treble, 0.0, 2.0);
  let kickF = clamp(pc.kick, 0.0, 1.5);

  var sp: SceneParams;
  sp.clock = pc.time;
  let speed = clamp(pc.speed, 0.0, 3.0);
  sp.time = pc.time * (0.55 * speed + 0.20 * speed * midR);
  sp.bass = bassR;
  sp.mid = midR;
  sp.treble = trebleR;
  sp.kick = kickF;
  sp.waves = pc.waves;
  sp.caustics = pc.caustics;
  sp.glow = pc.glow;
  sp.dispersion = pc.dispersion;
  sp.thickness = pc.glass_thickness;
  sp.reflections = pc.reflections;
  sp.shafts = pc.shafts;
  sp.quality = clamp(pc.quality, 0.4, 2.0);
  sp.view = i32(round(clamp(pc.view, 0.0, 7.0)));
  sp.lens = clamp(pc.lens, 0.25, 4.0);
  sp.orbitSpeed = pc.orbit_speed;
  sp.syncBpm = pc.sync_bpm;
  sp.beatPhase = pc.beat_phase;
  sp.algae = clamp(pc.algae, 0.0, 1.0);
  sp.particles = clamp(pc.particles, 0.0, 1.0);
  sp.exposure = clamp(pc.exposure, 0.05, 4.0);
  sp.temperature = pc.temperature;
  sp.tint = pc.tint;
  sp.saturation = pc.saturation;
  sp.contrast = pc.contrast;
  sp.vignette = pc.vignette;
  sp.orbY = orbHeight(sp.clock);

  var col = causticRender(pix, res, sp);
  col = col * whiteBalance(sp);
  // Use the same tone curve as the portable module, then let the Composer add
  // bloom and the display grade. Handing raw HDR to ACES blew the canopy out
  // while the ambient water stayed near black.
  col = tonemap(col, sp);
  // Bloom is NaN/Inf sensitive: one bad pixel would poison every mip. NaN
  // fails the self-comparison and Inf fails the bound, so both are caught
  // without relying on optional numeric built-ins.
  let finite = (col.x == col.x) && (col.y == col.y) && (col.z == col.z);
  let bounded = max(abs(col.x), max(abs(col.y), abs(col.z))) < 64.0;
  if (!finite || !bounded) {
    col = vec3<f32>(0.0);
  }
  col = clamp(col, vec3<f32>(0.0), vec3<f32>(64.0));
  return vec4<f32>(col, 1.0);
}
