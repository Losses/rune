#include "prelude.glsl"

// Shared exact tower geometry & precomputed layer table reader for Growth's view and depth passes.
// Included by growth/view.frag and growth/depth.frag.

layout(location = 0) out vec4 fragColor;
#ifdef RV_GROWTH_MRT
layout(location = 1) out vec4 fragDepth;
#endif

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"

const vec3 CELL = vec3(1.6, 0.9, 1.6);
const int FILL_LAYERS = 256;
const vec2 FILL_GIRTH = vec2(0.55, 1.35);

// State accessors matching growth.rs
// State 0..543 is in uHead (macros: literal or loop-index arguments only).
vec3 grCamPos() { return uHead[0].xyz; }
float grRoll() { return uHead[0].w; }
vec3 grLook() { return uHead[1].xyz; }
float grLens() { return uHead[1].w; }
float grDeep() { return uHead[2].y; }
float grFocus() { return uHead[2].z; }
float grTop() { return uHead[2].w; }
float grTopTo() { return uHead[3].x; }
float grSinceBeat() { return uHead[3].y; }
float grAzimuth() { return uHead[3].z; }
float grTopPrev() { return uHead[3].w; }
float grRod() { return uHead[4].x; }
float grFirstLayer() { return uHead[4].y; }
int grLayerCount() { return int(floor(uHead[4].z + 0.5)); }

#define grThemeV3(k) uHead[5 + (k)].xyz

float grLayerFill(float y) {
  int yi = int(floor(y + 0.1));
  int slot = yi - (yi / 256) * 256;
  if (slot < 0) slot += 256;
  return rvReadStateF(72.0 + float(slot));
}

float grHash3(vec3 p) {
  vec3 p3 = fract(p * 0.1031);
  p3 += dot(p3, p3.zyx + 31.32);
  return fract((p3.x + p3.y) * p3.z);
}

struct Plate {
  vec3 centre;
  vec3 halfSz;
  vec3 wholeC;
  vec3 wholeH;
  vec3 key;
  float on;
  float shade;
};

struct PlateBox {
  vec3 centre;
  vec3 halfSz;
  float on;
};

struct Hit {
  float t;
  float face;
  vec3 cell;
};

vec3 grFaceNormal(float face) {
  float s = (face < 0.0) ? -1.0 : 1.0;
  float a = abs(face);
  if (a < 1.5) return vec3(s, 0.0, 0.0);
  if (a < 2.5) return vec3(0.0, s, 0.0);
  return vec3(0.0, 0.0, s);
}

float grFillCount(float fill) {
  return mix(0.15, 1.3, fill);
}

float grGirthAt(float y) {
  float pGirth = rvReadParam(10.0);
  float pVary = rvReadParam(11.0);
  float slow = rv_noise(vec2(y * 0.02, 1.3));
  float layer = grHash3(vec3(0.0, floor(y / CELL.y), 41.0));
  float own = mix(0.25, 1.6, pow(layer, 1.3));
  float full = mix(FILL_GIRTH.x, FILL_GIRTH.y, grLayerFill(floor(y / CELL.y)));
  return pGirth * (1.0 + 0.4 * slow) * mix(1.0, own, pVary) * full + 1.0;
}

float grAppearsAt(vec3 mid) {
  float ring = max(abs(mid.x), abs(mid.z));
  return mid.y + ring * rvReadParam(12.0) / max(rvReadParam(10.0), 0.1);
}

vec4 grSquareFn(float y, float k, float rMax) {
  float pDensity = rvReadParam(13.0);
  vec3 id = vec3(0.0, y, k);
  float n = 1.0 + floor(pow(grHash3(id + 1.5), 1.4) * 4.0);
  float room = max(rMax / CELL.x - n * 0.5, 0.0);
  vec2 corner = floor((vec2(grHash3(id + 3.5), grHash3(id + 4.5)) * 2.0 - 1.0) * room - n * 0.5 + 0.5);
  float on = (grHash3(id + 0.5) <= min(pDensity * grFillCount(grLayerFill(y)), 1.0)) ? 1.0 : 0.0;
  return vec4(corner, n, on);
}

int grTableSlot(float y) {
  int s = int(floor(y - grFirstLayer() + 0.5));
  if (s < 0 || s >= grLayerCount()) {
    return -1;
  }
  return s;
}

