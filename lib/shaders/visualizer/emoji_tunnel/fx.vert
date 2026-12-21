#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aQuad;
layout(location = 1) in vec4 aScr;   // (cx, cy, rad, zCam)
layout(location = 2) in vec4 aStyle; // (isLight, scale, cos(tilt), sin(tilt))

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

out vec2 vQ;
flat out float vIsLight;
flat out vec4 vStyle;
flat out vec3 vTintScale;

void main() {
  vQ = aQuad;
  vIsLight = aStyle.x;
  vStyle = aStyle;
  vTintScale = stCol(11) * aStyle.y;
  vec2 pxP = aScr.xy + aQuad * aScr.z;
  gl_Position = etProjectScreenPoint(pxP, aScr.w);
}
