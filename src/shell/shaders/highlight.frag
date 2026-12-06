// Over the app: the specular highlight where the water's surface catches the
// light, top left of the ring, plus a faint sheen that runs onto the app's
// edge so app and water read as one drop.

void main() {
    vec2 p = pos();
    float inside = clamp(0.5 - drop_distance(p) / px, 0.0, 1.0);

    // On the ring, up and to the left, hugging the rim.
    float band = max(min(outline.x - content.x, outline.y - content.y), 1.0);
    vec2 dir = normalize(p / outline + vec2(1e-5));
    float toward = clamp(dot(dir, normalize(vec2(-0.55, -0.85))), 0.0, 1.0);
    float along = pow(toward, 6.0);
    float d = -drop_distance(p);
    float across = exp(-pow((d - band * 0.45) / max(band * 0.28, px), 2.0));
    float glow = 0.75 * along * across * (1.0 - in_content(p));

    // A faint sheen just inside the app's edge, on the same side.
    float a_in = -app_distance(p);
    float sheen = 0.10 * pow(toward, 4.0) * exp(-max(a_in, 0.0) / max(band * 0.25, px)) * in_content(p);

    float a = clamp(glow + sheen, 0.0, 1.0) * inside;
    gl_FragColor = finish(vec4(a, a, a, a));
}
