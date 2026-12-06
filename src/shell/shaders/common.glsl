// Shared by the drop shaders. Coordinates are logical pixels relative to the
// drop's centre; y grows downward.
//
// Uniforms every drop shader gets:
//   area         logical size of the element (drop bounds plus any margin)
//   outline      half-size of the drop's outline (a, b)
//   content      half-size of the app (the inner superellipse)
//   n            superellipse exponent (2 = oval, 12 = puddle)
//   px           one physical pixel in logical units, for anti-aliasing
//   offset       where the drop's centre sits relative to the element's centre

precision highp float;

varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec2 area;
uniform vec2 outline;
uniform vec2 content;
uniform float n;
uniform float px;
uniform vec2 offset;

// The app's soft edge: FEATHER ring widths wide, reaching FEATHER_OUT of
// that out past the app's shape.
#define FEATHER 0.6
#define FEATHER_OUT 0.0

vec2 pos() {
    return (v_coords - 0.5) * area - offset;
}

// Signed distance (approximate, in logical px) to the superellipse
// |x/a|^n + |y/b|^n = 1 with half-size (a, b). Negative inside.
float shape_distance(vec2 p, vec2 half_size) {
    vec2 q = max(abs(p) / half_size, vec2(1e-4));
    vec2 qn = pow(q, vec2(n));
    float r = pow(qn.x + qn.y, 1.0 / n);
    // Gradient of r, to turn "how far out in r" into pixels.
    vec2 g = pow(q, vec2(n - 1.0)) / half_size * pow(r, 1.0 - n);
    return (r - 1.0) / max(length(g), 1e-4);
}

// Distance to the drop's outline (the outer edge of the water).
float drop_distance(vec2 p) {
    return shape_distance(p, outline);
}

// Distance to the edge of the app (the inner superellipse).
float app_distance(vec2 p) {
    return shape_distance(p, content);
}

// 1.0 over the app, 0.0 outside it, with a one-pixel soft edge.
float in_content(vec2 p) {
    return clamp(0.5 - app_distance(p) / px, 0.0, 1.0);
}

// Width of the water ring.
float ring_width() {
    return max(min(outline.x - content.x, outline.y - content.y), 2.0 * px);
}

// How much of the app shows: it fades into the water over a band at its
// edge, ending exactly at its shape (past that there may be no pixels), so there is no line
// where the app stops. Must match clip.frag.
float app_fade(vec2 p) {
    float f = max(ring_width() * FEATHER, px);
    return 1.0 - smoothstep(-f, f * FEATHER_OUT, app_distance(p));
}

vec4 finish(vec4 premultiplied) {
    vec4 c = premultiplied * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) c = vec4(0.0, 0.2, 0.0, 0.2) + c * 0.8;
#endif
    return c;
}