vec4 grTableHeader(int slot, float y) {
  if (slot >= 0) {
    return rvReadStateV4Aligned(328 + slot * 24);
  }
#ifdef RV_LITE
  return vec4(0.0, grFillCount(grLayerFill(y)), 2.0, 0.0);
#else
  float rMax = grGirthAt((y + 0.5) * CELL.y);
  return vec4(rMax, grFillCount(grLayerFill(y)), rMax * 1.4 + 2.0, 5.0);
#endif
}

float grTableGirth(int slot, float y) {
  return grTableHeader(slot, y).x;
}

float grKeptFrom() {
  return min(grCamPos().y - rvReadParam(17.0), grTop() - max(4.0, grDeep()));
}

bool grInActiveSquare(vec2 c, vec4 sq) {
  vec2 rel = c - sq.xy;
  return rel.x >= 0.0 && rel.y >= 0.0 && rel.x < sq.z && rel.y < sq.z;
}

bool grInSquare(vec2 c, vec4 sq) {
  return sq.w > 0.5 && grInActiveSquare(c, sq);
}

float grTier(float h, vec3 sizes) {
  if (h > 0.82) return sizes.z;
  if (h > 0.5) return sizes.y;
  return sizes.x;
}

Plate grPlateAtRest(vec3 c, int slot, vec4 layerHdr) {
  Plate p;
  p.on = 0.0;
  p.centre = vec3(0.0);
  p.halfSz = vec3(0.001);
  p.wholeC = vec3(0.0);
  p.wholeH = vec3(0.001);
  p.key = vec3(0.0);
  p.shade = 0.0;

  float rMax = layerHdr.x;
  vec3 mid = (c + 0.5) * CELL;
  float ring = max(abs(mid.x), abs(mid.z));
  float pCore = rvReadParam(15.0);
  if (ring > layerHdr.z || (ring < pCore && rMax > pCore * 3.0)) {
    return p;
  }

  // The first of the layer's squares that holds the cell.
  float slab = -1.0;
  vec4 sq = vec4(0.0);
  if (slot >= 0) {
    int activeCount = int(layerHdr.w + 0.5);
    int rowBase = 328 + slot * 24 + 4;
    for (int idx = 0; idx < 5; idx++) {
      if (idx >= activeCount) break;
      vec4 square = rvReadStateV4Aligned(rowBase + idx * 4);
      if (grInActiveSquare(c.xz, square)) {
        slab = square.w;
        sq = square;
        break;
      }
    }
  }
#ifndef RV_LITE
  else {
    for (int k = 0; k < 5; k++) {
      vec4 square = grSquareFn(c.y, float(k), rMax);
      if (grInSquare(c.xz, square)) {
        slab = float(k);
        sq = square;
        break;
      }
    }
  }
#endif

  vec3 halfSz;
  vec3 centre = mid;
  vec3 key = vec3(0.0, c.y, slab);
  vec3 wholeC = mid;
  vec3 wholeH = vec3(0.0);
  if (slab >= 0.0) {
    halfSz = vec3(CELL.x * 0.5, CELL.y * 0.5 * grTier(grHash3(key + 5.5), vec3(0.1, 0.2, 0.38)), CELL.z * 0.5);
    wholeC = vec3((sq.x + sq.z * 0.5) * CELL.x, mid.y, (sq.y + sq.z * 0.5) * CELL.z);
    wholeH = vec3(sq.z * CELL.x * 0.5, halfSz.y, sq.z * CELL.z * 0.5);
  } else {
    float pScatter = rvReadParam(9.0);
    float pLoose = rvReadParam(14.0);
    float h = grHash3(c);
    bool inside = ring < rMax && h < pScatter * layerHdr.y;
    bool loose = ring >= rMax && h > 1.0 - pLoose * 0.04;
    if (!inside && !loose) {
      return p;
    }
    key = c;
    float s = grTier(grHash3(c + 2.1), vec3(0.4, 0.65, 0.9));
    halfSz = vec3(CELL.x * 0.5 * s, CELL.y * 0.5 * grTier(grHash3(c + 4.4), vec3(0.1, 0.2, 0.38)), CELL.z * 0.5 * s);
    centre += vec3(grHash3(c + 5.5) - 0.5, 0.0, grHash3(c + 7.7) - 0.5) * (CELL - 2.0 * halfSz);
    wholeC = centre;
    wholeH = halfSz;
  }

  float slack = CELL.y * 0.5 - halfSz.y;
  float lift = (grHash3(key + 6.6) * 2.0 - 1.0) * slack * 0.95;
  centre.y += lift;
  wholeC.y = centre.y;
  p.centre = centre;
  p.halfSz = max(halfSz, vec3(0.001));
  p.wholeC = wholeC;
  p.wholeH = max(wholeH, vec3(0.001));
  p.key = key;
  p.on = 1.0;

  float tone = grHash3(key + 8.8);
  if (tone < 0.3) p.shade = -1.0;
  else if (tone > 0.95) p.shade = 1.0;
  else if (tone > 0.65) p.shade = 0.5;
  else p.shade = 0.0;
  return p;
}

