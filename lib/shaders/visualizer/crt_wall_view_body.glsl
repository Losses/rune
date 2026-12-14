#include "prelude.glsl"

// GLSL port of HEAD:visualizer/scenes/crt-wall/{state.wgsl,wall.wgsl,view.wgsl}.
// The wall layout comes only from the Rust plan in uState; the procedural
// bay/pile generators were dropped because their nested loops, inlined into
// every trace step, made the SkSL/ANGLE/FXC compile hang on Windows.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"
uniform sampler2D uScopeBuf;
uniform sampler2D uCovers;
uniform sampler2D uPlastic;
uniform sampler2D uPlasticTone;

// The cover atlas flags whether anything is playing in its first texel. Every
// reader wants the same answer, so it is fetched once per fragment.
bool coversPlaying;

const float BAY = 2.4;
const float BLOCK = 1.6;
const float SIDE_GAP = 0.04;
const float STACK_GAP = 0.012;
const float DEEPEST = 0.95;
const int PLAN_BAYS = 8;
const int PLAN_BLOCKS = 8;
const int PLAN_POOLS = 8;
// crt_wall.rs plan rows: floats per row and per pile.
const float PLAN_STRIDE = 65.0;
const float PILE_STRIDE = 11.0;
const vec2 POOL_CELL = vec2(3.2, 2.8);

const float LINES = 96.0;
const float BLANK = 0.14;
const float TEAR_BANDS = 14.0;
const float SLIP_GAP = 0.1;
const float LINE_MIN = 0.012;
const float GHOST = 0.3;
const float COVER_AT = 1000.0;
const float TONE_KEY = 0.2;
const float GREY_DIM = 0.6;
const float GREY_TINT = 0.07;
const vec3 KEY_DIR = vec3(-0.42, 0.74, -0.53);

// ---- SkSL-safe table helpers ----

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

// Each part is fetched on its own: every call site is inlined, so a caller
// that needs only the screen must not build the whole model.
vec4 modelScreen(int m) {
  if (m == 0) return vec4(0.03, 0.04, 0.345, 0.36);
  if (m == 1) return vec4(0.04, 0.05, 0.5, 0.49);
  if (m == 2) return vec4(0.05, 0.16, 0.81, 0.62);
  if (m == 3) return vec4(0.025, 0.07, 0.315, 0.3);
  if (m == 4) return vec4(0.3, 0.05, 0.77, 0.51);
  if (m == 5) return vec4(0.04, 0.12, 0.54, 0.47);
  return vec4(0.05, 0.3, 0.47, 0.66);
}

vec4 modelPanel(int m) {
  if (m == 0) return vec4(0.36, 0.035, 0.435, 0.365);
  if (m == 1) return vec4(0.52, 0.04, 0.625, 0.5);
  if (m == 2) return vec4(0.045, 0.03, 0.815, 0.135);
  if (m == 3) return vec4(0.02, 0.012, 0.32, 0.058);
  if (m == 4) return vec4(0.03, 0.18, 0.27, 0.51);
  if (m == 5) return vec4(0.03, 0.02, 0.55, 0.095);
  return vec4(0.07, 0.04, 0.45, 0.2);
}

vec4 modelGrille(int m) {
  if (m == 0) return vec4(0.372, 0.06, 0.423, 0.2);
  if (m == 1) return vec4(0.535, 0.07, 0.61, 0.27);
  if (m == 2) return vec4(0.065, 0.045, 0.5, 0.12);
  if (m == 5) return vec4(0.04, 0.035, 0.2, 0.08);
  return vec4(-1.0);
}

vec3 modelKnob(int m, int k) {
  if (m == 0) return (k == 0) ? vec3(0.3975, 0.305, 0.021) : vec3(0.3975, 0.24, 0.015);
  if (m == 1) return (k == 0) ? vec3(0.5725, 0.43, 0.028) : vec3(0.5725, 0.35, 0.021);
  if (m == 2) return (k == 0) ? vec3(0.62, 0.0825, 0.03) : vec3(0.72, 0.0825, 0.03);
  if (m == 3) return (k == 0) ? vec3(0.235, 0.035, 0.012) : vec3(0.285, 0.035, 0.012);
  if (m == 4) return (k == 0) ? vec3(0.09, 0.1, 0.032) : vec3(0.21, 0.1, 0.032);
  if (m == 5) return (k == 0) ? vec3(0.44, 0.0575, 0.016) : vec3(0.5, 0.0575, 0.016);
  return (k == 0) ? vec3(0.17, 0.25, 0.025) : vec3(0.35, 0.25, 0.025);
}

// Screen corner radius, as a fraction of the screen's short half-axis.
float modelRound(int m) {
  if (m == 3) return 0.08;
  if (m == 4) return 0.2;
  if (m == 5) return 0.06;
  if (m == 6) return 0.3;
  return 0.16;
}

// Models 4 and 6 wear a woven panel; the rest are brushed metal.
bool modelWeave(int m) {
  return m == 4 || m == 6;
}

// ---- Bay / Column / Pile / Plan ----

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

int bayWidest(Bay b, int i) {
  return packedAt(b.w, i < 4 ? i : 4);
}

int bayCount(Bay b) {
  return packedAt(b.w, 5);
}

float bayLift(float b) {
  return cwHash(vec2(b, 3.7)) * BLOCK;
}

struct Column {
  float x0;
  float x1;
  int widest;
  int j;
  float id;
  float y0;
  float push;
};

Column columnIn(Bay bay, float b, float kb, float x) {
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
  c.widest = bayWidest(bay, j);
  c.j = j;
  c.id = b * 8.0 + float(j) + kb * 1009.0;
  c.y0 = kb * BLOCK + bayLift(b);
  float h = cwHash(vec2(c.id, 5.1));
  c.push = (h > 0.8) ? 0.25 : ((h > 0.45) ? 0.1 : 0.0);
  return c;
}

