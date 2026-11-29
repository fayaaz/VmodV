/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: phase stretch",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_phase_stretch.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    vec2 normPos = (gl_FragCoord.xy / RENDERSIZE.xy) * 2.0 - 1.0;
    float dist = length(normPos);

    float phaseFreq = 10.0 + aLow * 10.0;
    float phaseSpeed = 4.0 + aRms * 4.0;
    float phase = sin(dist * phaseFreq - TIME * phaseSpeed);
    float phaseAmt = 0.2 + aPk * 0.3;
    vec2 tcAdjusted = isf_FragNormCoord + (normPos * phaseAmt * phase);

    vec2 centeredCoord = isf_FragNormCoord * 2.0 - 1.0;
    float stretchFactor = 1.0 + (1.0 - abs(centeredCoord.y)) * (0.3 + aMid * 0.5);
    centeredCoord.x *= sin(stretchFactor * TIME);
    vec2 stretchedCoord = (centeredCoord + 1.0) / 2.0;
    vec4 color2 = IMG_NORM_PIXEL(samp, stretchedCoord);

    vec4 color1 = IMG_NORM_PIXEL(samp, tcAdjusted);

    float glitchAmt = 0.02 + aHigh * 0.12;
    float glitchFactor = sin(TIME * (30.0 + aPk * 30.0));
    vec4 glitchColor = IMG_NORM_PIXEL(samp, isf_FragNormCoord + vec2(glitchFactor * glitchAmt));

    float blend1 = 0.4 + aLow * 0.2;
    float blend2 = 0.3 + aMid * 0.2;
    float blend3 = 0.3 + aHigh * 0.2;
    float total = blend1 + blend2 + blend3;
    gl_FragColor = (color1 * blend1 + color2 * blend2 + glitchColor * blend3) / total;
}
