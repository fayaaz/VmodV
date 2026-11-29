/*{
  "CREDIT": "Jared Bruni (github.com/lostjared/shaders)",
  "DESCRIPTION": "Amplitude-driven mirrored drain",
  "CATEGORIES": [
    "Audio Visualizer",
    "Swirl"
  ],
  "ISFVSN": "2",
  "INPUTS": [
    {
      "NAME": "samp",
      "TYPE": "image"
    },
    {
      "NAME": "uamp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    },
    {
      "NAME": "amp",
      "TYPE": "float",
      "DEFAULT": 0.0,
      "MIN": 0.0,
      "MAX": 1.0
    }
  ]
}*/
// Upstream: https://github.com/lostjared/shaders/blob/main/D/drain_mirror_amp.glsl (MIT License, Copyright (c) 2026 Jared Bruni)
void main() {
    float loopDuration = 100.0;
    float currentTime = mod(amp, loopDuration);

    // Normalize texture coordinates to [-1, 1] and adjust for aspect ratio
    vec2 normCoord = (isf_FragNormCoord * 2.0 - 1.0) * vec2(RENDERSIZE.x / RENDERSIZE.y, 1.0);
    normCoord.x = abs(normCoord.x); // Make the spiral symmetric horizontally

    // Calculate distance and angle for polar coordinates
    float dist = length(normCoord);
    float angle = atan(normCoord.y, normCoord.x);

    // Spiral parameters influenced by audio
    float spiralSpeed = 5.0 + uamp * 10.0;  // Reacting to `amp` for speed
    float inwardSpeed = currentTime / loopDuration;
    angle += (1.0 - smoothstep(0.0, 8.0, dist)) * currentTime * spiralSpeed;

    // Use `uamp` to influence the inward distortion of the spiral
    dist *= 1.0 - inwardSpeed * (1.0 + uamp * 0.5);

    // Calculate new spiral coordinates
    vec2 spiralCoord = vec2(cos(angle), sin(angle)) * tan(dist);

    // Normalize spiral coordinates back to texture space
    spiralCoord = (spiralCoord / vec2(RENDERSIZE.x / RENDERSIZE.y, 1.0) + 1.0) / 2.0;

    // Sample texture with the spiraled coordinates
    gl_FragColor = IMG_NORM_PIXEL(samp, spiralCoord);
}