vec2 grWayOut(vec3 c) {
  vec2 mid = (c.xz + 0.5) * CELL.xz;
  if (max(abs(mid.x), abs(mid.y)) < 0.5) {
    return vec2(1.0, 0.0);
  }
  return (abs(mid.y) > abs(mid.x)) ? vec2(0.0, sign(mid.y)) : vec2(sign(mid.x), 0.0);
}

PlateBox grPlateBox(vec3 c, int slot, vec4 layerHdr) {
  PlateBox p;
  p.on = 0.0;
  p.centre = vec3(0.0);
  p.halfSz = vec3(0.001);

  vec3 mid = (c + 0.5) * CELL;
  float due = grAppearsAt(mid);
  if (grTopTo() < due) {
    return p;
  }
  float rMax = layerHdr.x;
  float ring = max(abs(mid.x), abs(mid.z));
  float pCore = rvReadParam(15.0);
  if (ring > layerHdr.z || (ring < pCore && rMax > pCore * 3.0)) {
    return p;
  }

  // The first of the layer's squares that holds the cell.
  float slab = -1.0;
  if (slot >= 0) {
    int activeCount = int(layerHdr.w + 0.5);
    int rowBase = 328 + slot * 24 + 4;
    for (int idx = 0; idx < 5; idx++) {
      if (idx >= activeCount) break;
      vec4 sq = rvReadStateV4Aligned(rowBase + idx * 4);
      if (grInActiveSquare(c.xz, sq)) {
        slab = sq.w;
        break;
      }
    }
  }
#ifndef RV_LITE
  else {
    for (int k = 0; k < 5; k++) {
      if (grInSquare(c.xz, grSquareFn(c.y, float(k), rMax))) {
        slab = float(k);
        break;
      }
    }
  }
#endif

  vec3 halfSz;
  vec3 centre = mid;
  vec3 key = vec3(0.0, c.y, slab);
  if (slab >= 0.0) {
    halfSz = vec3(CELL.x * 0.5, CELL.y * 0.5 * grTier(grHash3(key + 5.5), vec3(0.1, 0.2, 0.38)), CELL.z * 0.5);
  } else {
    float pScatter = rvReadParam(9.0);
    float pLoose = rvReadParam(14.0);
    float h = grHash3(c);
    bool inside = ring < rMax && h < pScatter * layerHdr.y;
    bool loose = ring >= rMax && h > 1.0 - pLoose * 0.04;
    if (!inside && !loose) {
      return p;
    }
    key = c;
    float s = grTier(grHash3(c + 2.1), vec3(0.4, 0.65, 0.9));
    halfSz = vec3(CELL.x * 0.5 * s, CELL.y * 0.5 * grTier(grHash3(c + 4.4), vec3(0.1, 0.2, 0.38)), CELL.z * 0.5 * s);
    centre += vec3(grHash3(c + 5.5) - 0.5, 0.0, grHash3(c + 7.7) - 0.5) * (CELL - 2.0 * halfSz);
  }

  float slack = CELL.y * 0.5 - halfSz.y;
  centre.y += (grHash3(key + 6.6) * 2.0 - 1.0) * slack * 0.95;

  if (due > grTopPrev()) {
    float pArrive = max(rvReadParam(7.0), 0.02);
    float delay = 0.06 * grHash3(key + 13.1);
    float settle = clamp((grSinceBeat() - delay) / pArrive, 0.0, 1.0);
    float u = 1.0 - settle;
    float away = (u * u) * (u * u);
    vec2 outDir = grWayOut(c);
    centre.xz += outDir * (away * CELL.x * 0.95 * rvReadParam(8.0));
  }

  p.centre = centre;
  p.halfSz = max(halfSz, vec3(0.001));
  p.on = 1.0;
  return p;
}

