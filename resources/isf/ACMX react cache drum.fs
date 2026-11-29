/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders) — ISF port for VmodV",
  "DESCRIPTION": "Drum-driven feedback tunnel: a persistent buffer is zoomed on kicks and trails are stretched by the pointer.",
  "CATEGORIES": ["Audio Visualizer", "Feedback"],
  "ISFVSN": "2",
  "INPUTS": [
    { "NAME": "inputImage", "TYPE": "image" },
    { "NAME": "u_mouse", "TYPE": "point2D", "DEFAULT": [0.5, 0.5], "MIN": [0.0, 0.0], "MAX": [1.0, 1.0] },
    { "NAME": "amp_peak", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_rms", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_low", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "amp_high", "TYPE": "float", "DEFAULT": 0.0, "MIN": 0.0, "MAX": 1.0 },
    { "NAME": "feedback", "TYPE": "float", "DEFAULT": 0.86, "MIN": 0.0, "MAX": 0.98 }
  ],
  "PASSES": [
    { "TARGET": "feedbackBuffer", "PERSISTENT": true }
  ]
}*/
// Port of https://github.com/lostjared/shaders/blob/main/R/react_cache_drum.glsl
// Upstream is MIT, Copyright (c) 2026 Jared Bruni. The eight sampler2DArray
// history layers are replaced with one ISF persistent feedback buffer.

void main() {
    vec2 uv = isf_FragNormCoord;
    float peak = clamp(amp_peak, 0.0, 1.0);
    float low = clamp(amp_low, 0.0, 1.0);
    float rms = clamp(amp_rms, 0.0, 1.0);

    float pulse = 1.0 + peak * 0.25 + low * 0.15 * sin(TIME * (8.0 + rms * 12.0));
    vec2 drift = (u_mouse - 0.5) * 0.15;
    vec2 warped = (uv - 0.5) * pulse + 0.5 + drift;

    vec4 live = IMG_NORM_PIXEL(inputImage, uv);
    vec4 trail = IMG_NORM_PIXEL(feedbackBuffer, warped);
    vec3 accumulated = mix(live.rgb, trail.rgb, feedback * (0.8 + rms * 0.2));

    // Kick-driven chromatic separation on the trailing frames.
    accumulated.r *= 1.0 + low * 0.15;
    accumulated.b *= 1.0 + peak * 0.1;
    accumulated += vec3(amp_high * 0.04);
    gl_FragColor = vec4(clamp(accumulated, 0.0, 1.0), 1.0);
}
