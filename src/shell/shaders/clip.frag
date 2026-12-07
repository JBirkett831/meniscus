#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

// An app's surface, clipped to the drop's inner superellipse so the
// rectangle's corners never show. Between that and the rim (the water ring)
// the main surface shows again, blurred and see-through: frosted glass.
// The texture clamps to its edge, so past the app's rectangle the glass
// carries on with the app's edge colours.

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
// And back.
uniform mat3 from_drop;
// The water ring's width and how far the glass blurs (logical px).
uniform float ring;
uniform float blur;
// Half-size of the visible app, the exponent, and one physical px.
uniform vec2 half_size;
uniform float n;
uniform float px;
// Width of the soft edge (see app_fade in common.glsl; keep them in step).
uniform float feather;

float shape_distance_to(vec2 p, vec2 h) {
    vec2 q = max(abs(p) / h, vec2(1e-4));
    vec2 qn = pow(q, vec2(n));
    float r = pow(qn.x + qn.y, 1.0 / n);
    vec2 g = pow(q, vec2(n - 1.0)) / h * pow(r, 1.0 - n);
    return (r - 1.0) / max(length(g), 1e-4);
}

float shape_distance(vec2 p) {
    return shape_distance_to(p, half_size);
}

// How much of the glass lets the app through.
#define GLASS 0.55
// Taps in the blur (a sunflower spiral over a disc).
#define TAPS 16

vec4 sample_at(vec2 tc) {
    // Clamp by hand: the texture may be set to repeat, and the glass would
    // then show the app's opposite edge (its top row under a puddle).
    vec4 c = texture2D(tex, clamp(tc, vec2(0.0), vec2(1.0)));
#if defined(NO_ALPHA)
    c = vec4(c.rgb, 1.0);
#endif
    return c;
}

void main() {
    vec4 color = sample_at(v_coords);

    vec2 p = (to_drop * vec3(v_coords, 1.0)).xy;
    float f = max(feather, px);
    float d = shape_distance(p);
    float app = 1.0 - smoothstep(-f, 0.0, d);
    color *= app;

    // The glass, from where the app fades out to the rim.
    if (app < 1.0 && ring > 0.0) {
        float rim = shape_distance_to(p, half_size + vec2(ring));
        float cover = clamp(0.5 - rim / px, 0.0, 1.0);
        if (cover > 0.0) {
            vec4 sum = vec4(0.0);
            for (int i = 0; i < TAPS; i++) {
                float k = float(i) + 0.5;
                float r = blur * sqrt(k / float(TAPS));
                float a = k * 2.39996;
                vec2 q = p + r * vec2(cos(a), sin(a));
                sum += sample_at((from_drop * vec3(q, 1.0)).xy);
            }
            color += (sum / float(TAPS)) * GLASS * (1.0 - app) * cover;
        }
    }
    color *= alpha;

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
