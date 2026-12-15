// 1:1 shared GLSL port of HEAD:visualizer/scenes/neon-street/{state.wgsl,city.wgsl(hit),hit.wgsl}.
// Must be SkSL-safe (no uint, no bitwise ops, no round(), no dynamic array indexing).

layout(location = 0) out vec4 fragColor;
#if defined(NS_PASS_ARCH) || defined(NS_PASS_PROPS) || (defined(NS_PASS_GROUND) && !defined(RV_T0))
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

const float HALF = 3.6;
const float UNIT = 4.5;
const float COL = 9.0;
const float STOREY = 3.2;
const float BLOCK = 9.0;
const float FAR = 180.0;
const float ROAD = 2.9;
const int ROWS = 28;
const float STREET_TORII = 2.2;
const int NS_X_BUCKETS = 16;
const int NS_PROP_BUCKET_BASE = 3012;
const int NS_PROP_BUCKET_STRIDE = 24;
const int NS_STRING_BUCKET_BASE = 3396;
const int NS_STRING_BUCKET_STRIDE = 12;

const float HERO_TORII = 0.0;
const float HERO_BIKE = 1.0;
const float HERO_SIGNAL = 2.0;
const float HERO_LAMP = 3.0;

const float LOG_DEPTH_MIN = -2.9957323; // log(0.05)
const float LOG_DEPTH_MAX = 5.5214609;  // log(250.0)

// Exact 24-bit RGBA8 packing for arch ray hit distance `t` in [0, FAR]
// (sampled with GL_NEAREST so channels never interpolate across edges).
vec4 nsPackArchT(float t) {
  float v = floor(sat(t / FAR) * 16777215.0 + 0.5);
  float r = floor(v / 65536.0);
  float rem = v - r * 65536.0;
  float g = floor(rem / 256.0);
  float b = rem - g * 256.0;
  return vec4(r, g, b, 255.0) / 255.0;
}

float nsUnpackArchT(vec4 px) {
  float r = floor(px.r * 255.0 + 0.5);
  float g = floor(px.g * 255.0 + 0.5);
  float b = floor(px.b * 255.0 + 0.5);
  return ((r * 65536.0 + g * 256.0 + b) / 16777215.0) * FAR;
}

float nsEncodeLogDepth(float depth) {
  return sat((log(max(depth, 0.05)) - LOG_DEPTH_MIN) / (LOG_DEPTH_MAX - LOG_DEPTH_MIN));
}

float nsLampPole(float s) { return s * (HALF - 0.4); }
float nsPoleX(float s) { return s * (HALF - 0.3); }

vec3 nsSafeInv(vec3 d) {
  // Component-wise select instead of three scalar ternaries: same values, but
  // the reciprocal is computed once for the vector and the guard folds into an
  // OpSelect rather than three OpSelectionMerge blocks per inlined copy.
  vec3 inv = 1.0 / d;
  return mix(inv, vec3(1e6), vec3(lessThan(abs(d), vec3(1e-6))));
}

// ---- State accessors matching neon_street.rs ----

// Row sign and shop tables for the hit search, which walks them by loop index
// (`i` the row, `k` the side): uniform arrays take loop indices, and one
// `uHead` load replaces a texture fetch.
#define stRowSignAt(i, k) uHead[10 + (i) * 2 + (k)]
#define stRowShopAt(i, k) uHead[66 + (i) * 2 + (k)]
vec4 stRowFront(int idx) { return rvReadStateV4Aligned(488 + idx * 4); }
vec4 stRowPerson(int idx) { return rvReadStateV4Aligned(712 + idx * 4); }

