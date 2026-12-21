#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aQuad;
layout(location = 1) in vec4 aMarkGeom; // (s.x, s.y, zCam, rad)
layout(location = 2) in vec4 aMarkCol;  // (col.r, col.g, col.b, plusFlag)

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

out vec2 vLocal;
flat out vec4 vColorPlus;
flat out float vRad;

void main() {
  float px1 = 1.0 / max(uSize.y, 1.0);
  float rad = aMarkGeom.w;
  float halfSize = (aMarkCol.w > 0.5) ? (rad * 1.7 + px1 * 1.25) : (rad + px1 * 0.75);
  vLocal = aQuad * halfSize;
  vColorPlus = aMarkCol;
  vRad = rad;
  vec2 pxP = aMarkGeom.xy + vLocal;
  gl_Position = armProjectScreenPoint(pxP, aMarkGeom.z);
}
