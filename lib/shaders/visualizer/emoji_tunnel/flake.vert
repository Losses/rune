#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in vec4 aInstPos; // (pos.xyz, sz)
layout(location = 3) in vec4 aInstRx;  // (rx.xyz, rx.w)
layout(location = 4) in vec4 aInstRy;  // (ry.xyz, ry.w)
layout(location = 5) in vec4 aInstRz;  // (rz.xyz, rz.w)

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

out vec3 vWorldRel;
flat out vec3 vWorldNormal;
flat out vec3 vLeafCol;

void main() {
  vec3 worldPos = aInstPos.xyz
    + (aInstRx.xyz * aPos.x + aInstRy.xyz * aPos.y + aInstRz.xyz * aPos.z) * aInstPos.w;
  vWorldRel = worldPos - CAM_POS;
  vWorldNormal = normalize(aInstRx.xyz * aNormal.x + aInstRy.xyz * aNormal.y + aInstRz.xyz * aNormal.z);
  float leafIdx = floor(aInstRy.w / 8.0);
  vLeafCol = (leafIdx > 0.5) ? stCol(16) : stCol(15);
  gl_Position = etProjectWorld(worldPos);
}
