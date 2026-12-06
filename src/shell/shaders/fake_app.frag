// A stand-in app for offscreen scenes and tests: flat grey, clipped to the
// drop like a real app.

uniform float grey;

void main() {
    float a = in_content(pos());
    gl_FragColor = finish(vec4(vec3(grey), 1.0) * a);
}
