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

// (f in [0, 1], side in {-1, +1})
layout(location = 0) in vec2 aSeg;
// (x0, y0, z0, 0)
layout(location = 1) in vec4 aInst0;

flat out vec3 vWire;

void main() {
  float x0 = aInst0.x;
  float y0 = aInst0.y;
  float z0 = aInst0.z;
  float f = aSeg.x;
  float side = aSeg.y;

  float z = z0 + f * (2.0 * UNIT);
  float w = 2.0 * f - 1.0;
  float y = y0 - 0.5 * (1.0 - w * w);
  vec3 worldCenter = vec3(x0, y, z);

  // Tangent along +Z: dy/dz = 2 * w / (2 * UNIT) = w / UNIT.
  vec3 tWorld = normalize(vec3(0.0, w / UNIT, 1.0));
  vec4 clip0 = nsProjectWorld(worldCenter);
  vec4 clip1 = nsProjectWorld(worldCenter + tWorld * 0.25);

  vec2 ndc0 = clip0.xy / max(abs(clip0.w), 1e-4);
  vec2 ndc1 = clip1.xy / max(abs(clip1.w), 1e-4);
  vec2 dScreen = (ndc1 - ndc0) * uSize;
  float dLen = length(dScreen);
  vec2 nScreen = (dLen > 1e-4) ? (vec2(-dScreen.y, dScreen.x) / dLen) : vec2(0.0, 1.0);

  // Expand by at least 2.5 pixels (or world radius 0.015 + 1.5px) so AA footprint is never clipped.
  float dist = length(worldCenter - uHead[0].xyz);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float halfPx = max(2.5, 0.015 / max(dist * pix, 1e-5) + 1.5);
  clip0.xy += side * nScreen * (2.0 * halfPx / max(uSize, vec2(1.0))) * max(clip0.w, 0.05);

  vWire = vec3(x0, y0, z0);
  gl_Position = clip0;
}
