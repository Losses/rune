// Shared constants, camera ray helper, and plan-grid readers for CRT Wall
// geometry and shading passes (`crt_wall_geom_body.glsl` and `crt_wall_view_body.glsl`).

const float BAY = 2.4;
const float BLOCK = 1.6;
const float SIDE_GAP = 0.04;
const float STACK_GAP = 0.012;
const float DEEPEST = 0.95;
const int PLAN_BAYS = 8;
const int PLAN_BLOCKS = 8;
// crt_wall.rs plan rows: floats per row and per pile (4-float aligned).
const int PLAN_STRIDE = 72;
const int PILE_STRIDE = 12;

float cwHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 sizeOf(int m) {
  if (m == 0) return vec3(0.46, 0.4, 0.4);
  if (m == 1) return vec3(0.66, 0.54, 0.5);
  if (m == 2) return vec3(0.86, 0.66, 0.6);
  if (m == 3) return vec3(0.34, 0.32, 0.34);
  if (m == 4) return vec3(0.8, 0.56, 0.5);
  if (m == 5) return vec3(0.58, 0.5, 0.52);
  return vec3(0.52, 0.7, 0.48);
}

#define CW_HAS_CAMERA_RAY 1
// Reconstruct world-space primary ray from CPU-precomputed camera basis in uHead[13..15].
vec3 cwCameraRay(vec2 pxP) {
  return normalize(uHead[13].xyz + uHead[14].xyz * pxP.x + uHead[15].xyz * pxP.y);
}

vec3 cwSafeDir(vec3 d0) {
  return vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
}

// Small whole numbers (0..7) held three bits each in one float, so a walk
// keeps a bay's widths and a pile's models in one register each. Every value
// stays below 2^24, where floats are exact.
// 8^i from three exact power-of-two factors. Every packed read and write
// inlines this, so three selects cost far less code than eight returns.
float p8(int i) {
  float v = (i >= 4) ? 4096.0 : 1.0;
  int r = i - (i / 4) * 4;
  v *= (r >= 2) ? 64.0 : 1.0;
  v *= ((r - (r / 2) * 2) == 1) ? 8.0 : 1.0;
  return v;
}

// Dividing by 8^i is exact, as it only shifts the exponent.
int packedAt(float bits, int i) {
  float v = floor(bits / p8(i));
  return int(v - 8.0 * floor(v * 0.125));
}

struct Bay {
  // boundaries 0..3, then 4 and 5
  vec4 xA;
  vec2 xB;
  // widest rank of columns 0..4, then the column count
  float w;
  // precomputed kb * BLOCK + bayLift(b)
  float y0;
};

// One-hot column selector. GLES has no dynamic indexing, and a branch chain
// per read and write is inlined into every step of every walk. Multiplying by
// an exact 0 or 1 and adding an exact 0 leaves every other lane untouched.
vec4 baySel(int i) {
  return vec4(float(i == 0), float(i == 1), float(i == 2), float(i == 3));
}

float bayX(Bay b, int i) {
  return dot(b.xA, baySel(i)) + ((i == 4) ? b.xB.x : 0.0) + ((i >= 5) ? b.xB.y : 0.0);
}

struct Pile {
  vec4 yA;
  vec4 yB;
  // models of sets 0..6, then the set count
  float m;
  float plinth;
  float push;
};

// One-hot set selector, for the same reason as baySel.
vec4 pileSel(int i) {
  return vec4(float(i == 0), float(i == 1), float(i == 2), float(i == 3));
}

float pileY(Pile p, int i) {
  return dot(p.yA, pileSel(i)) + dot(p.yB, pileSel(i - 4));
}

int pileModel(Pile p, int i) {
  return packedAt(p.m, i < 6 ? i : 6);
}

#if (!defined(RV_LITE) || defined(CW_GEOM_PASS)) && !defined(RV_NO_STATE)
int bayCount(Bay b) {
  return packedAt(b.w, 5);
}

float bayLift(float b) {
  return cwHash(vec2(b, 3.7)) * BLOCK;
}

struct Column {
  float x0;
  float x1;
  int j;
  float id;
  float y0;
  float push;
};

Column columnIn(Bay bay, float b, float kb, float x, int row) {
  int cnt = bayCount(bay);
  // Boundaries rise with index, so the columns left of x form a prefix and
  // counting them locates the column without a four-step search.
  vec4 gA = step(bay.xA, vec4(x)) * step(vec4(1.0, 2.0, 3.0, 4.0), vec4(float(cnt))) * vec4(0.0, 1.0, 1.0, 1.0);
  float g4 = (4 < cnt && x >= bay.xB.x) ? 1.0 : 0.0;
  int j = int(dot(gA, vec4(1.0)) + g4);
  Column c;
  // The column's two boundaries are the same selector read one index apart.
  for (int gk = 0; gk < 2; gk++) {
    float bx = bayX(bay, j + gk);
    if (gk == 0) {
      c.x0 = bx;
    } else {
      c.x1 = bx;
    }
  }
  c.j = j;
  c.id = b * 8.0 + float(j) + kb * 1009.0;
  c.y0 = bay.y0;
  if (row < 0) {
    float h = cwHash(vec2(c.id, 5.1));
    c.push = (h > 0.8) ? 0.25 : ((h > 0.45) ? 0.1 : 0.0);
  } else {
    c.push = 0.0;
  }
  return c;
}

