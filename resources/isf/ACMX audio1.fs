/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Amplitude-driven swirl and ping-pong distortion",
  "CATEGORIES": [
    "Audio Visualizer",
    "Distortion Effect"
  ],
  "ISFVSN": "2",
  "INPUTS": [
    {
      "NAME": "samp",
      "TYPE": "image"
    },
    {
      "NAME": "u_mouse",
      "TYPE": "point2D",
      "DEFAULT": [
        0.5,
        0.5
      ],
      "MIN": [
        0.0,
        0.0
      ],
      "MAX": [
        1.0,
        1.0
      ]
    },
    {
      "NAME": "amp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "uamp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/A/audio1.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// (Optional) swirl function for more controlled “twisting”
vec2 swirl(vec2 uv, float centerRadius, float swirlAmount) {
    float r = length(uv);
    float a = atan(uv.y, uv.x);
    // The 'f' blend factor makes the swirl die off
    // outside of 'centerRadius'
    float f = smoothstep(centerRadius, 0.0, r);
    a += swirlAmount * f;
    return r * vec2(cos(a), sin(a));
}

float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

void main() {
    // Combine your amplitude inputs (adjust to taste)
    float A = uamp * amp / TIME;

    // Normalized device coordinates in range [-1, +1],
    // preserving the aspect ratio
    vec2 uv = isf_FragNormCoord * 2.0 - 1.0;
    float aspect = RENDERSIZE.x / RENDERSIZE.y;
    uv.x *= aspect;

    // Add swirling based on time and amplitude
    uv = swirl(uv, 0.8, 2.0 * A * sin(TIME * 0.5));

    // Convert back to [0,1] range for sampling
    uv.x /= aspect;
    uv = uv * 0.5 + 0.5;

    // Read the base texture
    vec4 baseColor = IMG_NORM_PIXEL(samp, uv);

    // Add a color-shift effect that pulsates with time and amplitude
    // The sin() terms use different frequencies for each color channel
    float pulseR = 0.3 * sin(TIME * 3.0 + A * 4.0);
    float pulseG = 0.3 * sin(TIME * 5.0 + A * 6.0);
    float pulseB = 0.3 * sin(TIME * 7.0 + A * 2.0);

    // Blend them into the sampled texture
    baseColor.r += pulseR;
    baseColor.g += pulseG;
    baseColor.b += pulseB;

    // Optional: Additional offset or “kaleidoscopic” swirl
    // This can be turned up if you want extreme distortion
    uv = swirl(uv - 0.5, 1.0, A * 10.0) + 0.5;
    baseColor *= IMG_NORM_PIXEL(samp, uv);

    // Output the final color
    float t_amp = pingPong(amp, 8.0);
    gl_FragColor = sin(baseColor * (t_amp + uamp));
    gl_FragColor.a = 1.0; // Opaque, or adjust if needed
}
