/*{
    "DESCRIPTION": "Colour Sobel comic outline filter adapted from Adam Frisby's Comic-Shader-Pack.",
    "CREDIT": "Adam Frisby, adapted to ISF for modV",
    "ISFVSN": "2",
    "CATEGORIES": ["Stylize"],
    "INPUTS": [
        { "NAME": "inputImage", "TYPE": "image" },
        { "NAME": "outline_width", "TYPE": "float", "DEFAULT": 1.0, "MIN": 0.5, "MAX": 5.0 },
        { "NAME": "edge_threshold", "TYPE": "float", "DEFAULT": 0.2, "MIN": 0.0, "MAX": 2.0 },
        { "NAME": "edge_softness", "TYPE": "float", "DEFAULT": 0.1, "MIN": 0.0, "MAX": 1.0 },
        { "NAME": "sobel_scale", "TYPE": "float", "DEFAULT": 1.0, "MIN": 0.0, "MAX": 10.0 },
        { "NAME": "outline_color", "TYPE": "color", "DEFAULT": [0.0, 0.0, 0.0, 1.0] },
        { "NAME": "outline_darkness", "TYPE": "float", "DEFAULT": 0.8, "MIN": 0.0, "MAX": 1.0 },
        { "NAME": "edge_mode", "TYPE": "long", "DEFAULT": 0, "VALUES": [0, 1], "LABELS": ["Luminance", "RGB"] },
        { "NAME": "output_mode", "TYPE": "long", "DEFAULT": 0, "VALUES": [0, 1, 2], "LABELS": ["Ink", "Darken", "Edges Only"] }
    ]
}*/

// MIT License. Copyright (c) 2018 Adam Frisby
// Adapted from:
// https://github.com/AdamFrisby/Comic-Shader-Pack/blob/master/Sobel%20Filter.shader
// The original depth-Sobel pass is not portable because VmodV does not expose a depth texture.
// See THIRD_PARTY_NOTICES.md for provenance.

float luma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

void main() {
    vec2 uv = isf_FragNormCoord;
    vec2 o = vec2(outline_width) / RENDERSIZE;

    vec4 c00 = IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x, -o.y));
    vec4 c10 = IMG_NORM_PIXEL(inputImage, uv + vec2( 0.0, -o.y));
    vec4 c20 = IMG_NORM_PIXEL(inputImage, uv + vec2( o.x, -o.y));
    vec4 c01 = IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x,  0.0));
    vec4 c11 = IMG_NORM_PIXEL(inputImage, uv);
    vec4 c21 = IMG_NORM_PIXEL(inputImage, uv + vec2( o.x,  0.0));
    vec4 c02 = IMG_NORM_PIXEL(inputImage, uv + vec2(-o.x,  o.y));
    vec4 c12 = IMG_NORM_PIXEL(inputImage, uv + vec2( 0.0,  o.y));
    vec4 c22 = IMG_NORM_PIXEL(inputImage, uv + vec2( o.x,  o.y));

    float rawEdge;
    if (edge_mode == 0) {
        float gx = -luma(c00.rgb) - 2.0 * luma(c01.rgb) - luma(c02.rgb)
                 + luma(c20.rgb) + 2.0 * luma(c21.rgb) + luma(c22.rgb);
        float gy = -luma(c00.rgb) - 2.0 * luma(c10.rgb) - luma(c20.rgb)
                 + luma(c02.rgb) + 2.0 * luma(c12.rgb) + luma(c22.rgb);
        rawEdge = length(vec2(gx, gy));
    } else {
        vec3 gx = -c00.rgb - 2.0 * c01.rgb - c02.rgb
                 + c20.rgb + 2.0 * c21.rgb + c22.rgb;
        vec3 gy = -c00.rgb - 2.0 * c10.rgb - c20.rgb
                 + c02.rgb + 2.0 * c12.rgb + c22.rgb;
        rawEdge = max(
            max(length(vec2(gx.r, gy.r)), length(vec2(gx.g, gy.g))),
            length(vec2(gx.b, gy.b))
        );
    }

    float edge = smoothstep(
        edge_threshold,
        edge_threshold + max(edge_softness, 0.0001),
        rawEdge * sobel_scale
    ) * outline_color.a;

    vec3 color;
    if (output_mode == 1) {
        color = mix(c11.rgb, c11.rgb * (1.0 - outline_darkness), edge);
    } else if (output_mode == 2) {
        color = mix(vec3(0.0), outline_color.rgb, edge);
    } else {
        color = mix(c11.rgb, outline_color.rgb, edge);
    }

    gl_FragColor = vec4(color, c11.a);
}
