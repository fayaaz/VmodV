/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Spectrum-driven effect: glass vortex",
  "CATEGORIES": [
    "Audio Visualizer",
    "Spectrum"
  ],
  "ISFVSN": "2",
  "INPUTS": [
    {
      "NAME": "samp",
      "TYPE": "image"
    },
    {
      "NAME": "amp_peak",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "amp_smooth",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "audioFFT",
      "TYPE": "audioFFT"
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/R/random_spectrum_glass_vortex.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// Remix: gem_glass (crystalline refraction) + gem-ripple (vortex swirl)
// Spectrum drives: refraction strength (bass), swirl intensity (mid), chromatic split (treble)



vec2 mirror(vec2 uv) {
    vec2 m = mod(uv, 2.0);
    return mix(m, 2.0 - m, step(1.0, m));
}

void main() {
    vec2 uv = isf_FragNormCoord;

    float bass   = IMG_NORM_PIXEL(audioFFT, vec2(0.03, 0.5)).r;
    float mid    = IMG_NORM_PIXEL(audioFFT, vec2(0.18, 0.5)).r;
    float treble = IMG_NORM_PIXEL(audioFFT, vec2(0.55, 0.5)).r;

    // Glass normal from texture gradient
    float delta = 0.008;
    float h  = dot(IMG_NORM_PIXEL(samp, uv).rgb, vec3(0.33));
    float h1 = dot(IMG_NORM_PIXEL(samp, uv + vec2(delta, 0.0)).rgb, vec3(0.33));
    float h2 = dot(IMG_NORM_PIXEL(samp, uv + vec2(0.0, delta)).rgb, vec3(0.33));
    vec2 normal = vec2(h1 - h, h2 - h);

    // Vortex swirl centered on screen, intensity driven by mid frequencies
    vec2 centered = uv - 0.5;
    float r = length(centered);
    float angle = atan(centered.y, centered.x);
    float swirl = (2.0 + mid * 6.0) * exp(-r * 2.5);
    angle += swirl;

    // Reconstruct UV with glass normal displacement scaled by bass
    float glassStrength = 0.03 + bass * 0.08;
    vec2 warpedUV = vec2(cos(angle), sin(angle)) * r + 0.5;
    warpedUV += normal * glassStrength;

    // Chromatic aberration driven by treble
    float shift = (0.005 + treble * 0.04) * (1.0 + r);
    vec3 result;
    result.r = IMG_NORM_PIXEL(samp, mirror(warpedUV + normal * shift)).r;
    result.g = IMG_NORM_PIXEL(samp, mirror(warpedUV)).g;
    result.b = IMG_NORM_PIXEL(samp, mirror(warpedUV - normal * shift)).b;

    // Specular highlight on steep glass slopes
    float specular = pow(max(0.0, 1.0 - length(normal * 20.0)), 10.0);
    result += vec3(1.0, 0.95, 0.9) * specular * (0.3 + bass * 0.4);

    // Bass-driven brightness bloom
    result *= 1.0 + bass * 0.8;

    // Vignette
    result *= smoothstep(1.3, 0.3, r);

    gl_FragColor = vec4(result, 1.0);
}
