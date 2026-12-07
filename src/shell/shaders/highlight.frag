// Over the app: the specular highlight where the water's surface catches
// the light, top left of the ring.

void main() {
    vec2 p = pos();
    float inside = clamp(0.5 - drop_distance(p) / px, 0.0, 1.0);
    float band = ring_width();
    vec2 dir = normalize(p / outline + vec2(1e-5));
    float toward = clamp(dot(dir, normalize(vec2(-0.55, -0.85))), 0.0, 1.0);

    // No veil over the app's edge any more: the glass in clip.frag blurs
    // the app into the ring instead.
    float veil = 0.0;
    float tone = 0.0;

    // The highlight on the ring, up and to the left, hugging the rim.
    float along = pow(toward, 6.0);
    float d = -drop_distance(p);
    float across = exp(-pow((d - band * 0.45) / max(band * 0.28, px), 2.0));
    float glow = 0.75 * along * across * (1.0 - in_content(p));

    // Premultiplied: the veil in water grey, the glow in white on top.
    vec3 rgb = vec3(tone * veil);
    float a = veil;
    rgb = rgb * (1.0 - glow) + vec3(glow);
    a = a * (1.0 - glow) + glow;
    gl_FragColor = finish(vec4(rgb, a) * inside);
}