float nsH21(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

bool nsCrossing(float n) {
  return (n - BLOCK * floor(n / BLOCK)) < 0.5;
}

bool nsHeroRow(float n, vec4 stHero) {
  return stHero.w > 0.5 && n == stHero.y;
}

float nsBusy(float n) {
  return nsH21(vec2(floor(n / BLOCK), 77.7));
}

bool nsLanternBlock(float n) {
  return nsH21(vec2(floor(n / BLOCK), 12.1)) < 0.35;
}

bool nsMerged(float k, float s) {
  return nsH21(vec2(k, s * 5.3 + 2.0)) < 0.4 && !nsCrossing(2.0 * k) && !nsCrossing(2.0 * k + 1.0);
}

float nsFirstRow(float n, float s) {
  float k = floor(n * 0.5);
  return nsMerged(k, s) ? (2.0 * k) : n;
}

float nsRowsOf(float n, float s) {
  return nsMerged(floor(n * 0.5), s) ? 2.0 : 1.0;
}

// Both halves of the merge test in one call: `x` is the row the pair starts
// at and `y` how many rows it spans, so a caller that needs both does not run
// nsMerged (and its hash and crossings) twice.
vec2 nsRowSpan(float n, float s) {
  float k = floor(n * 0.5);
  bool merged = nsMerged(k, s);
  return merged ? vec2(2.0 * k, 2.0) : vec2(n, 1.0);
}

float nsInsetOf(float n, float s) {
  float h = nsH21(vec2(nsFirstRow(n, s), s * 2.1 + 21.1));
  return (h < 0.4) ? (0.5 + 1.6 * fract(h * 7.3)) : 0.0;
}

float nsWallX(float n, float s) {
  return HALF + nsInsetOf(n, s);
}

float nsFrontKind(float n, float s) {
  return nsH21(vec2(nsFirstRow(n, s), s) + 12.7);
}

float nsHeightOf(int i, float n) {
  if (i == 0 || nsCrossing(n)) {
    return 0.0;
  }
  float s = (i > 0) ? 1.0 : -1.0;
  if (i == 1 || i == -1) {
    float h = nsH21(vec2(nsFirstRow(n, s), s * 3.7 + 11.0));
    float floors = (h > 0.88) ? (10.0 + floor(fract(h * 13.0) * 6.0)) : (2.0 + floor(h * 7.5));
    return STOREY * floors + 3.0;
  }
  float h = nsH21(vec2(floor(n * 0.5) * 1.3 + float(i) * 17.1, 4.7));
  if (h < 0.06) {
    return 0.0;
  }
  return STOREY * (3.0 + floor(h * h * 16.0)) + 3.0;
}

bool nsArchOn(float n) {
  float archesP = rvReadParam(24.0);
  float b = floor(n / BLOCK);
  return n - b * BLOCK > 0.5 && n - b * BLOCK < 1.5 && nsH21(vec2(b, 61.1)) < archesP;
}

bool nsPoleOn(float n, vec4 stHero) {
  return !nsHeroRow(n, stHero) && !nsLanternBlock(n) && !nsCrossing(n) && fract(n * 0.5) < 0.25;
}

bool nsStreetTorii(float n, vec4 stHero) {
  if (nsHeroRow(n, stHero)) {
    return stHero.x == HERO_TORII;
  }
  return nsH21(vec2(n, 64.3)) < rvReadParam(21.0) && !nsCrossing(n) && !nsArchOn(n) && !nsPoleOn(n, stHero);
}

#ifndef NS_PASS_GROUND
float nsVendingsOf(float n, float s) {
  return 2.0 + floor(nsH21(vec2(n, s) + 97.1) * 2.0);
}

int nsColumn(float x) {
  if (abs(x) < HALF) {
    return 0;
  }
  int j = int(floor((abs(x) - HALF) / COL)) + 1;
  return (x > 0.0) ? j : -j;
}

vec2 nsColumnSpan(int i) {
  if (i == 0) {
    return vec2(-HALF, HALF);
  }
  float a = HALF + (abs(float(i)) - 1.0) * COL;
  return (i > 0) ? vec2(a, a + COL) : vec2(-a - COL, -a);
}

vec4 nsCellBox(int i, float n) {
  vec2 sp = nsColumnSpan(i);
  if (i == 1 || i == -1) {
    float w = nsWallX(n, float(i));
    return (i > 0) ? vec4(w, sp.y, n * UNIT, n * UNIT + UNIT) : vec4(sp.x, -w, n * UNIT, n * UNIT + UNIT);
  }
  float z0 = n * UNIT;
  float z1 = z0 + UNIT;
  if (fract(n * 0.5) < 0.25) {
    z0 += 0.6;
  } else {
    z1 -= 0.6;
  }
  return vec4(sp.x + 0.6, sp.y - 0.6, z0, z1);
}

vec2 nsBillboardOf(float n, float s) {
  float b = nsFirstRow(n, s);
  float hb = nsHeightOf(int(s), n);
  bool on = nsH21(vec2(b, s) + 33.3) < 0.35 && hb > 3.0 * STOREY;
  return on ? vec2(hb, hb + 2.5 + 2.0 * nsH21(vec2(b, s) + 3.3)) : vec2(0.0);
}

vec4 nsToriiOf(int i, float n) {
  float hb = nsHeightOf(i, n);
  if (hb <= 0.0) {
    return vec4(0.0);
  }
  float x0;
  float x1;
  float z0;
  float z1;
  vec2 id;
  if (i == 1 || i == -1) {
    float s = float(i);
    if (nsBillboardOf(n, s).y > 0.0) {
      return vec4(0.0);
    }
    vec2 span = nsRowSpan(n, s);
    float w = nsWallX(n, s);
    vec2 sp = nsColumnSpan(i);
    x0 = (s > 0.0) ? w : sp.x;
    x1 = (s > 0.0) ? sp.y : -w;
    z0 = span.x * UNIT;
    z1 = z0 + span.y * UNIT;
    id = vec2(span.x, s);
  } else {
    vec4 box = nsCellBox(i, n);
    float k = floor(n * 0.5);
    x0 = box.x;
    x1 = box.y;
    z0 = k * 2.0 * UNIT + 0.6;
    z1 = z0 + 2.0 * UNIT - 1.2;
    id = vec2(k, float(i) * 7.3);
  }
  if (nsH21(id + 71.3) >= rvReadParam(25.0)) {
    return vec4(0.0);
  }
  float sz = min(0.85 + 0.45 * nsH21(id + 72.1), (x1 - x0) / 3.6);
  float streetSide = (float(i) < 0.0) ? x1 : x0;
  float x = mix(streetSide, 0.5 * (x0 + x1), 0.45);
  return vec4(x, mix(z0 + 1.0, z1 - 1.0, nsH21(id + 73.7)), sz, hb);
}

vec2 nsBoxHit(vec3 o, vec3 inv, vec3 lo, vec3 hi) {
  vec3 t0 = (lo - o) * inv;
  vec3 t1 = (hi - o) * inv;
  vec3 tn = min(t0, t1);
  vec3 tf = max(t0, t1);
  float nearT = max(max(tn.x, tn.y), tn.z);
  float farT = min(min(tf.x, tf.y), tf.z);
  // Branchless miss. `farT >= nearT && nearT >= 1e-4` is the exact complement
  // of the old early-out; `hit * nearT + (hit - 1.0)` and `hit * face` are
  // exact in both cases, so callers see the identical vec2 without paying an
  // OpSelectionMerge here on every one of the 18 inlined call sites.
  float face = (nearT == tn.x) ? 1.0 : ((nearT == tn.y) ? 3.0 : 2.0);
  float hit = (farT >= nearT && nearT >= 1e-4) ? 1.0 : 0.0;
  return vec2(hit * nearT + (hit - 1.0), hit * face);
}

bool nsInBox(vec3 o, vec3 inv, vec3 lo, vec3 hi) {
  vec3 t0 = (lo - o) * inv;
  vec3 t1 = (hi - o) * inv;
  vec3 tn = min(t0, t1);
  vec3 tf = max(t0, t1);
  return max(max(max(tn.x, tn.y), tn.z), 0.0) <= min(min(tf.x, tf.y), tf.z);
}

vec3 nsToriiHit(vec3 o, vec3 inv, vec4 r) {
  vec3 base = vec3(r.x, r.w, r.y);
  float k = r.z;
  vec3 best = vec3(-1.0, 0.0, 0.0);
  for (int piece = 0; piece < 4; piece++) {
    vec3 c;
    vec3 h;
    if (piece < 2) {
      c = vec3((piece == 1) ? 1.0 : -1.0, 1.4, 0.0);
      h = vec3(0.12, 1.4, 0.12);
    } else if (piece == 2) {
      c = vec3(0.0, 2.25, 0.0);
      h = vec3(1.25, 0.08, 0.07);
    } else {
      c = vec3(0.0, 2.88, 0.0);
      h = vec3(1.6, 0.13, 0.17);
    }
    vec2 q = nsBoxHit(o, inv, base + (c - h) * k, base + (c + h) * k);
    if (q.x > 0.0 && (best.x < 0.0 || q.x < best.x)) {
      best = vec3(q, float(piece > 1 ? piece - 1 : 0));
    }
  }
  return best;
}

float nsCapsuleT(vec3 o, vec3 rd, vec3 a, vec3 b, float r) {
  vec3 ba = b - a;
  vec3 oa = o - a;
  float baba = dot(ba, ba);
  float bard = dot(ba, rd);
  float baoa = dot(ba, oa);
  float rdoa = dot(rd, oa);
  float qa = baba - bard * bard;
  float qb = baba * rdoa - baoa * bard;
  float qc = baba * dot(oa, oa) - baoa * baoa - r * r * baba;
  float h = qb * qb - qa * qc;
  if (h < 0.0 || abs(qa) < 1e-8) {
    return -1.0;
  }
  float t = (-qb - sqrt(h)) / qa;
  float y = baoa + t * bard;
  if (y > 0.0 && y < baba) {
    return t;
  }
  vec3 oc = (y <= 0.0) ? oa : (o - b);
  float b2 = dot(rd, oc);
  float h2 = b2 * b2 - dot(oc, oc) + r * r;
  return (h2 > 0.0) ? (-b2 - sqrt(h2)) : -1.0;
}

float nsSphereT(vec3 o, vec3 rd, vec3 c, float r) {
  vec3 oc = o - c;
  float b = dot(oc, rd);
  float h = b * b - dot(oc, oc) + r * r;
  return (h > 0.0) ? (-b - sqrt(h)) : -1.0;
}

float nsEllipsoidT(vec3 o, vec3 d, vec3 c, vec3 rad) {
  vec3 oc = (o - c) / rad;
  vec3 dd = d / rad;
  float a = dot(dd, dd);
  float b = dot(oc, dd);
  float h = b * b - a * (dot(oc, oc) - 1.0);
  return (h > 0.0 && abs(a) > 1e-8) ? ((-b - sqrt(h)) / a) : -1.0;
}

float nsNearer(float a, float b) {
  return (b > 0.0 && (a <= 0.0 || b < a)) ? b : a;
}

struct Hit {
  float t;
  float kind;
  int i;
  float n;
  float part;
};

#ifndef NS_PASS_PROPS
Hit nsTrace(vec3 o, vec3 d, vec3 inv, float steps, float tmax) {
  Hit hit;
  hit.t = tmax;
  hit.kind = 0.0;
  hit.i = 0;
  hit.n = 0.0;
  hit.part = 0.0;
  float invDx = inv.x;
  float invDz = inv.z;
  int i = nsColumn(o.x);
  float n = floor(o.z / UNIT);
  float first = 0.0;
  if (i == 0 && d.z > 1e-3) {
    float tx = 1e9;
    if (d.x > 1e-6) tx = (HALF - o.x) * invDx;
    else if (d.x < -1e-6) tx = (-HALF - o.x) * invDx;
    first = max(floor((o.z + d.z * min(tx, tmax)) / UNIT) - 1.0 - n, 0.0);
    n += first;
  }
  for (int kk = 0; kk < 72; kk++) {
    float k = first + float(kk);
    if (k >= steps) break;
    vec2 sp = nsColumnSpan(i);
    float tx = 1e9;
    if (d.x > 1e-6) tx = (sp.y - o.x) * invDx;
    else if (d.x < -1e-6) tx = (sp.x - o.x) * invDx;
    float tz = 1e9;
    if (d.z > 1e-6) tz = ((n + 1.0) * UNIT - o.z) * invDz;
    else if (d.z < -1e-6) tz = (n * UNIT - o.z) * invDz;
    float exitT = min(tx, tz);
    float h = nsHeightOf(i, n);
    if (h > 0.0) {
      vec4 b = nsCellBox(i, n);
      vec2 r = nsBoxHit(o, inv, vec3(b.x, 0.0, b.z), vec3(b.y, h, b.w));
      if (r.x > 0.0 && r.x < hit.t) {
        hit.t = r.x;
        hit.kind = r.y;
        hit.i = i;
        hit.n = n;
      }
      if (i == 1 || i == -1) {
        float s = float(i);
        vec2 bb = nsBillboardOf(n, s);
        if (bb.y > 0.0) {
          float w = nsWallX(n, s);
          vec2 span = nsRowSpan(n, s);
          float z0 = span.x * UNIT + 0.4;
          float z1 = z0 + span.y * UNIT - 0.8;
          float x0 = (s > 0.0) ? w : (-w - 0.3);
          vec2 rb = nsBoxHit(o, inv, vec3(x0, bb.x, z0), vec3(x0 + 0.3, bb.y, z1));
          if (rb.x > 0.0 && rb.x < hit.t) {
            hit.t = rb.x;
            hit.kind = rb.y;
            hit.i = i;
            hit.n = n;
            hit.part = 1.0;
          }
        }
      }
      vec4 shrine = nsToriiOf(i, n);
      if (shrine.z > 0.0) {
        vec3 rt = nsToriiHit(o, inv, shrine);
        if (rt.x > 0.0 && rt.x < hit.t) {
          hit.t = rt.x;
          hit.kind = rt.y;
          hit.i = i;
          hit.n = n;
          hit.part = 2.0 + rt.z;
        }
      }
      if (hit.kind > 0.5) {
        return hit;
      }
    }
    if (exitT >= tmax) {
      break;
    }
    if (tx < tz) {
      i += (d.x > 0.0) ? 1 : -1;
    } else {
      n += (d.z > 0.0) ? 1.0 : -1.0;
    }
  }
  return hit;
}
#endif

vec4 nsStackOf(float n, float s) {
  vec2 span = nsRowSpan(n, s);
  vec2 id = vec2(span.x, s);
  float hb = nsHeightOf(int(s), n);
  float width = span.y * UNIT;
  bool on = nsH21(id + 51.7) < mix(0.45, 0.85, nsBusy(n)) && hb > 12.0 && nsFrontKind(n, s) >= 0.16;
  float w = 0.8 + 0.5 * nsH21(id + 52.3);
  float start = (nsH21(id + 53.9) < 0.5) ? 0.3 : (width - 0.3 - w);
  float top = min(hb - 0.8, 3.5 + STOREY * (2.0 + floor(nsH21(id + 54.1) * 4.0)));
  return on ? vec4(start, w, 3.5, top) : vec4(0.0);
}

float nsBigShape(vec2 id) {
  return floor(nsH21(id + 63.7) * 4.0);
}

vec4 nsBigBoxOf(float n, float s, vec4 st) {
  vec2 span = nsRowSpan(n, s);
  vec2 id = vec2(span.x, s);
  float hb = nsHeightOf(int(s), n);
  float width = span.y * UNIT;
  vec2 freeSpan = vec2(0.2, width - 0.2);
  if (st.y > 0.0) {
    freeSpan = (st.x > 0.5 * width) ? vec2(0.2, st.x - 0.3) : vec2(st.x + st.y + 0.3, width - 0.2);
  }
  float sz = min(1.5 + 0.7 * nsH21(id + 62.9), freeSpan.y - freeSpan.x);
  float h = (nsBigShape(id) > 2.5) ? 1.85 * sz : sz;
  bool on = nsH21(id + 61.3) < 0.55 && nsFrontKind(n, s) >= 0.16 && sz >= 1.1 && hb > 4.6 + h;
  return on ? vec4(0.5 * (freeSpan.x + freeSpan.y - sz), 3.6 + h, sz, h) : vec4(0.0);
}

vec2 nsFrontZ(float b, float width, float s, float a0, float a1) {
  return ((s > 0.0) ? vec2(width - a1, width - a0) : vec2(a0, a1)) + b * UNIT;
}

#ifndef NS_PASS_ARCH
float nsHitSign(vec3 o, vec3 d, float invDz, float s, vec4 sg, float wall) {
  float t = (sg.x - o.z) * invDz;
  vec3 p = o + d * t;
  float a = (wall - 0.12) - s * p.x;
  if (sg.y > 0.0 && t > 0.0 && a > 0.0 && a < sg.y && p.y > sg.z && p.y < sg.w) {
    return t;
  }
  return FAR;
}

float nsSignalPole(float s) { return s * (HALF - 0.35); }
float nsSignalHead(float s) { return s * (HALF - 2.75); }
float nsSignalSide(float n) { return (nsH21(vec2(n, 81.3)) < 0.5) ? -1.0 : 1.0; }

vec2 nsSignalHit(vec3 o, vec3 inv, float len, vec3 rd, float zp, float s, float pix) {
  float px = nsSignalPole(s);
  float hx = nsSignalHead(s);
  vec2 ends = vec2(px + s * 0.12, px - s * 3.2);
  vec2 best = vec2(FAR, 0.0);
  if (!nsInBox(o, inv, vec3(min(ends.x, ends.y), 0.0, zp - 0.3), vec3(max(ends.x, ends.y), 5.85, zp + 0.2))) {
    return best;
  }
  float fp = 0.5 * pix * length(vec3(px, 3.0, zp) - o);
  float t = -1.0;
  // The post, the arm and the hood, through one nsCapsuleT call site.
  for (int ci = 0; ci < 3; ci++) {
    vec3 ca;
    vec3 cb;
    float cr;
    if (ci == 0) {
      ca = vec3(px, 0.0, zp); cb = vec3(px, 5.75, zp); cr = 0.09 + fp;
    } else if (ci == 1) {
      ca = vec3(px, 5.55, zp); cb = vec3(px - s * 3.1, 5.55, zp); cr = 0.055 + fp;
    } else {
      ca = vec3(hx, 5.55, zp); cb = vec3(hx, 5.33, zp); cr = 0.03 + fp;
    }
    t = nsNearer(t, nsCapsuleT(o, rd, ca, cb, cr));
  }
  if (t > 0.0) {
    best = vec2(t / len, 0.0);
  }
  // The head, its hoods, the walk box and the plate, through one nsBoxHit
  // call site.
  for (int bi = 0; bi < 6; bi++) {
    vec3 lo;
    vec3 hi;
    float part;
    if (bi == 0) {
      lo = vec3(hx - 0.62, 4.95, zp - 0.09); hi = vec3(hx + 0.62, 5.35, zp + 0.09); part = 1.0;
    } else if (bi < 4) {
      float c = hx + 0.4 * float(bi - 2);
      lo = vec3(c - 0.17, 5.29, zp - 0.27); hi = vec3(c + 0.17, 5.32, zp - 0.09); part = 2.0;
    } else if (bi == 4) {
      float xa = px - s * 0.12;
      float xb = px - s * 0.34;
      lo = vec3(min(xa, xb), 2.3, zp - 0.18); hi = vec3(max(xa, xb), 3.0, zp + 0.18); part = 3.0;
    } else {
      float xc = px - s * 0.06;
      float xd = px - s * 0.6;
      lo = vec3(min(xc, xd), 3.55, zp - 0.13); hi = vec3(max(xc, xd), 4.1, zp - 0.11); part = 4.0;
    }
    vec2 bxs = nsBoxHit(o, inv, lo, hi);
    if (bxs.x > 0.0 && bxs.x < best.x) {
      best = vec2(bxs.x, part);
    }
  }
  return best;
}

vec2 nsLampHit(vec3 o, vec3 d, vec3 inv, float len, vec3 rd, float zp, float s, float pix) {
  float px = nsLampPole(s);
  vec2 ends = vec2(px + s * 0.2, px - s * 0.75);
  vec2 best = vec2(FAR, 0.0);
  if (!nsInBox(o, inv, vec3(min(ends.x, ends.y), 0.0, zp - 0.72), vec3(max(ends.x, ends.y), 4.92, zp + 0.72))) {
    return best;
  }
  float fp = 0.5 * pix * length(vec3(px, 3.0, zp) - o);
  vec3 crown = vec3(px, 4.72, zp);
  float t = nsCapsuleT(o, rd, vec3(px, 0.0, zp), crown, 0.075 + fp);
  t = nsNearer(t, nsSphereT(o, rd, vec3(px, 4.82, zp), 0.07));
  // Every other rod of the lamp, through one nsCapsuleT call site.
  for (int ci = 0; ci < 5; ci++) {
    vec3 ca;
    vec3 cb;
    float cr;
    if (ci == 0) {
      ca = crown; cb = vec3(px, 4.53, zp - 0.5); cr = 0.028 + fp;
    } else if (ci == 1) {
      ca = crown; cb = vec3(px, 4.53, zp + 0.5); cr = 0.028 + fp;
    } else if (ci == 2) {
      ca = crown; cb = vec3(px - s * 0.5, 4.53, zp); cr = 0.028 + fp;
    } else if (ci == 3) {
      ca = vec3(px, 3.95, zp); cb = vec3(px - s * 0.55, 3.95, zp); cr = 0.018 + fp;
    } else {
      ca = vec3(px, 2.55, zp); cb = vec3(px - s * 0.55, 2.55, zp); cr = 0.018 + fp;
    }
    t = nsNearer(t, nsCapsuleT(o, rd, ca, cb, cr));
  }
  if (t > 0.0) {
    best = vec2(t / len, 0.0);
  }
  float g = nsSphereT(o, rd, vec3(px, 4.37, zp - 0.5), 0.16);
  g = nsNearer(g, nsSphereT(o, rd, vec3(px, 4.37, zp + 0.5), 0.16));
  g = nsNearer(g, nsSphereT(o, rd, vec3(px - s * 0.5, 4.37, zp), 0.16));
  if (g > 0.0 && g / len < best.x) {
    best = vec2(g / len, 1.0);
  }
  float tf = (zp - o.z) * inv.z;
  vec3 q = o + d * tf;
  float a = s * (px - q.x);
  if (tf > 0.0 && tf < best.x && a > 0.07 && a < 0.53 && q.y > 2.6 && q.y < 3.9) {
    best = vec2(tf, 2.0);
  }
  return best;
}

vec3 nsBikeAt(vec3 b0, float s, vec3 q) {
  return b0 + vec3(-s * q.x, q.y, q.z);
}

float nsBikeBox(vec3 o, vec3 inv, vec3 b0, float s, vec3 lo, vec3 hi) {
  vec3 a = nsBikeAt(b0, s, lo);
  vec3 b = nsBikeAt(b0, s, hi);
  vec2 r = nsBoxHit(o, inv, min(a, b), max(a, b));
  return (r.x > 0.0) ? r.x : -1.0;
}

vec2 nsMamachariHit(vec3 o, vec3 d, vec3 inv, float len, vec3 rd, float n, float s, float pix) {
  vec3 b0 = vec3(s * (nsWallX(n, s) - 0.55), 0.0, n * UNIT + 2.25);
  vec2 best = vec2(FAR, 0.0);
  vec3 lo = nsBikeAt(b0, s, vec3(-0.4, 0.0, -0.33));
  vec3 hi = nsBikeAt(b0, s, vec3(1.4, 1.12, 0.33));
  if (!nsInBox(o, inv, min(lo, hi), max(lo, hi))) {
    return best;
  }
  float fp = 0.5 * pix * length(nsBikeAt(b0, s, vec3(0.5, 0.6, 0.0)) - o);
  vec3 rear = nsBikeAt(b0, s, vec3(0.0, 0.33, 0.0));
  vec3 crank = nsBikeAt(b0, s, vec3(0.45, 0.27, 0.0));
  vec3 seat = nsBikeAt(b0, s, vec3(0.28, 0.86, 0.0));
  vec3 stem = nsBikeAt(b0, s, vec3(0.62, 0.42, 0.0));
  vec3 post = nsBikeAt(b0, s, vec3(0.84, 1.04, 0.0));
  float t = -1.0;
  float st = -1.0;
  // The frame and the handlebar cluster, through one nsCapsuleT call site.
  for (int ci = 0; ci < 11; ci++) {
    vec3 ca;
    vec3 cb;
    float cr;
    if (ci == 0) {
      ca = rear; cb = crank; cr = 0.018 + fp;
    } else if (ci == 1) {
      ca = rear; cb = nsBikeAt(b0, s, vec3(0.3, 0.8, 0.0)); cr = 0.015 + fp;
    } else if (ci == 2) {
      ca = crank; cb = seat; cr = 0.022 + fp;
    } else if (ci == 3) {
      ca = crank; cb = stem; cr = 0.026 + fp;
    } else if (ci == 4) {
      ca = stem; cb = nsBikeAt(b0, s, vec3(0.86, 0.82, 0.0)); cr = 0.026 + fp;
    } else if (ci == 5) {
      ca = nsBikeAt(b0, s, vec3(0.86, 0.8, 0.0)); cb = nsBikeAt(b0, s, vec3(0.88, 0.93, 0.0)); cr = 0.03 + fp;
    } else if (ci == 6) {
      ca = nsBikeAt(b0, s, vec3(0.88, 0.82, 0.0)); cb = nsBikeAt(b0, s, vec3(1.05, 0.33, 0.0)); cr = 0.02 + fp;
    } else if (ci == 7) {
      ca = nsBikeAt(b0, s, vec3(0.88, 0.92, 0.0)); cb = post; cr = 0.016 + fp;
    } else if (ci == 8) {
      ca = post; cb = nsBikeAt(b0, s, vec3(0.68, 1.02, 0.27)); cr = 0.014 + fp;
    } else if (ci == 9) {
      ca = post; cb = nsBikeAt(b0, s, vec3(0.68, 1.02, -0.27)); cr = 0.014 + fp;
    } else {
      ca = seat; cb = nsBikeAt(b0, s, vec3(0.27, 0.95, 0.0)); cr = 0.014 + fp;
    }
    float v = nsCapsuleT(o, rd, ca, cb, cr);
    if (ci < 7) {
      t = nsNearer(t, v);
    } else {
      st = nsNearer(st, v);
    }
  }
  if (t > 0.0) best = vec2(t / len, 0.0);
  if (st > 0.0 && st / len < best.x) best = vec2(st / len, 2.0);

  float tw = (b0.z - o.z) * inv.z;
  if (tw > 0.0 && tw < best.x) {
    vec3 q = o + d * tw;
    float u = s * (b0.x - q.x);
    float fw = 0.5 * pix * tw * len;
    for (int ki = 0; ki < 2; ki++) {
      vec2 c = vec2(u - 1.05 * float(ki), q.y - 0.33);
      float r = length(c);
      float a = (fract(atan(c.y, c.x) / 0.349066 + 0.5) - 0.5) * 0.349066;
      if (r > 0.295 - fw && r < 0.335 + fw) {
        best = vec2(tw, 1.0);
      } else if (r < 0.295 && (r > 0.275 - fw || r < 0.04 + fw || r * abs(a) < 0.003 + fw)) {
        best = vec2(tw, 2.0);
      }
    }
  }
  float saddle = nsBikeBox(o, inv, b0, s, vec3(0.17, 0.94, -0.09), vec3(0.38, 1.0, 0.09));
  if (saddle > 0.0 && saddle < best.x) best = vec2(saddle, 3.0);
  float basket = nsBikeBox(o, inv, b0, s, vec3(0.93, 0.8, -0.18), vec3(1.27, 1.04, 0.18));
  if (basket > 0.0 && basket < best.x) best = vec2(basket, 2.0);
  float carrier = nsBikeBox(o, inv, b0, s, vec3(-0.12, 0.8, -0.1), vec3(0.24, 0.83, 0.1));
  if (carrier > 0.0 && carrier < best.x) best = vec2(carrier, 2.0);
  float caseBox = nsBikeBox(o, inv, b0, s, vec3(0.0, 0.2, 0.03), vec3(0.5, 0.4, 0.06));
  if (caseBox > 0.0 && caseBox < best.x) best = vec2(caseBox, 4.0);
  return best;
}

vec2 nsHeroHit(vec3 o, vec3 d, vec3 inv, float len, vec3 dn, float n, float pix, vec4 stHero) {
  float s = stHero.z;
  float kind = stHero.x;
  if (kind == HERO_BIKE) return nsMamachariHit(o, d, inv, len, dn, n, s, pix);
  if (kind == HERO_SIGNAL) return nsSignalHit(o, inv, len, dn, n * UNIT + 1.2, s, pix);
  if (kind == HERO_LAMP) return nsLampHit(o, d, inv, len, dn, n * UNIT + 2.25, s, pix);
  return vec2(FAR, 0.0);
}

float nsHitPole(vec3 o, vec3 d, float invDz, float n, float s) {
  float t = (n * UNIT + 0.35 - o.z) * invDz;
  vec3 p = o + d * t;
  float x = p.x - nsPoleX(s);
  bool pole = abs(x) < 0.13 && p.y > 0.0 && p.y < 9.5;
  bool arm = abs(x) < 0.85 && abs(p.y - 8.7) < 0.06;
  bool box = nsH21(vec2(n, s) + 6.6) < 0.4 && abs(x + s * 0.32) < 0.22 && p.y > 6.2 && p.y < 7.0;
  if (t > 0.0 && (pole || arm || box)) return t;
  return FAR;
}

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

float nsHitPerson(vec3 o, vec3 d, float invDz, float len, vec4 who, float m, float k, float pix) {
  if (who.z <= 0.0) return FAR;
  float t = (who.y - o.z) * invDz;
  if (t <= 0.0) return FAR;
  vec3 p = o + d * t;
  vec2 q = vec2(p.x - who.x, p.y);
  if (abs(q.x) > 0.4 || q.y > who.z + 0.05 || q.y < 0.0) return FAR;
  if (nsFigure(q, who.z, who.w, nsH21(vec2(m, k) + 9.1)) < 0.5 * t * len * pix) return t;
  return FAR;
}

vec2 nsFrontParts(vec3 o, vec3 inv, float n, float s, vec4 front, float w, float y0, float y1) {
  vec2 best = vec2(FAR, 0.0);
  float b = front.x;
  float width = front.y * UNIT;
  float hb = front.z;
  float kind = front.w;
  float za = max(n * UNIT, b * UNIT + 0.2);
  float zb = min(n * UNIT + UNIT, b * UNIT + width - 0.2);
  vec4 st = nsStackOf(n, s);
  if (st.y > 0.0 && y1 > st.z && y0 < st.w) {
    vec2 z = nsFrontZ(b, width, s, st.x, st.x + st.y);
    vec2 zr = vec2(max(z.x, n * UNIT), min(z.y, n * UNIT + UNIT));
    if (zr.y > zr.x) {
      float xa = s * w;
      float xb = s * (w - 0.3);
      vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), st.z, zr.x), vec3(max(xa, xb), st.w, zr.y));
      if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, 4.0 + 0.1 * r.y);
    }
  }
  vec4 bx = nsBigBoxOf(n, s, st);
  float shape = nsBigShape(vec2(b, s));
  if (bx.z > 0.0 && (shape < 0.5 || shape > 2.5) && y1 > bx.y - bx.w && y0 < bx.y) {
    vec2 z = nsFrontZ(b, width, s, bx.x, bx.x + bx.z);
    vec2 zr = vec2(max(z.x, n * UNIT), min(z.y, n * UNIT + UNIT));
    if (zr.y > zr.x) {
      float xa = s * w;
      float xb = s * (w - 0.22);
      vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), bx.y - bx.w, zr.x), vec3(max(xa, xb), bx.y, zr.y));
      if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, 4.0 + 0.1 * (r.y + 5.0));
    }
  }
  if (kind < 0.16) {
    if (hb <= 12.0) return best;
    float top = min(hb - 1.2, 3.4 + 4.0 * STOREY);
    for (int k = 0; k < 4; k++) {
      vec2 y = vec2(3.15, 3.4);
      vec2 z = vec2(za, zb);
      if (k == 1) {
        y = vec2(top, top + 0.25);
      } else if (k == 2) {
        y = vec2(3.15, top + 0.25);
        z = vec2(b * UNIT + 0.05, b * UNIT + 0.3);
      } else if (k == 3) {
        y = vec2(3.15, top + 0.25);
        z = vec2(b * UNIT + width - 0.3, b * UNIT + width - 0.05);
      }
      z = vec2(max(z.x, n * UNIT), min(z.y, n * UNIT + UNIT));
      if (z.y <= z.x) continue;
      float xa = s * w;
      float xb = s * (w - 0.35);
      vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), y.x, z.x), vec3(max(xa, xb), y.y, z.y));
      if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, 3.0 + 0.1 * r.y);
    }
    return best;
  }
  if (kind < 0.32) return best;
  if (kind < 0.47) {
    float first = ceil((za - b * UNIT - 0.3) / 1.2);
    for (int ki = 0; ki < 5; ki++) {
      float zf = b * UNIT + 0.3 + (first + float(ki)) * 1.2;
      if (zf > zb) break;
      float xa = s * w;
      float xb = s * (w - 0.3);
      vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), 3.3, zf - 0.03), vec3(max(xa, xb), hb - 0.6, zf + 0.03));
      if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, 2.0 + 0.1 * r.y);
    }
    return best;
  }
  bool flats = kind < 0.6;
  float deep = flats ? 0.95 : 0.45;
  float f0 = max(floor((y0 - 3.3) / STOREY) - 1.0, 0.0);
  float f1 = floor((y1 - 3.3) / STOREY);
  for (int fi = 0; fi < 6; fi++) {
    float f = f0 + float(fi);
    if (f > f1) break;
    float yb = 3.3 + f * STOREY;
    if (yb + STOREY > hb - 0.6) break;
    float xa = s * w;
    float xb = s * (w - deep);
    vec2 slabY = flats ? vec2(yb, yb + 0.15) : vec2(yb + 2.6, yb + 2.7);
    vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), slabY.x, za), vec3(max(xa, xb), slabY.y, zb));
    if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, 0.1 * r.y);
    if (flats) {
      float xc = s * (w - deep + 0.05);
      vec2 rp = nsBoxHit(o, inv, vec3(min(xb, xc), yb + 0.15, za), vec3(max(xb, xc), yb + 1.1, zb));
      if (rp.x > 0.0 && rp.x < best.x) best = vec2(rp.x, 1.0 + 0.1 * rp.y);
    }
  }
  return best;
}

