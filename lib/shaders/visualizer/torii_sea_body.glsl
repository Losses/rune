#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/torii-sea/{state.wgsl,sea.wgsl,view.wgsl}.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"

const float FAR = 1500.0;
const int TORII = 384;
const int TX = 32;
const int TY = 18;
const int SPIRITS = 5;
const int POINTS = 40;
const float ROOT3 = 1.7320508;
const float SWELL_MAX = 1.5;
const float ROUGH_MAX = 1.6;
const int WALK = 16;
const float MARK_GAP = 1.6;
const vec3 LANTERN = vec3(1.0, 0.52, 0.2);

// State accessors matching torii_sea.rs
// State 0..543 is in uHead (macros: literal or loop-index arguments only).
#define stSpirit(h) uHead[5 + (h)]
#define stBounds(h) uHead[10 + (h)]
#define stChunk(k) uHead[15 + (k)]
// Consecutive state floats share their address math and their Float24 decode.
// Every lane runs exactly the operations rvReadStateF runs on its own, in the
// same order, so the decoded values are unchanged.
vec4 tsStateDecode(vec4 t0, vec4 t1, vec4 t2, vec4 t3) {
  vec4 r = floor(vec4(t0.r, t1.r, t2.r, t3.r) * 255.0 + 0.5);
  vec4 g = floor(vec4(t0.g, t1.g, t2.g, t3.g) * 255.0 + 0.5);
  vec4 b = floor(vec4(t0.b, t1.b, t2.b, t3.b) * 255.0 + 0.5);
  vec4 neg = step(vec4(128.0), r);
  vec4 expBiased = r - 128.0 * neg;
  vec4 nz = step(vec4(0.5), expBiased);
  vec4 mant = (g * 256.0 + b) * (1.0 / 65536.0);
  return nz * (1.0 - 2.0 * neg) * (1.0 + mant) * exp2(max(expBiased, vec4(1.0)) - 63.0);
}

vec4 tsStateV4(float idx) {
  vec4 k = floor(vec4(idx) + vec4(0.0, 1.0, 2.0, 3.0) + 0.001);
  vec4 r = floor(k / 256.0);
  vec4 col = k - r * 256.0;
  vec4 row = 4.0 + r;
  vec4 ux = (floor(col + 0.001) + 0.5) / 256.0;
  vec4 uy = (floor(row + 0.001) + 0.5) / max(uTierInfo.w, 32.0);
  return tsStateDecode(
    textureLod(uState, vec2(ux.x, uy.x), 0.0),
    textureLod(uState, vec2(ux.y, uy.y), 0.0),
    textureLod(uState, vec2(ux.z, uy.z), 0.0),
    textureLod(uState, vec2(ux.w, uy.w), 0.0));
}

vec3 tsStateV3(float idx) {
  vec3 k = floor(vec3(idx) + vec3(0.0, 1.0, 2.0) + 0.001);
  vec3 r = floor(k / 256.0);
  vec3 col = k - r * 256.0;
  vec3 row = 4.0 + r;
  vec3 ux = (floor(col + 0.001) + 0.5) / 256.0;
  vec3 uy = (floor(row + 0.001) + 0.5) / max(uTierInfo.w, 32.0);
  vec4 t0 = textureLod(uState, vec2(ux.x, uy.x), 0.0);
  vec4 t1 = textureLod(uState, vec2(ux.y, uy.y), 0.0);
  vec4 t2 = textureLod(uState, vec2(ux.z, uy.z), 0.0);
  vec3 rr = floor(vec3(t0.r, t1.r, t2.r) * 255.0 + 0.5);
  vec3 gg = floor(vec3(t0.g, t1.g, t2.g) * 255.0 + 0.5);
  vec3 bb = floor(vec3(t0.b, t1.b, t2.b) * 255.0 + 0.5);
  vec3 neg = step(vec3(128.0), rr);
  vec3 expBiased = rr - 128.0 * neg;
  vec3 nz = step(vec3(0.5), expBiased);
  vec3 mant = (gg * 256.0 + bb) * (1.0 / 65536.0);
  return nz * (1.0 - 2.0 * neg) * (1.0 + mant) * exp2(max(expBiased, vec3(1.0)) - 63.0);
}

vec4 stRibbon(int idx) { return tsStateV4(260.0 + float(idx) * 4.0); }
vec4 stRibbonZ(int idx) { return tsStateV4(1060.0 + float(idx) * 4.0); }
vec3 stRibbonN(int idx) { return tsStateV3(1860.0 + float(idx) * 3.0); }
vec4 stFlake(int idx) { return tsStateV4(3060.0 + float(idx) * 4.0); }
vec4 stFlakeN(int idx) { return tsStateV4(3860.0 + float(idx) * 4.0); }
vec4 stToriiA(int id) { return tsStateV4(4660.0 + float(id) * 4.0); }
vec4 stToriiB(int id) { return tsStateV4(6196.0 + float(id) * 4.0); }
vec4 stToriiC(int id) { return tsStateV4(7732.0 + float(id) * 4.0); }
vec2 stTileMeta(int k) { return rvReadStateV2(9268.0 + float(k) * 2.0); }
int stTileItem(float csrOff, int j) { return int(floor(rvReadStateF(10420.0 + csrOff + float(j)) + 0.5)); }

// ---- Shared state helpers (state.wgsl) ----

float tsHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

float tsBand(int i) {
  if (i == 1) return rvReadInput(22.0);
  if (i == 2) return rvReadInput(23.0);
  return rvReadInput(21.0);
}

float pathX(float z) {
  float w = rvReadParam(47.0);
  return w * (7.0 * sin(z * 0.011) + 3.5 * sin(z * 0.027 + 1.3) + 1.2 * sin(z * 0.061 + 0.4));
}

float pathDx(float z) {
  float w = rvReadParam(47.0);
  return w * (7.0 * 0.011 * cos(z * 0.011) + 3.5 * 0.027 * cos(z * 0.027 + 1.3) + 1.2 * 0.061 * cos(z * 0.061 + 0.4));
}

struct Gate {
  float kind;
  float broken;
  float size;
  float x;
  float z;
  float base;
  float lean;
  float here;
  float turn;
  float askew;
  float lod;
};

Gate unpackGate(vec4 a, vec4 b, vec4 c) {
  Gate g;
  g.kind = a.x;
  g.broken = a.y;
  g.size = a.z;
  g.x = a.w;
  g.z = b.x;
  g.base = b.y;
  g.lean = b.z;
  g.here = 1.0;
  g.turn = c.x;
  g.askew = c.y;
  g.lod = c.z;
  return g;
}

float kindOf(float i, float salt) {
  float stone = rvReadParam(48.0);
  float old = rvReadParam(49.0);
  float r = tsHash(vec2(i, 3.7 + salt));
  if (r < stone) return 1.0;
  if (r < stone + old) return 2.0;
  return 0.0;
}

float gateZ(float i) {
  float spacing = rvReadParam(46.0);
  float jitter = rvReadParam(51.0);
  return (i + (tsHash(vec2(i, 33.1)) - 0.5) * jitter) * spacing;
}

Gate getGate(float i) {
  float spacing = rvReadParam(46.0);
  float scatter = rvReadParam(55.0);
  float through = rvReadParam(41.0);
  float lineCrooked = rvReadParam(53.0);
  float lineRuin = rvReadParam(52.0);
  float grandEvery = rvReadParam(59.0);
  float missing = rvReadParam(54.0);

  Gate g;
  g.kind = kindOf(i, 0.0);
  g.broken = 0.0;
  g.size = mix(0.85, 1.5, pow(max(tsHash(vec2(i, 6.6)), 0.0), 1.3));
  g.z = gateZ(i);
  g.x = pathX(g.z) + (tsHash(vec2(i, 2.2)) - 0.5) * 2.0 * scatter;
  g.base = -mix(0.3, 1.8, tsHash(vec2(i, 1.3)));
  g.base = max(g.base, through + 1.0 - 4.28 * g.size);
  g.lean = (tsHash(vec2(i, 4.8)) - 0.5) * 0.04;
  g.turn = 0.0;
  g.askew = 0.0;
  float r = tsHash(vec2(i, 21.3));
  if (r < lineCrooked) {
    g.lean = (tsHash(vec2(i, 22.1)) - 0.5) * 0.36;
    g.turn = (tsHash(vec2(i, 23.4)) - 0.5) * 0.6;
    g.askew = (tsHash(vec2(i, 24.2)) - 0.5) * 0.3;
  }
  float b = tsHash(vec2(i, 25.7));
  g.broken = (b < lineRuin * 0.25) ? 3.0 : ((b < lineRuin * 0.6) ? 2.0 : ((b < lineRuin) ? 1.0 : 0.0));
  bool grand = grandEvery > 0.5 && (i - grandEvery * floor(i / grandEvery)) < 0.5;
  if (grand) {
    g.size = 1.8;
    g.kind = 0.0;
    g.broken = 0.0;
    g.base = -0.6;
    g.x = pathX(g.z);
    g.lean = 0.0;
    g.turn = 0.0;
    g.askew = 0.0;
  }
  g.here = (tsHash(vec2(i, 5.3)) > missing || grand) ? 1.0 : 0.0;
  return g;
}