int pileCount(Pile p) {
  return packedAt(p.m, 7);
}

// Slim trace-time box lookup: returns whether the set is present plus its
// AABB, vertical cell bounds, and pile index `setJ`, avoiding live shading
// fields in trace loops.
bool setBoxAt(
  Column c,
  Pile pile,
  float y,
  float gaps,
  out vec3 centre,
  out vec3 halfSz,
  out float sy0,
  out float sy1,
  out int setJ
) {
  centre = vec3(0.0);
  halfSz = vec3(0.0);
  sy0 = c.y0;
  sy1 = c.y0 + BLOCK;
  setJ = 0;
  int cnt = pileCount(pile);
  if (cnt == 0 || y < pile.yA.x) {
    return false;
  }
  float end = pileY(pile, cnt);
  if (y >= end) {
    sy0 = end;
    return false;
  }
  float fc = float(cnt);
  vec4 gA = step(pile.yA, vec4(y)) * step(vec4(1.0, 2.0, 3.0, 4.0), vec4(fc)) * vec4(0.0, 1.0, 1.0, 1.0);
  vec4 gB = step(pile.yB, vec4(y)) * step(vec4(5.0, 6.0, 7.0, 8.0), vec4(fc)) * vec4(1.0, 1.0, 1.0, 0.0);
  int j = int(dot(gA, vec4(1.0)) + dot(gB, vec4(1.0)));
  float y0 = pileY(pile, j);
  float y1 = pileY(pile, j + 1);
  int model = pileModel(pile, j);
  sy0 = y0;
  sy1 = y1;
  setJ = j;
  vec2 id = vec2(c.id, floor(y0 * 7.0));
  if (cwHash(id + 0.37) < gaps) {
    return false;
  }
  vec3 m = sizeOf(model);
  float room = c.x1 - c.x0 - SIDE_GAP - m.x;
  float side = floor(cwHash(id + 0.71) * 3.0) * 0.5;
  float x = c.x0 + 0.5 * SIDE_GAP + room * side + 0.5 * m.x;
  float depth = m.z + pile.push + 0.08 * cwHash(id + 0.93);
  float height = m.y + pile.plinth;
  centre = vec3(x, y0 + 0.5 * height, -0.5 * depth);
  halfSz = vec3(0.5 * m.x, 0.5 * height, 0.5 * depth);
  return true;
}

// ---- Plan readers from uState (crt_wall.rs layout) ----

int planRow(float b, float kb, float lift) {
  vec2 corner = uHead[12].xy;
  float bi = b - corner.x;
  float ki = kb - (floor((corner.y - lift) / BLOCK) - float(PLAN_BLOCKS / 2));
  if (bi < 0.0 || bi >= float(PLAN_BAYS) || ki < 0.0 || ki >= float(PLAN_BLOCKS)) {
    return -1;
  }
  return int(bi) + int(ki) * PLAN_BAYS;
}

Bay plannedBay(float b, float kb, float lift, out int rowOut) {
  rowOut = -1;
  int r = planRow(b, kb, lift);
  if (r >= 0) {
    int rBase = 676 + r * PLAN_STRIDE;
    vec4 hdr = rvReadStateV4Aligned(rBase);
    if (abs(hdr.x - b) < 0.25 && abs(hdr.y - kb) < 0.25) {
      rowOut = r;
      Bay bay;
      bay.xA = rvReadStateV4Aligned(rBase + 4);
      vec4 v8 = rvReadStateV4Aligned(rBase + 8);
      bay.xB = v8.xy;
      vec2 w = floor(v8.zw + 0.5);
      bay.w = w.x + 32768.0 * w.y;
      bay.y0 = hdr.z;
      return bay;
    }
  }
  float e1 = (b + 1.0) * BAY;
  Bay empty;
  empty.xA = vec4(b * BAY, e1, e1, e1);
  empty.xB = vec2(e1, e1);
  empty.w = 0.0;
  empty.y0 = kb * BLOCK + lift;
  return empty;
}

Pile plannedPile(int row, Column c) {
  Pile p;
  p.yA = vec4(0.0);
  p.yB = vec4(0.0);
  p.m = 0.0;
  p.plinth = 0.0;
  p.push = c.push;
  if (row < 0) {
    return p;
  }
  int pBase = 676 + row * PLAN_STRIDE + 12 + c.j * PILE_STRIDE;
  p.yA = rvReadStateV4Aligned(pBase);
  p.yB = rvReadStateV4Aligned(pBase + 4);
  // Models 0..3, then 4..6 with the set count, three bits each, then plinth and push.
  vec4 tail = rvReadStateV4Aligned(pBase + 8);
  vec2 m = floor(tail.xy + 0.5);
  p.m = m.x + 4096.0 * m.y;
  p.plinth = tail.z;
  p.push = tail.w;
  return p;
}
#endif
