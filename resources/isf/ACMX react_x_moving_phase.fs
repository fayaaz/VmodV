/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: moving phase",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_moving_phase.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);

    vec2 normPos = gl_FragCoord.xy / RENDERSIZE.xy;
    float cycle = sin(TIME * (0.3 + aLow * 0.5));
    float movingPhase = normPos.x + cycle;

    float phaseFreq = 10.0 + aMid * 10.0;
    float phaseSpeed = 2.0 + aHigh * 4.0;
    float phase = sin(movingPhase * phaseFreq - TIME * phaseSpeed);
    float phaseAmt = 0.2 + aPk * 0.2;
    vec2 tcAdjusted = isf_FragNormCoord + vec2(phase, 0.0) * phaseAmt;

    float glitchAmt = 0.02 + aPk * 0.12;
    float glitchFactor = sin(TIME * (5.0 + aHigh * 10.0));
    vec2 glitchOffset = vec2(glitchFactor * glitchAmt);
    vec4 glitchColor = IMG_NORM_PIXEL(samp, isf_FragNormCoord + glitchOffset);

    vec4 baseColor = IMG_NORM_PIXEL(samp, tcAdjusted);
    float mixAmt = 0.3 + aMid * 0.4;
    gl_FragColor = mix(baseColor, glitchColor, mixAmt);
}
