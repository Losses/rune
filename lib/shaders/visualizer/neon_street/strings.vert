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
// (m, z, y_base, 0)
layout(location = 1) in vec4 aInst0;
// (lantern_col.rgb, 0)
layout(location = 2) in vec4 aInst1;

out vec3 vWorldPos;
flat out vec4 vMeta;
flat out vec3 vCol;

void main() {
  float m = aInst0.x;
  float z = aInst0.y;
  float yBase = aInst0.z;
  float x = mix(-HALF, HALF, aQuadPos.x);
  // Conservative vertical band covering wire sag (0.55) + hanging lantern (0.24 + 0.25) + AA margin.
  float yMin = yBase - 1.35;
  float yMax = yBase + 0.35;
  float y = mix(yMin, yMax, aQuadPos.y);
  vec3 worldPos = vec3(x, y, z);
  vWorldPos = worldPos;
  vMeta = vec4(m, yBase, 0.0, 0.0);
  vCol = aInst1.rgb;
  gl_Position = nsProjectWorld(worldPos);
}
