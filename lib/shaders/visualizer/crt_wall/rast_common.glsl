// Shared constants, screen/material helpers, and full-tier shadow/spill
// helpers for hardware-rasterized CRT Wall fragment passes.

#include "vert_common.glsl"

const vec2 POOL_CELL = vec2(3.2, 2.8);

const float LINES = 96.0;
const float BLANK = 0.14;
const float TEAR_BANDS = 14.0;
const float SLIP_GAP = 0.1;
const float LINE_MIN = 0.012;
const float GHOST = 0.3;
const float COVER_AT = 1000.0;

float rrect(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

float ageOfId(vec2 id, float wearP) {
  return sat(pow(max(cwHash(id + 0.47), 0.0), 0.6) * wearP);
}

struct Finish {
  vec3 albedo;
  float shine;
  float sharp;
  bool wood;
  float age;
};

struct Screen {
  int chan;
  float seed;
  int old_chan;
  float old_seed;
  float roll;
};

float rollEase(float x) {
  float r = 1.0 - sat(x);
  return 1.0 - r * r * r;
}

float screensLight() {
  return uHead[16].x;
}

#ifdef CW_USES_COVERS
int chanPick(float kk, vec2 id, bool dark, float groupP, float regionU, float snowW, float scopeW, float wSum) {
  if (dark) {
    return 3;
  }
  float u = (cwHash(id + vec2(kk * 1.7, 9.1)) < groupP) ? regionU : cwHash(id * 2.11 + vec2(kk, 6.6));
  float x = u * wSum;
  if (x < snowW) return 0;
  if (x < snowW + scopeW) return 1;
  return 2;
}

vec2 heroPicture(bool coversPlaying) {
  float n = min(rvReadCore(23.0), 64.0);
  int kind = int(floor(uHead[4].w + 0.5));
  bool library = n > 1.5;
  float cell = 1.0 + floor(min(uHead[5].x * float(int(max(n, 2.0)) - 1), max(n, 2.0) - 2.0));
  bool playing = n > 0.5 && coversPlaying;
  if (kind == 1 || kind == 3) {
    if ((kind == 3 || !library) && playing) {
      return vec2(2.0, COVER_AT);
    }
    if (library) {
      return vec2(2.0, COVER_AT + cell);
    }
  }
  return vec2(1.0, (kind >= 2) ? 0.25 : 0.75);
}

Screen screenOfFor(vec2 id, vec2 centreXY, bool coversPlaying) {
  Screen sc;
  if (uHead[4].x > 0.5 && id.x == uHead[4].y && id.y == uHead[4].z) {
    vec2 h = heroPicture(coversPlaying);
    sc.chan = int(floor(h.x + 0.5));
    sc.seed = h.y;
    sc.old_chan = sc.chan;
    sc.old_seed = sc.seed;
    sc.roll = 1.0;
    return sc;
  }
  float count = uHead[2].x;
  float stepAge = uHead[2].y;
  float stDark = uHead[3].y;
  float stSection = uHead[3].z;
  float share = clamp(rvReadParam(0.0), 0.01, 1.0);
  float changeTime = rvReadParam(1.0);
  float h = cwHash(id + 2.9);
  float kk = floor(count * share + h);
  float groupP = rvReadParam(9.0);
  vec2 region = floor(centreXY / vec2(1.8, 1.3));
  bool dark = cwHash(id * 1.37 + vec2(stSection, 4.4)) < stDark;
  float regionU = cwHash(region + vec2(stSection * 7.1, 2.3));
  float snowW = uHead[16].z;
  float scopeW = uHead[16].w;
  float coverP = (rvReadCore(23.0) > 0.5) ? uHead[17].x : 0.0;
  float wSum = max(snowW + scopeW + coverP, 1e-3);
  sc.chan = chanPick(kk, id, dark, groupP, regionU, snowW, scopeW, wSum);
  sc.seed = cwHash(id + vec2(kk * 0.61, 0.0)) * 97.0;
  sc.old_chan = sc.chan;
  sc.old_seed = sc.seed;
  sc.roll = 1.0;
  float before = floor((count - 1.0) * share + h);
  if (stepAge < changeTime && kk != before) {
    sc.old_chan = chanPick(before, id, dark, groupP, regionU, snowW, scopeW, wSum);
    sc.old_seed = cwHash(id + vec2(before * 0.61, 0.0)) * 97.0;
    sc.roll = stepAge / max(changeTime, 1e-4);
  }
  return sc;
}

float coverCell(float seed, bool coversPlaying) {
  float n = min(rvReadCore(23.0), 64.0);
  if (seed >= COVER_AT) {
    return min(floor(seed - COVER_AT + 0.5), max(n - 1.0, 0.0));
  }
  if (n <= 1.5) {
    return 0.0;
  }
  float nowP = rvReadParam(7.0);
  bool now = fract(seed * 5.31) < nowP;
  if (now && coversPlaying) {
    return 0.0;
  }
  return 1.0 + min(floor(fract(seed * 0.7310) * (n - 1.0)), max(n - 2.0, 0.0));
}

vec3 channelGlow(int chan, float seed, bool coversPlaying) {
  if (chan == 0) return uHead[6].xyz * 0.3;
  if (chan == 1) return uHead[6].xyz * 0.1;
  if (chan == 2 && rvReadCore(23.0) > 0.5) {
    float k = coverCell(seed, coversPlaying);
    float kx = mod(k, 8.0);
    float ky = floor(k / 8.0);
    vec3 c0 = rv_srgb_to_linear(textureLod(uCovers, (vec2(kx, ky) + vec2(0.3, 0.3)) / 8.0, 0.0).rgb);
    vec3 c1 = rv_srgb_to_linear(textureLod(uCovers, (vec2(kx, ky) + vec2(0.7, 0.3)) / 8.0, 0.0).rgb);
    vec3 c2 = rv_srgb_to_linear(textureLod(uCovers, (vec2(kx, ky) + vec2(0.3, 0.7)) / 8.0, 0.0).rgb);
    vec3 c3 = rv_srgb_to_linear(textureLod(uCovers, (vec2(kx, ky) + vec2(0.7, 0.7)) / 8.0, 0.0).rgb);
    return (c0 + c1 + c2 + c3) * 0.25 * 0.35 * rvReadParam(8.0);
  }
  return vec3(0.0);
}

vec3 screenGlow(Screen sc, float sLight, bool coversPlaying) {
  vec3 c = vec3(0.0);
  for (int gk = 0; gk < 2; gk++) {
    if (gk == 1 && sc.roll >= 1.0) {
      break;
    }
    vec3 g = channelGlow((gk == 0) ? sc.chan : sc.old_chan, (gk == 0) ? sc.seed : sc.old_seed, coversPlaying);
    c = (gk == 0) ? g : mix(g, c, rollEase(sc.roll));
  }
  return c * sLight;
}
#endif

#include "lit_common.glsl"

#ifndef RV_LITE
bool boxHitsInv(vec3 ro, vec3 invRd, vec3 c, vec3 s) {
  vec3 n = invRd * (ro - c);
  vec3 k = abs(invRd) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float nearT = max(max(t1.x, t1.y), t1.z);
  float farT = min(min(t2.x, t2.y), t2.z);
  return nearT <= farT && farT >= 0.0 && nearT < 1e8;
}

bool traceShadow(vec3 o, vec3 d0, int steps, float start) {
  vec3 d = cwSafeDir(d0);
  vec3 invD = 1.0 / d;
  float ta = (-DEEPEST - o.z) * invD.z;
  float tb = -o.z * invD.z;
  float t = max(max(min(ta, tb), 0.0), start);
  float tEnd = max(ta, tb);
  if (tEnd <= 0.0) {
    return false;
  }
  float gaps = rvReadParam(15.0);
  for (int k = 0; k < 10; k++) {
    if (k >= steps || t >= tEnd) {
      break;
    }
    vec2 pxy = o.xy + d.xy * (t + 1e-4);
    float b = floor(pxy.x / BAY);
    float lift = bayLift(b);
    float kb = floor((pxy.y - lift) / BLOCK);
    int row;
    Bay bay = plannedBay(b, kb, lift, row);
    Column col = columnIn(bay, b, kb, pxy.x, row);
    float sy0 = col.y0;
    float sy1 = col.y0 + BLOCK;
    if (row >= 0) {
      Pile pile = plannedPile(row, col);
      vec3 centre;
      vec3 halfSz;
      int unusedSetJ;
      if (setBoxAt(col, pile, pxy.y, gaps, centre, halfSz, sy0, sy1, unusedSetJ) && boxHitsInv(o, invD, centre, halfSz)) {
        return true;
      }
    }
    float tx = ((d.x > 0.0 ? col.x1 : col.x0) - o.x) * invD.x;
    float ty = ((d.y > 0.0 ? sy1 : sy0) - o.y) * invD.y;
    t = max(min(tx, ty), t + 1e-4);
  }
  return false;
}
#endif

float keylit(vec3 p, vec3 n, int kind, vec4 slot) {
  if (dot(n, KEY_DIR) <= 0.0) return 0.0;
#ifdef RV_LITE
  return 1.0;
#else
  float quality = rvReadCore(24.0);
  float shadowsP = rvReadParam(22.0);
  if (shadowsP <= 0.0 || rvLowQuality(quality)) return 1.0;
  int steps = (quality > 0.375) ? 10 : ((quality > 0.125) ? 6 : 4);
  vec3 o = p + n * 0.003;
  float start = 0.0;
  int left = steps;
  if (kind == 1) {
    float tx = ((KEY_DIR.x > 0.0 ? slot.y : slot.x) - o.x) / KEY_DIR.x;
    float ty = ((KEY_DIR.y > 0.0 ? slot.w : slot.z) - o.y) / KEY_DIR.y;
    start = max(min(tx, ty), 1e-4);
    left = steps - 1;
  }
  bool occluded = traceShadow(o, KEY_DIR, left, start);
  return 1.0 - shadowsP * (occluded ? 1.0 : 0.0);
#endif
}