float nsVendingHit(vec3 o, vec3 inv, float n, float s, float k) {
  float w = nsWallX(n, s);
  float z0 = n * UNIT + 0.5 + k * 0.95;
  float xa = s * (w - 0.05);
  float xb = s * (w - 0.75);
  vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), 0.0, z0), vec3(max(xa, xb), 1.85, z0 + 0.9));
  return (r.x > 0.0) ? r.x : FAR;
}

vec3 nsBannerHit(vec3 o, vec3 d, float n, float s, float j, float stSway) {
  vec3 pole = vec3(s * (HALF - 0.3), 0.0, n * UNIT + 0.9 + 1.7 * j);
  vec3 best = vec3(FAR, 0.0, 0.0);
  float turn = stSway * mix(0.9, 1.5, nsH21(vec2(n * 2.0 + j, s) + 3.3));
  vec3 u = vec3(-s * cos(turn), 0.0, sin(turn));
  vec3 nrm = vec3(-u.z, 0.0, u.x);
  float den = dot(d, nrm);
  if (abs(den) > 1e-5) {
    float t = dot(pole - o, nrm) / den;
    vec3 p = o + d * t;
    float a = dot(p - pole, u);
    if (t > 0.0 && a > 0.03 && a < 0.48 && p.y > 0.55 && p.y < 2.05) {
      best = vec3(t, 0.0, a);
    }
  }
  float dd = dot(d.xz, d.xz);
  if (dd > 1e-6) {
    float t = dot(pole.xz - o.xz, d.xz) / dd;
    vec3 p = o + d * t;
    vec2 dp = p.xz - pole.xz;
    if (t > 0.0 && t < best.x && dot(dp, dp) < 0.000625 && p.y < 2.2) {
      best = vec3(t, 1.0, 0.0);
    }
  }
  return best;
}

