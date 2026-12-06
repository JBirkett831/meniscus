// Over the app: the specular highlight on the water, top left of the top
// band. Never covers the app's own rectangle.

void main() {
    vec2 p = pos();
    float d = drop_distance(p);
    float inside = clamp(0.5 - d / px, 0.0, 1.0);

    // In the top band, left of the middle, hugging the rim.
    float band_top = max(outline.y - content.y, 1.0);
    vec2 spot = vec2(-0.34 * outline.x, -(content.y + band_top * 0.48));
    vec2 radius = vec2(max(outline.x * 0.30, 3.0), max(band_top * 0.30, 1.5));
    float k = length((p - spot) / radius);
    // A bright core with a soft falloff.
    float glow = 0.55 * (1.0 - smoothstep(0.0, 1.0, k)) + 0.45 * (1.0 - smoothstep(0.0, 0.35, k));

    float a = clamp(glow, 0.0, 1.0) * inside * (1.0 - in_content(p));
    gl_FragColor = finish(vec4(a, a, a, a));
}
