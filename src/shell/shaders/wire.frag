// A wire: a thin black thread hanging between two drops, as a quadratic
// Bézier p0 -> c -> p1 in logical px from the element's top-left corner.

precision highp float;

varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec2 area;
uniform vec2 p0;
uniform vec2 c;
uniform vec2 p1;
uniform float width;
uniform float px;

float segment(vec2 p, vec2 a, vec2 b) {
    vec2 ab = b - a;
    float t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    return length(p - (a + t * ab));
}

void main() {
    vec2 p = v_coords * area;
    float d = 1e9;
    vec2 prev = p0;
    for (int i = 1; i <= 12; i++) {
        float t = float(i) / 12.0;
        float u = 1.0 - t;
        vec2 q = u * u * p0 + 2.0 * u * t * c + t * t * p1;
        d = min(d, segment(p, prev, q));
        prev = q;
    }
    float cover = clamp((width * 0.5 - d) / px + 0.5, 0.0, 1.0);
    vec4 color = vec4(0.0, 0.0, 0.0, 0.75 * cover) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
