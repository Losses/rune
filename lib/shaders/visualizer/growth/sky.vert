#version 460 core
#define RV_VERTEX_SHADER 1

void main() {
  vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
  gl_Position = vec4(pos, 1.0, 1.0);
}
