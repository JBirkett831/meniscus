// A bead: an app put away. A small dark glass sphere with a soft shadow and
// the same top-left light as the drops. Black, white and grey only.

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

    // The glass: near black, lighter toward the bottom right where light
    // comes through, with a crisp highlight up and to the left.
    vec2 q = p / radius;
    float through = clamp(dot(q, normalize(vec2(0.55, 0.85))), 0.0, 1.0);
    float shade = 0.10 + 0.22 * through * through;
    float spot = 1.0 - smoothstep(0.0, 0.32, length(q - vec2(-0.35, -0.42)));
    shade = mix(shade, 0.95, spot * 0.85);
    // A slightly darker rim.
    shade *= mix(1.0, 0.75, smoothstep(0.6, 1.0, length(q)));

    float cover = clamp(0.5 - d / px, 0.0, 1.0);
    vec4 glass = vec4(vec3(shade), 1.0) * cover;
    vec4 under = vec4(0.0, 0.0, 0.0, shadow) * (1.0 - cover);
    vec4 color = (glass + under) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
