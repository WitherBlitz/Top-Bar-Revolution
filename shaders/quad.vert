#version 450
layout(push_constant) uniform Push { vec2 size; vec2 atlas; };
layout(location = 0) in vec4 rect;
layout(location = 1) in vec4 uv;
layout(location = 2) in vec4 fill;
layout(location = 3) in vec4 edge;
layout(location = 4) in vec3 shape; // radius, border, kind
layout(location = 0) out vec2 at;
layout(location = 1) out vec2 tex;
layout(location = 2) flat out vec2 half_size;
layout(location = 3) flat out vec4 o_fill;
layout(location = 4) flat out vec4 o_edge;
layout(location = 5) flat out vec3 o_shape;
void main() {
    vec2 c = vec2(gl_VertexIndex & 1, gl_VertexIndex >> 1);
    float pad = shape.z < 0.5 ? 1.0 : 0.0; // room for the soft edge of a shape
    vec2 p = rect.xy - pad + c * (rect.zw + 2.0 * pad);
    half_size = rect.zw * 0.5;
    at = p - rect.xy - half_size;
    tex = (uv.xy + c * uv.zw) / atlas;
    o_fill = fill; o_edge = edge; o_shape = shape;
    gl_Position = vec4(p / size * 2.0 - 1.0, 0.0, 1.0);
}