Plate grPlate(vec3 c, int slot, vec4 layerHdr) {
  vec3 mid = (c + 0.5) * CELL;
  float due = grAppearsAt(mid);
  Plate p;
  p.on = 0.0;
  p.centre = vec3(0.0);
  p.halfSz = vec3(0.001);
  p.wholeC = vec3(0.0);
  p.wholeH = vec3(0.001);
  p.key = vec3(0.0);
  p.shade = 0.0;
  if (grTopTo() < due) {
    return p;
  }
  p = grPlateAtRest(c, slot, layerHdr);
  if (p.on < 0.5) {
    return p;
  }
  if (due > grTopPrev()) {
    float pArrive = max(rvReadParam(7.0), 0.02);
    float delay = 0.06 * grHash3(p.key + 13.1);
    float settle = clamp((grSinceBeat() - delay) / pArrive, 0.0, 1.0);
    float u = 1.0 - settle;
    float away = (u * u) * (u * u);
    vec2 outDir = grWayOut(c);
    vec3 shift = vec3(outDir.x, 0.0, outDir.y) * away * CELL.x * 0.95 * rvReadParam(8.0);
    p.centre += shift;
    p.wholeC += shift;
  }
  return p;
}

Plate grPlate(vec3 c, int slot, float rMax) {
  vec4 layerHdr;
  if (slot >= 0) {
    layerHdr = grTableHeader(slot, c.y);
  } else {
#ifdef RV_LITE
    layerHdr = vec4(0.0, grFillCount(grLayerFill(c.y)), 2.0, 0.0);
#else
    layerHdr = vec4(rMax, grFillCount(grLayerFill(c.y)), rMax * 1.4 + 2.0, 5.0);
#endif
  }
  return grPlate(c, slot, layerHdr);
}

bool grArriving(vec3 c) {
  float due = grAppearsAt((c + 0.5) * CELL);
  return due > grTopPrev() && due <= grTopTo() && grSinceBeat() < rvReadParam(7.0) + 0.1;
}

vec2 grBoxHitInv(vec3 ro, vec3 invD, vec3 c, vec3 s) {
  vec3 n = invD * (ro - c);
  vec3 k = abs(invD) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float near = max(max(t1.x, t1.y), t1.z);
  float far = min(min(t2.x, t2.y), t2.z);
  if (near > far || far < 0.0) {
    return vec2(1e9, 2.0);
  }
  float face;
  if (t1.x >= t1.y && t1.x >= t1.z) {
    face = (invD.x > 0.0) ? -1.0 : 1.0;
  } else if (t1.y >= t1.z) {
    face = (invD.y > 0.0) ? -2.0 : 2.0;
  } else {
    face = (invD.z > 0.0) ? -3.0 : 3.0;
  }
  return vec2(max(near, 0.0), face);
}

vec2 grBoxHit(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  return grBoxHitInv(ro, 1.0 / rd, c, s);
}

bool grBoxHitAny(vec3 ro, vec3 invD, vec3 c, vec3 s) {
  vec3 n = invD * (ro - c);
  vec3 k = abs(invD) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float near = max(max(t1.x, t1.y), t1.z);
  float far = min(min(t2.x, t2.y), t2.z);
  return near <= far && far >= 0.0;
}

vec3 grViewDir() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv0 = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv0.x - 0.5, 0.5 - uv0.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 f = normalize(grLook() - grCamPos());
  float azimuth = grAzimuth();
  vec3 right = vec3(-sin(azimuth), 0.0, cos(azimuth));
  vec3 up = normalize(cross(f, right));
  vec2 p2 = rv_rotate(pxP, grRoll()) * grLens() * 0.9;
  return normalize(f + right * p2.x + up * p2.y);
}

