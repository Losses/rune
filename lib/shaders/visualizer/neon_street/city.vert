#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude_vert.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "vert_common.glsl"

layout(location = 0) in vec2 aQuadPos;
// (origin.xyz, kind: 1=X-wall, 2=Z-wall, 3=Y-roof)
layout(location = 1) in vec4 aInst0;
// (du.xyz, col_i)
layout(location = 2) in vec4 aInst1;
// (dv.xyz, row_n)
layout(location = 3) in vec4 aInst2;

out vec3 vWorldPos;
flat out vec4 vMeta;

void main() {
  vec3 worldPos = aInst0.xyz + aQuadPos.x * aInst1.xyz + aQuadPos.y * aInst2.xyz;
  vWorldPos = worldPos;
  float hb = (aInst0.w > 2.5) ? aInst0.y : aInst2.y;
  vMeta = vec4(aInst1.w, aInst2.w, aInst0.w, hb);
  gl_Position = nsProjectWorld(worldPos);
}
