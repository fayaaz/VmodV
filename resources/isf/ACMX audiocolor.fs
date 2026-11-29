/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Amplitude-driven swirl with rainbow palette",
  "CATEGORIES": [
    "Audio Visualizer",
    "Color Effect"
  ],
  "ISFVSN": "2",
  "INPUTS": [
    {
      "NAME": "samp",
      "TYPE": "image"
    },
    {
      "NAME": "u_mouse",
      "TYPE": "point2D",
      "DEFAULT": [
        0.5,
        0.5
      ],
      "MIN": [
        0.0,
        0.0
      ],
      "MAX": [
        1.0,
        1.0
      ]
    },
    {
      "NAME": "amp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "uamp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/A/audiocolor.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
// Swirl function for more controlled “twisting”
vec2 swirl(vec2 uv, float centerRadius, float swirlAmount) {
    float r = length(uv);
    float a = atan(uv.y, uv.x);
    // The 'f' blend factor makes the swirl die off outside 'centerRadius'
    float f = smoothstep(centerRadius, 0.0, r);
    a += swirlAmount * f;
    return r * vec2(cos(a), sin(a));
}

// Ping-pong function, just in case you still need it
float pingPong(float x, float length) {
    float modVal = mod(x, length * 2.0);
    return modVal <= length ? modVal : length * 2.0 - modVal;
}

// Helper to make a rainbow color.  t in [0..1] loops the hue.
vec3 rainbow(float t) {
    // Shift phases by 120° (2π/3 = 2.0943951)
    return vec3(
       sin(2.0 * 3.14159 * t),
       sin(2.0 * 3.14159 * t + 2.0943951),
       sin(2.0 * 3.14159 * t + 4.18879)
    ) * 0.5 + 0.5; // Remap from [-1,1] to [0,1]
}

void main()
{
    // Combine your amplitude inputs (adjust to taste)
    float A = uamp * amp / TIME;

    // Normalized device coordinates in range [-1, +1]
    vec2 uv = isf_FragNormCoord * 2.0 - 1.0;
    float aspect = RENDERSIZE.x / RENDERSIZE.y;
    uv.x *= aspect;

    // Add swirling based on time and amplitude
    uv = swirl(uv, 0.8, 2.0 * A * sin(TIME * 0.5));

    // Convert back to [0,1] range for sampling
    uv.x /= aspect;
    uv = uv * 0.5 + 0.5;

    // Read the base texture
    vec4 baseColor = IMG_NORM_PIXEL(samp, uv);

    //------------------------------------------------------
    // Create a time-varying, rainbow-like color
    //------------------------------------------------------
    // Use uv, time, and amplitude to drive the hue
    float rainbowFactor = TIME * 0.2 + uv.x + uv.y + A * 2.0;
    vec3 rainbowColor   = rainbow(fract(rainbowFactor));

    // Mix the texture color with a bright rainbow
    // Increase or decrease the mix factor to taste
    baseColor.rgb = mix(baseColor.rgb, rainbowColor, 0.75);

    //------------------------------------------------------
    // Optional: Additional kaleidoscopic swirl
    //------------------------------------------------------
    uv = swirl(uv - 0.5, 1.0, A * 10.0) + 0.5;
    baseColor *= IMG_NORM_PIXEL(samp, uv);

    //------------------------------------------------------
    // Final output
    //------------------------------------------------------
    // Instead of sin(...), directly output the bright color
    // (Using pingPong just in case you still want amplitude bouncing)
    float t_amp = pingPong(amp, 8.0) + 1.0;
    baseColor.rgb *= (t_amp + uamp);

    // Make sure we clamp if you prefer not to blow out highlights
    baseColor = clamp(baseColor, 0.0, 1.0);

    float time_t = pingPong(TIME, 6.0) + 1.0;

    gl_FragColor = sin(baseColor * time_t);
    gl_FragColor.a = 1.0; 
}
