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
// (kind, height_y, p0, p1)
layout(location = 2) in vec4 aInst1;
// (p2, p3, p4, p5)
layout(location = 3) in vec4 aInst2;

out vec3 vWorldPos;
// (kind, p0, p1, p2)
flat out vec4 vMeta0;
// (p3, p4, p5, 0)
flat out vec4 vMeta1;

void main() {
  vec3 worldPos = vec3(
    aInst0.x + aQuadPos.x * aInst0.w,
    aInst0.y + aQuadPos.y * aInst1.y,
    aInst0.z
  );
  vWorldPos = worldPos;
  vMeta0 = vec4(aInst1.x, aInst1.z, aInst1.w, aInst2.x);
  vMeta1 = vec4(aInst2.y, aInst2.z, aInst2.w, 0.0);
  gl_Position = nsProjectWorld(worldPos);
}
