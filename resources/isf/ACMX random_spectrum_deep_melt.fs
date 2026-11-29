/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Spectrum-driven effect: deep melt",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/random_spectrum_deep_melt.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// Remix: gem-deep (escape-time fractal) + gem_spectrum_extreme (spiral melt)
// Spectrum drives: fractal constant (bass), zoom rate (mid), color inversion threshold (treble)



void main() {
    float bass   = IMG_NORM_PIXEL(audioFFT, vec2(0.03, 0.5)).r;
    float lowMid = IMG_NORM_PIXEL(audioFFT, vec2(0.10, 0.5)).r;
    float mid    = IMG_NORM_PIXEL(audioFFT, vec2(0.25, 0.5)).r;
    float treble = IMG_NORM_PIXEL(audioFFT, vec2(0.55, 0.5)).r;
    float air    = IMG_NORM_PIXEL(audioFFT, vec2(0.75, 0.5)).r;

    vec2 uv = (isf_FragNormCoord - 0.5) * 2.0;
    uv.x *= RENDERSIZE.x / RENDERSIZE.y;

    // Zoom rate modulated by mid frequencies
    float zoomSpeed = 0.3 + mid * 0.6;
    float zoom = pow(0.5, mod(TIME * zoomSpeed, 10.0));
    vec2 p = uv * zoom;

    // Escape-time fractal with bass-driven constant
    float iters = 0.0;
    const float maxIters = 48.0;
    vec2 c = vec2(0.8 + bass * 0.3, 0.5 + lowMid * 0.2 + 0.1 * sin(TIME * 0.3));

    for (float i = 0.0; i < maxIters; i++) {
        p = abs(p) / dot(p, p) - c;
        if (length(p) > 20.0) break;
        iters++;
    }

    float normIters = iters / maxIters;

    // Ghost-sample the texture through the fractal coordinates
    vec2 ghostUV = isf_FragNormCoord + p * 0.015;
    // Spiral twist from extreme shader — bass drives the twist strength
    vec2 ghostCentered = ghostUV - 0.5;
    float gDist = length(ghostCentered);
    float gAngle = atan(ghostCentered.y, ghostCentered.x);
    gAngle += bass * 3.0 * exp(-gDist);
    ghostUV = vec2(cos(gAngle), sin(gAngle)) * gDist + 0.5;

    vec4 tex = IMG_NORM_PIXEL(samp, ghostUV);

    // Multiple ghost offsets from spectrum (frequency smear from extreme shader)
    vec3 smeared = tex.rgb;
    for (float j = 1.0; j < 4.0; j++) {
        float freqSamp = IMG_NORM_PIXEL(audioFFT, vec2(j * 0.08, 0.5)).r;
        vec2 offset = vec2(freqSamp * 0.03 * j, 0.0);
        smeared = mix(smeared, IMG_NORM_PIXEL(samp, ghostUV + offset).rgb, 0.4);
    }

    // Fractal coloring
    vec3 fracColor;
    fracColor.r = normIters * 2.0;
    fracColor.g = sin(iters * 0.5 + TIME) * 0.5 + 0.5;
    fracColor.b = length(p) * 0.08;

    // Swap channels based on treble
    fracColor = mix(fracColor, fracColor.brg, smoothstep(0.3, 0.7, treble));

    // Fluid inversion driven by treble + amp_smooth
    float invTrigger = smoothstep(0.3, 0.8, amp_smooth + mid);
    vec3 negative = vec3(1.0) - fracColor;
    fracColor = mix(fracColor, negative, invTrigger);

    // Composite: texture + fractal
    vec3 result = mix(smeared, fracColor, 0.6 + air * 0.15);

    // Harmonic glow from spectrum bands
    result += vec3(bass, mid, treble) * 0.2;

    // Peak blackout fade (from extreme shader)
    result *= 1.0 - smoothstep(0.92, 1.0, amp_peak);

    gl_FragColor = vec4(result, 1.0);
}