bool grTraceShadow(vec3 o, vec3 d0, int steps) {
  vec3 d = vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
  vec3 invD = 1.0 / d;
  float pGirth = rvReadParam(10.0);
  float pTaper = rvReadParam(12.0);
  float reach = pGirth * 1.4 * 1.6 * FILL_GIRTH.y * 1.4 + 3.0 + CELL.x;
  vec3 lo = vec3(-reach, grKeptFrom(), -reach);
  vec3 hi = vec3(reach, grTop() + 1.0, reach);
  vec3 mid = 0.5 * (lo + hi);
  vec3 sz = 0.5 * (hi - lo);
  float t0 = 0.0;
  vec3 distMid = abs(o - mid);
  if (distMid.x > sz.x || distMid.y > sz.y || distMid.z > sz.z) {
    vec2 b = grBoxHitInv(o, invD, mid, sz);
    if (b.x > 1e8) {
      return false;
    }
    t0 = b.x + 1e-3;
  }

  float slope = pTaper / max(pGirth, 0.1);
  float roof = grTopTo() + 0.5;
  float tIn = t0;
  float tOut = 1e9;
  for (int side = 0; side < 5; side++) {
    vec3 n = vec3(0.0, 1.0, 0.0);
    float c = roof;
    if (side < 4) {
      float s = (side == 0 || side == 2) ? 1.0 : -1.0;
      n = (side < 2) ? vec3(s * slope, 1.0, 0.0) : vec3(0.0, 1.0, s * slope);
      c = roof + slope * 2.5;
    }
    float along = dot(n, d);
    float room = c - dot(n, o);
    if (along > 0.0) {
      tOut = min(tOut, room / along);
    } else if (along < 0.0) {
      tIn = max(tIn, room / along);
    } else if (room < 0.0) {
      return false;
    }
  }
  if (tIn > tOut) {
    return false;
  }

  vec3 first = floor((o + d * t0) / CELL);
  vec3 p = o + d * tIn;
  vec3 cell = floor(p / CELL);
  vec3 next = ((cell + step(vec3(0.0), invD)) * CELL - o) * invD;
  vec3 passed = abs(cell - first);
  int maxK = steps - int(floor(passed.x + passed.y + passed.z));
  vec3 lim = sz + CELL;
  vec3 tA = (mid - lim - o) * invD;
  vec3 tB = (mid + lim - o) * invD;
  vec3 tFar = max(tA, tB);
  float tStop = min(tOut, min(min(tFar.x, tFar.y), tFar.z));

  for (int k = 0; k < 40; k++) {
    if (k >= maxK) break;
    vec3 here = (cell + 0.5) * CELL;
    if (grTopTo() >= grAppearsAt(here)) {
      int slot = grTableSlot(cell.y);
      vec4 layerHdr = grTableHeader(slot, cell.y);
      if (max(abs(here.x), abs(here.z)) - CELL.x - 0.01 <= layerHdr.z) {
        int others = grArriving(cell) ? 1 : 0;
        float stepBack = 0.0;
        for (int j = 0; j < 2; j++) {
          if (j > others) break;
          if (j == 1) {
            vec2 back = grWayOut(cell);
            if (abs(back.x) > 0.5) {
              stepBack = back.x;
              cell.x -= back.x;
            } else {
              stepBack = back.y * 2.0;
              cell.z -= back.y;
            }
          }
          PlateBox pl = grPlateBox(cell, slot, layerHdr);
          if (pl.on > 0.5 && grBoxHitAny(o, invD, pl.centre, pl.halfSz)) {
            return true;
          }
        }
        if (stepBack != 0.0) {
          if (abs(stepBack) < 1.5) {
            cell.x += stepBack;
          } else {
            cell.z += stepBack * 0.5;
          }
        }
      }
    }
    float tNext = min(next.x, min(next.y, next.z));
    if (next.x < next.y && next.x < next.z) {
      cell.x += (invD.x > 0.0) ? 1.0 : -1.0;
      next.x += abs(CELL.x * invD.x);
    } else if (next.y < next.z) {
      cell.y += (invD.y > 0.0) ? 1.0 : -1.0;
      next.y += abs(CELL.y * invD.y);
    } else {
      cell.z += (invD.z > 0.0) ? 1.0 : -1.0;
      next.z += abs(CELL.z * invD.z);
    }
    if (tNext > tStop) {
      break;
    }
  }
  return false;
}

