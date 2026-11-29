/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Audio-reactive post-effect: ring spiral",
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
// Upstream: https://github.com/lostjared/shaders/blob/main/R/react_x_ring_spiral.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
vec3 rainbow(float t) {
    t = fract(t);
    float r = abs(t * 6.0 - 3.0) - 1.0;
    float g = 2.0 - abs(t * 6.0 - 2.0);
    float b = 2.0 - abs(t * 6.0 - 4.0);
    return clamp(vec3(r, g, b), 0.0, 1.0);
}

void main() {
    float aLow  = clamp(amp_low,  0.0, 1.0);
    float aMid  = clamp(amp_mid,  0.0, 1.0);
    float aHigh = clamp(amp_high, 0.0, 1.0);
    float aPk   = clamp(amp_peak, 0.0, 1.0);
    float aSmth = clamp(amp_smooth, 0.0, 1.0);
    float aRms  = clamp(amp_rms,  0.0, 1.0);

    vec2 center = vec2(0.5);
    vec2 uv = isf_FragNormCoord - center;
    float dist = length(uv);
    float angle = atan(uv.y, uv.x);

    float numRings = 6.0 + aLow * 8.0;
    float ringPhase = dist * numRings - TIME * (1.0 + aSmth * 3.0);
    float ringMask = 0.5 + 0.5 * sin(ringPhase * 6.28318);

    float spiralSpeed = 1.0 + aRms * 3.0;
    float spiralTwist = 5.0 + aMid * 10.0;
    float spiralAngle = angle + dist * spiralTwist + TIME * spiralSpeed;
    float s = sin(spiralAngle), c = cos(spiralAngle);
    vec2 warpUV = center + vec2(uv.x * c - uv.y * s, uv.x * s + uv.y * c) * (1.0 + aPk * 0.2);

    vec4 tex = IMG_NORM_PIXEL(samp, warpUV);

    float hue = fract(angle / 6.28318 + dist * 2.0 + TIME * 0.1 + aHigh * 0.5);
    vec3 rainbowColor = rainbow(hue);

    float rainbowMix = ringMask * (0.3 + aPk * 0.4);
    vec3 finalColor = mix(tex.rgb, rainbowColor, rainbowMix);

    finalColor *= 1.0 + aPk * 0.5;
    finalColor = mix(finalColor,
                     finalColor * vec3(1.0 + aLow * 0.2, 1.0 + aMid * 0.15, 1.0 + aHigh * 0.2),
                     aSmth);

    gl_FragColor = vec4(finalColor, 1.0);
}
