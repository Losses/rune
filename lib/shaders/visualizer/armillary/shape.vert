#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aQuad;
layout(location = 1) in vec4 aScr; // (cx, cy, rad, sDepth)
layout(location = 2) in vec4 aPos; // (pos.xyz, size)
layout(location = 3) in vec4 aN;   // (nn.xyz, sides)
layout(location = 4) in vec4 aU;   // (uAxis.xyz, lit)
layout(location = 5) in vec4 aCol; // (color.rgb, 0.0)

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

flat out vec4 vPos;
flat out vec4 vN;
flat out vec4 vU;
flat out vec4 vCol;

void main() {
  vPos = aPos;
  vN = aN;
  vU = aU;
  vCol = aCol;
  vec2 pxP = aScr.xy + aQuad * aScr.z;
  gl_Position = armProjectScreenPoint(pxP, aScr.w);
}
