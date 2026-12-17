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

const float HALF = 3.6;

float nsH21(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

in vec3 vWorldPos;
flat in vec4 vMeta;
flat in vec3 vCol;

void main() {
  float m = vMeta.x;
  float yBase = vMeta.y;
  float stSway = uHead[2].z;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;
  float footprint = dist * pix;

  float x1 = vWorldPos.x / HALF;
  float wireY = yBase - 0.55 * (1.0 - x1 * x1);
  float wire = smoothstep(0.012 + footprint, 0.0, abs(vWorldPos.y - wireY))
    * min(0.012 / (0.012 + footprint), 1.0) * 2.0;

  float k = floor(vWorldPos.x / 0.72 + 0.5);
  float a = stSway * mix(0.7, 1.15, nsH21(vec2(m, k) + 6.1));
  float sa = sin(a);
  float ca = cos(a);
  float kx = k * 0.72;
  float kx1 = kx / HALF;
  vec2 top = vec2(kx, yBase - 0.55 * (1.0 - kx1 * kx1));
  vec2 c = top + vec2(sa, -ca) * 0.24;
  vec2 dp = vWorldPos.xy - c;
  vec2 q = vec2(ca * dp.x + sa * dp.y, -sa * dp.x + ca * dp.y) / vec2(0.15, 0.21);
  float r = length(q);
  float aa = footprint / 0.15;
  float lantern = smoothstep(1.0 + aa, 1.0 - aa, r) * step(abs(kx), HALF - 0.4);

  float alpha = max(lantern, min(wire, 1.0) * 0.9);
  vec3 colour = vCol * (1.3 - 0.6 * r * r) * (0.75 + 0.25 * cos(q.y * 9.0));
  vec3 outHdr = colour * lantern + vec3(0.01, 0.008, 0.012);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec3 enc = rvEncodeHdr(outHdr + keepUniforms).rgb;
  fragColor = vec4(enc, alpha);
}
