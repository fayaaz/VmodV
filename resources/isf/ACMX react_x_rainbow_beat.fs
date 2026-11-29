/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: rainbow beat",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_rainbow_beat.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
vec3 getRainbowColor(float t) {
    float r = 0.5 + 0.5 * cos(6.28318 * (t + 0.0));
    float g = 0.5 + 0.5 * cos(6.28318 * (t + 0.333));
    float b = 0.5 + 0.5 * cos(6.28318 * (t + 0.666));
    return vec3(r, g, b);
}

void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);

    float chromaStr = 0.01 + aPk * 0.04;
    vec2 redOffset   = vec2(sin(TIME * 5.0), cos(TIME * 5.0)) * chromaStr;
    vec2 greenOffset = vec2(cos(TIME * 7.0), sin(TIME * 7.0)) * chromaStr;
    vec2 blueOffset  = vec2(sin(TIME * 3.0), cos(TIME * 3.0)) * chromaStr;

    float r = IMG_NORM_PIXEL(samp, isf_FragNormCoord + redOffset).r;
    float g = IMG_NORM_PIXEL(samp, isf_FragNormCoord + greenOffset).g;
    float b = IMG_NORM_PIXEL(samp, isf_FragNormCoord + blueOffset).b;

    vec4 originalColor = vec4(r, g, b, 1.0);
    float hueSpeed = 0.05 + aHigh * 0.2;
    vec3 rainbowColor = getRainbowColor(TIME * hueSpeed + aMid * 0.5);
    float mixAmt = 0.3 + aMid * 0.4;
    vec3 mixedColor = mix(originalColor.rgb, rainbowColor, mixAmt);

    float beat = aPk;
    gl_FragColor = vec4(mix(originalColor.rgb, mixedColor, beat), 1.0);
}