vec4 strayPlace(float j) {
  float spacing = rvReadParam(46.0);
  float strayReach = rvReadParam(57.0);
  float strays = rvReadParam(58.0);
  float i = floor(j * 0.5);
  float side = (j - 2.0 * i > 0.5) ? 1.0 : -1.0;
  float size = mix(0.6, 1.6, tsHash(vec2(j, 16.6)));
  float z = (i + tsHash(vec2(j, 12.7)) - 0.5) * spacing;
  float x = pathX(z) + side * (11.0 + 3.2 * size + strayReach * pow(max(tsHash(vec2(j, 12.2)), 0.0), 1.5));
  float cluster = smoothstep(-0.3, 0.3, sin(i * 0.23 + side * 2.1) * sin(i * 0.087 + side * 0.7 + 1.0));
  float here = (tsHash(vec2(j, 15.3)) < strays * mix(0.15, 1.4, cluster)) ? 1.0 : 0.0;
  return vec4(x, z, size, here);
}

Gate getStray(float j) {
  float brokenP = rvReadParam(50.0);
  float sunkP = rvReadParam(56.0);
  Gate g;
  vec4 place = strayPlace(j);
  g.kind = (tsHash(vec2(j, 17.7)) < 0.4) ? 2.0 : kindOf(j, 10.0);
  float b = tsHash(vec2(j, 18.1));
  g.broken = (b < brokenP * 0.4) ? 3.0 : ((b < brokenP * 0.7) ? 2.0 : ((b < brokenP) ? 1.0 : 0.0));
  g.size = place.z;
  g.z = place.y;
  g.x = place.x;
  float w = tsHash(vec2(j, 19.4));
  if (w < sunkP) {
    g.base = -mix(0.3, 0.65, tsHash(vec2(j, 11.3))) * 5.6 * g.size;
  } else {
    g.base = -mix(0.2, 1.8, tsHash(vec2(j, 11.3)));
  }
  g.lean = (tsHash(vec2(j, 14.8)) - 0.5) * 0.6;
  if (tsHash(vec2(j, 14.1)) < 0.15) {
    g.lean = sign(g.lean) * mix(0.4, 0.7, tsHash(vec2(j, 14.3)));
  }
  g.turn = (tsHash(vec2(j, 26.1)) - 0.5) * 3.2;
  g.askew = (tsHash(vec2(j, 27.3)) - 0.5) * 0.5;
  g.here = place.w;
  g.lod = 0.0;
  return g;
}

vec3 projectPoint(vec3 p) {
  vec3 rel = p - uHead[0].xyz;
  float z = dot(rel, uHead[1].xyz);
  float lens = max(uHead[1].w, 0.05);
  vec2 q = vec2(dot(rel, uHead[2].xyz), dot(rel, uHead[3].xyz)) / max(z, 1e-3) / (lens * 0.8);
  return vec3(rv_rotate(q, -uHead[0].w), z);
}

// ---- Geometry & Sea (sea.wgsl) ----

struct Hit {
  float t;
  vec3 n;
  float part;
  float slot;
};

Hit noHit() {
  Hit h;
  h.t = 1e9;
  h.n = vec3(0.0, 1.0, 0.0);
  h.part = -1.0;
  h.slot = 0.0;
  return h;
}

vec3 safeInv(vec3 v) {
  return vec3(
    abs(v.x) < 1e-9 ? 1e9 : 1.0 / v.x,
    abs(v.y) < 1e-9 ? 1e9 : 1.0 / v.y,
    abs(v.z) < 1e-9 ? 1e9 : 1.0 / v.z
  );
}

vec4 boxHit(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  vec3 m = safeInv(rd);
  vec3 n = m * (ro - c);
  vec3 k = abs(m) * s;
  vec3 t1 = -n - k;
  vec3 t2 = -n + k;
  float nearT = max(max(t1.x, t1.y), t1.z);
  float farT = min(min(t2.x, t2.y), t2.z);
  if (nearT > farT || farT < 0.0 || nearT < 0.0) {
    return vec4(1e9, 0.0, 1.0, 0.0);
  }
  vec3 nrm = -sign(rd) * step(t1.yzx, t1.xyz) * step(t1.zxy, t1.xyz);
  return vec4(nearT, nrm);
}

bool meetsBox(vec3 ro, vec3 rd, vec3 c, vec3 s) {
  vec3 m = safeInv(rd);
  vec3 n = m * (ro - c);
  vec3 k = abs(m) * s;
  float farT = min(min(-n.x + k.x, -n.y + k.y), -n.z + k.z);
  return max(max(-n.x - k.x, -n.y - k.y), -n.z - k.z) <= farT && farT >= 0.0;
}

bool meetsBall(vec3 ro, vec3 rd, vec3 c, float r) {
  vec3 oc = ro - c;
  float b = dot(oc, rd);
  float cc = dot(oc, oc) - r * r;
  return cc <= 0.0 || (b <= 0.0 && b * b - cc * dot(rd, rd) >= 0.0);
}

vec4 lanternHexHit(vec3 o, vec3 rd) {
  float nearT = -1e9;
  float farT = 1e9;
  vec3 nn = vec3(0.0, 1.0, 0.0);

  if (abs(rd.y) < 1e-7) {
    if (abs(o.y) > 0.32) return vec4(1e9, 0.0, 1.0, 0.0);
  } else {
    float inv = 1.0 / rd.y;
    float t0 = (-0.32 - o.y) * inv;
    float t1 = (0.32 - o.y) * inv;
    float tn = min(t0, t1);
    float tf = max(t0, t1);
    if (tn > nearT) {
      nearT = tn;
      nn = vec3(0.0, -sign(rd.y), 0.0);
    }
    farT = min(farT, tf);
  }

  if (abs(rd.z) < 1e-7) {
    if (abs(o.z) > 0.22) return vec4(1e9, 0.0, 1.0, 0.0);
  } else {
    float inv = 1.0 / rd.z;
    float t0 = (-0.22 - o.z) * inv;
    float t1 = (0.22 - o.z) * inv;
    float tn = min(t0, t1);
    float tf = max(t0, t1);
    if (tn > nearT) {
      nearT = tn;
      nn = vec3(0.0, 0.0, -sign(rd.z));
    }
    farT = min(farT, tf);
  }

  {
    vec3 n = vec3(0.8660254, 0.0, 0.5);
    float den = dot(n, rd);
    float at = dot(n, o);
    if (abs(den) < 1e-7) {
      if (abs(at) > 0.22) return vec4(1e9, 0.0, 1.0, 0.0);
    } else {
      float inv = 1.0 / den;
      float t0 = (-0.22 - at) * inv;
      float t1 = (0.22 - at) * inv;
      float tn = min(t0, t1);
      float tf = max(t0, t1);
      if (tn > nearT) {
        nearT = tn;
        nn = -n * sign(den);
      }
      farT = min(farT, tf);
    }
  }

  {
    vec3 n = vec3(-0.8660254, 0.0, 0.5);
    float den = dot(n, rd);
    float at = dot(n, o);
    if (abs(den) < 1e-7) {
      if (abs(at) > 0.22) return vec4(1e9, 0.0, 1.0, 0.0);
    } else {
      float inv = 1.0 / den;
      float t0 = (-0.22 - at) * inv;
      float t1 = (0.22 - at) * inv;
      float tn = min(t0, t1);
      float tf = max(t0, t1);
      if (tn > nearT) {
        nearT = tn;
        nn = -n * sign(den);
      }
      farT = min(farT, tf);
    }
  }

  if (nearT > farT || farT < 0.0 || nearT < 0.0) {
    return vec4(1e9, 0.0, 1.0, 0.0);
  }
  return vec4(nearT, nn);
}

bool clipPlane(inout float nearT, inout float farT, inout vec3 nn, vec3 o, vec3 dir, vec3 n, float d) {
  float den = dot(n, dir);
  float room = d - dot(n, o);
  if (abs(den) < 1e-7) {
    return room >= 0.0;
  }
  float t = room / den;
  if (den < 0.0) {
    if (t > nearT) {
      nearT = t;
      nn = n;
    }
  } else {
    farT = min(farT, t);
  }
  return true;
}

vec4 taperedPillar(vec3 ro, vec3 rd, float cx, float rb, float rt, float y0, float y1, vec2 slant) {
  vec3 o = ro - vec3(cx, 0.0, 0.0);
  float nearT = -1e9;
  float farT = 1e9;
  vec3 nn = vec3(0.0, 1.0, 0.0);
  vec3 top = normalize(vec3(slant.x, 1.0, slant.y));
  bool ok = clipPlane(nearT, farT, nn, o, rd, top, top.y * y1)
         && clipPlane(nearT, farT, nn, o, rd, vec3(0.0, -1.0, 0.0), -y0);
  float lean = (rb - rt) / max(y1 - y0, 1e-3);
  for (int k = 0; k < 6; k++) {
    float a = float(k) * 1.0471976 + 0.5235988;
    vec3 side = vec3(cos(a), 0.0, sin(a));
    vec3 n = normalize(side + vec3(0.0, lean, 0.0));
    ok = ok && clipPlane(nearT, farT, nn, o, rd, n, dot(n, side * rb + vec3(0.0, y0, 0.0)));
  }
  if (!ok || nearT > farT || farT < 0.0 || nearT < 0.0) {
    return vec4(1e9, 0.0, 1.0, 0.0);
  }
  return vec4(nearT, nn);
}

