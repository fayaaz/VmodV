/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: pingpong glitch",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_pingpong_glitch.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    float glitchStrength = 0.01 + aPk * 0.08;
    float speed = 8.0 + aRms * 15.0;
    float freqX = 20.0 + aLow * 20.0;
    float freqY = 20.0 + aHigh * 20.0;
    vec2 glitch = vec2(
        pingPong(TIME * speed + isf_FragNormCoord.y * freqX, 1.0) * glitchStrength,
        pingPong(TIME * speed + isf_FragNormCoord.x * freqY, 1.0) * glitchStrength
    );

    vec2 displacedTc = isf_FragNormCoord + glitch;

    float chromaStr = aPk * 0.015;
    float r = IMG_NORM_PIXEL(samp, displacedTc + vec2(chromaStr, 0.0)).r;
    float g = IMG_NORM_PIXEL(samp, displacedTc).g;
    float b = IMG_NORM_PIXEL(samp, displacedTc - vec2(chromaStr, 0.0)).b;

    vec3 col = vec3(r, g, b);
    col *= 1.0 + aPk * 0.4;
    gl_FragColor = vec4(col, 1.0);
}
