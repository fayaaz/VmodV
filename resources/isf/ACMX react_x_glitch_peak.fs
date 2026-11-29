/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: glitch peak",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_glitch_peak.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    vec4 baseColor = IMG_NORM_PIXEL(samp, isf_FragNormCoord);
    float glitchAmt = 0.02 + aPk * 0.12;
    float glitchSpeed = 10.0 + aRms * 30.0;
    float glitchOffsetX = sin(TIME * glitchSpeed + isf_FragNormCoord.y * (20.0 + aLow * 20.0)) * glitchAmt;
    float glitchOffsetY = cos(TIME * (glitchSpeed * 1.5) + isf_FragNormCoord.x * (25.0 + aHigh * 15.0)) * glitchAmt;
    vec2 glitchTc = isf_FragNormCoord + vec2(glitchOffsetX, glitchOffsetY);
    vec4 glitchColor = IMG_NORM_PIXEL(samp, glitchTc);
    float glitchStrength = 0.3 + 0.7 * aPk;
    gl_FragColor = mix(baseColor, glitchColor, glitchStrength);
}
