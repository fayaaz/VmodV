/*{
    "CATEGORIES": [
        "Masking",
        "Utility"
    ],
    "CREDIT": "VmodV",
    "DESCRIPTION": "Chroma key: pixels whose hue and saturation match Key Colour become transparent, so luminance changes are tolerated. The copy-blend default lets the keyed result replace the canvas.",
    "ISFVSN": "2",
    "INPUTS": [
        {
            "NAME": "inputImage",
            "TYPE": "image"
        },
        {
            "DEFAULT": [
                0,
                1,
                0,
                1
            ],
            "LABEL": "Key Colour",
            "NAME": "keyColor",
            "TYPE": "color"
        },
        {
            "DEFAULT": 0.28,
            "LABEL": "Tolerance",
            "MAX": 1,
            "MIN": 0,
            "NAME": "tolerance",
            "TYPE": "float"
        },
        {
            "DEFAULT": 0.08,
            "LABEL": "Softness",
            "MAX": 0.5,
            "MIN": 0,
            "NAME": "softness",
            "TYPE": "float"
        },
        {
            "DEFAULT": 0.5,
            "LABEL": "Spill Suppression",
            "MAX": 1,
            "MIN": 0,
            "NAME": "spill",
            "TYPE": "float"
        }
    ]
}
*/

// Luminance-independent chromaticity so shaded or brightly lit key-coloured
// pixels still match: dividing by the RGB sum keeps only hue/saturation.
vec2 chroma_of(vec3 colour) {
    float sum = max(colour.r + colour.g + colour.b, 0.0001);
    return colour.rg / sum;
}

void main() {
    vec4 src = IMG_THIS_NORM_PIXEL(inputImage);

    // Internal canvases are premultiplied; key against straight colour.
    float srcAlpha = max(src.a, 0.0001);
    vec3 straight = src.rgb / srcAlpha;

    vec3 keyStraight = keyColor.a > 0.0001
        ? keyColor.rgb / keyColor.a
        : keyColor.rgb;

    // 0 = matching chroma, 1 = far enough away in hue/saturation to keep.
    float chromaDistance = distance(chroma_of(straight), chroma_of(keyStraight));
    float matte = smoothstep(
        tolerance,
        tolerance + max(softness, 0.0001),
        chromaDistance
    );

    // Desaturate soft edges towards luma so the key colour leaves no fringe.
    float luma = dot(straight, vec3(0.2126, 0.7152, 0.0722));
    vec3 rgb = mix(straight, vec3(luma), (1.0 - matte) * spill);

    float outAlpha = srcAlpha * matte;
    gl_FragColor = vec4(rgb * outAlpha, outAlpha);
}
