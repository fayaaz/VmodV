/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: multi rainbow",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_multi_rainbow.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
vec3 rainbow(float t) {
    t = fract(t);
    float r = abs(t * 6.0 - 3.0) - 1.0;
    float g = 2.0 - abs(t * 6.0 - 2.0);
    float b = 2.0 - abs(t * 6.0 - 4.0);
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);

    vec2 uv = isf_FragNormCoord * 2.0 - 1.0;
    uv.y *= RENDERSIZE.y / RENDERSIZE.x;

    float t = pingPong(TIME, 15.0);
    float wave = sin(uv.x * (10.0 + aLow * 10.0) + t * 2.0) * (0.1 + aPk * 0.15);
    float expand = 0.5 + 0.5 * sin(t * 2.0) + aLow * 0.3;
    vec2 spiral_uv = uv * expand + vec2(cos(t), sin(t)) * 0.2;

    float angle = atan(spiral_uv.y + wave, spiral_uv.x) + t * 2.0;
    vec3 rainbow_color = rainbow(angle / 6.28318 + aHigh * 0.5);

    vec4 original_color = IMG_NORM_PIXEL(samp, isf_FragNormCoord);
    float mixAmt = 0.3 + aMid * 0.4;
    vec3 blended_color = mix(original_color.rgb, rainbow_color, mixAmt);

    vec3 shifted_color = sin(blended_color * t * 2.0);
    vec4 color_result = vec4(shifted_color, original_color.a);

    vec4 color2 = IMG_NORM_PIXEL(samp, isf_FragNormCoord * (0.5 + aLow * 0.2));
    vec2 tc1 = vec2(1.0 - isf_FragNormCoord.x, isf_FragNormCoord.y);
    vec2 tc2 = vec2(isf_FragNormCoord.x, 1.0 - isf_FragNormCoord.y);
    vec4 color3 = IMG_NORM_PIXEL(samp, tc1 * (0.25 + aMid * 0.1));
    vec4 color4 = IMG_NORM_PIXEL(samp, tc2 * (0.25 + aHigh * 0.1));

    float w = 0.3 + aPk * 0.2;
    color_result = color_result * w + color2 * w + color3 * (w * 0.7) + color4 * (w * 0.7);

    gl_FragColor = color_result;
}
