#version 460 core
#define RV_VERTEX_SHADER 1
#include "../prelude.glsl"

layout(location = 0) in vec2 aSeg;     // (u in [0, 1], side in {-1, +1})
layout(location = 1) in vec4 aRingX;   // (rx.xyz, rMid)
layout(location = 2) in vec4 aRingY;   // (ry.xyz, amp)
layout(location = 3) in vec4 aRingZ;   // (rz.xyz, farPx)
layout(location = 4) in vec4 aRingCol; // (colBase.rgb, 0.0)

uniform vec2 uSize;
uniform sampler2D uState;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

flat out vec4 vRingX;
flat out vec4 vRingY;
flat out vec4 vRingZ;
flat out vec4 vRingCol;

void main() {
  float ang = aSeg.x * 6.2831853;
  vec3 outVec = aRingX.xyz * cos(ang) + aRingY.xyz * sin(ang);
  float amp = aRingY.w;
  float lift = (amp >= 0.001) ? (amp * roundSpectrum(aSeg.x)) : 0.0;
  float rCenter = aRingX.w + lift;
  vec3 pCenter = CENTRE + outVec * rCenter;
  vec3 rel = pCenter - CAM_POS;
  float dist = length(rel);
  vec3 dEst = rel / max(dist, 1e-4);
  float pxWorld = dist / max(CAM_FOCAL * uSize.y, 1.0);
  float pad = clamp(aRingZ.w * pxWorld / max(abs(dot(dEst, aRingZ.xyz)), 0.05), 0.05, 1.02);
  vec3 worldPos = CENTRE + outVec * max(rCenter + aSeg.y * pad, 0.02);

  vRingX = aRingX;
  vRingY = aRingY;
  vRingZ = aRingZ;
  vRingCol = aRingCol;
  gl_Position = armProjectWorld(worldPos);
}
