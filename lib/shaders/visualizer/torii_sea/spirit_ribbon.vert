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

layout(location = 0) in vec2 aCorner;
layout(location = 1) in vec4 aTriAB;
layout(location = 2) in vec4 aTriCZ;
layout(location = 3) in vec4 aAgeZ;
layout(location = 4) in vec4 aNormalPresent;
layout(location = 5) in vec4 aLive;

flat out vec4 vTriAB;
flat out vec4 vTriCZ;
flat out vec4 vAgeZ;
flat out vec4 vNormalPresent;
flat out vec4 vLive;

void main() {
  vec2 a = aTriAB.xy;
  vec2 b = aTriAB.zw;
  vec2 c = aTriCZ.xy;
  float za = max(aTriCZ.z, 0.1);
  float zb = max(aTriCZ.w, 0.1);
  float zc = max(aAgeZ.x, 0.1);

  float pix = 1.0 / max(uSize.y, 1.0);
  vec2 lo = min(min(a, b), c) - vec2(pix);
  vec2 hi = max(max(a, b), c) + vec2(pix);
  vec2 cornerPx = mix(lo, hi, aCorner);

  float area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
  float minZ = min(za, min(zb, zc));
  float maxZ = max(za, max(zb, zc));
  float zCorner = minZ;
  if (abs(area) > 1e-9) {
    float w0 = ((b.x - cornerPx.x) * (c.y - cornerPx.y) - (b.y - cornerPx.y) * (c.x - cornerPx.x)) / area;
    float w1 = ((c.x - cornerPx.x) * (a.y - cornerPx.y) - (c.y - cornerPx.y) * (a.x - cornerPx.x)) / area;
    float w2 = 1.0 - w0 - w1;
    float invZ = w0 / za + w1 / zb + w2 / zc;
    if (invZ > 1e-6) {
      zCorner = clamp(1.0 / invZ, minZ, maxZ);
    }
  }

  vTriAB = aTriAB;
  vTriCZ = aTriCZ;
  vAgeZ = aAgeZ;
  vNormalPresent = aNormalPresent;
  vLive = aLive;
  gl_Position = tsProjectScreenPoint(cornerPx, zCorner);
}
