// Under the app: the drop's cast shadow and its ring of water.
// Light comes from the top left. Black, white and grey only.

uniform float shadow_offset;
uniform float shadow_blur;

void main() {
    vec2 p = pos();
    float d = drop_distance(p);

    // Soft shadow cast on the page, a little below the drop.
    float ds = drop_distance(p - vec2(0.0, shadow_offset));
    float shadow = 0.20 * (1.0 - smoothstep(-shadow_blur * 0.6, shadow_blur, ds));

    // How far across the ring we are: 0 at the rim, 1 where the app starts.
    float band = ring_width();
    float depth = clamp(-d / band, 0.0, 1.0);

    // The ring is glass: see-through, the app shows blurred through it (see
    // clip.frag). Here only a faint grey tint, deepest at the rim and gone
    // by the app, and a thin rim line so the drop keeps its edge.
    float tint = mix(0.18, 0.0, smoothstep(0.0, 1.0, depth));
    float line = 0.30 * (1.0 - smoothstep(0.0, 1.0 * px, -d - 0.5 * px));
    // Light focused through the drop brightens the far (bottom right) side
    // a little; the near side stays darker.
    vec2 dir = normalize(p / outline + vec2(1e-5));
    float far = clamp(dot(dir, normalize(vec2(0.55, 0.85))), 0.0, 1.0);
    tint *= 1.0 - 0.6 * pow(far, 1.5);
    float a = clamp(tint + line, 0.0, 1.0);

    float cover = clamp(0.5 - d / px, 0.0, 1.0);
    vec4 water = vec4(vec3(0.45 * a), a) * cover;
    vec4 under = vec4(0.0, 0.0, 0.0, shadow) * (1.0 - cover);
    gl_FragColor = finish(water + under);
}
