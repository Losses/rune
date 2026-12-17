#version 460 core
#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) in vec3 aPos;

uniform vec2 uSize;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

void main() {
  float planetR = rvReadParam(22.0) * (0.82 + 0.35 * clamp(uHead[0].x - 1.0, 0.0, 0.8));
  gl_Position = armProjectWorld(aPos * planetR);
}
