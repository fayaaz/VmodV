/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Pointer-centred audio glitch burst",
  "CATEGORIES": [
    "Audio Visualizer",
    "Glitch"
  ],
  "ISFVSN": "2",
  "INPUTS": [
    {
      "NAME": "samp",
      "TYPE": "image"
    },
    {
      "NAME": "uamp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "amp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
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
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/A/audio_mouse.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    vec2 mousePos = u_mouse; 
    float dist = distance(isf_FragNormCoord, mousePos);
    float glitchStrength = exp(-dist * 10.0) * (uamp) * 4.0;
    vec2 glitchOffset = vec2(
        sin(TIME * 10.0 + isf_FragNormCoord.y * 20.0) * glitchStrength,
        cos(TIME * 15.0 + isf_FragNormCoord.x * 25.0) * glitchStrength
    );

    vec2 distortedTc = isf_FragNormCoord + glitchOffset;
    gl_FragColor = IMG_NORM_PIXEL(samp, distortedTc);
    vec4 originalColor = IMG_NORM_PIXEL(samp, isf_FragNormCoord);
    float blendFactor = smoothstep(0.0, 0.1, glitchStrength);
    gl_FragColor = mix(originalColor, gl_FragColor, blendFactor);
}
