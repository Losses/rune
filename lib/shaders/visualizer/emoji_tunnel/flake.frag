#version 460 core
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"
#include "material_common.glsl"

in vec3 vWorldRel;
flat in vec3 vWorldNormal;
flat in vec3 vLeafCol;

void main() {
  float t = length(vWorldRel);
  vec3 d = vWorldRel / max(t, 1e-6);
  float far = smoothstep(55.0, 95.0, t);
  vec3 col = shadeMaterial(vLeafCol, vWorldNormal, d, 1.0);
  fragColor = vec4(col, 1.0 - far);
}