vec4 tippedBox(vec3 ro, vec3 rd, vec3 c, vec3 hs, float a) {
  float ca = cos(a);
  float sa = sin(a);
  vec3 o2 = ro - c;
  vec3 ro2 = vec3(o2.x * ca + o2.y * sa, -o2.x * sa + o2.y * ca, o2.z);
  vec3 rd2 = vec3(rd.x * ca + rd.y * sa, -rd.x * sa + rd.y * ca, rd.z);
  vec4 h = boxHit(ro2, rd2, vec3(0.0), hs);
  return vec4(h.x, h.y * ca - h.z * sa, h.y * sa + h.z * ca, h.w);
}

vec4 lyingBox(vec3 ro, vec3 rd, vec3 c, vec3 hs, float yaw, float tilt) {
  vec3 o = ro - c;
  float cy = cos(yaw);
  float sy = sin(yaw);
  vec3 o1 = vec3(o.x * cy - o.z * sy, o.y, o.x * sy + o.z * cy);
  vec3 d1 = vec3(rd.x * cy - rd.z * sy, rd.y, rd.x * sy + rd.z * cy);
  vec4 h = tippedBox(o1, d1, vec3(0.0), hs, tilt);
  vec3 n1 = h.yzw;
  return vec4(h.x, n1.x * cy + n1.z * sy, n1.y, -n1.x * sy + n1.z * cy);
}

void keepHit(inout vec4 best, inout float part, vec4 h, float which) {
  if (h.x < best.x) {
    best = h;
    part = which;
  }
}

void partHits(vec3 ro, vec3 rd, Gate g, float i, inout vec4 best, inout float part) {
  float b = g.broken;
  vec3 span = (b > 1.5) ? vec3(4.4, 3.4, 3.4) : vec3(3.6, 3.4, 0.5);
  vec3 relBox = abs(ro - vec3(0.0, 3.0, 0.0));
  bool inside = relBox.x < span.x && relBox.y < span.y && relBox.z < span.z;
  if (!inside && boxHit(ro, rd, vec3(0.0, 3.0, 0.0), span).x > 1e8) {
    return;
  }
  if (b < 1.5) {
    vec3 m = safeInv(rd);
    vec3 n = m * (ro - vec3(0.0, 3.0, 0.0));
    vec3 k = abs(m) * span;
    vec3 into = ro + rd * max(max(max(-n.x - k.x, -n.y - k.y), -n.z - k.z), 0.0);
    vec3 outP = ro + rd * min(min(-n.x + k.x, -n.y + k.y), -n.z + k.z);
    if (max(abs(into.x), abs(outP.x)) < 1.38 && max(into.y, outP.y) < 4.26 && min(into.y, outP.y) > -0.39) {
      return;
    }
  }
  float side = (tsHash(vec2(i, 31.7)) < 0.5) ? -1.0 : 1.0;
  float topL = 5.6;
  float topR = 5.6;
  vec2 cutL = vec2(0.0);
  vec2 cutR = vec2(0.0);
  if (b > 2.5) {
    topL = 1.0 + 3.0 * tsHash(vec2(i, 1.1));
    topR = 1.0 + 3.0 * tsHash(vec2(i, 2.2));
    cutL = (vec2(tsHash(vec2(i, 3.3)), tsHash(vec2(i, 4.4))) - 0.5) * 1.6;
    cutR = (vec2(tsHash(vec2(i, 5.5)), tsHash(vec2(i, 6.6))) - 0.5) * 1.6;
  } else if (b > 1.5) {
    float low = 2.8 + 1.6 * tsHash(vec2(i, 7.7));
    vec2 cut = (vec2(tsHash(vec2(i, 8.8)), tsHash(vec2(i, 9.9))) - 0.5) * 1.4;
    if (side > 0.0) {
      topR = low;
      cutR = cut;
    } else {
      topL = low;
      cutL = cut;
    }
  }
  if (g.lod > 0.5 || rvLowOnly) {
    for (int pk = 0; pk < 2; pk++) {
      float tp = (pk == 0) ? topL : topR;
      keepHit(best, part, boxHit(ro, rd, vec3((pk == 0) ? -2.0 : 2.0, 0.5 * (tp - 3.0), 0.0), vec3(0.27, 0.5 * (tp + 3.0), 0.27)), 0.0);
    }
    if (b < 1.5) {
      for (int pk = 0; pk < 2; pk++) {
        keepHit(best, part, boxHit(ro, rd, vec3(0.0, (pk == 0) ? 4.45 : 5.75, 0.0), (pk == 0) ? vec3(2.75, 0.17, 0.11) : vec3(3.3, 0.3, 0.3)), 1.0);
      }
      if (g.lod < 0.9 && part == 1.0 && best.z > 0.6 && ro.y + rd.y * best.x > 5.9) {
        part = 2.0;
      }
    }
    return;
  }
  float upL = topL + 0.35 * (abs(cutL.x) + abs(cutL.y)) + 0.05;
  float upR = topR + 0.35 * (abs(cutR.x) + abs(cutR.y)) + 0.05;
  bool nearL = meetsBox(ro, rd, vec3(-2.0, 0.5 * (upL - 3.05), 0.0), vec3(0.62, 0.5 * (upL + 3.05), 0.62));
  bool nearR = meetsBox(ro, rd, vec3(2.0, 0.5 * (upR - 3.05), 0.0), vec3(0.62, 0.5 * (upR + 3.05), 0.62));
  // The four tapered pillars differ only in which side they stand on and in
  // whether they are the shaft or its base, so one call site draws them all.
  for (int pk = 0; pk < 4; pk++) {
    bool lft = (pk == 0 || pk == 2);
    bool base = pk >= 2;
    if (lft ? nearL : nearR) {
      keepHit(best, part, taperedPillar(
        ro, rd,
        lft ? -2.0 : 2.0,
        base ? 0.5 : 0.29,
        base ? 0.36 : 0.23,
        -3.0,
        base ? 0.45 : (lft ? topL : topR),
        base ? vec2(0.0) : (lft ? cutL : cutR)), base ? 3.0 : 0.0);
    }
  }
  if (b < 1.5) {
    keepHit(best, part, boxHit(ro, rd, vec3(0.0, 4.45, 0.0), vec3(2.75, 0.17, 0.11)), 1.0);
  } else if (b < 2.5) {
    float a = 0.5;
    keepHit(best, part, tippedBox(ro, rd, vec3(-side * 2.0 + side * 2.3 * cos(a), 4.45 - 2.3 * sin(a), 0.0), vec3(2.3, 0.17, 0.11), -side * a), 1.0);
  }
  if (b < 1.5) {
    if (b > 0.5) {
      for (int pk = 0; pk < 2; pk++) {
        keepHit(best, part, boxHit(ro, rd, vec3(side * ((pk == 0) ? 1.45 : 0.55), (pk == 0) ? 5.5 : 5.86, 0.0), (pk == 0) ? vec3(1.5, 0.13, 0.17) : vec3(0.55, 0.2, 0.3)), 1.0);
      }
      for (int pk = 0; pk < 3; pk++) {
        keepHit(best, part, tippedBox(
          ro, rd,
          (pk == 0) ? vec3(1.83 * side, 5.9, 0.0) : ((pk == 1) ? vec3(2.95 * side, 6.04, 0.0) : vec3(-side * 0.3, 5.55, 0.02)),
          (pk == 0) ? vec3(0.76, 0.2, 0.3) : ((pk == 1) ? vec3(0.42, 0.21, 0.31) : vec3(0.34, 0.18, 0.27)),
          (pk == 0) ? 0.06 * side : ((pk == 1) ? 0.2 * side : side * 0.95)), 1.0);
      }
    } else {
      for (int pk = 0; pk < 2; pk++) {
        keepHit(best, part, boxHit(ro, rd, vec3(0.0, (pk == 0) ? 5.5 : 4.98, 0.0), (pk == 0) ? vec3(2.95, 0.13, 0.17) : vec3(0.16, 0.38, 0.08)), 1.0);
      }
      float sk = g.askew;
      float csk = cos(sk);
      float ssk = sin(sk);
      vec3 rk = vec3(ro.x * csk + (ro.y - 5.86) * ssk, -ro.x * ssk + (ro.y - 5.86) * csk + 5.86, ro.z);
      vec3 dk = vec3(rd.x * csk + rd.y * ssk, -rd.x * ssk + rd.y * csk, rd.z);
      vec4 kb = vec4(1e9, 0.0, 1.0, 0.0);
      float kp = -1.0;
      if (meetsBox(rk, dk, vec3(0.0, 5.95, 0.0), vec3(3.5, 0.5, 0.36))) {
        keepHit(kb, kp, boxHit(rk, dk, vec3(0.0, 5.86, 0.0), vec3(1.1, 0.2, 0.3)), 1.0);
        for (int ki = 0; ki < 2; ki++) {
          float k = (ki == 0) ? -1.0 : 1.0;
          keepHit(kb, kp, tippedBox(rk, dk, vec3(1.83 * k, 5.9, 0.0), vec3(0.76, 0.2, 0.3), 0.06 * k), 1.0);
          keepHit(kb, kp, tippedBox(rk, dk, vec3(2.95 * k, 6.04, 0.0), vec3(0.42, 0.21, 0.31), 0.2 * k), 1.0);
        }
      }
      if (kb.x < 1e8) {
        vec3 kn = vec3(kb.y * csk - kb.z * ssk, kb.y * ssk + kb.z * csk, kb.w);
        keepHit(best, part, vec4(kb.x, kn), 1.0);
      }
    }
    if (part == 1.0 && best.z > 0.6 && ro.y + rd.y * best.x > 5.9) {
      part = 2.0;
    }
  }
  if (b > 1.5) {
    float water = -g.base / max(g.size, 1e-4);
    float h1 = tsHash(vec2(i, 41.3));
    float h2 = tsHash(vec2(i, 42.9));
    float zs = (h2 < 0.5) ? -1.0 : 1.0;
    keepHit(best, part, lyingBox(ro, rd, vec3(side * (0.8 + 0.8 * h1), water + 0.04, zs * (1.6 + 0.8 * h2)), vec3(2.2, 0.2, 0.3), (h1 - 0.5) * 1.4, (h2 - 0.5) * 0.35), 1.0);
    if (b > 2.5) {
      keepHit(best, part, lyingBox(ro, rd, vec3(-side * (0.6 + h2), water + 0.02, -zs * (1.4 + 0.9 * h1)), vec3(2.0, 0.17, 0.11), (h2 - 0.5) * 2.0, (h1 - 0.5) * 0.3), 1.0);
    }
  }
}

