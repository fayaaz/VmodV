/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: chromatic split",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_chromatic_split.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);

    float chromaStr = 0.01 + aPk * 0.04;
    float rSpeed = 5.0 + aLow * 8.0;
    float gSpeed = 7.0 + aMid * 6.0;
    float bSpeed = 3.0 + aHigh * 10.0;

    vec2 redOffset   = vec2(sin(TIME * rSpeed), cos(TIME * rSpeed)) * chromaStr;
    vec2 greenOffset = vec2(cos(TIME * gSpeed), sin(TIME * gSpeed)) * chromaStr;
    vec2 blueOffset  = vec2(sin(TIME * bSpeed), cos(TIME * bSpeed)) * chromaStr;

    float r = IMG_NORM_PIXEL(samp, isf_FragNormCoord + redOffset).r;
    float g = IMG_NORM_PIXEL(samp, isf_FragNormCoord + greenOffset).g;
    float b = IMG_NORM_PIXEL(samp, isf_FragNormCoord + blueOffset).b;

    vec3 col = vec3(r, g, b);
    col *= 1.0 + aPk * 0.5;
    gl_FragColor = vec4(col, 1.0);
}