struct Pile {
  vec4 yA;
  vec4 yB;
  // models of sets 0..6, then the set count
  float m;
  float plinth;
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

int pileCount(Pile p) {
  return packedAt(p.m, 7);
}

struct Set {
  vec3 centre;
  vec3 halfSz;
  int model;
  vec2 id;
  bool on;
  float y0;
  float y1;
  float plinth;
};

Set setAt(Column c, Pile pile, float y) {
  float gaps = rvReadParam(15.0);
  Set s;
  s.centre = vec3(0.0);
  s.halfSz = vec3(0.0);
  s.model = 0;
  s.id = vec2(0.0);
  s.on = false;
  s.y0 = c.y0;
  s.y1 = s.y0 + BLOCK;
  s.plinth = 0.0;
  int cnt = pileCount(pile);
  if (cnt == 0 || y < pile.yA.x) {
    return s;
  }
  // Boundaries rise with index, so the sets below y form a prefix and counting
  // them locates the set without a six-step search. Lane L of gA is set L, and
  // lane L of gB is set L + 4; set 0 is the fallback and set 7 is never a step.
  float fc = float(cnt);
  vec4 gA = step(pile.yA, vec4(y)) * step(vec4(1.0, 2.0, 3.0, 4.0), vec4(fc)) * vec4(0.0, 1.0, 1.0, 1.0);
  vec4 gB = step(pile.yB, vec4(y)) * step(vec4(5.0, 6.0, 7.0, 8.0), vec4(fc)) * vec4(1.0, 1.0, 1.0, 0.0);
  int j = int(dot(gA, vec4(1.0)) + dot(gB, vec4(1.0)));
  float y0 = pileY(pile, j);
  float y1 = pileY(pile, j + 1);
  int model = pileModel(pile, j);
  float end = pileY(pile, cnt);
  if (y >= end) {
    s.y0 = end;
    return s;
  }
  s.y0 = y0;
  s.y1 = y1;
  s.model = model;
  vec3 m = sizeOf(s.model);
  s.id = vec2(c.id, floor(s.y0 * 7.0));
  s.on = cwHash(s.id + 0.37) >= gaps;
  float room = c.x1 - c.x0 - SIDE_GAP - m.x;
  float side = floor(cwHash(s.id + 0.71) * 3.0) * 0.5;
  float x = c.x0 + 0.5 * SIDE_GAP + room * side + 0.5 * m.x;
  float depth = m.z + c.push + 0.08 * cwHash(s.id + 0.93);
  float height = m.y + pile.plinth;
  s.plinth = pile.plinth;
  s.centre = vec3(x, s.y0 + 0.5 * height, -0.5 * depth);
  s.halfSz = vec3(0.5 * m.x, 0.5 * height, 0.5 * depth);
  return s;
}

// ---- Plan readers from uState (crt_wall.rs layout) ----

// Consecutive state floats share their address math and their Float24 decode.
// Every lane runs exactly the operations rvReadStateF runs on its own, in the
// same order, so the decoded values are unchanged.
vec4 rvStateDecode(vec4 t0, vec4 t1, vec4 t2, vec4 t3) {
  vec4 r = floor(vec4(t0.r, t1.r, t2.r, t3.r) * 255.0 + 0.5);
  vec4 g = floor(vec4(t0.g, t1.g, t2.g, t3.g) * 255.0 + 0.5);
  vec4 b = floor(vec4(t0.b, t1.b, t2.b, t3.b) * 255.0 + 0.5);
  vec4 neg = step(vec4(128.0), r);
  vec4 expBiased = r - 128.0 * neg;
  vec4 nz = step(vec4(0.5), expBiased);
  vec4 mant = (g * 256.0 + b) * (1.0 / 65536.0);
  return nz * (1.0 - 2.0 * neg) * (1.0 + mant) * exp2(max(expBiased, vec4(1.0)) - 63.0);
}

vec4 rvStateV4(float idx) {
  vec4 k = floor(vec4(idx) + vec4(0.0, 1.0, 2.0, 3.0) + 0.001);
  vec4 r = floor(k / 256.0);
  vec4 col = k - r * 256.0;
  vec4 row = 4.0 + r;
  vec4 ux = (floor(col + 0.001) + 0.5) / 256.0;
  vec4 uy = (floor(row + 0.001) + 0.5) / max(uTierInfo.w, 32.0);
  return rvStateDecode(
    texture(uState, vec2(ux.x, uy.x)),
    texture(uState, vec2(ux.y, uy.y)),
    texture(uState, vec2(ux.z, uy.z)),
    texture(uState, vec2(ux.w, uy.w)));
}

vec2 rvStateV2(float idx) {
  vec2 k = floor(vec2(idx) + vec2(0.0, 1.0) + 0.001);
  vec2 r = floor(k / 256.0);
  vec2 col = k - r * 256.0;
  vec2 row = 4.0 + r;
  vec2 ux = (floor(col + 0.001) + 0.5) / 256.0;
  vec2 uy = (floor(row + 0.001) + 0.5) / max(uTierInfo.w, 32.0);
  vec4 t0 = texture(uState, vec2(ux.x, uy.x));
  vec4 t1 = texture(uState, vec2(ux.y, uy.y));
  vec2 rr = floor(vec2(t0.r, t1.r) * 255.0 + 0.5);
  vec2 gg = floor(vec2(t0.g, t1.g) * 255.0 + 0.5);
  vec2 bb = floor(vec2(t0.b, t1.b) * 255.0 + 0.5);
  vec2 neg = step(vec2(128.0), rr);
  vec2 expBiased = rr - 128.0 * neg;
  vec2 nz = step(vec2(0.5), expBiased);
  vec2 mant = (gg * 256.0 + bb) * (1.0 / 65536.0);
  return nz * (1.0 - 2.0 * neg) * (1.0 + mant) * exp2(max(expBiased, vec2(1.0)) - 63.0);
}

int planRow(float b, float kb, float lift, vec2 corner) {
  float bi = b - corner.x;
  float ki = kb - (floor((corner.y - lift) / BLOCK) - float(PLAN_BLOCKS / 2));
  if (bi < 0.0 || bi >= float(PLAN_BAYS) || ki < 0.0 || ki >= float(PLAN_BLOCKS)) {
    return -1;
  }
  return int(bi) + int(ki) * PLAN_BAYS;
}

Bay plannedBay(float b, float kb, float lift, vec2 corner, out int rowOut) {
  rowOut = -1;
  int r = planRow(b, kb, lift, corner);
  if (r >= 0) {
    float rBase = 676.0 + float(r) * PLAN_STRIDE;
    vec4 key = rvStateV4(rBase);
    if (abs(key.x - b) < 0.25 && abs(key.y - kb) < 0.25) {
      rowOut = r;
      Bay bay;
      bay.xA = vec4(0.0);
      bay.xB = vec2(0.0);
      bay.w = 0.0;
      // Boundaries 0..5 and the two packed widest words are two vectors back to
      // back, so they share one call site.
      for (int gk = 0; gk < 2; gk++) {
        vec4 v4 = rvStateV4(rBase + 2.0 + float(gk) * 4.0);
        if (gk == 0) {
          bay.xA = v4;
        } else {
          bay.xB = v4.xy;
          vec2 w = floor(v4.zw + 0.5);
          bay.w = w.x + 32768.0 * w.y;
        }
      }
      return bay;
    }
  }
  // Outside the plan window the bay is empty. The procedural generator that
  // used to fill it (nested loops over packed widths/models) was inlined into
  // every trace step and blew up the SkSL/ANGLE/FXC compile on Windows; the
  // plan covers the camera's view, so this only empties far off-screen bays.
  float e1 = (b + 1.0) * BAY;
  Bay empty;
  empty.xA = vec4(b * BAY, e1, e1, e1);
  empty.xB = vec2(e1, e1);
  empty.w = 0.0;
  return empty;
}

Pile plannedPile(int row, Column c) {
  Pile p;
  p.yA = vec4(0.0);
  p.yB = vec4(0.0);
  p.m = 0.0;
  p.plinth = 0.0;
  if (row < 0) {
    return p;
  }
  float pBase = 676.0 + float(row) * PLAN_STRIDE + 10.0 + float(c.j) * PILE_STRIDE;
  // The pile's two boundary words and its model/plinth tail are three
  // consecutive vector reads, so they share one call site.
  for (int gk = 0; gk < 3; gk++) {
    vec4 v4 = rvStateV4(pBase + float(gk) * 4.0);
    if (gk == 0) {
      p.yA = v4;
    } else if (gk == 1) {
      p.yB = v4;
    } else {
      // Models 0..3, then 4..6 with the set count, three bits each, then plinth.
      vec2 m = floor(v4.xy + 0.5);
      p.m = m.x + 4096.0 * m.y;
      p.plinth = v4.z;
    }
  }
  return p;
}

Set setFromPlan(float x, float y, vec2 corner) {
  float b = floor(x / BAY);
  float lift = bayLift(b);
  float kb = floor((y - lift) / BLOCK);
  int row = -1;
  Bay bay = plannedBay(b, kb, lift, corner, row);
  Column c = columnIn(bay, b, kb, x);
  return setAt(c, plannedPile(row, c), y);
}

vec4 boxHit(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  vec3 m = 1.0 / rd;
  vec3 n = m * (ro - c);
  vec3 k = abs(m) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float nearT = max(max(t1.x, t1.y), t1.z);
  float farT = min(min(t2.x, t2.y), t2.z);
  if (nearT > farT || farT < 0.0) {
    return vec4(1e9, 0.0, 0.0, -1.0);
  }
  vec3 nrm = -sign(rd) * step(t1.yzx, t1.xyz) * step(t1.zxy, t1.xyz);
  return vec4(max(nearT, 0.0), nrm);
}

struct Hit {
  float t;
  vec3 n;
  int kind;
  Set tv;
  vec4 slot;
};

// The bay and pile readers are pure functions of the step's cell, so each step
// reads them fresh. Caching them across steps in a carried struct made FXC build
// a select tree over every plan fetch at every unrolled step (the key guard
// chooses between the new fetches and the carried ones), which blew up the
// Windows compile; reading them unconditionally keeps each step's fetches
// dependent only on that step's ray position and holds no plan state live
// across iterations.
Hit traceWith(vec3 o, vec3 d0, int steps, float start, vec2 corner) {
  Hit hit;
  hit.t = 1e9;
  hit.n = vec3(0.0, 0.0, -1.0);
  hit.kind = 0;
  hit.slot = vec4(0.0);
  vec3 d = vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
  float ta = (-DEEPEST - o.z) / d.z;
  float tb = -o.z / d.z;
  float t = max(max(min(ta, tb), 0.0), start);
  float tEnd = max(ta, tb);
  if (tEnd <= 0.0) {
    return hit;
  }
  for (int k = 0; k < 24; k++) {
    if (k >= steps || t >= tEnd) {
      break;
    }
    vec3 p = o + d * (t + 1e-4);
    float b = floor(p.x / BAY);
    float lift = bayLift(b);
    float kb = floor((p.y - lift) / BLOCK);
    int row;
    Bay bay = plannedBay(b, kb, lift, corner, row);
    Column col = columnIn(bay, b, kb, p.x);
    Pile pile = plannedPile(row, col);
    Set s = setAt(col, pile, p.y);
    if (s.on) {
      vec4 h = boxHit(o, d, s.centre, s.halfSz);
      if (h.x < 1e8) {
        hit.t = h.x;
        hit.n = h.yzw;
        hit.kind = 1;
        hit.tv = s;
        hit.slot = vec4(col.x0, col.x1, s.y0, s.y1);
        return hit;
      }
    }
    float tx = ((d.x > 0.0 ? col.x1 : col.x0) - o.x) / d.x;
    float ty = ((d.y > 0.0 ? s.y1 : s.y0) - o.y) / d.y;
    t = max(min(tx, ty), t + 1e-4);
  }
  if (d.z > 0.0 && t >= tEnd) {
    hit.t = tb;
    hit.n = vec3(0.0, 0.0, -1.0);
    hit.kind = 2;
  }
  return hit;
}

bool boxHits(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  vec3 m = 1.0 / rd;
  vec3 n = m * (ro - c);
  vec3 k = abs(m) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float nearT = max(max(t1.x, t1.y), t1.z);
  float farT = min(min(t2.x, t2.y), t2.z);
  return nearT <= farT && farT >= 0.0 && nearT < 1e8;
}

// Occlusion-only shadow walk for keylit(): bounded to 10 steps (the maximum
// shadow step count) and returning only whether a set blocks the ray, so FXC
// does not unroll traceWith()'s 24-step loop a second time.
bool traceShadow(vec3 o, vec3 d0, int steps, float start, vec2 corner) {
  vec3 d = vec3(
    abs(d0.x) < 1e-6 ? 1e-6 : d0.x,
    abs(d0.y) < 1e-6 ? 1e-6 : d0.y,
    abs(d0.z) < 1e-6 ? 1e-6 : d0.z
  );
  float ta = (-DEEPEST - o.z) / d.z;
  float tb = -o.z / d.z;
  float t = max(max(min(ta, tb), 0.0), start);
  float tEnd = max(ta, tb);
  if (tEnd <= 0.0) {
    return false;
  }
  for (int k = 0; k < 10; k++) {
    if (k >= steps || t >= tEnd) {
      break;
    }
    vec3 p = o + d * (t + 1e-4);
    float b = floor(p.x / BAY);
    float lift = bayLift(b);
    float kb = floor((p.y - lift) / BLOCK);
    int row;
    Bay bay = plannedBay(b, kb, lift, corner, row);
    Column col = columnIn(bay, b, kb, p.x);
    Pile pile = plannedPile(row, col);
    Set s = setAt(col, pile, p.y);
    if (s.on && boxHits(o, d, s.centre, s.halfSz)) {
      return true;
    }
    float tx = ((d.x > 0.0 ? col.x1 : col.x0) - o.x) / d.x;
    float ty = ((d.y > 0.0 ? s.y1 : s.y0) - o.y) / d.y;
    t = max(min(tx, ty), t + 1e-4);
  }
  return false;
}

// ---- Channels & Pictures ----

struct Screen {
  int chan;
  float seed;
  int old_chan;
  float old_seed;
  float roll;
};

// The two channel picks a screen makes share everything but the step hash, so
// the weights and the region hash are computed once for both.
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

vec2 heroPicture(float heroKind, float heroPick, float coversCount) {
  float n = min(coversCount, 64.0);
  int kind = int(floor(heroKind + 0.5));
  bool library = n > 1.5;
  float cell = 1.0 + floor(min(heroPick * float(int(max(n, 2.0)) - 1), max(n, 2.0) - 2.0));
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

Screen screenOf(Set s, float count, float stepAge, float stDark, float stSection, float heroOn, vec2 heroId, float heroKind, float heroPick, float coverW, float coversCount) {
  Screen sc;
  if (heroOn > 0.5 && s.id.x == heroId.x && s.id.y == heroId.y) {
    vec2 h = heroPicture(heroKind, heroPick, coversCount);
    sc.chan = int(floor(h.x + 0.5));
    sc.seed = h.y;
    sc.old_chan = sc.chan;
    sc.old_seed = sc.seed;
    sc.roll = 1.0;
    return sc;
  }
  float share = clamp(rvReadParam(0.0), 0.01, 1.0);
  float changeTime = rvReadParam(1.0);
  float h = cwHash(s.id + 2.9);
  float kk = floor(count * share + h);
  float groupP = rvReadParam(9.0);
  vec2 region = floor(s.centre.xy / vec2(1.8, 1.3));
  bool dark = cwHash(s.id * 1.37 + vec2(stSection, 4.4)) < stDark;
  float regionU = cwHash(region + vec2(stSection * 7.1, 2.3));
  float snowW = max(rvReadParam(3.0), 0.0);
  float scopeW = max(rvReadParam(4.0), 0.0);
  float coverP = max(rvReadParam(5.0) * coverW * (coversCount > 0.5 ? 1.0 : 0.0), 0.0);
  float wSum = max(snowW + scopeW + coverP, 1e-3);
  sc.chan = chanPick(kk, s.id, dark, groupP, regionU, snowW, scopeW, wSum);
  sc.seed = cwHash(s.id + vec2(kk * 0.61, 0.0)) * 97.0;
  sc.old_chan = sc.chan;
  sc.old_seed = sc.seed;
  sc.roll = 1.0;
  float before = floor((count - 1.0) * share + h);
  if (stepAge < changeTime && kk != before) {
    sc.old_chan = chanPick(before, s.id, dark, groupP, regionU, snowW, scopeW, wSum);
    sc.old_seed = cwHash(s.id + vec2(before * 0.61, 0.0)) * 97.0;
    sc.roll = stepAge / max(changeTime, 1e-4);
  }
  return sc;
}

float rollEase(float x) {
  float r = 1.0 - sat(x);
  return 1.0 - r * r * r;
}

float coverCell(float seed, float coversCount) {
  float n = min(coversCount, 64.0);
  if (seed >= COVER_AT) {
    return min(floor(seed - COVER_AT + 0.5), max(n - 1.0, 0.0));
  }
  if (n <= 1.5) {
    return 0.0;
  }
  float nowP = rvReadParam(7.0);
  bool now = fract(seed * 5.31) < nowP;
  bool playing = coversPlaying;
  if (now && playing) {
    return 0.0;
  }
  return 1.0 + min(floor(fract(seed * 0.7310) * (n - 1.0)), max(n - 2.0, 0.0));
}

vec3 channelGlow(int chan, float seed, vec3 stPhosphor, float coversCount) {
  if (chan == 0) return stPhosphor * 0.3;
  if (chan == 1) return stPhosphor * 0.1;
  if (chan == 2 && coversCount > 0.5) {
    float k = coverCell(seed, coversCount);
    float kx = mod(k, 8.0);
    float ky = floor(k / 8.0);
    vec3 c0 = rv_srgb_to_linear(texture(uCovers, (vec2(kx, ky) + vec2(0.3, 0.3)) / 8.0).rgb);
    vec3 c1 = rv_srgb_to_linear(texture(uCovers, (vec2(kx, ky) + vec2(0.7, 0.3)) / 8.0).rgb);
    vec3 c2 = rv_srgb_to_linear(texture(uCovers, (vec2(kx, ky) + vec2(0.3, 0.7)) / 8.0).rgb);
    vec3 c3 = rv_srgb_to_linear(texture(uCovers, (vec2(kx, ky) + vec2(0.7, 0.7)) / 8.0).rgb);
    return (c0 + c1 + c2 + c3) * 0.25 * 0.35 * rvReadParam(8.0);
  }
  return vec3(0.0);
}

float screensLight() {
  return rvReadParam(12.0) * (1.0 + rvReadParam(13.0) * (0.45 * rvReadInput(6.0) - 0.25));
}

vec3 screenGlow(Screen sc, vec3 stPhosphor, float coversCount) {
  // The new picture and the one it rolls over are the same lookup twice; a
  // roll that has finished has no old picture, so the loop stops after one.
  vec3 c = vec3(0.0);
  for (int gk = 0; gk < 2; gk++) {
    if (gk == 1 && sc.roll >= 1.0) {
      break;
    }
    vec3 g = channelGlow((gk == 0) ? sc.chan : sc.old_chan, (gk == 0) ? sc.seed : sc.old_seed, stPhosphor, coversCount);
    c = (gk == 0) ? g : mix(g, c, rollEase(sc.roll));
  }
  return c * screensLight();
}

vec3 phosphorCol(float v, vec3 stPhosphor) {
  return stPhosphor * v + vec3(max(v - 0.85, 0.0) * 0.7);
}

float drawSnow(vec2 s, float asp, float seed, float fade, float stBar) {
  float t = uTimeInfo.z;
  vec2 g = floor(vec2(s.x * asp * LINES * 2.0, s.y * LINES));
  float n = cwHash(g + vec2(floor(t * 30.0) * 13.17, seed * 7.3));
  float bar = 0.18 * smoothstep(0.82, 1.0, sin(s.y * 3.0 - stBar * 1.7 + seed));
  return mix(n, 0.5, fade * 0.4) * 0.3 + bar * 0.7;
}

float drawScope(vec2 s, float asp, float seed, float fade) {
  float v = 0.0;
  if (fract(seed) < 0.5) {
    vec2 q = vec2((s.x - 0.5) * asp, s.y - 0.5) * 2.1;
    if (abs(q.x) < 1.0 && abs(q.y) < 1.0) {
      v = texture(uScopeBuf, vec2(0.25 + q.x * 0.25, 0.5 - q.y * 0.5)).r;
    }
  } else {
    v = texture(uScopeBuf, vec2(0.5 + clamp(s.x, 0.001, 0.999) * 0.5, 1.0 - s.y)).r;
  }
  vec2 g = abs(fract(s * vec2(10.0, 8.0)) - 0.5);
  float line = smoothstep(0.47, 0.49, max(g.x, g.y)) * (1.0 - fade);
  return 1.3 * v + 0.05 * line;
}

vec3 drawCover(vec2 s, float asp, float seed, float foot, float coversCount) {
  if (coversCount < 0.5) {
    return vec3(0.0);
  }
  float k = coverCell(seed, coversCount);
  float side = 0.94;
  vec2 f = vec2((s.x - 0.5) * asp, s.y - 0.5) / side + 0.5;
  if (f.x < 0.0 || f.y < 0.0 || f.x > 1.0 || f.y > 1.0) {
    return vec3(0.0);
  }
  float kx = mod(k, 8.0);
  float ky = floor(k / 8.0);
  vec2 uv = (vec2(kx, ky) + clamp(vec2(f.x, 1.0 - f.y), vec2(0.01), vec2(0.99))) / 8.0;
  vec3 c = rv_srgb_to_linear(texture(uCovers, uv).rgb) * rvReadParam(8.0);
  float triad = fract(s.x * asp * LINES * 1.3) * 3.0;
  vec3 mask = vec3(triad < 1.0 ? 1.0 : 0.0, (triad >= 1.0 && triad < 2.0) ? 1.0 : 0.0, triad >= 2.0 ? 1.0 : 0.0);
  float fine = 1.0 - smoothstep(0.15, 0.4, foot * LINES * 1.3 * 3.0);
  return c * mix(vec3(1.0), 0.4 + 1.8 * mask, fine * 0.6);
}

struct Pic {
  vec3 rest;
  vec3 cover;
};

Pic picMix(Pic a, Pic b, float t) {
  Pic p;
  p.rest = mix(a.rest, b.rest, t);
  p.cover = mix(a.cover, b.cover, t);
  return p;
}

Pic picScale(Pic a, float k) {
  Pic p;
  p.rest = a.rest * k;
  p.cover = a.cover * k;
  return p;
}

Pic noPic() {
  Pic p;
  p.rest = vec3(0.0);
  p.cover = vec3(0.0);
  return p;
}

Pic pictureAt(int chan, float seed, vec2 s, float asp, float foot, float stBar, vec3 stPhosphor, float coversCount) {
  float fade = smoothstep(0.5, 1.5, foot * LINES);
  if (chan == 0) {
    float v = drawSnow(s, asp, seed, fade, stBar);
    Pic p;
    p.rest = mix(vec3(v), phosphorCol(v, stPhosphor), 0.3);
    p.cover = vec3(0.0);
    return p;
  }
  if (chan == 1) {
    Pic p;
    p.rest = phosphorCol(drawScope(s, asp, seed, fade), stPhosphor);
    p.cover = vec3(0.0);
    return p;
  }
  if (chan == 2) {
    Pic p;
    p.rest = vec3(0.0);
    p.cover = drawCover(s, asp, seed, foot, coversCount);
    return p;
  }
  return noPic();
}

int wayNow(float stWay) {
  int cw = int(floor(rvReadParam(2.0) + 0.5));
  if (cw > 0) {
    return cw - 1;
  }
  return int(clamp(floor(stWay + 0.5), 0.0, 4.0));
}

// One picture a screen shows: its channel, seed, position and footprint.
struct PicTap {
  int chan;
  float seed;
  vec2 at;
  float foot;
};

// Rolling the new picture in from the top (`down`) or the bottom: the old
// picture, the new one, or the blank gap between them (returns the tap count).
int rollOver(Screen sc, vec2 s, float foot, bool down, out PicTap a) {
  float y = down ? (1.0 - s.y) : s.y;
  float up = rollEase(sc.roll) * (1.0 + BLANK);
  float band = floor(y * TEAR_BANDS);
  float tick = floor(sc.roll * 6.0) + sc.seed;
  float torn = step(0.7, cwHash(vec2(band, tick)));
  float tear = (cwHash(vec2(band + 31.0, tick * 1.7)) - 0.5) * 0.3 * torn * sin(PI * sc.roll);
  float x = s.x + tear;
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (y >= up) {
    float v = y - up;
    a = PicTap(sc.old_chan, sc.old_seed, vec2(x, down ? (1.0 - v) : v), foot);
    return 1;
  }
  if (y <= up - BLANK) {
    float v = y - up + BLANK + 1.0;
    a = PicTap(sc.chan, sc.seed, vec2(x, down ? (1.0 - v) : v), foot);
    return 1;
  }
  return 0;
}

// Sliding the new picture in from a side.
int slipPic(Screen sc, vec2 s, float foot, out PicTap a) {
  float dir = (cwHash(vec2(sc.old_seed, 3.3)) < 0.5) ? -1.0 : 1.0;
  float at = rollEase(sc.roll) * (1.0 + SLIP_GAP);
  float band = floor(s.y * TEAR_BANDS);
  float tick = floor(sc.roll * 6.0) + sc.seed;
  float shear = sin(PI * sc.roll) * ((s.y - 0.5) * 0.5 + (cwHash(vec2(band, tick)) - 0.5) * 0.25);
  float x = (dir < 0.0) ? (1.0 - (s.x + shear)) : (s.x + shear);
  float u = x - at;
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (u >= 0.0) {
    a = PicTap(sc.old_chan, sc.old_seed, vec2(dir < 0.0 ? (1.0 - u) : u, s.y), foot);
    return 1;
  }
  if (u <= -SLIP_GAP) {
    float v = u + 1.0 + SLIP_GAP;
    a = PicTap(sc.chan, sc.seed, vec2(dir < 0.0 ? (1.0 - v) : v, s.y), foot);
    return 1;
  }
  return 0;
}

// The old picture collapsing to a line, then the new one opening from it.
int collapsePic(Screen sc, vec2 s, float foot, out PicTap a) {
  bool closing = sc.roll < 0.5;
  float k = 1.0;
  if (closing) {
    float u = sat(sc.roll / 0.45);
    k = (1.0 - u) * (1.0 - u);
  } else {
    float u = sat((sc.roll - 0.55) / 0.45);
    k = 1.0 - (1.0 - u) * (1.0 - u);
  }
  k = max(k, LINE_MIN);
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (abs(s.y - 0.5) > 0.5 * k) {
    return 0;
  }
  vec2 at = vec2(s.x, 0.5 + (s.y - 0.5) / k);
  if (closing) {
    a = PicTap(sc.old_chan, sc.old_seed, at, foot / k);
  } else {
    a = PicTap(sc.chan, sc.seed, at, foot / k);
  }
  return 1;
}

// The picture on a screen, changing channel the way the wall does now. Every way
// shows at most two pictures, so they are worked out first and drawn through one
// pictureAt call site.
Pic screenPicture(Screen sc, vec2 s, float asp, float foot, float stBar, float stWay, vec3 stPhosphor, float coversCount) {
  PicTap a = PicTap(sc.chan, sc.seed, s, foot);
  PicTap b = a;
  float g = 0.0;
  int taps = 1;
  if (sc.roll < 1.0) {
    int w = wayNow(stWay);
    if (w == 1) {
      taps = rollOver(sc, s, foot, true, a);
    } else if (w == 2) {
      taps = slipPic(sc, s, foot, a);
    } else if (w == 3) {
      taps = collapsePic(sc, s, foot, a);
    } else if (w == 4) {
      vec2 cell = floor(vec2(s.x * asp * LINES * 2.0, s.y * LINES));
      float n = cwHash(cell + vec2(floor(uTimeInfo.z * 30.0) * 5.3, sc.seed * 3.1));
      PicTap snowy = PicTap(0, sc.seed + 7.0, s, foot);
      vec2 off = vec2(0.04, 0.0);
      if (sc.roll < 0.5) {
        float t = smoothstep(0.0, 0.5, sc.roll);
        if (n < t) {
          a = snowy;
        } else {
          g = GHOST * smoothstep(0.0, 0.3, sc.roll);
          a = PicTap(sc.old_chan, sc.old_seed, s, foot);
          b = PicTap(sc.old_chan, sc.old_seed, s + off, foot);
          taps = 2;
        }
      } else {
        float t = smoothstep(0.5, 1.0, sc.roll);
        if (n >= t) {
          a = snowy;
        } else {
          g = GHOST * (1.0 - t);
          a = PicTap(sc.chan, sc.seed, s, foot);
          b = PicTap(sc.chan, sc.seed, s + off, foot);
          taps = 2;
        }
      }
    } else {
      taps = rollOver(sc, s, foot, false, a);
    }
  }
  Pic first = noPic();
  Pic second = noPic();
  for (int k = 0; k < 2; k++) {
    if (k >= taps) {
      break;
    }
    PicTap t;
    if (k == 0) {
      t = a;
    } else {
      t = b;
    }
    Pic pk = pictureAt(t.chan, t.seed, t.at, asp, t.foot, stBar, stPhosphor, coversCount);
    if (k == 0) {
      first = pk;
    } else {
      second = pk;
    }
  }
  if (taps == 2) {
    return picMix(first, second, g);
  }
  return first;
}

Pic screenLight(Screen sc, vec2 s0, float asp, float foot, float stBar, float stWay, vec3 stPhosphor, float coversCount) {
  vec2 c = s0 - 0.5;
  vec2 s = c * (1.0 + 0.08 * dot(c, c)) + 0.5;
  Pic v = screenPicture(sc, s, asp, foot, stBar, stWay, stPhosphor, coversCount);
  float lines = 0.5 + 0.5 * cos(s.y * LINES * TAU);
  float k = mix(1.0, 0.6 + 0.4 * lines, 1.0 - smoothstep(0.35, 0.6, foot * LINES)) * sat(1.0 - 1.6 * dot(c, c));
  v = picScale(v, k * screensLight());
  Pic res;
  res.rest = max(v.rest, vec3(0.0));
  res.cover = max(v.cover, vec3(0.0));
  return res;
}

// ---- Surfaces ----

struct Finish {
  vec3 albedo;
  float shine;
  float sharp;
  bool wood;
  float age;
};

float ageOf(Set s) {
  return sat(pow(max(cwHash(s.id + 0.47), 0.0), 0.6) * rvReadParam(17.0));
}

Finish baseFinish(Set s) {
  float h = cwHash(s.id + 0.53);
  int f = 0;
  if (s.model == 0) {
    f = (h > 0.75) ? 5 : ((h > 0.4) ? 1 : 0);
  } else if (s.model == 1) {
    f = (h > 0.8) ? 1 : ((h > 0.45) ? 0 : 2);
  } else if (s.model == 2) {
    f = (h > 0.6) ? 0 : 3;
  } else if (s.model == 3) {
    f = (h > 0.8) ? 4 : ((h > 0.5) ? 2 : 1);
  } else if (s.model == 4) {
    f = 3;
  } else if (s.model == 5) {
    f = (h > 0.5) ? 4 : 2;
  } else {
    f = (h > 0.5) ? 1 : 3;
  }
  if (cwHash(s.id + 0.19) < rvReadParam(18.0)) {
    f = 5;
  }
  Finish fin;
  fin.age = 0.0;
  if (f == 1) {
    fin.albedo = vec3(0.42, 0.37, 0.28); fin.shine = 0.3; fin.sharp = 30.0; fin.wood = false;
  } else if (f == 2) {
    fin.albedo = vec3(0.2, 0.21, 0.22); fin.shine = 0.45; fin.sharp = 40.0; fin.wood = false;
  } else if (f == 3) {
    fin.albedo = vec3(0.17, 0.08, 0.035); fin.shine = 0.35; fin.sharp = 30.0; fin.wood = true;
  } else if (f == 4) {
    fin.albedo = vec3(0.012); fin.shine = 1.2; fin.sharp = 120.0; fin.wood = false;
  } else if (f == 5) {
    fin.albedo = vec3(0.3, 0.045, 0.03); fin.shine = 0.35; fin.sharp = 30.0; fin.wood = false;
  } else {
    fin.albedo = vec3(rvReadParam(16.0)); fin.shine = 0.25; fin.sharp = 24.0; fin.wood = false;
  }
  return fin;
}

Finish aged(Finish f, Set s) {
  Finish a = f;
  a.age = ageOf(s);
  float tint = cwHash(s.id + 0.67) - 0.5;
  a.albedo *= (0.8 + 0.4 * cwHash(s.id + 0.61)) * vec3(1.0 + 0.12 * tint, 1.0, 1.0 - 0.12 * tint);
  if (!f.wood) {
    float light = smoothstep(0.05, 0.2, rv_luma(f.albedo));
    a.albedo = mix(a.albedo, a.albedo * vec3(1.06, 0.94, 0.66), a.age * light);
    a.albedo += vec3(0.022, 0.019, 0.015) * a.age * (1.0 - light);
  } else {
    a.albedo = mix(a.albedo, a.albedo * 1.4 + vec3(0.015, 0.01, 0.005), a.age * 0.35);
  }
  a.shine *= 1.0 - 0.6 * a.age;
  a.sharp *= 1.0 - 0.4 * a.age;
  return a;
}

Finish finishOf(Set s) {
  return aged(baseFinish(s), s);
}

void faceAxes(vec3 n, out vec3 ax0, out vec3 ax1) {
  vec3 an = abs(n);
  if (an.y > 0.5) {
    ax0 = vec3(1.0, 0.0, 0.0);
    ax1 = vec3(0.0, 0.0, 1.0);
  } else if (an.x > 0.5) {
    ax0 = vec3(0.0, 0.0, 1.0);
    ax1 = vec3(0.0, 1.0, 0.0);
  } else {
    ax0 = vec3(1.0, 0.0, 0.0);
    ax1 = vec3(0.0, 1.0, 0.0);
  }
}

vec4 samplePlastic(vec3 p, vec3 ax0, vec3 ax1, vec2 seed) {
  float surfaceP = rvReadParam(19.0);
  vec2 uv = fract(vec2(dot(p, ax0), dot(p, ax1)) / 0.4 + seed);
  vec3 rgb = texture(uPlastic, uv).rgb;
  float tone = texture(uPlasticTone, uv).r;
  return vec4((rgb.xy * 2.0 - 1.0) * surfaceP, mix(1.0, rgb.z, surfaceP), mix(0.5, tone, surfaceP));
}

vec2 sampleWood(vec3 p, vec3 ax0, vec3 ax1, float foot, float seed, float quality) {
  float u = dot(p, ax0);
#ifdef RV_T0
  // T0 draws straight rings with the grain's mean brightness.
  float v = dot(p, ax1);
#else
  float v = dot(p, ax1) + 0.012 * rv_noise(vec2(u * 3.0, seed));
#endif
  if (quality > 0.875) {
    v += 0.004 * rv_noise(vec2(u * 20.0, seed + 5.0));
  }
  float ring = fract(v * 70.0 + seed);
  float fine = 1.0 - smoothstep(0.004, 0.012, foot);
  float streak = mix(0.5, smoothstep(0.0, 0.5, ring) * smoothstep(1.0, 0.6, ring), fine);
#ifdef RV_T0
  float broad = 0.5;
#else
  float broad = 0.5 + 0.5 * rv_noise(vec2(u * 1.5, v * 12.0 + seed));
#endif
  return vec2(0.7 + 0.35 * streak + 0.25 * broad, (ring - 0.5) * 0.15 * fine);
}

vec3 roundedNormal(vec3 n, vec3 q, vec3 halfSz, vec3 ax0, vec3 ax1, float r, float foot) {
  float wide = max(r, foot * 1.5);
  float lean = r / wide;
  float eu = sat(1.0 - (dot(halfSz, abs(ax0)) - abs(dot(q, ax0))) / wide) * lean;
  float ev = sat(1.0 - (dot(halfSz, abs(ax1)) - abs(dot(q, ax1))) / wide) * lean;
  return n * sqrt(max(1.0 - eu * eu - ev * ev, 0.0)) + ax0 * sign(dot(q, ax0)) * eu + ax1 * sign(dot(q, ax1)) * ev;
}

struct Skin {
  vec3 n;
  vec3 albedo;
  float open;
  float dull;
};

Skin getSkin(vec3 p, vec3 n0, vec3 ax0, vec3 ax1, Set s, Finish fin, float foot, float quality) {
  Skin k;
  vec2 at = vec2(dot(p, ax0), dot(p, ax1)) + s.id * vec2(0.37, 0.71);
  if (fin.wood) {
    vec2 w = sampleWood(p, ax0, ax1, foot, cwHash(s.id + 0.11) * 40.0, quality);
    k.n = normalize(n0 + ax1 * w.y);
    k.albedo = fin.albedo * w.x;
    k.open = 1.0;
  } else {
    vec4 tex = samplePlastic(p, ax0, ax1, s.id * vec2(0.37, 0.71));
    float scratches = 0.6 + 0.9 * fin.age;
    k.n = normalize(n0 + (ax0 * tex.x + ax1 * tex.y) * scratches);
    k.albedo = fin.albedo * (0.7 + 0.6 * tex.w);
    k.open = tex.z;
  }
  k.dull = 1.0;
#ifdef RV_T0
  // T0 uses the mean of the grime and of the dust instead of their noise:
  // the noise lookups were a fifth of the frame on the Mali-G52.
  k.albedo *= 1.0 - 0.6 * fin.age * 0.2;
  if (n0.y > 0.5) {
    float dust = fin.age * 0.74;
#else
  float g = rv_noise(at * 7.0) * 0.6;
  if (quality > 0.875) {
    g += rv_noise(at * 26.0) * 0.4;
  }
  k.albedo *= 1.0 - 0.6 * fin.age * smoothstep(-0.15, 0.5, g);
  if (n0.y > 0.5) {
    float dust = fin.age * (0.55 + 0.45 * smoothstep(-0.4, 0.5, rv_noise(at * 4.0)));
#endif
    k.albedo = mix(k.albedo, vec3(0.17, 0.16, 0.14), dust * 0.85);
    k.dull = 1.0 - dust;
  }
  vec3 q = p - s.centre;
  float edge = min(dot(s.halfSz, abs(ax0)) - abs(dot(q, ax0)), dot(s.halfSz, abs(ax1)) - abs(dot(q, ax1)));
  if (edge < 0.027 && fin.age > 0.0) {
    float wobble = 0.0;
    float blot = 0.0;
    if (quality > 0.625) {
      wobble = rv_noise(at * 40.0);
      blot = rv_noise(at * 9.0 + 3.0);
    }
    float rub = fin.age * (1.0 - smoothstep(0.0, 0.018 + 0.012 * wobble, edge)) * smoothstep(-0.2, 0.3, blot);
    vec3 rubTarget = fin.wood ? vec3(0.3, 0.21, 0.13) : (k.albedo * 1.6 + vec3(0.03));
    k.albedo = mix(k.albedo, rubTarget, rub);
  }
  return k;
}

float keylit(vec3 p, Hit at, float quality, vec2 corner) {
  vec3 n = at.n;
  float shadowsP = rvReadParam(22.0);
  if (dot(n, KEY_DIR) <= 0.0) return 0.0;
  // T0/T1 leave out the sets' shadows, as a shadow strength of 0 does.
  if (shadowsP <= 0.0 || rvLowQuality(quality)) return 1.0;
  int steps = (quality > 0.375) ? 10 : ((quality > 0.125) ? 6 : 4);
  vec3 o = p + n * 0.003;
  float start = 0.0;
  int left = steps;
  if (at.kind == 1) {
    float tx = ((KEY_DIR.x > 0.0 ? at.slot.y : at.slot.x) - o.x) / KEY_DIR.x;
    float ty = ((KEY_DIR.y > 0.0 ? at.slot.w : at.slot.z) - o.y) / KEY_DIR.y;
    start = max(min(tx, ty), 1e-4);
    left = steps - 1;
  }
  bool occluded = traceShadow(o, KEY_DIR, left, start, corner);
  return 1.0 - shadowsP * (occluded ? 1.0 : 0.0);
}

vec3 calcSpill(vec3 p, vec3 n, Set s, vec2 corner, float count, float stepAge, float stDark, float stSection, float heroOn, vec2 heroId, float heroKind, float heroPick, float coverW, float coversCount, vec3 stPhosphor) {
  Set o = setFromPlan(s.centre.x + sign(n.x) * (s.halfSz.x + 0.08), p.y, corner);
  if (!o.on) {
    return vec3(0.0);
  }
  vec4 scr = modelScreen(o.model);
  vec3 low = o.centre - o.halfSz + vec3(0.0, o.plinth, 0.0);
  vec3 mid = vec3(low.x + 0.5 * (scr.x + scr.z), low.y + 0.5 * (scr.y + scr.w), low.z);
  vec3 l = mid - p;
  float r2 = dot(l, l);
  float r = sqrt(r2);
  float cosIn = max(dot(n, l / max(r, 1e-5)), 0.0);
  float cosOut = max(l.z / max(r, 1e-5), 0.0);
  float area = (scr.z - scr.x) * (scr.w - scr.y);
  Screen osc = screenOf(o, count, stepAge, stDark, stSection, heroOn, heroId, heroKind, heroPick, coverW, coversCount);
  return screenGlow(osc, stPhosphor, coversCount) * area * cosIn * cosOut / (PI * r2 + 0.02) * rvReadParam(23.0);
}

vec3 stPool(int px, int py) {
  return rvReadStateV3(52.0 + float(py * PLAN_POOLS + px) * 3.0);
}

vec3 poolOf(vec2 cell) {
  vec2 at = (cell + 0.5 + (vec2(cwHash(cell + 0.17), cwHash(cell + 0.59)) - 0.5) * 0.6) * POOL_CELL;
  return vec3(at, 0.6 + 0.6 * cwHash(cell + 0.83));
}

float samplePool(vec3 p, vec2 firstPool) {
#ifdef RV_T0
  // T0 leaves out the pools of light on the wall, as a pool strength of 0
  // does: reading nine pools was about a fifth of the frame on the Mali-G52.
  return 1.0;
#else
  vec2 base = floor(p.xy / POOL_CELL);
  vec2 rel = base - firstPool;
  bool planned = rel.x >= 1.0 && rel.y >= 1.0 && rel.x <= float(PLAN_POOLS - 2) && rel.y <= float(PLAN_POOLS - 2);
  float sum = 0.0;
  for (int ji = -1; ji <= 1; ji++) {
    for (int ii = -1; ii <= 1; ii++) {
      vec3 c;
      if (planned) {
        c = stPool(int(floor(rel.x)) + ii, int(floor(rel.y)) + ji);
      } else {
        c = poolOf(base + vec2(float(ii), float(ji)));
      }
      float r = length(p.xy - c.xy);
      sum += c.z * exp(-r * r / 1.8);
    }
  }
  return mix(1.0, 0.45 + 0.7 * min(sum, 1.2), rvReadParam(24.0));
#endif
}

vec3 lit(vec3 albedo, vec3 n, vec3 d, float key, float open, float shine, float sharp, vec3 extra, vec3 stKey) {
  float diffuse = max(dot(n, KEY_DIR), 0.0) * key;
  vec3 h = normalize(KEY_DIR - d);
  float spec = pow(max(dot(n, h), 0.0), sharp) * (sharp + 8.0) / 25.0 * shine * key * (dot(n, KEY_DIR) > 0.0 ? 1.0 : 0.0);
  vec3 fillCol = vec3(0.6, 0.65, 0.75) * rvReadParam(25.0) * (0.4 + 0.6 * max(n.y, 0.0)) * open;
  return albedo * (stKey * diffuse + fillCol + extra) + stKey * spec;
}

float rrect(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

vec3 shadeFront(
  vec3 p, vec3 d, Set s, Finish fin, float foot, float key, float quality,
  float count, float stepAge, float stBar, float stDark, float stSection, float stWay,
  float heroOn, vec2 heroId, float heroKind, float heroPick, float coverW, float coversCount,
  vec3 stPhosphor, vec3 stKey, inout vec3 coverLight
) {
  vec3 low = s.centre - s.halfSz;
  vec2 u = p.xy - low.xy - vec2(0.0, s.plinth);
  vec3 ax0;
  vec3 ax1;
  faceAxes(vec3(0.0, 0.0, -1.0), ax0, ax1);
  vec3 q = p - s.centre;
  vec3 n = vec3(0.0, 0.0, -1.0);
  Screen sc = screenOf(s, count, stepAge, stDark, stSection, heroOn, heroId, heroKind, heroPick, coverW, coversCount);
  vec3 glow = screenGlow(sc, stPhosphor, coversCount);

  // The model's parts are looked up where they are used, so they are not held
  // in registers across the screen and the skin.
  vec4 screen = modelScreen(s.model);
  vec2 sh = 0.5 * (screen.zw - screen.xy);
  vec2 sp = u - 0.5 * (screen.xy + screen.zw);
  float corner = modelRound(s.model) * min(sh.x, sh.y);
  float sd = rrect(sp, sh, corner);
  if (sd < 0.0) {
    vec2 g = sp / sh;
    vec3 gn = normalize(vec3(g * 0.2, -1.0));
    Pic pic = screenLight(sc, sp / (2.0 * sh) + 0.5, sh.x / sh.y, foot / (2.0 * sh.y), stBar, stWay, stPhosphor, coversCount);
    vec3 c = pic.rest;
    coverLight = pic.cover;
    float stop = mix(0.15, 1.0, smoothstep(0.0, 0.025 * min(sh.x, sh.y) / 0.15, -sd));
    c *= stop;
    coverLight *= stop;
    float cosv = max(dot(gn, -d), 0.0);
    float fres = 0.04 + 0.96 * pow(1.0 - cosv, 5.0);
    vec3 r = reflect(d, gn);
    vec3 room = vec3(0.006, 0.007, 0.009) * (0.5 + 0.5 * r.y);
    float toward = max(dot(r, KEY_DIR), 0.0);
    vec3 glare = stKey * pow(toward, 900.0) * 6.0 * key;
    float fillP = rvReadParam(25.0);
    float glassP = rvReadParam(20.0);
    c += vec3(0.018, 0.021, 0.02) * (stKey * max(dot(gn, KEY_DIR), 0.0) * key + vec3(fillP));
    c += (room + glare) * mix(fres, 1.0, 0.08) * glassP;
    c += stKey * pow(toward, 6.0) * 0.25 * (0.25 + fres) * key * glassP;
    float smudge = (quality > 0.625) ? rv_noise(sp * 18.0 + s.id) : 0.0;
    float film = fin.age * (0.4 + 0.6 * smoothstep(-0.2, 0.6, smudge));
    c = c * (1.0 - 0.12 * film) + film * 0.02 * (stKey * key + vec3(fillP * 4.0));
    coverLight *= 1.0 - 0.12 * film;
    float wearP = rvReadParam(17.0);
    float tag = cwHash(s.id + 0.29);
    if (tag < wearP * 0.45) {
      float cx = (cwHash(s.id + 0.31) < 0.5) ? -1.0 : 1.0;
      float cy = (cwHash(s.id + 0.37) < 0.5) ? -1.0 : 1.0;
      vec2 at = sh - vec2(0.05, 0.04) - corner * 0.3;
      vec2 local = (sp - vec2(cx, cy) * at) * vec2(cx, cy);
      if (tag < wearP * 0.28) {
        vec2 sz = vec2(0.03, 0.019);
        float rr = rrect(local, sz, 0.002);
        if (rr < 0.0) {
          float lines = step(0.5, fract((local.y + sz.y) / 0.006)) * step(abs(local.x), sz.x * 0.75) * step(abs(local.y), sz.y * 0.7);
          float fine = 1.0 - smoothstep(0.001, 0.003, foot);
          vec3 paper = mix(vec3(0.62, 0.6, 0.52), vec3(0.6, 0.5, 0.3), fin.age) * (1.0 - 0.6 * lines * fine);
          coverLight = vec3(0.0);
          return lit(paper, gn, d, key, 1.0, 0.1, 12.0, glow * 0.3, stKey);
        }
      } else {
        float along = (local.x + local.y) * 0.7071;
        float across = (local.x - local.y) * 0.7071;
        if (abs(across) < 0.011 && along > -0.06 + 0.004 * rv_noise(vec2(across * 300.0, 1.0)) && along < 0.05) {
          vec3 tape = vec3(0.42, 0.37, 0.24) * (1.0 + 0.3 * fin.age);
          coverLight *= 0.15;
          return mix(c, lit(tape, gn, d, key, 1.0, 0.3, 20.0, glow * 0.4, stKey), 0.85);
        }
      }
    }
    return c;
  }

  Skin k0 = getSkin(p, n, ax0, ax1, s, fin, foot, quality);
  vec3 albedo = k0.albedo;
  float open = k0.open;
  vec3 bent = k0.n - n;
  float shine = fin.shine * k0.dull;
  float sharp = fin.sharp;
  bool plain = true;

  float ring = 0.016;
  vec3 extra = glow * 0.7 * exp(-sd / 0.02);
  if (sd < ring) {
    float e = 0.002;
    vec2 grad = normalize(vec2(
      rrect(sp + vec2(e, 0.0), sh, corner) - rrect(sp - vec2(e, 0.0), sh, corner),
      rrect(sp + vec2(0.0, e), sh, corner) - rrect(sp - vec2(0.0, e), sh, corner)
    ));
    float lean = 0.9 * sat(ring / max(foot * 1.5, ring));
    n = normalize(vec3(-grad * lean, -1.0));
    open *= 0.75;
    extra = glow * 1.6 * (1.0 - sd / ring);
    albedo = min(albedo, vec3(0.03));
  }

  vec4 panel = modelPanel(s.model);
  vec2 ph = 0.5 * (panel.zw - panel.xy);
  vec2 pp = u - 0.5 * (panel.xy + panel.zw);
  bool alongX = ph.x > ph.y;
  float pd = rrect(pp, ph, 0.004);
  if (pd < 0.0 && sd >= ring) {
    plain = false;
    if (modelWeave(s.model)) {
      float fine = 1.0 - smoothstep(0.0008, 0.003, foot);
      vec2 wv = abs(fract(u / 0.0025) - 0.5) + abs(fract(u.yx / 0.0025) - 0.5);
      float weave = mix(0.5, 0.5 + 0.5 * sin((wv.x - wv.y) * 6.28), fine);
      albedo = (!fin.wood ? vec3(0.2, 0.18, 0.14) : vec3(0.11, 0.085, 0.06)) * (0.8 + 0.3 * weave);
      bent = vec3(0.0);
      n = normalize(vec3((weave - 0.5) * 0.3 * fine, 0.0, -1.0));
      open *= 0.8 * mix(0.6, 1.0, smoothstep(0.0, 0.008, -pd));
      shine = 0.03;
      sharp = 8.0;
    } else {
      float across = alongX ? u.y : u.x;
      float streak = cwHash(vec2(floor(across * 2400.0), s.id.x)) - 0.5;
      float fine = 1.0 - smoothstep(0.0003, 0.0012, foot);
      float b = streak * 0.25 * fine;
      bent = vec3(0.0);
      n = normalize(vec3(alongX ? 0.0 : b, alongX ? b : 0.0, -1.0));
      float edge = sat(1.0 + pd / max(0.003, foot * 1.5));
      if (pd > -0.003) {
        n = normalize(n + vec3(normalize(pp) * edge * 0.5, 0.0));
      }
      albedo = vec3(0.3, 0.31, 0.32) * (0.92 + 0.16 * streak * fine);
      float spots = (quality > 0.625) ? rv_noise(u * 40.0 + s.id) : 0.1;
      albedo *= 1.0 - 0.45 * fin.age * smoothstep(0.0, 0.5, spots);
      shine = 1.4 * (1.0 - 0.6 * fin.age);
      sharp = 60.0;
      open = 1.0;
    }
    extra *= 0.4;
  }

  vec4 grille = modelGrille(s.model);
  vec2 gh = 0.5 * (grille.zw - grille.xy);
  vec2 gp = u - 0.5 * (grille.xy + grille.zw);
  if (rrect(gp, gh, 0.003) < 0.0) {
    float pitch = 0.0075;
    vec2 cell = vec2(pitch, pitch * 0.866);
    float row = floor(gp.y / cell.y);
    float gx = gp.x + (fract(row * 0.5) > 0.25 ? 0.5 * pitch : 0.0);
    vec2 local = vec2(fract(gx / pitch) - 0.5, fract(gp.y / cell.y) - 0.5) * cell;
    float hole = length(local) - 0.0024;
    float nearF = 1.0 - smoothstep(pitch * 0.25, pitch * 0.6, foot);
    float insideF = smoothstep(foot * 0.5, -foot * 0.5, hole) * nearF;
    float rim = smoothstep(0.0012, 0.0, abs(hole)) * nearF;
    if (hole < 0.0012) {
      n = normalize(n + vec3(-normalize(local + 1e-5) * rim * 0.6, 0.0));
    }
    open *= (1.0 - 0.45 * (1.0 - nearF)) * (1.0 - 0.92 * insideF);
    albedo *= mix(0.55, 1.0, nearF);
  }

  float wearP = rvReadParam(17.0);
  for (int k = 0; k < 2; k++) {
    vec3 kb = modelKnob(s.model, k);
    vec2 kp = u - kb.xy;
    float kr = length(kp) / kb.z;
    if (kr < 1.0 && cwHash(s.id + float(k) * 5.9) < wearP * 0.08) {
      bent = vec3(0.0);
      plain = false;
      bool shaft = kr < 0.18;
      albedo = shaft ? vec3(0.25) : vec3(0.005);
      shine = shaft ? 0.8 : 0.0;
      n = vec3(0.0, 0.0, -1.0);
      open = shaft ? 1.0 : 0.3;
      extra = vec3(0.0);
    } else if (kr < 1.0) {
      vec2 outD = kp / max(length(kp), 1e-5);
      float edge = smoothstep(0.78, 1.0, kr);
      float a = atan(kp.y, kp.x);
      float knurl = sin(a * 36.0) * smoothstep(0.84, 0.9, kr) * (1.0 - smoothstep(0.0005, 0.002, foot));
      vec2 tangent = vec2(-outD.y, outD.x);
      n = normalize(vec3(outD * edge * 1.6 + tangent * knurl * 0.3, -1.0));
      bent = vec3(0.0);
      albedo = fin.wood ? vec3(0.4, 0.37, 0.3) : vec3(0.03);
      shine = 0.9;
      sharp = 40.0;
      open = 1.0;
      plain = false;
      extra = glow * 0.6;
      float turn = cwHash(s.id + float(k) * 3.3) * 5.0 - 2.5;
      vec2 pointer = vec2(sin(turn), cos(turn));
      float along = dot(kp, pointer);
      float side = abs(dot(kp, vec2(-pointer.y, pointer.x)));
      if (along > kb.z * 0.25 && along < kb.z * 0.8 && side < kb.z * 0.06 + foot * 0.5) {
        albedo = fin.wood ? vec3(0.03) : vec3(0.6);
      }
    }
  }

  if (plain) {
    n = normalize(n + bent);
  }
  open *= mix(0.45, 1.0, smoothstep(0.0, 0.3, (p.y - low.y) / (2.0 * s.halfSz.y)));
  n = normalize(roundedNormal(n, q, s.halfSz, ax0, ax1, 0.012, foot));
  return lit(albedo, n, d, key, open, shine, sharp, extra, stKey) * open;
}

vec3 shadeSide(
  vec3 p, vec3 d, vec3 n0, Set s, Finish fin, float foot, float key, float quality, vec2 corner,
  float count, float stepAge, float stDark, float stSection,
  float heroOn, vec2 heroId, float heroKind, float heroPick, float coverW, float coversCount,
  vec3 stPhosphor, vec3 stKey
) {
  vec3 ax0;
  vec3 ax1;
  faceAxes(n0, ax0, ax1);
  vec3 q = p - s.centre;
  Skin k = getSkin(p, n0, ax0, ax1, s, fin, foot, quality);
  float open = k.open;
  float behind = p.z - (s.centre.z - s.halfSz.z);
  float seam = 1.0 - smoothstep(0.0, max(0.0015, foot), abs(behind - 0.035));
  open *= 1.0 - 0.7 * seam * (fin.wood ? 0.0 : 1.0);
  vec3 n = normalize(roundedNormal(k.n, q, s.halfSz, ax0, ax1, 0.012, foot));
  float deep = sat(-p.z / (2.0 * s.halfSz.z));
  open *= mix(0.35, 1.0, 1.0 - deep);
  vec3 extra = vec3(0.0);
  // T0/T1 leave out the light a neighbouring screen spills on a set's side,
  // as a spill strength of 0 does.
  if (abs(n0.x) > 0.5 && !rvLowQuality(quality)) {
    extra = calcSpill(p, n0, s, corner, count, stepAge, stDark, stSection, heroOn, heroId, heroKind, heroPick, coverW, coversCount, stPhosphor);
  }
  return lit(k.albedo, n, d, key, open, fin.shine * k.dull, fin.sharp, extra, stKey) * open;
}

vec3 atLightness(vec3 c, float l) {
  return c / max(rv_luma(c), 1e-4) * l;
}

vec3 rampCol(float t, vec3 r0, vec3 r1, vec3 r2, vec3 r3) {
  float x = sat(t) * 3.0;
  if (x < 1.0) return mix(r0, r1, x);
  if (x < 2.0) return mix(r1, r2, x - 1.0);
  return mix(r2, r3, x - 2.0);
}

vec3 grade(vec3 c, float colour, vec3 r0, vec3 r1, vec3 r2, vec3 r3) {
  float l = rv_luma(c);
  vec3 outCol = vec3(0.0);
  if (colour < 0.999) {
    vec3 tint = r2 / max(rv_luma(r2), 1e-3);
    outCol = atLightness(mix(vec3(1.0), tint, GREY_TINT), l * GREY_DIM) * (1.0 - colour);
  }
  if (colour > 0.001) {
    outCol += atLightness(rampCol(l / (l + TONE_KEY), r0, r1, r2, r3), l) * colour;
  }
  return outCol;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec4 s0 = uHead[0];
  vec4 s1 = uHead[1];
  vec4 s2 = uHead[2];
  vec4 s3 = uHead[3];
  vec4 s4 = uHead[4];
  vec4 s5 = uHead[5];
  vec3 stPhosphor = uHead[6].xyz;
  vec3 stKey = uHead[7].xyz;
  vec3 r0 = uHead[8].xyz;
  vec3 r1 = uHead[9].xyz;
  vec3 r2 = uHead[10].xyz;
  vec3 r3 = uHead[11].xyz;
  vec4 pWin = uHead[12];
  vec2 corner = pWin.xy;
  vec2 firstPool = pWin.zw;
  float coversCount = rvReadCore(23.0);
  float quality = rvReadCore(24.0);
  coversPlaying = texture(uCovers, vec2(0.0625)).a > 0.5;

  vec3 cam = s0.xyz;
  float yaw = s0.w;
  float pitch = s1.x;
  float lens = s1.y;
  float view = s1.z;
  float roll = s1.w;
  float count = s2.x;
  float stepAge = s2.y;
  float stBar = s2.z;
  float stDark = s3.y;
  float stSection = s3.z;
  float stWay = s3.w;
  float heroOn = s4.x;
  vec2 heroId = s4.yz;
  float heroKind = s4.w;
  float heroPick = s5.x;
  float coverW = s5.y;
  float colour = s5.z;

  vec3 f = vec3(sin(yaw) * cos(pitch), sin(pitch), cos(yaw) * cos(pitch));
  vec3 right0 = vec3(cos(yaw), 0.0, -sin(yaw));
  vec3 up0 = cross(f, right0);
  vec3 right = cos(roll) * right0 + sin(roll) * up0;
  vec3 up = cos(roll) * up0 - sin(roll) * right0;
  vec3 ro = cam;
  vec3 rd = normalize(f + (right * pxP.x + up * pxP.y) * 2.0 * lens);

  int viewSteps = int(floor(mix(12.0, 24.0, quality) + 0.5));
  Hit h = traceWith(ro, rd, viewSteps, 0.0, corner);
  vec3 coverLight = vec3(0.0);
  vec3 c = vec3(0.0);
  float intoDark = 1.0;
  if (h.kind != 0) {
    vec3 p = ro + rd * h.t;
    float pixel = 2.0 * lens * invSize.y;
    float foot = h.t * pixel / max(abs(dot(h.n, rd)), 0.2);
    float key = keylit(p, h, quality, corner) * samplePool(p, firstPool);
    if (h.kind == 2) {
      c = lit(vec3(0.025), h.n, rd, key, 0.5, 0.1, 8.0, vec3(0.0), stKey) * 0.5;
    } else {
      // Both faces wear the same finish, so it is built once for either branch.
      Finish fin = finishOf(h.tv);
      if (h.n.z < -0.5) {
        c = shadeFront(
          p, rd, h.tv, fin, foot, key, quality,
          count, stepAge, stBar, stDark, stSection, stWay,
          heroOn, heroId, heroKind, heroPick, coverW, coversCount,
          stPhosphor, stKey, coverLight
        );
      } else {
        c = shadeSide(
          p, rd, h.n, h.tv, fin, foot, key, quality, corner,
          count, stepAge, stDark, stSection,
          heroOn, heroId, heroKind, heroPick, coverW, coversCount,
          stPhosphor, stKey
        );
      }
    }
    if (view > 2.5 && view < 3.5) {
      intoDark = exp(-0.12 * max(h.t - 3.0, 0.0));
    }
  }

  // One finisher call site. A miss passes black through ungraded, as the early
  // return did.
  vec3 outCol = (h.kind == 0) ? vec3(0.0) : (grade(c, colour, r0, r1, r2, r3) + coverLight) * intoDark;
  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
