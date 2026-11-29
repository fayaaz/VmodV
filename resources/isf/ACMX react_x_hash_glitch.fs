/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: hash glitch",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_hash_glitch.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);

    vec4 baseColor = IMG_NORM_PIXEL(samp, isf_FragNormCoord);
    float hashSeed = fract(sin(dot(isf_FragNormCoord, vec2(12.9898, 78.233))) * 43758.5453);
    float glitchAmt = 0.02 + aPk * 0.15;
    float glitchOffsetX = hashSeed * glitchAmt * sin(TIME * (15.0 + aHigh * 15.0));
    float glitchOffsetY = fract(cos(dot(isf_FragNormCoord, vec2(4.898, 7.23))) * 23421.6312) * glitchAmt * cos(TIME * (15.0 + aLow * 15.0));
    vec2 glitchTc = isf_FragNormCoord + vec2(glitchOffsetX, glitchOffsetY);
    vec4 glitchColor = IMG_NORM_PIXEL(samp, glitchTc);
    float glitchStrength = 0.2 + 0.6 * aMid + 0.2 * aPk;
    gl_FragColor = mix(baseColor, glitchColor, glitchStrength);
}
