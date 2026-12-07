#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

// Frosted glass: the page under a drop's water ring (or under a bead),
// blurred. `tex` is the backdrop: the page with its wallpaper, wires and
// ripples, drawn small. Inside `hole` (the app) nothing is drawn.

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

// Logical size the whole backdrop covers, and the shape's centre on it.
uniform vec2 page;
uniform vec2 centre;
// Half-sizes of the outer edge and of the part left clear (0 = none).
uniform vec2 outline;
uniform vec2 hole;
uniform float n;
// How far the glass blurs, and one physical px (logical px).
uniform float blur;
uniform float px;

float shape_distance(vec2 p, vec2 h) {
    vec2 q = max(abs(p) / h, vec2(1e-4));
    vec2 qn = pow(q, vec2(n));
    float r = pow(qn.x + qn.y, 1.0 / n);
    vec2 g = pow(q, vec2(n - 1.0)) / h * pow(r, 1.0 - n);
    return (r - 1.0) / max(length(g), 1e-4);
}

#define TAPS 24
// How much the frost whitens what's under it.
#define MILK 0.10

void main() {
    vec2 p = v_coords * page - centre;
    float cover = clamp(0.5 - shape_distance(p, outline) / px, 0.0, 1.0);
    if (hole.x > 0.0 && hole.y > 0.0)
        cover *= clamp(0.5 + shape_distance(p, hole) / px, 0.0, 1.0);
    if (cover <= 0.0) {
        gl_FragColor = vec4(0.0);
        return;
    }
    // Each pixel turns the spiral its own way: grain, like real frost,
    // instead of the taps showing as stripes.
    float spin = 6.2832 * fract(52.9829 * fract(dot(gl_FragCoord.xy, vec2(0.0671, 0.00584))));
    vec4 sum = vec4(0.0);
    for (int i = 0; i < TAPS; i++) {
        float k = float(i) + 0.5;
        float r = blur * sqrt(k / float(TAPS));
        float a = k * 2.39996 + spin;
        vec2 q = p + centre + r * vec2(cos(a), sin(a));
        sum += texture2D(tex, q / page);
    }
    vec4 color = sum / float(TAPS);
    color = vec4(mix(color.rgb, vec3(color.a), MILK), color.a);
    color *= cover * alpha;

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
