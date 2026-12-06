#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

// An app's surface, clipped to the drop's inner superellipse so the
// rectangle's corners never show.

precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

// Maps texture coordinates to logical px relative to the drop's centre.
uniform mat3 to_drop;
// Half-size of the visible app, the exponent, and one physical px.
uniform vec2 half_size;
uniform float n;
uniform float px;
// Width of the soft edge (see app_fade in common.glsl; keep them in step).
uniform float feather;

float shape_distance(vec2 p) {
    vec2 q = max(abs(p) / half_size, vec2(1e-4));
    vec2 qn = pow(q, vec2(n));
    float r = pow(qn.x + qn.y, 1.0 / n);
    vec2 g = pow(q, vec2(n - 1.0)) / half_size * pow(r, 1.0 - n);
    return (r - 1.0) / max(length(g), 1e-4);
}

void main() {
    vec4 color = texture2D(tex, v_coords);

#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0) * alpha;
#else
    color = color * alpha;
#endif

    vec2 p = (to_drop * vec3(v_coords, 1.0)).xy;
    float f = max(feather, px);
    color *= 1.0 - smoothstep(-f, 0.0, shape_distance(p));

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
