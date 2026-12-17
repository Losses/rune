#version 460 core
#define RV_NO_STATE 1
#define RV_VERTEX_SHADER 1
#include "../prelude_vert.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"
#include "vert_common.glsl"

layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in vec4 aRow0;
layout(location = 3) in vec4 aRow1;
layout(location = 4) in vec4 aRow2;
layout(location = 5) in vec4 aMeta; // (slot_i, 0, 0, 0)

out vec3 vWorldPos;
flat out vec3 vWorldN;
flat out float vSlotI;

void main() {
  vec3 worldPos = vec3(
    dot(aRow0.xyz, aPos) + aRow0.w,
    dot(aRow1.xyz, aPos) + aRow1.w,
    dot(aRow2.xyz, aPos) + aRow2.w
  );
  vec3 worldN = normalize(vec3(
    dot(aRow0.xyz, aNormal),
    dot(aRow1.xyz, aNormal),
    dot(aRow2.xyz, aNormal)
  ));

  vWorldPos = worldPos;
  vWorldN = worldN;
  vSlotI = aMeta.x;
  gl_Position = tsProjectWorld(worldPos);
}
