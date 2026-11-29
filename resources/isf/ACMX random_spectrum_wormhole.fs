/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Spectrum-driven effect: wormhole",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/random_spectrum_wormhole.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// Remix: gem_polar (log-polar warp) + gem-spiral-frac (spiral fold) + gem_rainbow_spectrum (chromatic aberration)
// Spectrum drives: wormhole pull (bass), spiral arm count (mid sweep), aberration magnitude (treble)
// Creates a wormhole that breathes and spirals with the music



const float PI = 3.14159265;

mat2 rot(float a) {
    float s = sin(a), c = cos(a);
    return mat2(c, -s, s, c);
}

vec3 palette(float t) {
    vec3 a = vec3(0.5);
    vec3 b = vec3(0.5);
    vec3 c = vec3(1.0);
    vec3 d = vec3(0.30, 0.20, 0.20);
    return a + b * cos(6.28318 * (c * t + d));
}

void main() {
    // Dense 8-band spectrum sampling
    float sub    = IMG_NORM_PIXEL(audioFFT, vec2(0.01, 0.5)).r;
    float bass   = IMG_NORM_PIXEL(audioFFT, vec2(0.04, 0.5)).r;
    float lowMid = IMG_NORM_PIXEL(audioFFT, vec2(0.10, 0.5)).r;
    float mid    = IMG_NORM_PIXEL(audioFFT, vec2(0.20, 0.5)).r;
    float hiMid  = IMG_NORM_PIXEL(audioFFT, vec2(0.32, 0.5)).r;
    float pres   = IMG_NORM_PIXEL(audioFFT, vec2(0.45, 0.5)).r;
    float treble = IMG_NORM_PIXEL(audioFFT, vec2(0.60, 0.5)).r;
    float air    = IMG_NORM_PIXEL(audioFFT, vec2(0.80, 0.5)).r;

    float aspect = RENDERSIZE.x / RENDERSIZE.y;
    vec2 uv = (isf_FragNormCoord - 0.5) * vec2(aspect, 1.0);

    float r = length(uv);
    float angle = atan(uv.y, uv.x);

    // === Wormhole pull: bass contracts the center ===
    float pull = 1.0 + bass * 2.0;
    float warpR = pow(r, 0.7 + sub * 0.3) * pull;

    // === Spiral arms from gem-spiral-frac ===
    float armCount = 3.0 + mid * 5.0;
    float spiralTwist = angle + log(warpR + 0.001) * (2.0 + lowMid * 3.0) - TIME * (0.5 + bass);
    float spiralPattern = sin(spiralTwist * armCount);
    float spiralMask = smoothstep(-0.2, 0.2, spiralPattern);

    // Spiral fold distortion on UV
    vec2 spiralUV = uv;
    spiralUV *= rot(spiralPattern * (0.1 + hiMid * 0.3));

    // === Log-polar wormhole tunnel from gem_polar ===
    float tunnelSpeed = 0.5 + bass * 1.5;
    vec2 tunnelUV;
    tunnelUV.x = angle / PI;
    tunnelUV.y = 1.0 / (warpR + 0.01) + TIME * tunnelSpeed;

    // Fold for seamless wrap
    vec2 wrapUV = abs(fract(tunnelUV * 0.5) * 2.0 - 1.0);

    // === Chromatic aberration from gem_rainbow_spectrum ===
    float abr = (0.01 + treble * 0.05) * (1.0 + pres * 0.5);
    vec2 chrDir = normalize(uv + 0.001);
    vec3 tex;
    tex.r = IMG_NORM_PIXEL(samp, wrapUV + chrDir * abr).r;
    tex.g = IMG_NORM_PIXEL(samp, wrapUV).g;
    tex.b = IMG_NORM_PIXEL(samp, wrapUV - chrDir * abr).b;

    // Also sample with spiral distortion
    vec2 spiralTexUV = fract(spiralUV * 0.3 + 0.5);
    vec4 spiralTex = IMG_NORM_PIXEL(samp, spiralTexUV);

    // === Event horizon ring ===
    float ringR = 0.15 + sub * 0.05;
    float ringGlow = exp(-pow((r - ringR) * 15.0, 2.0));
    vec3 horizonColor = palette(angle / PI + TIME * 0.5 + mid);

    // === Compose ===
    // Inside horizon: tunnel texture; outside: spiral texture
    float horizonBlend = smoothstep(ringR - 0.1, ringR + 0.1, r);
    vec3 result = mix(tex, spiralTex.rgb, horizonBlend * spiralMask);

    // Arm glow from palette
    result += spiralMask * 0.15 * palette(angle / PI + r + TIME * 0.2);

    // Event horizon ring
    result += ringGlow * horizonColor * (1.0 + bass * 1.5);

    // Center bright core
    float core = exp(-r * (6.0 - bass * 3.0));
    result += core * vec3(1.0, 0.95, 0.85) * (0.5 + sub * 0.8);

    // Air frequency adds sparkling edge
    result += air * 0.08 * vec3(0.6, 0.8, 1.0) * sin(angle * 40.0 + TIME * 10.0);

    // Vignette
    result *= smoothstep(2.0, 0.4, r);

    // Peak: brief whiteout flash
    result += amp_peak * 0.3;

    gl_FragColor = vec4(result, 1.0);
}