bool gateShadowHit(vec3 o, vec3 d, Gate g, float i) {
  float ya = atan(pathDx(g.z)) + g.turn;
  float cya = cos(ya);
  float sya = sin(ya);
  vec3 rel = (o - vec3(g.x, g.base, g.z)) / max(g.size, 1e-4);
  vec3 ro = vec3(rel.x * cya - rel.z * sya, rel.y, rel.x * sya + rel.z * cya);
  vec3 rd = vec3(d.x * cya - d.z * sya, d.y, d.x * sya + d.z * cya);
  float la = g.lean;
  float cla = cos(la);
  float sla = sin(la);
  ro = vec3(ro.x * cla - ro.y * sla, ro.x * sla + ro.y * cla, ro.z);
  rd = vec3(rd.x * cla - rd.y * sla, rd.x * sla + rd.y * cla, rd.z);
  float b = g.broken;
  float side = (tsHash(vec2(i, 31.7)) < 0.5) ? -1.0 : 1.0;
  float topL = 5.6;
  float topR = 5.6;
  if (b > 2.5) {
    topL = 1.0 + 3.0 * tsHash(vec2(i, 1.1));
    topR = 1.0 + 3.0 * tsHash(vec2(i, 2.2));
  } else if (b > 1.5) {
    float low = 2.8 + 1.6 * tsHash(vec2(i, 7.7));
    if (side > 0.0) {
      topR = low;
    } else {
      topL = low;
    }
  }
  for (int pk = 0; pk < 2; pk++) {
    float tp = (pk == 0) ? topL : topR;
    if (boxHit(ro, rd, vec3((pk == 0) ? -2.0 : 2.0, 0.5 * (tp - 3.0), 0.0), vec3(0.27, 0.5 * (tp + 3.0), 0.27)).x < 1e8) {
      return true;
    }
  }
  if (b < 1.5) {
    for (int pk = 0; pk < 2; pk++) {
      if (boxHit(ro, rd, vec3(0.0, (pk == 0) ? 4.45 : 5.75, 0.0), (pk == 0) ? vec3(2.75, 0.17, 0.11) : vec3(3.3, 0.3, 0.3)).x < 1e8) {
        return true;
      }
    }
  }
  return false;
}

void toriiLanternsSeen(vec3 d, float tmax, float csrOff, int count, inout Hit best) {
  float lanternSwing = rvReadParam(4.0);
  float songTime = uTimeInfo.z;
  for (int j = 0; j < 96; j++) {
    if (j >= count) break;
    int id = stTileItem(csrOff, j);
    vec4 b = stToriiB(id);
    if (b.w > min(best.t, tmax)) {
      continue;
    }
    vec4 c = stToriiC(id);
    if (c.w < 0.0 || c.z >= 0.9) {
      continue;
    }
    vec4 a = stToriiA(id);
    if (a.y >= 0.5) {
      continue;
    }
    vec3 oc = uHead[0].xyz - vec3(a.w, b.y + 3.0 * a.z, b.x);
    float rr = 5.0 * a.z;
    float bb = dot(oc, d);
    float cc = dot(oc, oc) - rr * rr;
    if (cc > 0.0 && (bb > 0.0 || bb * bb - cc * dot(d, d) < 0.0)) {
      continue;
    }
    float ya = atan(pathDx(b.x)) + c.x;
    float cya = cos(ya);
    float sya = sin(ya);
    vec3 rel = (uHead[0].xyz - vec3(a.w, b.y, b.x)) / max(a.z, 1e-4);
    vec3 ro = vec3(rel.x * cya - rel.z * sya, rel.y, rel.x * sya + rel.z * cya);
    vec3 rd = vec3(d.x * cya - d.z * sya, d.y, d.x * sya + d.z * cya);
    float la = b.z;
    float cla = cos(la);
    float sla = sin(la);
    ro = vec3(ro.x * cla - ro.y * sla, ro.x * sla + ro.y * cla, ro.z);
    rd = vec3(rd.x * cla - rd.y * sla, rd.x * sla + rd.y * cla, rd.z);
    float sk = c.y;
    float csk = cos(sk);
    float ssk = sin(sk);
    vec3 rk = vec3(ro.x * csk + (ro.y - 5.86) * ssk, -ro.x * ssk + (ro.y - 5.86) * csk + 5.86, ro.z);
    vec3 dk = vec3(rd.x * csk + rd.y * ssk, -rd.x * ssk + rd.y * csk, rd.z);
    vec4 lBest = vec4(1e9, 0.0, 1.0, 0.0);
    for (int ki = 0; ki < 2; ki++) {
      float kk = (ki == 0) ? -1.0 : 1.0;
      if (!meetsBall(rk, dk, vec3(3.1 * kk, 5.66, 0.0), 1.15)) {
        continue;
      }
      float sw = lanternSwing * sin(songTime * (0.5 + 0.25 * tsHash(vec2(c.w, kk + 3.0))) + c.w * 1.3 + kk * 0.9);
      float cs = cos(sw);
      float sn = sin(sw);
      vec3 q = rk - vec3(3.1 * kk, 5.66, 0.0);
      vec3 qo = vec3(q.x, q.y * cs + q.z * sn, -q.y * sn + q.z * cs);
      vec3 qd = vec3(dk.x, dk.y * cs + dk.z * sn, -dk.y * sn + dk.z * cs);
      vec4 lh = lanternHexHit(qo - vec3(0.0, -0.71, 0.0), qd);
      if (lh.x < lBest.x) {
        vec3 sn1 = vec3(lh.y, lh.z * cs - lh.w * sn, lh.z * sn + lh.w * cs);
        lBest = vec4(lh.x, sn1.x * csk - sn1.y * ssk, sn1.x * ssk + sn1.y * csk, sn1.z);
      }
    }
    if (lBest.x < 1e8 && lBest.x * a.z < best.t) {
      vec3 n = lBest.yzw;
      n = vec3(n.x * cla + n.y * sla, -n.x * sla + n.y * cla, n.z);
      n = vec3(n.x * cya + n.z * sya, n.y, -n.x * sya + n.z * cya);
      best.t = lBest.x * a.z;
      best.n = normalize(n);
      best.part = 4.0;
      best.slot = c.w;
    }
  }
}

Hit toriiSeen(vec3 d, float tmax, vec2 uv) {
  Hit best = noHit();
  int tx = int(clamp(floor(uv.x * float(TX)), 0.0, float(TX - 1)));
  int ty = int(clamp(floor(uv.y * float(TY)), 0.0, float(TY - 1)));
  int k = ty * TX + tx;
  vec2 meta = stTileMeta(k);
  float csrOff = meta.x;
  int count = int(clamp(floor(meta.y + 0.5), 0.0, 96.0));
  float quality = rvReadCore(24.0);
  float plain = (quality < 0.75) ? mix(0.17, 0.11, clamp(quality * 2.0, 0.0, 1.0)) : 0.0;
  float focal = 1.0 / (max(uHead[1].w, 0.05) * 0.8);
  for (int j = 0; j < 96; j++) {
    if (j >= count) break;
    int id = stTileItem(csrOff, j);
    vec4 b = stToriiB(id);
    if (b.w > min(best.t, tmax)) {
      continue;
    }
    vec4 a = stToriiA(id);
    vec3 oc = uHead[0].xyz - vec3(a.w, b.y + 3.0 * a.z, b.x);
    float rr = 5.0 * a.z;
    float bb = dot(oc, d);
    float cc = dot(oc, oc) - rr * rr;
    if (cc > 0.0 && (bb > 0.0 || bb * bb - cc * dot(d, d) < 0.0)) {
      continue;
    }
    vec4 c = stToriiC(id);
    Gate g = unpackGate(a, b, c);
    if (g.lod < 0.5 && focal * 7.2 * g.size < plain * (b.w + 5.0 * g.size)) {
      g.lod = 0.75;
    }
    // T0/T1 draw every gate with the plain geometry the scene gives small gates.
    if (rvLowQuality(quality)) {
      g.lod = max(g.lod, 0.75);
    }
    float ya = atan(pathDx(g.z)) + g.turn;
    float cya = cos(ya);
    float sya = sin(ya);
    vec3 rel = (uHead[0].xyz - vec3(g.x, g.base, g.z)) / max(g.size, 1e-4);
    vec3 ro = vec3(rel.x * cya - rel.z * sya, rel.y, rel.x * sya + rel.z * cya);
    vec3 rd = vec3(d.x * cya - d.z * sya, d.y, d.x * sya + d.z * cya);
    float la = g.lean;
    float cla = cos(la);
    float sla = sin(la);
    ro = vec3(ro.x * cla - ro.y * sla, ro.x * sla + ro.y * cla, ro.z);
    rd = vec3(rd.x * cla - rd.y * sla, rd.x * sla + rd.y * cla, rd.z);
    vec4 gBest = vec4(1e9, 0.0, 1.0, 0.0);
    float gPart = -1.0;
    partHits(ro, rd, g, (c.w >= 0.0) ? c.w : (-1.0 - c.w), gBest, gPart);
    if (gBest.x < 1e8 && gBest.x * g.size < best.t) {
      vec3 n = gBest.yzw;
      n = vec3(n.x * cla + n.y * sla, -n.x * sla + n.y * cla, n.z);
      n = vec3(n.x * cya + n.z * sya, n.y, -n.x * sya + n.z * cya);
      best.t = gBest.x * g.size;
      best.n = normalize(n);
      best.part = gPart;
      best.slot = c.w;
    }
  }
  if (rvReadParam(3.0) > 0.0) {
    toriiLanternsSeen(d, tmax, csrOff, count, best);
  }
  if (best.t > tmax) {
    return noHit();
  }
  return best;
}

