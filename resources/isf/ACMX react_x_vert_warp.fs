/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: vert warp",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_vert_warp.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    float amplitude = aLow * 3.0 + 0.2;
    float distFromCenter = abs(isf_FragNormCoord.y - 0.5);
    vec2 distorted_tc = isf_FragNormCoord;
    float warpFreq = 1.0 + aMid * 4.0;
    distorted_tc.y += amplitude * (0.5 - distFromCenter) * distFromCenter * sin(TIME * warpFreq);
    distorted_tc.x += aPk * 0.05 * sin(isf_FragNormCoord.y * 30.0 + TIME * 8.0);
    distorted_tc = clamp(distorted_tc, vec2(0.0), vec2(1.0));
    gl_FragColor = IMG_NORM_PIXEL(samp, distorted_tc);
}
