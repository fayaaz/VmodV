/*{
    "DESCRIPTION": "Rotoscoped cel-shaded effect with edge-preserving paint smoothing and ink outlines.",
    "CREDIT": "VmodV contributors (Gemini-assisted)",
    "ISFVSN": "2.0",
    "CATEGORIES": [
        "Stylize",
        "Cartoon"
    ],
    "INPUTS": [
        {
            "NAME": "inputImage",
            "TYPE": "image"
        },
        {
            "NAME": "smoothing",
            "LABEL": "Paint Smoothing",
            "TYPE": "float",
            "DEFAULT": 0.65,
            "MIN": 0.0,
            "MAX": 1.0
        },
        {
            "NAME": "colorSteps",
            "LABEL": "Color Bands",
            "TYPE": "float",
            "DEFAULT": 6.0,
            "MIN": 2.0,
            "MAX": 16.0
        },
        {
            "NAME": "bandSoftness",
            "LABEL": "Band Blend",
            "TYPE": "float",
            "DEFAULT": 0.25,
            "MIN": 0.0,
            "MAX": 1.0
        },
        {
            "NAME": "saturation",
            "LABEL": "Saturation",
            "TYPE": "float",
            "DEFAULT": 1.25,
            "MIN": 0.0,
            "MAX": 2.0
        },
        {
            "NAME": "edgeThreshold",
            "LABEL": "Ink Sensitivity",
            "TYPE": "float",
            "DEFAULT": 0.25,
            "MIN": 0.01,
            "MAX": 1.0
        },
        {
            "NAME": "edgeThickness",
            "LABEL": "Ink Thickness",
            "TYPE": "float",
            "DEFAULT": 1.5,
            "MIN": 0.5,
            "MAX": 4.0
        },
        {
            "NAME": "edgeOpacity",
            "LABEL": "Ink Opacity",
            "TYPE": "float",
            "DEFAULT": 0.9,
            "MIN": 0.0,
            "MAX": 1.0
        },
        {
            "NAME": "inkColor",
            "LABEL": "Ink Color",
            "TYPE": "color",
            "DEFAULT": [0.05, 0.04, 0.06, 1.0]
        }
    ]
}*/

// MIT License. Copyright (c) 2026 VmodV contributors
// Originally created as scannerdarkly with Google Gemini assistance and renamed
// to danner_starkly for the bundled VmodV module catalogue.
// See THIRD_PARTY_NOTICES.md for provenance.

// Luminance helper
float getLuma(vec3 c) {
    return dot(c, vec3(0.299, 0.587, 0.114));
}

// RGB <-> HSV conversion for clean luminance posterization without hue shifting
vec3 rgb2hsv(vec3 c) {
    vec4 K = vec4(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    vec4 p = mix(vec4(c.bg, K.wz), vec4(c.gb, K.xy), step(c.b, c.g));
    vec4 q = mix(vec4(p.xyw, c.r), vec4(c.r, p.yzx), step(p.x, c.r));
    float d = q.x - min(q.w, q.y);
    float e = 1.0e-10;
    return vec3(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

vec3 hsv2rgb(vec3 c) {
    vec4 K = vec4(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
    vec3 p = abs(fract(c.xxx + K.xyz) * 6.0 - K.www);
    return c.z * mix(K.xxx, clamp(p - K.xxx, 0.0, 1.0), c.y);
}

// Edge-preserving bilateral blur to create flat "rotoscoped" vector shapes
vec3 bilateralFilter(vec2 uv, vec2 texelSize) {
    vec3 centerColor = IMG_NORM_PIXEL(inputImage, uv).rgb;
    if (smoothing <= 0.01) return centerColor;

    vec3 sum = vec3(0.0);
    float totalWeight = 0.0;

    float sigmaSpace = 2.0;
    float sigmaColor = mix(0.02, 0.35, smoothing);
    float stepScale = mix(1.0, 2.5, smoothing);

    for (int x = -2; x <= 2; x++) {
        for (int y = -2; y <= 2; y++) {
            vec2 offset = vec2(float(x), float(y)) * texelSize * stepScale;
            vec3 sampleColor = IMG_NORM_PIXEL(inputImage, clamp(uv + offset, 0.0, 1.0)).rgb;

            float spatialDist = float(x * x + y * y);
            float spatialWeight = exp(-spatialDist / (2.0 * sigmaSpace * sigmaSpace));

            vec3 colorDiff = sampleColor - centerColor;
            float colorDist = dot(colorDiff, colorDiff);
            float colorWeight = exp(-colorDist / (2.0 * sigmaColor * sigmaColor));

            float weight = spatialWeight * colorWeight;
            sum += sampleColor * weight;
            totalWeight += weight;
        }
    }
    return sum / totalWeight;
}

// Sobel edge detection for comic/rotoscope outlines
float detectEdges(vec2 uv, vec2 texelSize) {
    vec2 offset = texelSize * edgeThickness;

    float tl = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2(-offset.x,  offset.y)).rgb);
    float t  = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2( 0.0,       offset.y)).rgb);
    float tr = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2( offset.x,  offset.y)).rgb);
    float l  = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2(-offset.x,  0.0)).rgb);
    float r  = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2( offset.x,  0.0)).rgb);
    float bl = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2(-offset.x, -offset.y)).rgb);
    float b  = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2( 0.0,      -offset.y)).rgb);
    float br = getLuma(IMG_NORM_PIXEL(inputImage, uv + vec2( offset.x, -offset.y)).rgb);

    float gx = -tl - 2.0 * l - bl + tr + 2.0 * r + br;
    float gy = -tl - 2.0 * t - tr + bl + 2.0 * b + br;
    float mag = length(vec2(gx, gy));

    float thresh = mix(0.05, 0.8, 1.0 - edgeThreshold);
    return smoothstep(thresh * 0.6, thresh * 1.2, mag);
}

void main() {
    vec2 uv = isf_FragNormCoord.xy;
    vec2 texelSize = 1.0 / RENDERSIZE.xy;
    vec4 orig = IMG_NORM_PIXEL(inputImage, uv);

    vec3 smoothed = bilateralFilter(uv, texelSize);

    vec3 hsv = rgb2hsv(smoothed);
    hsv.y = clamp(hsv.y * saturation, 0.0, 1.0);

    float steps = floor(colorSteps);
    float steppedV = floor(hsv.z * steps) / (steps - 1.0);

    hsv.z = mix(clamp(steppedV, 0.0, 1.0), hsv.z, bandSoftness);
    vec3 celColor = hsv2rgb(hsv);

    float edge = detectEdges(uv, texelSize);
    vec3 finalColor = mix(celColor, inkColor.rgb, edge * edgeOpacity * inkColor.a);

    gl_FragColor = vec4(finalColor, orig.a);
}