Hit grTrace(vec3 o, vec3 d0, int steps) {
  Hit hit;
  hit.t = 1e9;
  hit.face = 2.0;
  hit.cell = vec3(0.0);

  vec3 d = vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
  vec3 invD = 1.0 / d;
  float pGirth = rvReadParam(10.0);
  float pTaper = rvReadParam(12.0);
  float reach = pGirth * 1.4 * 1.6 * FILL_GIRTH.y * 1.4 + 3.0 + CELL.x;
  vec3 lo = vec3(-reach, grKeptFrom(), -reach);
  vec3 hi = vec3(reach, grTop() + 1.0, reach);
  vec3 mid = 0.5 * (lo + hi);
  vec3 sz = 0.5 * (hi - lo);
  float t0 = 0.0;
  vec3 distMid = abs(o - mid);
  if (distMid.x > sz.x || distMid.y > sz.y || distMid.z > sz.z) {
    vec2 b = grBoxHitInv(o, invD, mid, sz);
    if (b.x > 1e8) {
      return hit;
    }
    t0 = b.x + 1e-3;
  }

  float slope = pTaper / max(pGirth, 0.1);
  float roof = grTopTo() + 0.5;
  float tIn = t0;
  float tOut = 1e9;
  for (int side = 0; side < 5; side++) {
    vec3 n = vec3(0.0, 1.0, 0.0);
    float c = roof;
    if (side < 4) {
      float s = (side == 0 || side == 2) ? 1.0 : -1.0;
      n = (side < 2) ? vec3(s * slope, 1.0, 0.0) : vec3(0.0, 1.0, s * slope);
      c = roof + slope * 2.5;
    }
    float along = dot(n, d);
    float room = c - dot(n, o);
    if (along > 0.0) {
      tOut = min(tOut, room / along);
    } else if (along < 0.0) {
      tIn = max(tIn, room / along);
    } else if (room < 0.0) {
      return hit;
    }
  }
  if (tIn > tOut) {
    return hit;
  }

  vec3 first = floor((o + d * t0) / CELL);
  vec3 p = o + d * tIn;
  vec3 cell = floor(p / CELL);
  vec3 next = ((cell + step(vec3(0.0), invD)) * CELL - o) * invD;
  vec3 passed = abs(cell - first);
  int maxK = steps - int(floor(passed.x + passed.y + passed.z));
  // Where the ray leaves the tower's box grown by a cell, so each step
  // compares one distance instead of keeping the box in registers.
  vec3 lim = sz + CELL;
  vec3 tA = (mid - lim - o) * invD;
  vec3 tB = (mid + lim - o) * invD;
  vec3 tFar = max(tA, tB);
  float tStop = min(tOut, min(min(tFar.x, tFar.y), tFar.z));

  for (int k = 0; k < 90; k++) {
    if (k >= maxK) break;
    vec3 here = (cell + 0.5) * CELL;
    if (grTopTo() >= grAppearsAt(here)) {
      int slot = grTableSlot(cell.y);
      vec4 layerHdr = grTableHeader(slot, cell.y);
      if (max(abs(here.x), abs(here.z)) - CELL.x - 0.01 <= layerHdr.z) {
        int others = grArriving(cell) ? 1 : 0;
        float stepBack = 0.0;
        for (int j = 0; j < 2; j++) {
          if (j > others) break;
          if (j == 1) {
            vec2 back = grWayOut(cell);
            if (abs(back.x) > 0.5) {
              stepBack = back.x;
              cell.x -= back.x;
            } else {
              stepBack = back.y * 2.0;
              cell.z -= back.y;
            }
          }
          PlateBox pl = grPlateBox(cell, slot, layerHdr);
          if (pl.on > 0.5) {
            vec2 b = grBoxHitInv(o, invD, pl.centre, pl.halfSz);
            if (b.x < hit.t) {
              hit.t = b.x;
              hit.face = b.y;
              hit.cell = cell;
            }
          }
        }
        if (stepBack != 0.0) {
          if (abs(stepBack) < 1.5) {
            cell.x += stepBack;
          } else {
            cell.z += stepBack * 0.5;
          }
        }
      }
    }
    float tNext = min(next.x, min(next.y, next.z));
    if (hit.t <= tNext) {
      break;
    }
    if (next.x < next.y && next.x < next.z) {
      cell.x += (invD.x > 0.0) ? 1.0 : -1.0;
      next.x += abs(CELL.x * invD.x);
    } else if (next.y < next.z) {
      cell.y += (invD.y > 0.0) ? 1.0 : -1.0;
      next.y += abs(CELL.y * invD.y);
    } else {
      cell.z += (invD.z > 0.0) ? 1.0 : -1.0;
      next.z += abs(CELL.z * invD.z);
    }
    if (tNext > tStop) {
      break;
    }
  }
  return hit;
}

Hit grTrace(
  vec3 o,
  vec3 d0,
  int steps,
  float top,
  float topTo,
  float topPrev,
  float sinceBeat,
  float firstLayer,
  int layerCount
) {
  return grTrace(o, d0, steps);
}