vec2 nsShrineHit(vec3 o, vec3 d, vec3 inv, float n, float s) {
  float w = s * nsWallX(n, s);
  float zc = n * UNIT + 2.25;
  vec2 best = vec2(FAR, 0.0);
  for (int k = 0; k < 7; k++) {
    vec2 x = vec2(0.05, 0.95);
    float hz = 0.5;
    vec2 y = vec2(0.0, 0.5);
    float part = 0.0;
    if (k == 1) {
      x = vec2(0.15, 0.8); hz = 0.38; y = vec2(0.5, 1.25); part = 1.0;
    } else if (k == 2) {
      x = vec2(0.05, 0.92); hz = 0.5; y = vec2(1.25, 1.42); part = 2.0;
    } else if (k == 3 || k == 4) {
      x = vec2(1.47, 1.55); hz = 0.035; y = vec2(0.0, 1.5); part = 3.0;
    } else if (k == 5) {
      x = vec2(1.49, 1.53); hz = 0.55; y = vec2(1.15, 1.21); part = 3.0;
    } else if (k == 6) {
      x = vec2(1.46, 1.56); hz = 0.68; y = vec2(1.42, 1.5); part = 4.0;
    }
    float z0 = zc - hz;
    float z1 = zc + hz;
    if (k == 3) { z0 = zc - 0.48; z1 = zc - 0.41; }
    else if (k == 4) { z0 = zc + 0.41; z1 = zc + 0.48; }
    float xa = w - s * x.x;
    float xb = w - s * x.y;
    vec2 r = nsBoxHit(o, inv, vec3(min(xa, xb), y.x, z0), vec3(max(xa, xb), y.y, z1));
    if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, part + 0.1 * r.y);
  }
  float xl = w - s * 1.51;
  float tl = nsEllipsoidT(o, d, vec3(xl, 1.17, zc - 0.6), vec3(0.09, 0.13, 0.09));
  tl = nsNearer(tl, nsEllipsoidT(o, d, vec3(xl, 1.17, zc + 0.6), vec3(0.09, 0.13, 0.09)));
  if (tl > 0.0 && tl < best.x) best = vec2(tl, 5.0);
  return best;
}

