/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: double spin",
  "CATEGORIES": [
    "Audio Visualizer",
    "Post FX"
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
      "NAME": "amp_rms",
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
      "NAME": "amp_low",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "amp_mid",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "amp_high",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "iamp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 10.0
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_double_spin.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aSmth = clamp(amp_smooth, 0.0, 1.0);

    vec2 center = vec2(0.5);
    vec2 uv = isf_FragNormCoord - center;
    float dist = length(uv);
    float angle = atan(uv.y, uv.x);

    float spinAmt = aLow * 4.0 + 0.5;
    float spin1 = spinAmt * dist;
    float spin2 = -spinAmt * dist;

    float a1 = angle + spin1 + TIME * (0.5 + aSmth);
    float a2 = angle + spin2 - TIME * (0.5 + aSmth);

    vec2 uv1 = center + vec2(cos(a1), sin(a1)) * dist;
    vec2 uv2 = center + vec2(cos(a2), sin(a2)) * dist;

    uv1 = clamp(uv1, vec2(0.0), vec2(1.0));
    uv2 = clamp(uv2, vec2(0.0), vec2(1.0));

    vec4 c1 = IMG_NORM_PIXEL(samp, uv1);
    vec4 c2 = IMG_NORM_PIXEL(samp, uv2);

    float blendAmt = 0.5 + aMid * 0.3 * sin(TIME * 2.0);
    gl_FragColor = mix(c1, c2, blendAmt);
}
