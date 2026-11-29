/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Amplitude-driven swirl overlay",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/A/audio2.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

void main() {
    // -------------------------------------------------------------
    // 1. Prepare UV coordinates and center them.
    // -------------------------------------------------------------
    // We’ll treat the center of the screen (0.5,0.5 in texture coords)
    // as the swirl origin.
    vec2 center = vec2(0.5, 0.5);

    // Shift texture coordinate so that (0.5, 0.5) is at origin
    vec2 uv = isf_FragNormCoord - center;

    // -------------------------------------------------------------
    // 2. Compute swirl angle.
    // -------------------------------------------------------------
    // length(uv) - distance from center
    // "amp" and "uamp" let you adjust swirl amount & swirl speed
    float swirlAngle = (TIME / max(amp, 0.001)) * length(uv) + TIME * uamp;
    float amp_t = pingPong(amp, 8.0) + 1.0;
    swirlAngle = sin(swirlAngle * amp_t);

    // Compute rotation via sin/cos
    float s = sin(swirlAngle);
    float c = cos(swirlAngle);
    mat2 rotation = mat2(c, -s,
                         s, c);

    // Rotate around the origin
    uv = rotation * uv;

    // Move back so that the center is (0.5, 0.5)
    uv += center;

    // -------------------------------------------------------------
    // 3. Sample the base texture using the distorted UV.
    // -------------------------------------------------------------
    vec4 baseColor = IMG_NORM_PIXEL(samp, uv);

    // -------------------------------------------------------------
    // 4. Create a psychedelic rainbow overlay.
    // -------------------------------------------------------------
    // This uses cosine waves with different phase shifts for R/G/B.
    // The factor "10.0" controls how many color bands appear;
    // increasing it intensifies the rainbow “frequency.”
    vec3 rainbow = 0.5 + 0.5 * cos((uv.xyx + TIME) * 10.0 + vec3(0.0, 2.0, 4.0));

    // -------------------------------------------------------------
    // 5. Blend the base texture with the rainbow for a psychedelic effect.
    // -------------------------------------------------------------
    // 0.5 here is the blend factor—feel free to adjust!
    vec3 finalColor = mix(baseColor.rgb, rainbow, 0.3);

    // Output the final color
    gl_FragColor = vec4(finalColor, 1.0);
}
