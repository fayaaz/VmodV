/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders) — ISF port for VmodV",
  "DESCRIPTION": "Spectrum-driven ripple feedback: an FFT-modulated displacement folds a persistent buffer back into the live frame.",
  "CATEGORIES": ["Audio Visualizer", "Feedback"],
  "ISFVSN": "2",
  "INPUTS": [
    { "NAME": "inputImage", "TYPE": "image" },
    { "NAME": "audioFFT", "TYPE": "audioFFT" },
    { "NAME": "u_mouse", "TYPE": "point2D", "DEFAULT": [0.5, 0.5], "MIN": [0.0, 0.0], "MAX": [1.0, 1.0] },
    { "NAME": "amp_peak", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_low", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_mid", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_high", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "feedback", "TYPE": "float", "DEFAULT": 0.88, "MIN": 0.0, "MAX": 0.98 },
    { "NAME": "ripple_amount", "TYPE": "float", "DEFAULT": 0.035, "MIN": 0.0, "MAX": 0.12 }
  ],
  "PASSES": [
    { "TARGET": "feedbackBuffer", "PERSISTENT": true }
  ]
}*/
// Port of https://github.com/lostjared/shaders/blob/main/R/ripple-cache-loom-crown-velvet-cyclone.glsl
// Upstream is MIT, Copyright (c) 2026 Jared Bruni. The sampler2DArray history
// layers are replaced with one ISF persistent feedback buffer and a live FFT.

void main() {
    vec2 uv = isf_FragNormCoord;
    float aspect = RENDERSIZE.x / max(RENDERSIZE.y, 1.0);
    vec2 center = u_mouse;
    vec2 point = (uv - center) * vec2(aspect, 1.0);

    float bass = IMG_NORM_PIXEL(audioFFT, vec2(0.03, 0.5)).r;
    float middle = IMG_NORM_PIXEL(audioFFT, vec2(0.22, 0.5)).r;
    float treble = IMG_NORM_PIXEL(audioFFT, vec2(0.58, 0.5)).r;

    float radius = length(point) + 0.0001;
    float wave = sin(radius * (18.0 + bass * 14.0) - TIME * (4.0 + amp_mid * 2.0));
    vec2 displacement = (point / radius) * wave * ripple_amount * (1.0 + amp_low);

    vec4 live = IMG_NORM_PIXEL(inputImage, uv);
    vec4 trail = IMG_NORM_PIXEL(feedbackBuffer, uv - displacement);
    vec3 color = mix(live.rgb, trail.rgb, feedback);

    color += vec3(bass, middle, treble) * (0.04 + amp_high * 0.02);
    color *= 1.0 + amp_peak * 0.08;
    gl_FragColor = vec4(clamp(color, 0.0, 1.0), 1.0);
}
