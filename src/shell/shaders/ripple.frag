// A ring spreading on the page: where a drop landed, or where one dried.
// A thin grey line with a soft inner edge, as strong as `strength`.

precision highp float;

varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec2 area;
uniform vec2 centre;
uniform float radius;
uniform float strength;
uniform float px;

void main() {
    vec2 p = v_coords * area - centre;
    float d = length(p) - radius;
    // A crisp line, plus a faint wash just inside it.
    float line = clamp(1.0 - abs(d) / (1.2 + px), 0.0, 1.0);
    float wash = 0.35 * (1.0 - smoothstep(0.0, 10.0, -d)) * step(d, 0.0);
    float a = strength * clamp(line + wash, 0.0, 1.0);
    vec4 color = vec4(0.0, 0.0, 0.0, a) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
