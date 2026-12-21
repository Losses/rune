#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aQuad;

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

void main() {
  vec3 v = CENTRE - CAM_POS;
  float zc = dot(v, CAM_FWD);
  if (zc < 0.5) {
    gl_Position = vec4(0.0, 0.0, 2.0, 1.0);
    return;
  }
  float px1 = 1.0 / max(uSize.y, 1.0);
  float focal = CAM_FOCAL;
  vec2 s0 = floor(focal * vec2(dot(v, CAM_RIGHT), dot(v, CAM_UP)) / zc / px1 + 0.5) * px1;
  float planetParam = rvReadParam(22.0);
  float textRows = max(rvReadParam(23.0), 1.0);
  float big = planetParam * (0.82 + 0.35 * clamp(uHead[0].x - 1.0, 0.0, 0.8));
  float rs = focal * big / zc;
  float cellY = 2.0 * (focal * planetParam / zc) / textRows;
  float maxR = rs + cellY * 2.0 + px1 * 2.0;

  vec2 pxP = s0 + aQuad * maxR;
  float aspect = uSize.x / max(uSize.y, 1.0);
  gl_Position = vec4(2.0 * pxP.x / aspect, -2.0 * pxP.y, 0.0, 1.0);
}
