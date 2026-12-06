// The half-ring: a white band around the bottom-left corner with the same
// water rim as the drops, a soft shadow, and a grey pill behind the picked
// row. Coordinates: logical px from the page's bottom-left corner, y up.

precision highp float;

varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec2 area;
uniform float inner;
uniform float outer;
uniform vec4 pill;   // x, y (bottom-left, y up), width, height
uniform float px;

float band_distance(vec2 p) {
    float r = length(p);
    // Negative inside the band.
    return max(inner - r, r - outer);
}

void main() {
    // v_coords has y down from the element's top; the element's bottom-left
    // is the page corner.
    vec2 p = vec2(v_coords.x * area.x, (1.0 - v_coords.y) * area.y);
    float d = band_distance(p);
    float cover = clamp(0.5 - d / px, 0.0, 1.0);

    // Soft shadow outside the band, falling to the lower right.
    float ds = band_distance(p - vec2(4.0, -6.0));
    float shadow = 0.16 * (1.0 - smoothstep(-6.0, 22.0, ds));

    // White water, darker toward both rims, brighter just inside.
    float depth = clamp(-d / 26.0, 0.0, 1.0);
    float shade = mix(0.80, 0.975, smoothstep(0.0, 1.0, depth));
    shade += 0.05 * (1.0 - smoothstep(0.0, 1.5 * px, -d)) * step(-d, 1.5 * px);

    // The picked row.
    vec2 c = pill.xy + pill.zw * 0.5;
    vec2 q = abs(p - c) - pill.zw * 0.5 + vec2(pill.w * 0.5);
    float dp = length(max(q, 0.0)) - pill.w * 0.5;
    float in_pill = clamp(0.5 - dp / px, 0.0, 1.0) * step(1.0, pill.z);
    shade = mix(shade, 0.86, in_pill);

    vec4 band = vec4(vec3(shade), 1.0) * cover;
    vec4 under = vec4(0.0, 0.0, 0.0, shadow) * (1.0 - cover);
    vec4 color = (band + under) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0) color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
