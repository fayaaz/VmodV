/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: xor gradient",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_xor_gradient.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
vec4 xor_RGB(vec4 icolor, vec4 source) {
    ivec3 int_color;
    ivec4 isource = ivec4(source * 255);
    for (int i = 0; i < 3; ++i) {
        int_color[i] = int(255 * icolor[i]);
        int_color[i] = int_color[i] ^ isource[i];
        if (int_color[i] > 255)
            int_color[i] = int_color[i] % 255;
        icolor[i] = float(int_color[i]) / 255;
    }
    icolor.a = 1.0;
    return icolor;
}

float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

vec4 blur5(sampler2D image, vec2 uv, vec2 resolution, float strength) {
    vec2 texelSize = strength / resolution;
    vec4 result = vec4(0.0);
    float total = 0.0;
    for (int x = -2; x <= 2; ++x) {
        for (int y = -2; y <= 2; ++y) {
            float w = 1.0 / (1.0 + float(x * x + y * y));
            result += texture(image, uv + vec2(float(x), float(y)) * texelSize) * w;
            total += w;
        }
    }
    return result / total;
}

void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    float amplitude = aRms * 0.8 + 0.1;
    vec3 gradLow  = vec3(0.0, 0.2, 1.0) * (0.5 + aLow * 0.5);
    vec3 gradHigh = vec3(1.0, 0.1, 0.2) * (0.5 + aHigh * 0.5);
    vec3 gradientColor = mix(gradLow, gradHigh, amplitude);

    float blurStr = 1.0 + aPk * 3.0;
    vec4 texColor = blur5(samp, isf_FragNormCoord, RENDERSIZE, blurStr);

    vec2 uv = isf_FragNormCoord / RENDERSIZE;
    float gradMix = 0.5 * sin(TIME * (1.0 + aMid * 2.0) + uv.y * 3.14159) + 0.5;
    gradMix *= 0.3 + aMid * 0.4;
    vec3 finalColor = mix(texColor.rgb, gradientColor, gradMix);

    gl_FragColor = vec4(finalColor, texColor.a);
    float time_t = pingPong(TIME, 10.0) + 0.5;
    vec4 blurred = blur5(samp, isf_FragNormCoord, RENDERSIZE, 1.0 + aLow * 2.0);
    gl_FragColor = xor_RGB(gl_FragColor, blurred * time_t);

    gl_FragColor.rgb *= 1.0 + aPk * 0.5;
    gl_FragColor.rgb = mix(gl_FragColor.rgb,
                    gl_FragColor.rgb * vec3(1.0 + aLow * 0.3, 1.0, 1.0 + aHigh * 0.3),
                    aPk);
}
