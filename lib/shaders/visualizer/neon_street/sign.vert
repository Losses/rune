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
// (x_min, y_min, z, width_x)
layout(location = 1) in vec4 aInst0;
// (n, s, height_y, wall_x)
layout(location = 2) in vec4 aInst1;

out vec3 vWorldPos;
flat out vec4 vMeta;

void main() {
  vec3 worldPos = vec3(
    aInst0.x + aQuadPos.x * aInst0.w,
    aInst0.y + aQuadPos.y * aInst1.z,
    aInst0.z
  );
  vWorldPos = worldPos;
  vMeta = vec4(aInst1.x, aInst1.y, aInst1.w, 0.0);
  gl_Position = nsProjectWorld(worldPos);
}
