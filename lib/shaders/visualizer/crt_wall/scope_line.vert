#version 460 core
#define RV_VERTEX_SHADER 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec4 aSeg;
layout(location = 2) in vec4 aMeta;

out vec2 vLocal;
flat out vec3 vSegParams;

void main() {
  vec2 p0 = aSeg.xy;
  vec2 p1 = aSeg.zw;
  vec2 d = p1 - p0;
  float len = length(d);
  vec2 t = (len > 1e-6) ? (d / len) : vec2(1.0, 0.0);
  vec2 n = vec2(-t.y, t.x);
  float pad = aMeta.y;

  float u = (aCorner.x < 0.0) ? -pad : (len + pad);
  float v = aCorner.y * pad;
  vec2 aPos = p0 + t * u + n * v;

  float ndcX = 0.5 * aPos.x + 0.5 * aMeta.x;
  float ndcY = -aPos.y;
  gl_Position = vec4(ndcX, ndcY, 0.0, 1.0);

  vLocal = vec2(u, v);
  vSegParams = vec3(len, aMeta.z, aMeta.x);
}
