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

layout(location = 0) in vec3 aLocalPos;
layout(location = 1) in vec3 aLocalNorm;
// (center.xyz, span_x)
layout(location = 2) in vec4 aInst0;
// (size.xyz, s)
layout(location = 3) in vec4 aInst1;

out vec3 vWorldPos;
flat out vec3 vNorm;
// (span_x, s, bb_y0, bb_y1)
flat out vec4 vMeta;
// (z0, w, 0, 0)
flat out vec2 vSpan;

void main() {
  vec3 worldPos = aInst0.xyz + aLocalPos * aInst1.xyz;
  vWorldPos = worldPos;
  vNorm = aLocalNorm;
  float y0 = aInst0.y - 0.5 * aInst1.y;
  float y1 = aInst0.y + 0.5 * aInst1.y;
  vMeta = vec4(aInst0.w, aInst1.w, y0, y1);
  vSpan = vec2(aInst0.z - 0.5 * aInst1.z, aInst1.z);
  gl_Position = nsProjectWorld(worldPos);
}
