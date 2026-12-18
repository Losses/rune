#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec3 aPos;
layout(location = 1) in vec4 aInstPos; // (pos.xyz, sz)
layout(location = 2) in vec4 aInstRx;  // (rx.xyz, sc.w)
layout(location = 3) in vec4 aInstRy;  // (ry.xyz, 0.0)
layout(location = 4) in vec4 aInstRz;  // (rz.xyz, glyphK)

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

out vec3 vWorldRel;
flat out vec3 vRo;
flat out vec3 vRx;
flat out vec3 vRy;
flat out vec3 vRz;
flat out vec4 vMeta; // (sz, invW, sc.w, glyphK)

void main() {
  float sz = aInstPos.w;
  float invW = 1.0 / max(sz, 1e-4);
  vec3 worldPos = aInstPos.xyz
    + (aInstRx.xyz * aPos.x + aInstRy.xyz * aPos.y + aInstRz.xyz * aPos.z) * sz;
  vWorldRel = worldPos - CAM_POS;
  vec3 relCam = CAM_POS - aInstPos.xyz;
  vRo = vec3(dot(relCam, aInstRx.xyz), dot(relCam, aInstRy.xyz), dot(relCam, aInstRz.xyz)) * invW;
  vRx = aInstRx.xyz;
  vRy = aInstRy.xyz;
  vRz = aInstRz.xyz;
  vMeta = vec4(sz, invW, aInstRx.w, aInstRz.w);
  gl_Position = etProjectWorld(worldPos);
}