vec2 nsArchHit(vec3 o, vec3 inv, float n) {
  float z0 = n * UNIT + 0.4;
  vec2 best = vec2(FAR, 0.0);
  for (int k = 0; k < 4; k++) {
    vec3 lo = vec3(-HALF + 0.23, 0.0, z0);
    vec3 hi = vec3(-HALF + 0.47, 5.6, z0 + 0.3);
    float part = 0.0;
    if (k == 1) {
      lo = vec3(HALF - 0.47, 0.0, z0); hi = vec3(HALF - 0.23, 5.6, z0 + 0.3);
    } else if (k == 2) {
      lo = vec3(-HALF + 0.15, 5.6, z0); hi = vec3(HALF - 0.15, 7.0, z0 + 0.3); part = 1.0;
    } else if (k == 3) {
      lo = vec3(-HALF - 0.1, 7.0, z0 - 0.1); hi = vec3(HALF + 0.1, 7.15, z0 + 0.4); part = 2.0;
    }
    vec2 r = nsBoxHit(o, inv, lo, hi);
    if (r.x > 0.0 && r.x < best.x) best = vec2(r.x, part);
  }
  return best;
}

vec4 nsBoardOf(float n, float s) {
  vec2 id = vec2(n, s);
  float zc = n * UNIT + 1.2 + 2.0 * nsH21(id + 93.1);
  if (nsH21(id + 93.9) < 0.45) {
    return vec4(s * (HALF - 0.55), zc, 0.24, 0.92);
  }
  return vec4(s * (HALF - 0.5), zc, 0.19 + 0.05 * nsH21(id + 94.7), 1.0 + 0.5 * nsH21(id + 95.3));
}

