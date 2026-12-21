#version 460 core
#define RV_NO_STATE 1
#include "../prelude_min.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_uniforms.glsl"

const float UNIT = 4.5;
const float BLOCK = 9.0;
const float FAR = 180.0;

float nsH21(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

bool nsLanternBlock(float n) {
  return nsH21(vec2(floor(n / BLOCK), 12.1)) < 0.35;
}

// (sideWorldMeters, footprintMeters, distMeters, worldZ)
in vec4 vWireInfo;

void main() {
  float d = abs(vWireInfo.x);
  float footprint = vWireInfo.y;
  float dist = vWireInfo.z;
  float worldZ = vWireInfo.w;

  float cover = 0.0;
  float r = 0.015;
  float limit = r + footprint;
  if (dist > 0.0 && dist <= FAR && d < limit && !nsLanternBlock(floor(worldZ / UNIT))) {
    cover = smoothstep(limit, 0.0, d) * min(2.0 * r / limit, 1.0);
  }

  float keepUniforms = (uSize.x + uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  // Blend mode GL_ZERO, GL_ONE_MINUS_SRC_ALPHA multiplies destination by (1 - alpha).
  // Account for rvEncodeHdr's sqrt curve: sqrt(1 - 0.9 * cover).
  float alpha = clamp(1.0 - sqrt(max(1.0 - 0.9 * cover, 0.0)), 0.0, 1.0);
  fragColor = vec4(0.0, 0.0, 0.0, alpha + keepUniforms);
}
