// A bead: an app put away. A small frosted-glass sphere (the frost itself,
// the page blurred, is drawn under this by frost.frag) with a soft shadow,
// a rim, and the same top-left light as the drops. Black, white and grey only.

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
uniform float px;

void main() {
    vec2 p = v_coords * area - centre;
    float d = length(p) - radius;

    // Shadow on the page, a little below.
    float ds = length(p - vec2(0.0, radius * 0.35)) - radius;
    float shadow = 0.28 * (1.0 - smoothstep(-radius * 0.3, radius * 0.9, ds));

    // The glass: see-through, a faint grey that deepens toward the rim
    // and the near (top left) side, a crisp highlight up and to the left,
    // and a thin darker rim line so the bead keeps its edge.
    vec2 q = p / radius;
    float l = length(q);
    float through = clamp(dot(q, normalize(vec2(0.55, 0.85))), 0.0, 1.0);
    float shade = 0.06 + 0.16 * smoothstep(0.45, 1.0, l);
    shade *= 1.0 - 0.6 * pow(through, 1.5);
    float line = 0.35 * (1.0 - smoothstep(0.0, 1.0 * px, -d - 0.5 * px));
    float a = clamp(shade + line, 0.0, 1.0);
    float spot = 1.0 - smoothstep(0.0, 0.30, length(q - vec2(-0.35, -0.42)));
    // Premultiplied: grey tint, then the white highlight over it.
    vec4 glass = vec4(vec3(0.35 * a), a);
    glass = mix(glass, vec4(1.0), spot * 0.8);

    float cover = clamp(0.5 - d / px, 0.0, 1.0);
    glass *= cover;
    vec4 under = vec4(0.0, 0.0, 0.0, shadow) * (1.0 - cover);
    vec4 color = (glass + under) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
