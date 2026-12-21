#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform vec4 uRodBounds; // (rodWidth, yMin, yMax, 0.0)
#include "../state_helpers.glsl"
#include "rast_common.glsl"

layout(location = 0) in vec3 aLocalPos;

out vec3 vWorldPos;

void main() {
  float y = mix(uRodBounds.y, uRodBounds.z, aLocalPos.y * 0.5 + 0.5);
  vec3 worldPos = vec3(aLocalPos.x * uRodBounds.x, y, aLocalPos.z * uRodBounds.x);
  vWorldPos = worldPos;
  gl_Position = grProjectWorld(worldPos);
}