vec3 pillarNear(vec2 xz) {
  float spacing = rvReadParam(46.0);
  float i = floor(xz.y / spacing + 0.5);
  vec3 best = vec3(1e9, 0.0, 0.0);
  for (int wi = 0; wi < 3; wi++) {
    float w = float(wi);
    Gate g;
    if (wi > 0) {
      g = getStray(2.0 * i + w - 1.0);
    } else {
      g = getGate(i);
    }
    if (g.here < 0.5) {
      continue;
    }
    float ya = atan(pathDx(g.z)) + g.turn;
    float cya = cos(ya);
    float sya = sin(ya);
    vec2 rel = xz - vec2(g.x, g.z);
    float qx = rel.x * cya - rel.y * sya;
    float qz = rel.x * sya + rel.y * cya;
    float shift = g.base * tan(g.lean);
    for (int ki = 0; ki < 2; ki++) {
      float k = (ki == 0) ? -1.0 : 1.0;
      float px = (2.0 * k) * g.size - shift;
      float gap = length(vec2(qx - px, qz)) - 0.38 * g.size;
      if (gap < best.x) {
        best = vec3(gap, atan(qz, qx - px), i * 2.0 + k + w * 0.33);
      }
    }
  }
  return best;
}

float pillarGap(vec2 xz) {
  return pillarNear(xz).x;
}

float tsBroad(vec2 p) {
  return 0.75 * sin(dot(p, vec2(1.7, 0.6)) + 0.8 * sin(dot(p, vec2(-0.5, 1.3)) + 1.1))
              * sin(dot(p, vec2(0.4, -1.5)) + 2.3);
}

float crest(float t) {
  float s = max(0.5 + 0.5 * sin(t), 0.0);
  return 2.0 * (s * s * sqrt(s)) - 0.7;
}

float seaH(vec2 xz, float seaGen, float seaAmp) {
  float g = seaGen;
  float sets = mix(0.3, SWELL_MAX, smoothstep(-0.4, 0.4, tsBroad(xz / 85.0 + vec2(g * 0.05, g * 0.02))));
  float a = seaAmp * sets;
  float bend = 2.2 * tsBroad(xz / 55.0 + vec2(3.1, 7.7));
  float h = 0.0;
  h += a * 0.6 * crest(dot(xz, vec2(0.95, 0.31)) * 0.16 - g * 0.9 + bend);
  h += a * 0.3 * crest(dot(xz, vec2(0.6, -0.8)) * 0.29 - g * 1.4 + 2.0 + 0.6 * bend);
  h += a * 0.12 * sin(dot(xz, vec2(0.2, 0.98)) * 0.5 - g * 1.9 + 4.0);
  return h;
}

float cornerH(vec2 v, float seaGen, float seaAmp, float facetRough) {
  float g = seaGen;
  float cycle = cos(g * 0.8 + tsHash(v * 0.517 + 3.0) * 6.2832);
  float chop = mix(0.4, ROUGH_MAX, smoothstep(-0.35, 0.35, tsBroad(v / 37.0 + vec2(9.0, g * 0.04))));
  float rough = (tsHash(v * 0.731) - 0.5 + 0.35 * cycle) * facetRough * chop * (0.6 + 0.4 * min(seaAmp, 2.0));
  return seaH(v, seaGen, seaAmp) + rough;
}

struct Facet {
  vec3 n;
  vec3 centre;
  float id;
  float size;
};

vec2 cornerAt(vec2 k, float s) {
  return vec2(s * (k.x + 0.5 * k.y), s * k.y * ROOT3 * 0.5);
}

vec3 cornerP(vec2 k, float s, float seaGen, float seaAmp, float facetRough) {
  vec2 a = cornerAt(k, s);
  return vec3(a.x, cornerH(a, seaGen, seaAmp, facetRough), a.y);
}

Facet facetFrom(vec3 pa, vec3 pb, vec3 pc, vec2 cell, float which, float s) {
  vec3 n = normalize(cross(pc - pa, pb - pa));
  if (n.y < 0.0) {
    n = -n;
  }
  Facet fa;
  fa.n = n;
  fa.centre = (pa + pb + pc) / 3.0;
  fa.id = tsHash(cell * 1.31 + vec2(which * 7.7, 0.0));
  fa.size = s;
  return fa;
}

Facet facetOf(vec2 cell, float which, float s, float seaGen, float seaAmp, float facetRough) {
  vec2 k0 = (which > 0.5) ? (cell + vec2(1.0, 1.0)) : cell;
  return facetFrom(
    cornerP(k0, s, seaGen, seaAmp, facetRough),
    cornerP(cell + vec2(1.0, 0.0), s, seaGen, seaAmp, facetRough),
    cornerP(cell + vec2(0.0, 1.0), s, seaGen, seaAmp, facetRough),
    cell,
    which,
    s
  );
}

vec2 gridUv(vec2 xz, float s) {
  float v = xz.y / (s * ROOT3 * 0.5);
  return vec2(xz.x / s - 0.5 * v, v);
}

Facet facetAt(vec2 xz, float s, float seaGen, float seaAmp, float facetRough) {
  vec2 uv = gridUv(xz, s);
  vec2 cell = floor(uv);
  vec2 f = uv - cell;
  return facetOf(cell, (f.x + f.y > 1.0) ? 1.0 : 0.0, s, seaGen, seaAmp, facetRough);
}

float seaTop(float seaAmp, float facetRough) {
  return seaAmp * 1.3 * SWELL_MAX + facetRough * 1.2 * ROUGH_MAX + 0.02;
}

float seaBottom(float seaAmp, float facetRough) {
  return -(seaAmp * 0.76 * SWELL_MAX + facetRough * 1.2 * ROUGH_MAX) - 0.02;
}

int walkLimit(float quality) {
  return int(ceil(float(WALK) * (0.4 + 0.6 * sat(quality))));
}

struct SeaHit {
  float t;
  Facet fac;
};

