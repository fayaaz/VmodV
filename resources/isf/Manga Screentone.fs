/*{
    "DESCRIPTION": "Manga screentone: flat tone bands, dots, lines or crosshatch, plus ink outlines.",
    "CREDIT": "GameShipKit (gameshipkit.com), adapted to ISF for modV",
    "ISFVSN": "2",
    "CATEGORIES": ["Stylize"],
    "INPUTS": [
        { "NAME": "inputImage", "TYPE": "image" },
        { "NAME": "keep_color", "TYPE": "float", "DEFAULT": 0.35, "MIN": 0.0, "MAX": 1.0 },
        { "NAME": "paper_color", "TYPE": "color", "DEFAULT": [0.97, 0.96, 0.92, 1.0] },
        { "NAME": "ink_color", "TYPE": "color", "DEFAULT": [0.06, 0.06, 0.08, 1.0] },
        { "NAME": "tone_steps", "TYPE": "long", "DEFAULT": 3, "VALUES": [2, 3, 4, 5, 6], "LABELS": ["2", "3", "4", "5", "6"] },
        { "NAME": "brightness", "TYPE": "float", "DEFAULT": 1.0, "MIN": 0.5, "MAX": 1.5 },
        { "NAME": "pattern", "TYPE": "long", "DEFAULT": 1, "VALUES": [0, 1, 2, 3], "LABELS": ["None", "Dots", "Lines", "Crosshatch"] },
        { "NAME": "pattern_size", "TYPE": "float", "DEFAULT": 6.0, "MIN": 3.0, "MAX": 24.0 },
        { "NAME": "pattern_angle", "TYPE": "float", "DEFAULT": 45.0, "MIN": 0.0, "MAX": 180.0 },
        { "NAME": "pattern_reach", "TYPE": "float", "DEFAULT": 0.5, "MIN": 0.05, "MAX": 1.0 },
        { "NAME": "pattern_strength", "TYPE": "float", "DEFAULT": 0.9, "MIN": 0.0, "MAX": 1.0 },
        { "NAME": "outline_strength", "TYPE": "float", "DEFAULT": 0.8, "MIN": 0.0, "MAX": 1.0 },
        { "NAME": "outline_threshold", "TYPE": "float", "DEFAULT": 0.18, "MIN": 0.01, "MAX": 1.0 },
        { "NAME": "outline_width", "TYPE": "float", "DEFAULT": 1.0, "MIN": 0.5, "MAX": 3.0 }
    ]
}*/

// MIT License. Copyright (c) 2026 GameShipKit (gameshipkit.com)
// Adapted from:
// https://github.com/johnisking/godot-manga-screentone/blob/main/addons/manga_screentone/manga_screentone_post.gdshader
// See THIRD_PARTY_NOTICES.md for provenance.

float luma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

float hatch(float c, float s) {
    float d = abs(fract(c) - 0.5) * 2.0;
    return (1.0 - smoothstep(s * 0.9, s * 0.9 + 0.15, d)) * smoothstep(0.0, 0.1, s);
}

float screentone(vec2 frag, float l) {
    if (pattern == 0) return 0.0;
    float s = clamp((pattern_reach - l) / max(pattern_reach, 0.01), 0.0, 1.0);
    if (s <= 0.0) return 0.0;
    float a = radians(pattern_angle);
    vec2 q = mat2(vec2(cos(a), sin(a)), vec2(-sin(a), cos(a))) * frag / pattern_size;
    if (pattern == 1) {
        float r = sqrt(s) * 0.62;
        return 1.0 - smoothstep(r - 0.06, r + 0.06, length(fract(q) - 0.5));
    }
    float m = hatch(q.y, s);
    if (pattern == 3) m = max(m, hatch(q.x, (s - 0.45) * 1.8));
    return m;
}

float edges(vec2 uv, vec2 px) {
    vec2 o = px * outline_width;
    float tl = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x, -o.y)).rgb);
    float t  = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(0.0, -o.y)).rgb);
    float tr = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(o.x, -o.y)).rgb);
    float l  = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x, 0.0)).rgb);
    float r  = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(o.x, 0.0)).rgb);
    float bl = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x, o.y)).rgb);
    float b  = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(0.0, o.y)).rgb);
    float br = luma(IMG_NORM_PIXEL(inputImage, uv + vec2(o.x, o.y)).rgb);
    float gx = -tl - 2.0 * l - bl + tr + 2.0 * r + br;
    float gy = -tl - 2.0 * t - tr + bl + 2.0 * b + br;
    return length(vec2(gx, gy));
}

void main() {
    vec2 uv = isf_FragNormCoord;
    vec4 source = IMG_NORM_PIXEL(inputImage, uv);
    vec3 c = source.rgb * brightness;
    float l = clamp(luma(c), 0.0, 1.0);
    float steps = float(tone_steps);
    float band = clamp(floor(l * steps) / (steps - 1.0), 0.0, 1.0);
    vec3 paper = paper_color.rgb * mix(0.55, 1.0, band);
    vec3 tinted = c / max(l, 0.001) * mix(0.55, 1.0, band) * 0.85;
    vec3 base = mix(paper, clamp(tinted, 0.0, 1.0), keep_color);
    vec3 col = mix(base, ink_color.rgb, screentone(gl_FragCoord.xy, l) * pattern_strength);
    if (outline_strength > 0.0) {
        float e = smoothstep(outline_threshold, outline_threshold * 1.6, edges(uv, 1.0 / RENDERSIZE));
        col = mix(col, ink_color.rgb, e * outline_strength);
    }
    gl_FragColor = vec4(col, source.a);
}