float nsBoardDepth(vec4 b) {
  return (b.z > 0.235) ? 0.17 : 0.13;
}

float nsBoardHit(vec3 o, vec3 inv, float n, float s) {
  vec4 b = nsBoardOf(n, s);
  float hz = nsBoardDepth(b);
  vec2 r = nsBoxHit(o, inv, vec3(b.x - b.z, 0.0, b.y - hz), vec3(b.x + b.z, b.w, b.y + hz));
  return (r.x > 0.0) ? r.x : FAR;
}

float nsBikesOf(float n, float s) {
  return 2.0 + floor(nsH21(vec2(n, s) + 95.1) * 3.0);
}

float nsBikeZ(float n, float k) {
  return n * UNIT + 0.8 + k * 0.5;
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

float nsBikeHit(vec3 o, vec3 d, float invDz, float len, float n, float s, float k, float pix) {
  float t = (nsBikeZ(n, k) - o.z) * invDz;
  if (t <= 0.0) return FAR;
  vec3 p = o + d * t;
  vec2 q = vec2(s * (s * (HALF - 0.32) - p.x), p.y);
  if (q.x < -0.4 || q.x > 1.4 || q.y > 1.15) return FAR;
  if (nsBikeSd(q) < 0.5 * t * len * pix) return t;
  return FAR;
}

vec4 nsHitStreet(vec3 o, vec3 d, vec3 inv, float len, vec3 dn, float best, float steps, float pix, float dither, float stRow0, float stSway, vec4 stHero, float quality, float songTime, int xBucket) {
  vec4 r = vec4(best, 0.0, 0.0, 0.0);
  if (d.z < 1e-3) {
    return r;
  }
  float invDz = inv.z;
  float n0 = stRow0;
  float detail = rvReadParam(27.0) * mix(0.6, 1.0, quality);
  // T0/T1 leave out the small street props (banners, boards, bikes, shrines,
  // vending machines, shop-front parts) and the people.
  bool props = !rvLowQuality(quality);
  vec2 clear = vec2(-1e9, 1e9);
  if (abs(d.x) > 1e-6) {
    float ta = (-1.4 - o.x) * inv.x;
    float tb = (1.4 - o.x) * inv.x;
    clear = vec2(min(ta, tb), max(ta, tb));
  } else if (abs(o.x) >= 1.4) {
    clear = vec2(1.0, -1.0);
  }
  if (abs(d.y) > 1e-6) {
    float ty = (7.3 - o.y) * inv.y;
    clear = (d.y > 0.0) ? vec2(max(clear.x, ty), clear.y) : vec2(clear.x, min(clear.y, ty));
  } else if (o.y <= 7.3) {
    clear = vec2(1.0, -1.0);
  }

  // Hoist the single hero row out of the 28-row loop so compilers do not keep
  // nsHeroHit's register footprint live across every street iteration.
  if (stHero.w > 0.5) {
    float hn = stHero.y;
    float hi = hn - n0;
    if (hi >= 1.0 && hi < float(ROWS) && hi < steps && n0 + floor(hi + 0.5) == hn) {
      float hta = (hn * UNIT - o.z) * invDz;
      if (hta <= r.x && !(hta >= clear.x && ((hn + 1.0) * UNIT - o.z) * invDz <= clear.y)) {
        vec2 th = nsHeroHit(o, d, inv, len, dn, hn, pix, stHero);
        if (th.x < r.x) r = vec4(th.x, 19.0 + 0.01 * th.y, hn, stHero.z);
      }
    }
  }

  int bucketBase = NS_PROP_BUCKET_BASE + xBucket * NS_PROP_BUCKET_STRIDE;
  vec4 curPack = rvReadStateV4Aligned(bucketBase);
  bool overflow = curPack.x < -0.5;
  int nextI = 1;
  for (int stepIdx = 0; stepIdx < ROWS - 1; stepIdx++) {
    int i;
    float mask;
    if (overflow) {
      i = stepIdx + 1;
      mask = 7.0;
    } else {
      if (stepIdx >= NS_PROP_BUCKET_STRIDE) break;
      int v = stepIdx / 4;
      int c = stepIdx - v * 4;
      if (c == 0 && v > 0) {
        curPack = rvReadStateV4Aligned(bucketBase + v * 4);
      }
      float entry = rvSelect4(curPack, c);
      if (entry <= 0.0) break;
      i = int(floor(entry * 0.125 + 1e-4));
      mask = entry - float(i) * 8.0;
    }
    if (i < nextI) continue;
    float n = n0 + float(i);
    float ta = (n * UNIT - o.z) * invDz;
    if (float(i) >= steps || ta > r.x) {
      break;
    }
    float tb = ((n + 1.0) * UNIT - o.z) * invDz;
    if (ta >= clear.x && tb <= clear.y) {
      float last = floor((o.z + d.z * clear.y) / UNIT) - 2.0;
      int jumpI = int(floor(max(last - n0, 0.0))) + 1;
      if (jumpI > nextI) nextI = jumpI;
      continue;
    }
    float far = max(ta, 0.0) * len - detail;
    bool small = far < 15.0 * dither;
    bool people = far < 0.6 * detail + 20.0 * dither;
    vec3 pa = o + d * max(ta, 0.0);
    vec3 pb = o + d * tb;
    vec2 lo = min(pa.xy, pb.xy);
    vec2 hi = max(pa.xy, pb.xy);

    bool doCenter = mask >= 3.5;
    float sideMask = doCenter ? (mask - 4.0) : mask;
    bool doRight = sideMask >= 1.5;
    bool doLeft = (doRight ? (sideMask - 2.0) : sideMask) >= 0.5;

    for (int k = 0; k < 2; k++) {
      if ((k == 0) ? !doLeft : !doRight) continue;
      float s = float(k) * 2.0 - 1.0;
      int row = i * 2 + k;
      vec4 shop = rvReadStateV4Aligned(264 + row * 4);
      float wall = shop.x;
      float outD = (s > 0.0) ? hi.x : -lo.x;
      // Every probe below only ever replaces `r` when it is nearer, so one
      // branchless write per candidate replaces the compare-and-store.
      if (outD > 1.4 && hi.y > 3.2) {
        float ts = nsHitSign(o, d, invDz, s, rvReadStateV4Aligned(40 + row * 4), wall);
        if (ts < r.x) r = vec4(ts, 4.0, n, s);
      }
      bool crossing = nsCrossing(n);
      if (crossing) {
        if (s == nsSignalSide(n) && lo.y < 5.85) {
          vec2 tl = nsSignalHit(o, inv, len, dn, n * UNIT + 0.25, s, pix);
          if (tl.x < r.x) r = vec4(tl.x, 5.0 + 0.01 * tl.y, n, s);
        }
      } else if (outD > HALF - 1.0 && lo.y < 2.6 && hi.y > 2.3 && shop.z > 0.5) {
        float x0 = (s > 0.0) ? (wall - 1.0) : -wall;
        vec2 ra = nsBoxHit(o, inv, vec3(x0, 2.3, n * UNIT + 0.15), vec3(x0 + 1.0, 2.6, n * UNIT + UNIT - 0.15));
        if (ra.x > 0.0 && ra.x < r.x) r = vec4(ra.x, 5.0 + ra.y, n, s);
      }
      if (props && small && outD > HALF - 2.0 && lo.y < 2.2) {
        float what = shop.y;
        if (what == 1.0 && outD > HALF - 0.85) {
          for (int ji = 0; ji < 2; ji++) {
            float j = float(ji);
            if (ji > 0 && nsH21(vec2(n, s) + 96.1) < 0.5) break;
            vec3 tb = nsBannerHit(o, d, n, s, j, stSway);
            if (tb.x < r.x) r = vec4(tb.x, 11.0 + 0.5 * tb.y, n + 0.5 * j + tb.z * 0.2, s);
          }
        } else if (what == 2.0 && outD > HALF - 0.85 && lo.y < 1.5) {
          float tb = nsBoardHit(o, inv, n, s);
          if (tb < r.x) r = vec4(tb, 14.0, n, s);
        } else if (what == 3.0 && lo.y < 1.2) {
          float bkCnt = nsBikesOf(n, s);
          for (int bi = 0; bi < 4; bi++) {
            float b = float(bi);
            if (b >= bkCnt) break;
            float tb = nsBikeHit(o, d, invDz, len, n, s, b, pix);
            if (tb < r.x) r = vec4(tb, 15.0, n + 0.2 * b, s);
          }
        } else if (what == 4.0 && lo.y < 1.6) {
          vec2 tb = nsShrineHit(o, d, inv, n, s);
          if (tb.x < r.x) r = vec4(tb.x, 12.0 + 0.1 * tb.y, n, s);
        } else if (what == 5.0 && outD > wall - 0.8 && lo.y < 1.9) {
          float vCnt = nsVendingsOf(n, s);
          for (int vi = 0; vi < 3; vi++) {
            float v = float(vi);
            if (v >= vCnt) break;
            float tv = nsVendingHit(o, inv, n, s, v);
            if (tv < r.x) r = vec4(tv, 17.0, n + 0.2 * v, s);
          }
        }
      }
      if (props && small && !crossing && hi.y > 3.1 && outD > wall - 1.0) {
        vec2 tf = nsFrontParts(o, inv, n, s, stRowFront(row), wall, lo.y, hi.y);
        if (tf.x < r.x) r = vec4(tf.x, 16.0 + 0.1 * tf.y, n, s);
      }
      if (outD > HALF - 1.2 && lo.y < 9.5 && shop.w > 0.5) {
        float tp = nsHitPole(o, d, invDz, n, s);
        if (tp < r.x) r = vec4(tp, 9.0, n, s);
      }
    }

    if (doCenter) {
      if (lo.y < 6.7 && nsStreetTorii(n, stHero)) {
        vec3 tt = nsToriiHit(o, inv, vec4(0.0, (n + 0.5) * UNIT, STREET_TORII, 0.0));
        if (tt.x > 0.0 && tt.x < r.x) r = vec4(tt.x, 18.0 + 0.1 * tt.z, n, tt.y);
      }
      if (lo.y < 7.2 && nsArchOn(n)) {
        vec2 taHit = nsArchHit(o, inv, n);
        if (taHit.x < r.x) r = vec4(taHit.x, 13.0 + 0.1 * taHit.y, n, 0.0);
      }
      if (props && people && lo.y < 2.0 && lo.x < ROAD + 0.2 && hi.x > -ROAD - 0.2) {
        for (int k = 0; k < 3; k++) {
          float pace = (k == 0) ? 1.25 : ((k == 1) ? -1.15 : 0.95);
          for (int j = 0; j < 2; j++) {
            vec4 who = stRowPerson(i * 6 + k * 2 + j);
            if (who.z <= 0.0) continue;
            float m = floor((n * UNIT - pace * songTime) / UNIT) + float(j);
            float tq = nsHitPerson(o, d, invDz, len, who, m, float(k), pix);
            if (tq < r.x) r = vec4(tq, 10.0, m, float(k));
          }
        }
      }
    }
  }
  return r;
}
#endif // !NS_PASS_ARCH
#endif // !NS_PASS_GROUND

float nsBayer4x4(int ix, int iy) {
  int idx = iy * 4 + ix;
  if (idx == 0) return 0.0;
  if (idx == 1) return 8.0;
  if (idx == 2) return 2.0;
  if (idx == 3) return 10.0;
  if (idx == 4) return 12.0;
  if (idx == 5) return 4.0;
  if (idx == 6) return 14.0;
  if (idx == 7) return 6.0;
  if (idx == 8) return 3.0;
  if (idx == 9) return 11.0;
  if (idx == 10) return 1.0;
  if (idx == 11) return 9.0;
  if (idx == 12) return 15.0;
  if (idx == 13) return 7.0;
  if (idx == 14) return 13.0;
  return 5.0;
}

void nsCameraRay(vec2 pxP, float invSizeY, vec3 stPos, float yaw, float pitch, float roll, float lens, out vec3 oOut, out vec3 dOut, out float pixOut) {
  vec2 p2 = rv_rotate(pxP, roll) * lens * 0.72;
  vec3 d = vec3(p2.x, p2.y, 1.0);
  vec2 dyz = rv_rotate(d.yz, -pitch);
  d = vec3(d.x, dyz.x, dyz.y);
  vec2 dxz = rv_rotate(d.xz, yaw);
  d = vec3(dxz.x, d.y, dxz.y);
  oOut = stPos;
  dOut = d;
  pixOut = lens * 0.72 * invSizeY * 1.2;
}
