#version 450
layout(set = 0, binding = 0) uniform sampler2D atlas_tex;
layout(location = 0) in vec2 at;
layout(location = 1) in vec2 tex;
layout(location = 2) flat in vec2 half_size;
layout(location = 3) flat in vec4 fill;
layout(location = 4) flat in vec4 edge;
layout(location = 5) flat in vec3 shape;
layout(location = 0) out vec4 color; // premultiplied
void main() {
    vec4 f = vec4(fill.rgb * fill.a, fill.a);
    if (shape.z > 1.5) { color = texture(atlas_tex, tex) * fill.a; return; }   // icon
    if (shape.z > 0.5) { color = f * texture(atlas_tex, tex).a; return; }      // glyph
    float r = min(shape.x, min(half_size.x, half_size.y));
    vec2 q = abs(at) - half_size + r;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    float cover = clamp(0.5 - d, 0.0, 1.0);
    float inner = shape.y > 0.0 ? clamp(0.5 - d - shape.y, 0.0, 1.0) : 1.0;
    color = mix(vec4(edge.rgb * edge.a, edge.a), f, inner) * cover;
}
