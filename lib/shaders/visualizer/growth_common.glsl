#include "prelude.glsl"

// Shared exact tower geometry & precomputed layer table reader for Growth's view and depth passes.
// Included by growth/view.frag and growth/depth.frag.

layout(location = 0) out vec4 fragColor;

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
vec3 grCamPos() { return rvReadStateV3(0.0); }
float grRoll() { return rvReadStateF(3.0); }
vec3 grLook() { return rvReadStateV3(4.0); }
float grLens() { return rvReadStateF(7.0); }
float grDeep() { return rvReadStateF(9.0); }
float grFocus() { return rvReadStateF(10.0); }
float grTop() { return rvReadStateF(11.0); }
float grTopTo() { return rvReadStateF(12.0); }
float grSinceBeat() { return rvReadStateF(13.0); }
float grAzimuth() { return rvReadStateF(14.0); }
float grTopPrev() { return rvReadStateF(15.0); }
float grRod() { return rvReadStateF(16.0); }
float grFirstLayer() { return rvReadStateF(17.0); }
int grLayerCount() { return int(floor(rvReadStateF(18.0) + 0.5)); }

vec3 grThemeV3(int k) { return rvReadStateV3(20.0 + float(k) * 4.0); }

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

struct Squares {
  vec4 a;
  vec4 b;
  vec4 c;
  vec4 d;
  vec4 e;
  float rMax;
};

struct Plate {
  vec3 centre;
  vec3 halfSz;
  vec3 wholeC;
  vec3 wholeH;
  vec3 key;
  float on;
  float shade;
};

struct Hit {
  float t;
  vec3 n;
  vec3 cell;
};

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

int grTableSlot(float y, float firstLayer, int layerCount) {
  int s = int(floor(y - firstLayer + 0.5));
  if (s < 0 || s >= layerCount) {
    return -1;
  }
  return s;
}

float grTableGirth(int slot, float y) {
  if (slot < 0) {
    return grGirthAt((y + 0.5) * CELL.y);
  }
  return rvReadStateF(328.0 + float(slot) * 24.0);
}

Squares grTablePlates(int slot, float y, float rMax) {
  if (slot < 0) {
    return Squares(
      grSquareFn(y, 0.0, rMax),
      grSquareFn(y, 1.0, rMax),
      grSquareFn(y, 2.0, rMax),
      grSquareFn(y, 3.0, rMax),
      grSquareFn(y, 4.0, rMax),
      rMax
    );
  }
  float base = 328.0 + float(slot) * 24.0;
  return Squares(
    rvReadStateV4(base + 4.0),
    rvReadStateV4(base + 8.0),
    rvReadStateV4(base + 12.0),
    rvReadStateV4(base + 16.0),
    rvReadStateV4(base + 20.0),
    rMax
  );
}

float grKeptFrom() {
  return min(grCamPos().y - rvReadParam(17.0), grTop() - max(4.0, grDeep()));
}

bool grMayHold(vec3 mid, float rMax, float topTo) {
  float pCore = rvReadParam(15.0);
  float ring = max(abs(mid.x), abs(mid.z));
  return topTo >= grAppearsAt(mid) && !(ring > rMax * 1.4 + 2.0 || (ring < pCore && rMax > pCore * 3.0));
}

vec4 grSquareOf(Squares sqs, float slab) {
  if (slab < 0.5) return sqs.a;
  if (slab < 1.5) return sqs.b;
  if (slab < 2.5) return sqs.c;
  if (slab < 3.5) return sqs.d;
  return sqs.e;
}

bool grInSquare(vec2 c, vec4 sq) {
  vec2 rel = c - sq.xy;
  return sq.w > 0.5 && rel.x >= 0.0 && rel.y >= 0.0 && rel.x < sq.z && rel.y < sq.z;
}

float grTier(float h, vec3 sizes) {
  if (h > 0.82) return sizes.z;
  if (h > 0.5) return sizes.y;
  return sizes.x;
}

