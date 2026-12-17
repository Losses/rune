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
flat in vec4 vMeta0;
flat in vec4 vMeta1;

#ifndef RV_LITE
float nsFigure(vec2 q, float height, float phase, float build) {
  float k = height / 1.7;
  float head = length((q - vec2(0.0, 1.585 * k)) * vec2(1.0, 0.9)) - 0.1 * k;
  float neck = rv_sd_box(q - vec2(0.0, 1.47 * k), vec2(0.04, 0.05) * k);
  float top = 1.43 * k;
  float hem = (0.62 - 0.12 * build) * k;
  float t = sat((top - q.y) / (top - hem));
  float halfWidth = mix(0.2, 0.15 + 0.06 * build, t) * k;
  float coat = max(abs(q.x) - halfWidth, max(q.y - top, hem - q.y));
  float shoulders = length((q - vec2(0.0, 1.36 * k)) / vec2(0.21, 0.09)) * 0.09 * k - 0.09 * k;
  float swing = sin(phase) * 0.11 * k;
  float leg1 = rv_sd_segment(q, vec2(-0.06 * k, hem + 0.05), vec2(-0.06 * k + swing, 0.03)) - 0.05 * k;
  float leg2 = rv_sd_segment(q, vec2(0.06 * k, hem + 0.05), vec2(0.06 * k - swing, 0.03)) - 0.05 * k;
  float arm1 = rv_sd_segment(q, vec2(-0.19 * k, 1.34 * k), vec2(-0.2 * k - swing * 0.4, 0.84 * k)) - 0.045 * k;
  float arm2 = rv_sd_segment(q, vec2(0.19 * k, 1.34 * k), vec2(0.2 * k + swing * 0.4, 0.84 * k)) - 0.045 * k;
  return min(min(min(head, neck), min(coat, shoulders)), min(min(leg1, leg2), min(arm1, arm2)));
}

float nsBikeSd(vec2 q) {
  float r = 0.3;
  float back = abs(length(q - vec2(0.0, r)) - r) - 0.022;
  float front = abs(length(q - vec2(1.0, r)) - r) - 0.022;
  float f = min(back, front);
  f = min(f, rv_sd_segment(q, vec2(0.0, r), vec2(0.45, 0.28)) - 0.018);
  f = min(f, rv_sd_segment(q, vec2(0.45, 0.28), vec2(0.86, 0.86)) - 0.02);
  f = min(f, rv_sd_segment(q, vec2(0.86, 0.86), vec2(1.0, r)) - 0.018);
  f = min(f, rv_sd_segment(q, vec2(0.4, 0.3), vec2(0.33, 0.88)) - 0.018);
  f = min(f, rv_sd_segment(q, vec2(0.24, 0.9), vec2(0.42, 0.9)) - 0.03);
  f = min(f, rv_sd_segment(q, vec2(0.86, 0.86), vec2(0.76, 1.04)) - 0.016);
  f = min(f, rv_sd_box(q - vec2(1.04, 0.86), vec2(0.13, 0.1)));
  return f;
}
#endif

void main() {
  float kind = vMeta0.x;
  float p0 = vMeta0.y;
  float p1 = vMeta0.z;
  float p2 = vMeta0.w;

  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 dn = rel / max(dist, 1e-5);
  float pix = uHead[1].z * 0.72 / max(uSize.y, 1.0) * 1.2;

  float stRow0 = uHead[4].z;
  float stM0Base = uHead[4].w;
  float stDistrict = uHead[3].w;
  float stDark = uHead[3].y;
  vec4 stHero = uHead[5];
  float quality = rvReadCore(24.0);

  vec3 col = vec3(0.0);
  if (kind < 0.5) {
    // 0: Hero bike wheels (p0=n, p1=s, p2=b0.x)
    float u = p1 * (p2 - vWorldPos.x);
    float fw = 0.5 * pix * dist;
    float part = -1.0;
    for (int ki = 0; ki < 2; ki++) {
      vec2 c = vec2(u - 1.05 * float(ki), vWorldPos.y - 0.33);
      float r = length(c);
      float a = (fract(atan(c.y, c.x) / 0.349066 + 0.5) - 0.5) * 0.349066;
      if (r > 0.295 - fw && r < 0.335 + fw) {
        part = 1.0;
      } else if (r < 0.295 && (r > 0.275 - fw || r < 0.04 + fw || r * abs(a) < 0.003 + fw)) {
        part = 2.0;
      }
    }
    if (part < 0.0) discard;
    vec3 street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
    vec3 light = street * 0.35 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) * 3.0;
    col = (part < 1.5) ? (vec3(0.02) * light) : (vec3(0.5, 0.52, 0.55) * light);
  }
#ifndef RV_LITE
  else if (kind < 1.5) {
    // 1: Walking person (p0=m, p1=k, p2=who.x, vMeta1.x=who.z (height), vMeta1.y=who.w (phase))
    vec2 q = vec2(vWorldPos.x - p2, vWorldPos.y);
    float h = vMeta1.x;
    float ph = vMeta1.y;
    vec2 id2 = vec2(p0, p1);
    float sd = nsFigure(q, h, ph, nsH21(id2 + 9.1));
    if (sd >= 0.5 * dist * pix) discard;
    vec3 street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
    vec3 clothes = mix(vec3(0.02, 0.02, 0.024), vec3(0.07, 0.055, 0.045), nsH21(id2 + 8.8));
    vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
    float rim = smoothstep(-0.025, 0.0, sd) * smoothstep(0.6, 1.4, q.y);
    col = clothes * light + light * rim * 0.25;
  } else {
    // 2: Parked bicycle (p0=n, p1=s, p2=k)
    vec2 q = vec2(p1 * (p1 * (HALF - 0.32) - vWorldPos.x), vWorldPos.y);
    if (nsBikeSd(q) >= 0.5 * dist * pix) discard;
    vec3 street = nsStreetLight(vec3(vWorldPos.x, 0.0, vWorldPos.z), true, stRow0, stM0Base, stDistrict, stDark, stHero, quality);
    vec3 light = street * 0.3 + rvReadParam(30.0) * vec3(0.9, 0.95, 1.1);
    vec3 paint = (nsH21(vec2(p0 * 3.0 + p2, p1) + 7.7) < 0.3) ? vec3(0.35, 0.06, 0.05) : vec3(0.3, 0.3, 0.32);
    col = paint * light * 0.8;
  }
#endif

  col = nsFogged(col, dist, dn);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef RV_T0
  fragDepth = vec4(nsEncodeLogDepth(dist), 0.0, 0.0, 1.0);
#endif
}
