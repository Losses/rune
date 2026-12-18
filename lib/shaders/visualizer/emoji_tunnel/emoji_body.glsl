#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 outRest;
layout(location = 1) out vec4 outEmoji;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uEmoji;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

in vec3 vWorldRel;
flat in vec3 vRo;
flat in vec3 vRx;
flat in vec3 vRy;
flat in vec3 vRz;
flat in vec4 vMeta; // (sz, invW, sc.w, glyphK)

vec4 emojiTexel(vec2 q, float k) {
  vec2 uv = q * 0.5 + 0.5;
  uv.y = 1.0 - uv.y;
  uv = clamp(uv, vec2(0.002), vec2(0.998));
  float kf = floor(k + 0.5);
  vec2 cell = vec2(mod(kf, 8.0), floor(kf / 8.0));
  return textureLod(uEmoji, (cell + uv) / 8.0, 0.0);
}

vec4 emojiTexelFiltered(vec2 q, float k, float foot) {
#if defined(RV_T0) || defined(RV_T1)
  float lod = clamp(log2(max(foot * 128.0, 1.0)), 0.0, 3.0);
  float inset = max(0.002, exp2(ceil(lod)) / 512.0);
  vec2 uv = q * 0.5 + 0.5;
  uv.y = 1.0 - uv.y;
  uv = clamp(uv, vec2(inset), vec2(1.0 - inset));
  float kf = floor(k + 0.5);
  vec2 cell = vec2(mod(kf, 8.0), floor(kf / 8.0));
  return textureLod(uEmoji, (cell + uv) / 8.0, lod);
#else
  bool wide = foot > 0.008;
  vec2 o1 = vec2(0.35, 0.15) * foot;
  vec2 o2 = vec2(-0.15, 0.35) * foot;
  vec4 lo = vec4(0.0);
  vec4 hi = vec4(0.0);
  for (int ti = 0; ti < 4; ti++) {
    if (!wide && ti > 0) {
      break;
    }
    vec2 off = !wide ? vec2(0.0)
             : ((ti == 0) ? o1
             : ((ti == 1) ? -o1
             : ((ti == 2) ? o2 : -o2)));
    vec4 t = emojiTexel(q + off, k);
    if (ti < 2) {
      lo += t;
    } else {
      hi += t;
    }
  }
  return wide ? (lo + hi) * 0.25 : lo;
#endif
}

bool insideEmoji(vec2 q, float k, float foot) {
  return abs(q.x) < 1.0 && abs(q.y) < 1.0 && emojiTexelFiltered(q, k, foot).a > 0.5;
}

vec4 emojiHit(vec3 ro, vec3 rd, float k, float quality, float foot) {
  vec4 miss = vec4(1e9, 0.0, 0.0, 0.0);
  if (abs(rd.z) < 1e-7) {
    return miss;
  }
  float a = (-EMOJI_THICK - ro.z) / rd.z;
  float b = (EMOJI_THICK - ro.z) / rd.z;
  float t0 = min(a, b);
  float t1 = max(a, b);
  if (t1 < 0.0) {
    return miss;
  }
  vec2 q0 = ro.xy + rd.xy * t0;
  if (abs(q0.x) < 1.0 && abs(q0.y) < 1.0 && emojiTexelFiltered(q0, k, foot).a > 0.22) {
    return vec4(t0, 0.0, 0.0, -sign(rd.z));
  }
  float last = t0;
  float hitT = t0;
  bool found = false;
#if defined(RV_T0)
  for (int s = 1; s <= 2; s++) {
    float t = mix(t0, t1, float(s) * 0.5);
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#elif defined(RV_T1)
  for (int s = 1; s <= 3; s++) {
    float t = mix(t0, t1, float(s) * (1.0 / 3.0));
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#else
  int steps = 2 + int(floor(4.0 * quality + 0.5));
  float invSteps = 1.0 / float(steps);
  for (int s = 1; s <= 6; s++) {
    if (s > steps) break;
    float t = mix(t0, t1, float(s) * invSteps);
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#endif
  if (found) {
#if defined(RV_T0)
    float th = hitT;
#else
    float mid = 0.5 * (last + hitT);
    float th = insideEmoji(ro.xy + rd.xy * mid, k, foot * 0.5) ? mid : hitT;
#endif
    vec2 q = ro.xy + rd.xy * th;
    float e = max(0.02, foot * 0.5);
    vec2 g = vec2(0.0);
    for (int ti = 0; ti < 4; ti++) {
      vec2 step = (ti < 2) ? vec2(e, 0.0) : vec2(0.0, e);
      float tap = emojiTexelFiltered(q + ((ti == 0 || ti == 2) ? step : -step), k, foot * 0.5).a;
      if (ti == 0) {
        g.x += tap;
      } else if (ti == 1) {
        g.x -= tap;
      } else if (ti == 2) {
        g.y -= tap;
      } else {
        g.y += tap;
      }
    }
    vec2 n2 = (dot(g, g) > 1e-8) ? -normalize(g) : -normalize(rd.xy);
    return vec4(th, n2, 0.0);
  }
  return miss;
}

vec4 shadeEmoji(vec3 rx, vec3 ry, vec3 rz, float glyphK, vec3 d, vec3 nl, vec3 q, float foot) {
  vec3 n = normalize(mat3(rx, ry, rz) * nl);
  if (abs(nl.z) < 0.5) {
    float stepIn = max(0.02, foot * 0.5);
    vec4 e = emojiTexelFiltered(q.xy - nl.xy * stepIn, glyphK, foot);
    vec3 c = rv_srgb_to_linear(e.rgb / max(e.a, 1e-3));
    float outerA = smoothstep(0.12, 0.55, emojiTexelFiltered(q.xy, glyphK, foot).a);
    return vec4(c * (0.25 + 0.45 * max(dot(n, normalize(KEY)), 0.0)), outerA);
  }
  vec4 e = emojiTexelFiltered(q.xy, glyphK, foot);
  vec3 c = rv_srgb_to_linear(e.rgb / max(e.a, 1e-3)) * (0.65 + 0.15 * abs(dot(n, d)));
  return vec4(c, smoothstep(0.18, 0.78, e.a));
}

void main() {
  vec3 d = normalize(vWorldRel);
  vec3 rd = vec3(dot(d, vRx), dot(d, vRy), dot(d, vRz)) * vMeta.y;
  float pixel = 1.0 / (ET_FOCAL * max(uSize.y, 1.0));
  float foot = clamp(vMeta.z * pixel / max(vMeta.x, 1e-4), 0.0, 0.25);
  vec4 h = emojiHit(vRo, rd, vMeta.w, rvReadCore(24.0), foot);
  if (h.x >= 1e8) {
    discard;
  }
  vec3 q = vRo + rd * h.x;
  float far = smoothstep(55.0, 95.0, h.x);
  vec4 e = shadeEmoji(vRx, vRy, vRz, vMeta.w, d, h.yzw, q, foot);
  float k = e.a * (1.0 - far);
  outRest = vec4(0.0, 0.0, 0.0, k);
  outEmoji = vec4(e.rgb, k);
}