SeaHit seaHit(vec3 o, vec3 d, float tStop, float facetSize, float seaGen, float seaAmp, float facetRough, float quality) {
  SeaHit h;
  h.t = 1e9;
  h.fac.n = vec3(0.0, 1.0, 0.0);
  h.fac.centre = vec3(0.0);
  h.fac.id = 0.0;
  h.fac.size = facetSize;
  float stp = seaTop(seaAmp, facetRough);
  float t0 = max((o.y - stp) / -d.y, 0.0);
  float t1 = min((o.y - seaBottom(seaAmp, facetRough)) / -d.y, tStop);
  if (t0 > t1) {
    return h;
  }
  vec2 uv0 = gridUv(o.xz + d.xz * t0, facetSize);
  float dv = d.z / (facetSize * ROOT3 * 0.5);
  vec2 duv = vec2(d.x / facetSize - 0.5 * dv, dv);
  vec2 cell = floor(uv0);
  vec2 stepDir = sign(duv);
  bool sxStill = abs(duv.x) < 1e-7;
  bool syStill = abs(duv.y) < 1e-7;
  vec2 inv = vec2(sxStill ? 1.0 : 1.0 / duv.x, syStill ? 1.0 : 1.0 / duv.y);
  vec2 nextT = vec2(
    sxStill ? 1e9 : ((cell.x + max(stepDir.x, 0.0) - uv0.x) * inv.x + t0),
    syStill ? 1e9 : ((cell.y + max(stepDir.y, 0.0) - uv0.y) * inv.y + t0)
  );
  vec2 gap = vec2(sxStill ? 1e9 : abs(inv.x), syStill ? 1e9 : abs(inv.y));
  int walk = walkLimit(quality);
  vec3 c00 = cornerP(cell, facetSize, seaGen, seaAmp, facetRough);
  vec3 c10 = cornerP(cell + vec2(1.0, 0.0), facetSize, seaGen, seaAmp, facetRough);
  vec3 c01 = cornerP(cell + vec2(0.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
  vec3 c11 = cornerP(cell + vec2(1.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
  for (int k = 0; k < WALK; k++) {
    if (k >= walk) break;
    for (int wi = 0; wi < 2; wi++) {
      float w = float(wi);
      Facet f = facetFrom(wi > 0 ? c11 : c00, c10, c01, cell, w, facetSize);
      float dn = dot(d, f.n);
      if (dn < -1e-6) {
        float t = dot(f.centre - o, f.n) / dn;
        vec2 q = gridUv(o.xz + d.xz * t, facetSize) - cell;
        float sumQ = q.x + q.y;
        bool inQuad = q.x >= -1e-3 && q.y >= -1e-3 && q.x <= 1.001 && q.y <= 1.001;
        bool inside = inQuad && (wi > 0 ? (sumQ >= 0.999) : (sumQ <= 1.001));
        if (inside && t >= t0 - 0.01 && t < h.t) {
          h.t = t;
          h.fac = f;
        }
      }
    }
    if (h.t < 1e8 || k + 1 >= walk || min(nextT.x, nextT.y) > t1) {
      break;
    }
    if (nextT.x < nextT.y) {
      cell.x += stepDir.x;
      nextT.x += gap.x;
      if (stepDir.x > 0.0) {
        c00 = c10;
        c01 = c11;
        c10 = cornerP(cell + vec2(1.0, 0.0), facetSize, seaGen, seaAmp, facetRough);
        c11 = cornerP(cell + vec2(1.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
      } else {
        c10 = c00;
        c11 = c01;
        c00 = cornerP(cell, facetSize, seaGen, seaAmp, facetRough);
        c01 = cornerP(cell + vec2(0.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
      }
    } else {
      cell.y += stepDir.y;
      nextT.y += gap.y;
      if (stepDir.y > 0.0) {
        c00 = c01;
        c10 = c11;
        c01 = cornerP(cell + vec2(0.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
        c11 = cornerP(cell + vec2(1.0, 1.0), facetSize, seaGen, seaAmp, facetRough);
      } else {
        c01 = c00;
        c11 = c10;
        c00 = cornerP(cell, facetSize, seaGen, seaAmp, facetRough);
        c10 = cornerP(cell + vec2(1.0, 0.0), facetSize, seaGen, seaAmp, facetRough);
      }
    }
  }
  return h;
}

vec3 swellNormal(vec2 xz, float e, float seaGen, float seaAmp) {
  // The finite-difference stencil is four samples of the same function, so they
  // share one call site.
  float hx = 0.0;
  float hz = 0.0;
  for (int k = 0; k < 4; k++) {
    vec2 off = (k == 0) ? vec2(e, 0.0) : ((k == 1) ? vec2(-e, 0.0) : ((k == 2) ? vec2(0.0, e) : vec2(0.0, -e)));
    float hh = seaH(xz + off, seaGen, seaAmp);
    if (k == 0) {
      hx += hh;
    } else if (k == 1) {
      hx -= hh;
    } else if (k == 2) {
      hz += hh;
    } else {
      hz -= hh;
    }
  }
  return normalize(vec3(-hx / (2.0 * e), 1.0, -hz / (2.0 * e)));
}

// ---- Light & Sky ----

// The frame's light and the colours made from it come from the state's look
// block (220..259), which the scene's update works out once per frame. Reading
// them at point of use avoids holding 24 floats live across the trace loops.
#define LIGHT_SUN        (uHead[55].xyz)
#define LIGHT_CLOUDS     (uHead[55].w)
#define LIGHT_SUN_COLOUR (uHead[56].xyz)
#define LIGHT_NIGHT      (uHead[56].w)
#define LIGHT_ZENITH     (uHead[57].xyz)
#define LIGHT_DISC       (uHead[57].w)
#define LIGHT_HORIZON    (uHead[58].xyz)
#define LIGHT_AMBIENT    (uHead[59].xyz)
#define LIGHT_SKY_SUN    (uHead[60].xyz)
#define LIGHT_SKY_COLOUR (uHead[61].xyz)

vec3 sky(vec3 d) {
  float up = max(d.y, 0.0);
  vec3 c = mix(LIGHT_HORIZON, LIGHT_ZENITH, pow(up, 0.55));
  c = mix(c, LIGHT_HORIZON * 0.8, smoothstep(0.0, -0.05, d.y));
  float s = max(dot(d, LIGHT_SKY_SUN), 0.0);
  float s2 = s * s;
  float s3 = s2 * s;
  float s4 = s2 * s2;
  float s8 = s4 * s4;
  float s16 = s8 * s8;
  float s32 = s16 * s16;
  float s64 = s32 * s32;
  c += LIGHT_SKY_COLOUR * (smoothstep(0.9993, 0.9997, s) * 6.0 * LIGHT_DISC + s64 * 0.35 + (s3 * s3) * 0.08);
  if (d.y > 0.01) {
    vec2 uv = d.xz / (d.y + 0.08) * 0.7 + vec2(uTimeInfo.z * 0.004, 0.0);
#ifdef RV_T0
    float n = rv_fbm(uv * 1.3, 2);
#elif defined(RV_LITE)
    float n = rv_fbm(uv * 1.3, 3);
#else
    float n = rv_fbm(uv * 1.3, 5);
#endif
    float cover = smoothstep(0.35 - 0.55 * LIGHT_CLOUDS, 0.6, n + 0.25);
    vec3 lit = mix(LIGHT_HORIZON * 0.9, LIGHT_SKY_COLOUR * 0.35 + LIGHT_HORIZON * 0.5, s3);
    c = mix(c, lit * (0.75 + 0.35 * n), cover * smoothstep(0.01, 0.15, d.y) * min(LIGHT_CLOUDS + 0.3, 1.0));
  }
  if (LIGHT_NIGHT > 0.0 && d.y > 0.0) {
    vec2 g = floor(d.xz / (d.y + 0.3) * 180.0);
    float star = step(0.997, tsHash(g)) * LIGHT_NIGHT * smoothstep(0.05, 0.3, d.y);
    c += vec3(0.8, 0.85, 1.0) * star * 0.6;
  }
  if (d.y > -0.002 && d.y < 0.06) {
    float az = atan(d.x, d.z);
    float stacks = rvReadParam(63.0);
    float big = max(rv_noise(vec2(az * 3.0, 0.5)) - 0.12, 0.0);
    float small = max(rv_noise(vec2(az * 11.0, 2.5)) - 0.3, 0.0);
    float h = big * 0.09 * stacks * 2.0 + small * 0.05 * stacks * 2.0;
    float edge = h + 0.004 * rv_noise(vec2(az * 90.0, 4.0));
    if (d.y < edge) {
      vec3 rock = vec3(0.05, 0.05, 0.055) * (LIGHT_AMBIENT + LIGHT_SUN_COLOUR * 0.15);
      c = mix(rock, LIGHT_HORIZON, 0.55);
    }
  }
  return c;
}

float lanternGlow(float i) {
  int bi = int(mod(floor(abs(i) + 0.5), 3.0));
  float b = clamp(tsBand(bi) / 1.5, 0.0, 1.0);
  float lanterns = rvReadParam(3.0);
  float energy = rvReadInput(25.0);
  return lanterns * mix(1.0, 1.6, LIGHT_NIGHT) * mix(0.3, 1.8, energy) * (0.6 + 0.8 * b);
}

vec3 spiritColour() {
  return uHead[62].xyz;
}

// ---- Shading & View (view.wgsl) ----

float sunlit(vec3 p, vec3 n, float strength, Gate g, float i) {
  if (strength <= 0.0 || LIGHT_NIGHT > 0.5 || dot(n, LIGHT_SUN) <= 0.0) {
    return 1.0;
  }
  return gateShadowHit(p + n * 0.08 + LIGHT_SUN * 0.02, LIGHT_SUN, g, i) ? (1.0 - strength) : 1.0;
}

vec3 spiritLight(vec3 p, vec3 n) {
  vec3 c = vec3(0.0);
  vec3 tint = spiritColour();
  float spLight = rvReadParam(66.0);
  for (int k = 0; k < SPIRITS; k++) {
    vec4 s = stSpirit(k);
    if (s.w < 0.01) {
      continue;
    }
    vec3 to = s.xyz - p;
    float d2 = dot(to, to);
    c += tint * s.w * max(dot(n, to * inversesqrt(max(d2, 1e-4))), 0.0) / (1.0 + d2 * 0.6);
  }
  return c * spLight;
}

vec3 shadeTorii(vec3 p, vec3 d, float t, Hit h, bool marks) {
  float i = h.slot;
  Gate g;
  if (i < 0.0) {
    i = -1.0 - i;
    g = getStray(i);
  } else {
    g = getGate(i);
  }
  vec3 n = h.n;
  vec3 rn = vec3(floor(n.x * 4.0 + 0.5), floor(n.y * 4.0 + 0.5), floor(n.z * 4.0 + 0.5));
  float face = tsHash(vec2(i * 3.7 + h.part, dot(rn, vec3(1.0, 7.0, 49.0))));
  if (h.part > 3.5) {
    float glow = lanternGlow(i);
    vec3 paper = vec3(0.7, 0.5, 0.34) * (LIGHT_SUN_COLOUR * max(dot(n, LIGHT_SUN), 0.0) * 0.3 + LIGHT_AMBIENT * 0.35);
    return paper * (0.9 + 0.2 * face) + LANTERN * glow * 1.4 * (0.6 + 0.4 * max(dot(n, -d), 0.0));
  }
  float y = (p.y - g.base) / max(g.size, 1e-4);
  vec3 albedo;
  if (h.part > 2.5) {
    albedo = vec3(0.11, 0.105, 0.1);
  } else if (h.part > 1.5) {
    albedo = vec3(0.025);
  } else if (g.kind > 1.5) {
    albedo = vec3(0.36, 0.13, 0.09);
  } else if (g.kind > 0.5) {
    albedo = vec3(0.3, 0.29, 0.27);
  } else {
    albedo = vec3(0.62, 0.07, 0.025);
    if (h.part < 0.5 && y < 0.9) {
      albedo = vec3(0.03);
    }
  }
  albedo *= 0.96 + 0.08 * face;
  if (g.broken > 0.5 && h.part < 2.5) {
    albedo = mix(albedo, vec3(albedo.y) * 0.6 + vec3(0.12, 0.08, 0.06), 0.35) * 0.85;
  }
  if (p.y < 3.0) {
    float water;
    if (marks) {
      water = seaH(p.xz, uHead[2].w, uHead[3].w);
    } else {
      Facet wf = facetAt(p.xz, rvReadParam(67.0), uHead[2].w, uHead[3].w, rvReadParam(68.0));
      water = wf.centre.y - (wf.n.x * (p.x - wf.centre.x) + wf.n.z * (p.z - wf.centre.z)) / wf.n.y;
    }
    bool wet = (p.y - water) < ((g.broken > 0.5) ? 1.1 : 0.4);
    if (wet) {
      albedo *= 0.45;
    }
  }
  // T0/T1 leave out the gates' shadows on themselves, as a shadow strength of 0 does.
  float lit = rvLowQuality(rvReadCore(24.0)) ? 1.0 : sunlit(p, n, rvReadParam(65.0), g, i);
  float ao = mix(0.55, 1.0, sat(0.5 + 0.5 * n.y)) * mix(0.7, 1.0, smoothstep(0.0, 3.0, p.y));
  float sun = max(dot(n, LIGHT_SUN), 0.0) * lit;
  vec3 lamp = vec3(0.0);
  if (h.slot >= 0.0) {
    lamp = LANTERN * lanternGlow(i) * 0.18 * smoothstep(1.5, 4.5, y);
  }
  vec3 spiritsHere = spiritLight(p, n);
  vec3 c = albedo * (LIGHT_SUN_COLOUR * sun + LIGHT_AMBIENT * (0.55 + 0.45 * n.y) * ao + lamp + spiritsHere);
  float gloss = ((g.kind < 0.5 || g.kind > 1.5) && h.part < 2.5) ? 1.0 : 0.0;
  float sp = max(dot(n, normalize(LIGHT_SUN - d)), 0.0);
  float sp2 = sp * sp;
  float sp3 = sp2 * sp;
  float sp6 = sp3 * sp3;
  float sp15 = sp6 * sp6 * sp3;
  float sp30 = sp15 * sp15;
  c += LIGHT_SUN_COLOUR * sp30 * 0.12 * gloss * lit;
  return c;
}

vec3 shadeSea(vec3 p, vec3 d, float dist, float pixel, Facet f) {
  float across = dist * pixel / max(-d.y, 0.01);
  float far = smoothstep(0.08, 0.35, across / max(f.size, 1e-4));
  vec3 n = normalize(mix(f.n, swellNormal(p.xz, clamp(0.5 * across, 0.05 + dist * 0.002, 40.0), uHead[2].w, uHead[3].w), far));
  vec3 albedo = vec3(0.02, 0.08, 0.15);
  float key = max(dot(n, LIGHT_SUN), 0.0);
  vec3 c = albedo * (LIGHT_SUN_COLOUR * key * 0.9 + LIGHT_AMBIENT * (0.55 + 0.45 * n.y));
  c *= mix(0.7, 1.0, smoothstep(0.0, 1.4, pillarGap(p.xz)));
  return c;
}

float markAt(vec2 at, vec3 p, float size, float px1, float key) {
  vec3 q = projectPoint(p);
  if (q.z < 0.5) {
    return 0.0;
  }
  float focal = 1.0 / (max(uHead[1].w, 0.05) * 0.8);
  float trueRad = focal * size / q.z;
  float rad = max(trueRad, px1 * 0.7);
  float tr = trueRad / rad;
  float dim = min(tr * tr, 1.0);
  vec2 off = at - q.xy;
  float far = smoothstep(60.0, 160.0, q.z);
  if (far > 0.0) {
    float halfW = rad * mix(1.6, 5.0, far);
    if (abs(off.x) > halfW + px1 || abs(off.y) > rad * 0.6 + px1) {
      return 0.0;
    }
    float cell = floor((off.x + halfW) / (2.0 * halfW) * 4.0);
    bool on = tsHash(vec2(key, cell)) > 0.35;
    float ink = 1.0 - smoothstep(rad * 0.5, rad * 0.5 + px1, abs(off.y));
    return ink * (on ? 1.0 : 0.0) * mix(dim, 0.6, far);
  }
  float arm = rad * 1.6;
  float thin = max(rad * 0.4, px1 * 0.6);
  float hh = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(off.y))) * (1.0 - smoothstep(arm, arm + px1, abs(off.x)));
  float vv = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(off.x))) * (1.0 - smoothstep(arm, arm + px1, abs(off.y)));
  return max(hh, vv) * dim;
}

vec3 seaInMarks(vec3 d, float t, vec2 at, float px1) {
  vec3 p = uHead[0].xyz + d * t;
  float markSize = rvReadParam(71.0);
  float ink = 0.0;
#ifdef RV_T0
  // T0 sets the marks 1.5 times as far apart and reads the four around the
  // point: that far apart a mark reaches no further than its own cells, and
  // the sea costs a tenth less of the frame on the Mali-G52.
  const float GAP = MARK_GAP * 1.5;
  vec2 c0 = floor(p.xz / GAP);
  for (int ji = 0; ji <= 1; ji++) {
    for (int ii = 0; ii <= 1; ii++) {
#else
  const float GAP = MARK_GAP;
  vec2 c0 = floor(p.xz / GAP + 0.5);
  for (int ji = -1; ji <= 1; ji++) {
    for (int ii = -1; ii <= 1; ii++) {
#endif
      vec2 c = c0 + vec2(float(ii), float(ji));
      vec2 g = c * GAP;
      bool keep = tsHash(c + 0.37) > smoothstep(30.0, 140.0, t) * 0.85;
      if (keep) {
        ink = max(ink, markAt(at, vec3(g.x, seaH(g, uHead[2].w, uHead[3].w), g.y), markSize, px1, tsHash(c)));
      }
    }
  }
  vec3 lightCol = uHead[63].xyz;
  vec3 waterCol = uHead[64].xyz;
  vec3 c = waterCol + lightCol * ink * 0.55 * rvReadParam(72.0) * exp(-t / 90.0);
  return mix(c, LIGHT_AMBIENT * 0.25, smoothstep(120.0, 600.0, t));
}

vec4 triCover(vec2 p, vec2 a, vec2 b, vec2 c, float pix) {
  float area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
  if (abs(area) < 1e-9) {
    return vec4(0.0);
  }
  float w0 = ((b.x - p.x) * (c.y - p.y) - (b.y - p.y) * (c.x - p.x)) / area;
  float w1 = ((c.x - p.x) * (a.y - p.y) - (c.y - p.y) * (a.x - p.x)) / area;
  float w2 = 1.0 - w0 - w1;
  float d0 = w0 * abs(area) / max(length(c - b), 1e-6);
  float d1 = w1 * abs(area) / max(length(a - c), 1e-6);
  float d2 = w2 * abs(area) / max(length(b - a), 1e-6);
  float edge = min(d0, min(d1, d2)) / pix;
  return vec4(sat(edge + 0.5), w0, w1, w2);
}

float sdTri(vec2 p0, float r) {
  float k = sqrt(3.0);
  vec2 p = vec2(abs(p0.x) - r, p0.y + r / k);
  if (p.x + k * p.y > 0.0) {
    p = vec2(p.x - k * p.y, -k * p.x - p.y) * 0.5;
  }
  p.x -= clamp(p.x, -2.0 * r, 0.0);
  return -length(p) * sign(p.y);
}

vec3 paperLit(vec3 n0, vec3 d, vec3 glow) {
  vec3 n = (dot(n0, d) > 0.0) ? -n0 : n0;
  vec3 paper = vec3(0.93, 0.9, 0.84);
  float sun = max(dot(n, LIGHT_SUN), 0.0) + 0.3 * max(dot(-n, LIGHT_SUN), 0.0);
  vec3 c = paper * (LIGHT_SUN_COLOUR * sun * 0.8 + LIGHT_AMBIENT * (0.55 + 0.45 * n.y)) + glow;
  float sp = max(dot(reflect(d, n), LIGHT_SUN), 0.0);
  float sp2 = sp * sp;
  float sp3 = sp2 * sp;
  float sp6 = sp3 * sp3;
  float sp12 = sp6 * sp6;
  float sp24 = sp12 * sp12;
  c += LIGHT_SUN_COLOUR * sp24 * 0.25;
  return c;
}

vec4 drawSpirits(vec2 p, vec3 d, float sceneZ, float pix) {
  float bestZ = sceneZ;
  vec4 best = vec4(0.0);
  for (int h = 0; h < SPIRITS; h++) {
    float present = stSpirit(h).w;
    if (present < 0.01) {
      continue;
    }
    vec4 b = stBounds(h);
    if (p.x < b.x || p.y < b.y || p.x > b.z || p.y > b.w) {
      continue;
    }
    int bi = h - (h / 3) * 3;
    float live = mix(1.0, pow(clamp(0.2 + 0.8 * tsBand(bi), 0.2, 2.1), 1.5), rvReadParam(26.0));

    // Ribbon chunks (8 chunks * 5 points, capped at j < 39 segments)
    for (int ci = 0; ci < 8; ci++) {
      vec4 cb = stChunk(h * 8 + ci);
      if (p.x < cb.x || p.y < cb.y || p.x > cb.z || p.y > cb.w) {
        continue;
      }
      // Each segment's far point is the next segment's near point, so it is
      // read once and carried over.
      vec4 za = stRibbonZ(h * POINTS + ci * 5);
      vec4 ra = stRibbon(h * POINTS + ci * 5);
      for (int jj = 0; jj < 5; jj++) {
        int j = ci * 5 + jj;
        if (j >= POINTS - 1) break;
        vec4 zb = stRibbonZ(h * POINTS + j + 1);
        vec4 rb = stRibbon(h * POINTS + j + 1);
        vec2 lo = min(min(ra.xy, ra.zw), min(rb.xy, rb.zw)) - pix;
        vec2 hi = max(max(ra.xy, ra.zw), max(rb.xy, rb.zw)) + pix;
        bool drawn = za.z >= 0.5 && zb.z >= 0.5 && !(p.x < lo.x || p.y < lo.y || p.x > hi.x || p.y > hi.y);
        for (int k = 0; k < 2; k++) {
          if (!drawn) {
            break;
          }
          vec4 cov;
          float depth;
          float age;
          if (k == 0) {
            cov = triCover(p, ra.xy, ra.zw, rb.xy, pix);
            depth = 1.0 / (cov.y / za.x + cov.z / za.y + cov.w / zb.x);
            age = (cov.y + cov.z) * za.w + cov.w * zb.w;
          } else {
            cov = triCover(p, ra.zw, rb.zw, rb.xy, pix);
            depth = 1.0 / (cov.y / za.y + cov.z / zb.y + cov.w / zb.x);
            age = cov.y * za.w + (cov.z + cov.w) * zb.w;
          }
          if (cov.x <= 0.0 || depth >= bestZ || depth < 0.3) {
            continue;
          }
          vec3 n = stRibbonN(2 * (h * POINTS + j) + k);
          float glowK = rvReadParam(35.0) * mix(1.0, 2.2, LIGHT_NIGHT);
          vec3 glow = spiritColour() * glowK * (0.35 + 0.65 * pow(max(1.0 - age, 0.0), rvReadParam(34.0) * 3.0)) * (0.7 + 0.3 * live);
          best = vec4(paperLit(n, d, glow), cov.x * present * smoothstep(1.5, 3.0, depth));
          bestZ = depth;
        }
        za = zb;
        ra = rb;
      }
    }

    // Flakes (chunks 0..7, j >= 2)
    for (int ci = 0; ci < 8; ci++) {
      vec4 cb = stChunk(h * 8 + ci);
      if (p.x < cb.x || p.y < cb.y || p.x > cb.z || p.y > cb.w) {
        continue;
      }
      for (int jj = 0; jj < 5; jj++) {
        int j = ci * 5 + jj;
        if (j < 2 || j >= POINTS) continue;
        vec4 fl = stFlakeN(h * POINTS + j);
        if (fl.w <= 0.0) {
          continue;
        }
        vec4 f = stFlake(h * POINTS + j);
        vec2 rel = p - f.xy;
        if (dot(rel, rel) > fl.w * fl.w * 1.5 || f.z >= bestZ) {
          continue;
        }
        vec2 q = rv_rotate(rel, -f.w) / vec2(1.0, max(abs(dot(fl.xyz, d)), 0.15));
        float dist = sdTri(q, fl.w * 0.5);
        float cov = sat(-dist / pix + 0.5);
        if (cov <= 0.0) {
          continue;
        }
        vec3 n = (dot(fl.xyz, d) > 0.0) ? -fl.xyz : fl.xyz;
        float glowK = rvReadParam(35.0) * mix(1.0, 2.2, LIGHT_NIGHT);
        vec3 c = paperLit(n, d, spiritColour() * glowK * 0.3);
        float sp = max(dot(reflect(d, n), LIGHT_SUN), 0.0);
        float sp2 = sp * sp;
        float sp3 = sp2 * sp;
        float sp6 = sp3 * sp3;
        float sp12 = sp6 * sp6;
        float sp15 = sp12 * sp3;
        float sp30 = sp15 * sp15;
        float sp60 = sp30 * sp30;
        c += LIGHT_SUN_COLOUR * sp60 * 2.0;
        best = vec4(c, cov * present);
        bestZ = f.z;
      }
    }
  }
  return best;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);

  vec3 d;
  {
    vec3 fwd = normalize(uHead[1].xyz);
    vec3 right = normalize(cross(vec3(0.0, 1.0, 0.0), fwd));
    vec3 up = cross(fwd, right);
    vec2 p2 = rv_rotate(pxP, uHead[0].w) * max(uHead[1].w, 0.05) * 0.8;
    d = normalize(fwd + right * p2.x + up * p2.y);
  }

#ifdef RV_T0
  // T0 draws the marks sea whichever look is chosen: the low-poly sea's
  // trace is a third of this shader and doubled its compile time on the
  // Mali-G52 while costing nothing to draw when the marks sea is shown.
  const bool marks = true;
#else
  bool marks = floor(rvReadParam(70.0) + 0.5) < 0.5;
#endif

  float tSea = 1e9;
  Hit h = noHit();

  Facet fac;
  fac.n = vec3(0.0, 1.0, 0.0);
  fac.centre = vec3(0.0);
  fac.id = 0.0;
  fac.size = rvReadParam(67.0);
  // toriiSeen is called once for both sea styles (the marks sea finds the gates
  // first and the faceted sea last) so the gate geometry is inlined only once.
  float tTop = 1e9;
  float tStop = FAR;
  if (marks) {
    float tLow = 1e9;
    if (d.y < -1e-4) {
      float hy = abs(uHead[3].w) * SWELL_MAX * 1.3 + 0.02;
      tTop = (uHead[0].y - hy) / -d.y;
      tLow = (uHead[0].y + hy) / -d.y;
    }
    tStop = min(tLow, FAR);
  } else if (d.y < -1e-4) {
    float facetSize = rvReadParam(67.0);
    float facetRough = rvReadParam(68.0);
    float pixel = max(uHead[1].w, 0.05) * 0.8 / max(uSize.y, 1.0);
    SeaHit sh = seaHit(uHead[0].xyz, d, 0.35 * facetSize * max(-d.y, 0.01) / max(pixel, 1e-6), facetSize, uHead[2].w, uHead[3].w, facetRough, rvReadCore(24.0));
    tSea = sh.t;
    fac = sh.fac;
    if (tSea > 1e8) {
      tSea = -uHead[0].y / d.y;
      for (int k = 0; k < 3; k++) {
        fac = facetAt((uHead[0].xyz + d * tSea).xz, facetSize, uHead[2].w, uHead[3].w, facetRough);
        float dn = dot(d, fac.n);
        if (dn < -1e-5) {
          tSea = dot(fac.centre - uHead[0].xyz, fac.n) / dn;
        }
      }
      tSea = max(tSea, max((uHead[0].y - seaTop(uHead[3].w, facetRough)) / -d.y, 0.0));
    }
  }
  if (!marks) {
    tStop = min(tSea, FAR);
  }

  h = toriiSeen(d, tStop, uvInit);
  if (marks && d.y < -1e-4 && !(h.t < tTop)) {
    tSea = -uHead[0].y / d.y;
    for (int k = 0; k < 3; k++) {
      tSea = (uHead[0].y - seaH((uHead[0].xyz + d * tSea).xz, uHead[2].w, uHead[3].w)) / -d.y;
    }
  }

  vec3 col;
  float t = FAR;
  float invH = 1.0 / max(uSize.y, 1.0);
  if (h.t < tSea && h.t < FAR) {
    t = h.t;
    col = shadeTorii(uHead[0].xyz + d * t, d, t, h, marks);
  } else if (tSea < 1e8) {
    t = tSea;
    if (marks) {
      col = seaInMarks(d, t, pxP, invH);
    } else {
      col = shadeSea(uHead[0].xyz + d * t, d, t, max(uHead[1].w, 0.05) * 0.8 * invH, fac);
    }
  } else {
    col = sky(d);
  }

  float sceneZ = t * dot(d, normalize(uHead[1].xyz));
  vec4 sp = drawSpirits(pxP, d, sceneZ, invH);
  col = mix(col, sp.rgb, sp.a);
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