Plate grPlateAtRest(vec3 c, Squares sqs) {
  Plate p;
  p.on = 0.0;
  p.centre = vec3(0.0);
  p.halfSz = vec3(0.001);
  p.wholeC = vec3(0.0);
  p.wholeH = vec3(0.001);
  p.key = vec3(0.0);
  p.shade = 0.0;

  vec3 mid = (c + 0.5) * CELL;
  float rMax = sqs.rMax;
  float ring = max(abs(mid.x), abs(mid.z));
  float pCore = rvReadParam(15.0);
  if (ring > rMax * 1.4 + 2.0 || (ring < pCore && rMax > pCore * 3.0)) {
    return p;
  }

  float slab = -1.0;
  if (grInSquare(c.xz, sqs.a)) slab = 0.0;
  else if (grInSquare(c.xz, sqs.b)) slab = 1.0;
  else if (grInSquare(c.xz, sqs.c)) slab = 2.0;
  else if (grInSquare(c.xz, sqs.d)) slab = 3.0;
  else if (grInSquare(c.xz, sqs.e)) slab = 4.0;

  vec3 halfSz;
  vec3 centre = mid;
  vec3 key = vec3(0.0, c.y, slab);
  vec3 wholeC = mid;
  vec3 wholeH = vec3(0.0);
  if (slab >= 0.0) {
    halfSz = vec3(CELL.x * 0.5, CELL.y * 0.5 * grTier(grHash3(key + 5.5), vec3(0.1, 0.2, 0.38)), CELL.z * 0.5);
    vec4 sq = grSquareOf(sqs, slab);
    wholeC = vec3((sq.x + sq.z * 0.5) * CELL.x, mid.y, (sq.y + sq.z * 0.5) * CELL.z);
    wholeH = vec3(sq.z * CELL.x * 0.5, halfSz.y, sq.z * CELL.z * 0.5);
  } else {
    float pScatter = rvReadParam(9.0);
    float pLoose = rvReadParam(14.0);
    float h = grHash3(c);
    bool inside = ring < rMax && h < pScatter * grFillCount(grLayerFill(c.y));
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

Plate grPlate(vec3 c, Squares sqs, float topTo, float topPrev, float sinceBeat) {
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
  if (topTo < due) {
    return p;
  }
  p = grPlateAtRest(c, sqs);
  if (p.on < 0.5) {
    return p;
  }
  float settle = 1.0;
  if (due > topPrev) {
    float pArrive = max(rvReadParam(7.0), 0.02);
    float delay = 0.06 * grHash3(p.key + 13.1);
    settle = clamp((sinceBeat - delay) / pArrive, 0.0, 1.0);
  }
  float away = pow(1.0 - settle, 4.0);
  vec2 outDir = grWayOut(c);
  vec3 shift = vec3(outDir.x, 0.0, outDir.y) * away * CELL.x * 0.95 * rvReadParam(8.0);
  p.centre += shift;
  p.wholeC += shift;
  return p;
}

bool grArriving(vec3 c, float topTo, float topPrev, float sinceBeat) {
  float due = grAppearsAt((c + 0.5) * CELL);
  return due > topPrev && due <= topTo && sinceBeat < rvReadParam(7.0) + 0.1;
}

vec4 grBoxHit(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  vec3 m = 1.0 / rd;
  vec3 n = m * (ro - c);
  vec3 k = abs(m) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float near = max(max(t1.x, t1.y), t1.z);
  float far = min(min(t2.x, t2.y), t2.z);
  if (near > far || far < 0.0) {
    return vec4(1e9, 0.0, 1.0, 0.0);
  }
  vec3 nrm = -sign(rd) * step(t1.yzx, t1.xyz) * step(t1.zxy, t1.xyz);
  return vec4(max(near, 0.0), nrm);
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
  Hit hit;
  hit.t = 1e9;
  hit.n = vec3(0.0, 1.0, 0.0);
  hit.cell = vec3(0.0);

  vec3 d = vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
  float pGirth = rvReadParam(10.0);
  float pTaper = rvReadParam(12.0);
  float reach = pGirth * 1.4 * 1.6 * FILL_GIRTH.y * 1.4 + 3.0 + CELL.x;
  vec3 lo = vec3(-reach, grKeptFrom(), -reach);
  vec3 hi = vec3(reach, top + 1.0, reach);
  vec3 mid = 0.5 * (lo + hi);
  vec3 sz = 0.5 * (hi - lo);
  float t0 = 0.0;
  vec3 distMid = abs(o - mid);
  if (distMid.x > sz.x || distMid.y > sz.y || distMid.z > sz.z) {
    vec4 b = grBoxHit(o, d, mid, sz);
    if (b.x > 1e8) {
      return hit;
    }
    t0 = b.x + 1e-3;
  }

  float slope = pTaper / max(pGirth, 0.1);
  float roof = topTo + 0.5;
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
  vec3 stp = sign(d);
  vec3 delta = abs(CELL / d);
  vec3 next = ((cell + max(stp, vec3(0.0))) * CELL - o) / d;
  float layer = 1e9;
  int slot = -1;
  float rMax = 0.0;
  vec3 passed = abs(cell - first);
  int startK = int(floor(passed.x + passed.y + passed.z));

#ifdef RV_LITE
  for (int k = 0; k < 28; k++) {
#else
  for (int k = 0; k < 90; k++) {
#endif
    if (k >= steps - startK) break;
    vec3 here = (cell + 0.5) * CELL;
    if (topTo >= grAppearsAt(here)) {
      if (cell.y != layer) {
        layer = cell.y;
        slot = grTableSlot(layer, firstLayer, layerCount);
        rMax = grTableGirth(slot, layer);
      }
      if (max(abs(here.x), abs(here.z)) - CELL.x - 0.01 <= rMax * 1.4 + 2.0) {
        bool doArrive = grArriving(cell, topTo, topPrev, sinceBeat);
        int others = doArrive ? 1 : 0;
        Squares sqs = grTablePlates(slot, layer, rMax);
        vec2 back = grWayOut(cell);
#ifdef RV_LITE
        for (int j = 0; j < 1; j++) {
#else
        for (int j = 0; j < 2; j++) {
#endif
          if (j > others) break;
          vec3 owner = cell - vec3(back.x, 0.0, back.y) * float(j);
          if (!grMayHold((owner + 0.5) * CELL, rMax, topTo)) {
            continue;
          }
          Plate pl = grPlate(owner, sqs, topTo, topPrev, sinceBeat);
          if (pl.on > 0.5) {
            vec4 b = grBoxHit(o, d, pl.centre, pl.halfSz);
            if (b.x < hit.t) {
              hit.t = b.x;
              hit.n = b.yzw;
              hit.cell = owner;
            }
          }
        }
      }
    }
    float tNext = min(next.x, min(next.y, next.z));
    if (hit.t <= tNext) {
      break;
    }
    if (next.x < next.y && next.x < next.z) {
      cell.x += stp.x;
      next.x += delta.x;
    } else if (next.y < next.z) {
      cell.y += stp.y;
      next.y += delta.y;
    } else {
      cell.z += stp.z;
      next.z += delta.z;
    }
    vec3 at = o + d * tNext;
    vec3 dm = abs(at - mid);
    vec3 lim = sz + CELL;
    if (dm.x > lim.x || dm.y > lim.y || dm.z > lim.z || tNext > tOut) {
      break;
    }
  }
  return hit;
}
