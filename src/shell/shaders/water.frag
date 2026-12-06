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
    float band = max(min(outline.x - content.x, outline.y - content.y), 2.0 * px);
    float depth = clamp(-d / band, 0.0, 1.0);

    // The lens: dark at the rim, brightening toward the app.
    float shade = mix(0.70, 0.95, smoothstep(0.0, 1.0, depth));
    // A thin bright line right at the edge, where the surface turns.
    shade += 0.07 * (1.0 - smoothstep(0.0, 1.5 * px, -d)) * step(-d, 1.5 * px);

    // Caustic: light focused through the drop lands on the far side
    // (bottom right), in the middle of the ring.
    vec2 dir = normalize(p / outline + vec2(1e-5));
    float far = clamp(dot(dir, normalize(vec2(0.55, 0.85))), 0.0, 1.0);
    float ring = exp(-pow((depth - 0.5) / 0.3, 2.0));
    shade += 0.14 * pow(far, 1.5) * ring;

    // The near side (top left) is a little darker: the lens bends light away.
    float near = clamp(dot(dir, normalize(vec2(-0.55, -0.85))), 0.0, 1.0);
    shade -= 0.05 * near * (1.0 - depth);

    // A soft contact shadow where the water meets the app.
    float dc = max(app_distance(p), 0.0);
    shade -= 0.10 * exp(-dc / max(band * 0.25, px));

    float cover = clamp(0.5 - d / px, 0.0, 1.0);
    vec4 water = vec4(vec3(clamp(shade, 0.0, 1.0)), 1.0) * cover;
    vec4 under = vec4(0.0, 0.0, 0.0, shadow) * (1.0 - cover);
    gl_FragColor = finish(water + under);
}
