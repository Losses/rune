#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;
#ifndef RV_T0
layout(location = 1) out vec4 fragDepth;
#endif

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uState;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec3 vWorldPos;
flat in vec3 vNorm;
flat in vec4 vMeta;
flat in vec2 vSpan;

vec3 nsBigScreenBB(vec2 id, float x, float y, float w, float h, float aa, float stChanges, float stRingTime, float stRingGap, float stScroll, float stDistrict, float stDark) {
  float mode = floor(nsH21(id + vec2(floor(stChanges / 16.0), 4.2)) * 3.0);
  vec2 uv = vec2(x / w, y / h);
  vec3 nc = nsNeon(nsH21(id + 4.7), stDistrict);
  vec3 nc2 = nsNeon(nsH21(id + 8.8), stDistrict);
  vec3 c;
  if (mode < 1.0) {
    float bars = 24.0;
    float b = floor(uv.x * bars);
    float level = rvReadSpectrum(0.05 + 0.8 * (b + 0.5) / bars);
    float up = 1.0 - uv.y;
    c = mix(nc, nc2, up) * step(up, level * level * 1.3) * rv_band(fract(uv.x * bars), 0.1, 0.9, aa * bars / w);
  } else if (mode < 2.0) {
    float r = length((uv - 0.5) * vec2(w / h, 1.0));
    float since = uTimeInfo.x - stRingTime;
    float audible = rvReadInput(14.0);
    float ring = (exp(-abs(r - since * 1.2) * 18.0) + 0.5 * exp(-abs(r - (since + stRingGap) * 1.2) * 18.0)) * audible;
    c = mix(nc, nc2, smoothstep(0.0, 0.8, r)) * ring + nc2 * 0.05;
  } else {
    float band = fract(uv.x * 3.0 + uv.y * 1.5 - stScroll * 0.25);
    c = mix(nc, nc2, step(0.5, band)) * (0.3 + 0.7 * smoothstep(0.5, 0.0, abs(band - 0.5)));
  }
  float cell = 0.1;
  float px = rv_band(fract(x / cell), 0.1, 0.9, aa / cell) * rv_band(fract(y / cell), 0.1, 0.9, aa / cell);
  float pixels = mix(px, 0.8, smoothstep(0.3, 1.0, aa / cell));
  return vec3(0.004) + c * 1.8 * nsGlowNow() * pixels * nsSignLit(id, stDark);
}

void main() {
  float spanX = vMeta.x;
  float s = vMeta.y;
  float bbY0 = vMeta.z;
  float bbY1 = vMeta.w;
  float z0 = vSpan.x;
  float w = vSpan.y;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;

  vec3 col;
  if (vNorm.x * s < -0.5) {
    float along = (s > 0.0) ? (w - (vWorldPos.z - z0)) : (vWorldPos.z - z0);
    float aa = dist * pix / max(abs(dn.x), 0.08);
    col = nsBigScreenBB(
      vec2(spanX, s) + 0.71,
      along,
      bbY1 - vWorldPos.y,
      w,
      bbY1 - bbY0,
      aa,
      uHead[3].z,
      uHead[2].x,
      uHead[2].y,
      uHead[2].w,
      uHead[3].w,
      uHead[3].y
    );
  } else {
    col = vec3(0.015, 0.015, 0.018);
  }

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
