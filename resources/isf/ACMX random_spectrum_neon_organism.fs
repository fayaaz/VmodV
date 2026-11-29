/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Spectrum-driven effect: neon organism",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/random_spectrum_neon_organism.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// Remix: gem-hue-frac (neon rings, hue shift) + gem-deep (fractal feedback) + gem_spectrum_test (FFT bar)
// Spectrum drives: hue rotation speed (bass), fractal depth (mid), FFT overlay opacity (treble)
// Creates a pulsing organism of neon fractal rings with embedded spectrum analyzer



vec3 hsv2rgb(vec3 c) {
    vec3 p = abs(fract(c.xxx + vec3(0.0, 2.0/3.0, 1.0/3.0)) * 6.0 - 3.0);
    return c.z * mix(vec3(1.0), clamp(p - 1.0, 0.0, 1.0), c.y);
}

vec3 palette(float t) {
    vec3 a = vec3(0.5);
    vec3 b = vec3(0.5);
    vec3 c = vec3(1.0);
    vec3 d = vec3(0.0, 0.1, 0.2);
    return a + b * cos(6.28318 * (c * t + d));
}

mat2 rot(float a) {
    float s = sin(a), c = cos(a);
    return mat2(c, -s, s, c);
}

void main() {
    float bass   = IMG_NORM_PIXEL(audioFFT, vec2(0.03, 0.5)).r;
    float lowMid = IMG_NORM_PIXEL(audioFFT, vec2(0.12, 0.5)).r;
    float mid    = IMG_NORM_PIXEL(audioFFT, vec2(0.25, 0.5)).r;
    float hiMid  = IMG_NORM_PIXEL(audioFFT, vec2(0.40, 0.5)).r;
    float treble = IMG_NORM_PIXEL(audioFFT, vec2(0.60, 0.5)).r;

    float aspect = RENDERSIZE.x / RENDERSIZE.y;
    vec2 uv = (isf_FragNormCoord - 0.5) * vec2(aspect, 1.0);
    vec2 uv0 = uv;

    // === Neon ring fractal from gem-hue-frac ===
    vec3 neonAccum = vec3(0.0);
    float hueShift = TIME * (0.2 + bass * 1.5);

    for (float i = 0.0; i < 6.0; i++) {
        float foldScale = 1.4 + mid * 0.3;
        uv = fract(uv * foldScale) - 0.5;
        uv *= rot(TIME * 0.1 + i * 0.4);

        float d = length(uv) * exp(-length(uv0));

        // Ring frequency varies per layer
        float ringFreq = 6.0 + lowMid * 8.0 + i * 2.0;
        d = sin(d * ringFreq + TIME) / 8.0;
        d = abs(d);
        d = pow(0.01 / d, 1.1);

        // HSV color with bass-driven hue rotation
        float hue = fract(hueShift + length(uv0) * 0.5 + i * 0.16);
        vec3 col = hsv2rgb(vec3(hue, 0.9, 1.0));
        neonAccum += col * d;
    }

    // === Fractal feedback sample from gem-deep ===
    vec2 fUV = uv0;
    vec2 c = vec2(0.7 + bass * 0.2, 0.3 + mid * 0.3);
    float iters = 0.0;
    for (float j = 0.0; j < 24.0; j++) {
        fUV = abs(fUV) / dot(fUV, fUV) - c;
        if (length(fUV) > 10.0) break;
        iters++;
    }
    float fractalMask = iters / 24.0;

    // Texture through fractal distortion
    vec2 distort = fUV * 0.01;
    vec4 tex = IMG_NORM_PIXEL(samp, isf_FragNormCoord + distort);

    // === FFT bar overlay from gem_spectrum_test ===
    vec3 fftOverlay = vec3(0.0);
    if (isf_FragNormCoord.y < 0.08) {
        float idx = isf_FragNormCoord.x;
        float specVal = IMG_NORM_PIXEL(audioFFT, vec2(idx, 0.5)).r;
        float barH = specVal * 0.08;
        if (isf_FragNormCoord.y < barH) {
            vec3 barColor = palette(idx + TIME * 0.3);
            fftOverlay = barColor * (0.5 + treble * 0.5);
        }
    }

    // === Compose ===
    vec3 result = mix(tex.rgb, neonAccum * fractalMask, 0.5 + hiMid * 0.2);

    // Blend FFT overlay (treble controls opacity)
    float fftOpacity = 0.4 + treble * 0.6;
    result = mix(result, fftOverlay, step(0.001, length(fftOverlay)) * fftOpacity);

    // Breathing brightness from amp_smooth
    result *= 0.8 + amp_smooth * 0.4;

    // Peak inversion pulse
    float inv = smoothstep(0.88, 1.0, amp_peak);
    result = mix(result, vec3(1.0) - result, inv);

    gl_FragColor = vec4(result, 1.0);
}
