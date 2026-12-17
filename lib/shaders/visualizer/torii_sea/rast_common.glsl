// Shared constants, projection, lighting, sea height/facet, and full-tier
// self-shadow helpers for hardware-rasterized Torii Sea passes.

const float FAR = 1500.0;
const float TS_Z_NEAR = 0.1;
const float TS_Z_FAR = 1500.0;
const float TS_PROJ_A = (TS_Z_FAR + TS_Z_NEAR) / (TS_Z_FAR - TS_Z_NEAR);
const float TS_PROJ_B = -2.0 * TS_Z_FAR * TS_Z_NEAR / (TS_Z_FAR - TS_Z_NEAR);

const int SPIRITS = 5;
const float ROOT3 = 1.7320508;
const float SWELL_MAX = 1.5;
const float ROUGH_MAX = 1.6;
const int WALK = 16;
const float MARK_GAP = 1.6;
const vec3 LANTERN = vec3(1.0, 0.52, 0.2);

#define stSpirit(h) uHead[5 + (h)]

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

vec3 spiritColour() {
  return uHead[62].xyz;
}

float lanternGlow(float i) {
  int bi = int(mod(floor(abs(i) + 0.5), 3.0));
  float b = clamp(tsBand(bi) / 1.5, 0.0, 1.0);
  float lanterns = rvReadParam(3.0);
  float energy = rvReadInput(25.0);
  return lanterns * mix(1.0, 1.6, LIGHT_NIGHT) * mix(0.3, 1.8, energy) * (0.6 + 0.8 * b);
}

#ifdef RV_VERTEX_SHADER
// Exact algebraic inverse of Torii Sea's camera ray with row 0 = top (ndc.y = -1).
vec4 tsProjectWorld(vec3 worldPos) {
  vec3 rel = worldPos - uHead[0].xyz;
  vec3 fwd = normalize(uHead[1].xyz);
  vec3 right = normalize(cross(vec3(0.0, 1.0, 0.0), fwd));
  vec3 up = cross(fwd, right);
  float lens = max(uHead[1].w, 0.05);
  float roll = uHead[0].w;
  float aspect = uSize.x / max(uSize.y, 1.0);

  float zCam = dot(rel, fwd);
  vec2 q = vec2(dot(rel, right), dot(rel, up)) / (lens * 0.8);
  vec2 pxUnscaled = rv_rotate(q, -roll);

  float clipX = 2.0 * pxUnscaled.x / aspect;
  float clipY = -2.0 * pxUnscaled.y;
  float clipZ = TS_PROJ_A * zCam + TS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}

vec4 tsProjectScreenPoint(vec2 pxP, float zCam) {
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * pxP.x / aspect) * zCam;
  float clipY = (-2.0 * pxP.y) * zCam;
  float clipZ = TS_PROJ_A * zCam + TS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

#ifndef RV_VERTEX_SHADER
vec3 tsViewDir(vec2 pxP) {
  vec3 fwd = normalize(uHead[1].xyz);
  vec3 right = normalize(cross(vec3(0.0, 1.0, 0.0), fwd));
  vec3 up = cross(fwd, right);
  vec2 p2 = rv_rotate(pxP, uHead[0].w) * max(uHead[1].w, 0.05) * 0.8;
  return normalize(fwd + right * p2.x + up * p2.y);
}

vec3 projectPoint(vec3 p) {
  vec3 rel = p - uHead[0].xyz;
  float z = dot(rel, uHead[1].xyz);
  float lens = max(uHead[1].w, 0.05);
  vec2 q = vec2(dot(rel, uHead[2].xyz), dot(rel, uHead[3].xyz)) / max(z, 1e-3) / (lens * 0.8);
  return vec3(rv_rotate(q, -uHead[0].w), z);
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

#ifndef TS_MARKS_ONLY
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
#endif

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

#if defined(TS_NEEDS_GATES)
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
  g.lod = 0.0;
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
  float rDist = max(tsHash(vec2(j, 12.2)), 0.0);
  float x = pathX(z) + side * (11.0 + 3.2 * size + strayReach * (rDist * sqrt(rDist)));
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
#endif

#if defined(TS_NEEDS_SHADOWS) && !defined(RV_LITE)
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
  float invN = inversesqrt(1.0 + lean * lean);
  float ny = lean * invN;
  float hx = 0.8660254 * invN;
  float hz = 0.5 * invN;
  float sideD = (rb + lean * y0) * invN;
  ok = ok && clipPlane(nearT, farT, nn, o, rd, vec3(hx, ny, hz), sideD)
          && clipPlane(nearT, farT, nn, o, rd, vec3(0.0, ny, invN), sideD)
          && clipPlane(nearT, farT, nn, o, rd, vec3(-hx, ny, hz), sideD)
          && clipPlane(nearT, farT, nn, o, rd, vec3(-hx, ny, -hz), sideD)
          && clipPlane(nearT, farT, nn, o, rd, vec3(0.0, ny, -invN), sideD)
          && clipPlane(nearT, farT, nn, o, rd, vec3(hx, ny, -hz), sideD);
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
  if (g.lod > 0.5) {
    for (int pk = 0; pk < 2; pk++) {
      float tp = (pk == 0) ? topL : topR;
      keepHit(best, part, boxHit(ro, rd, vec3((pk == 0) ? -2.0 : 2.0, 0.5 * (tp - 3.0), 0.0), vec3(0.27, 0.5 * (tp + 3.0), 0.27)), 0.0);
    }
    if (b < 1.5) {
      for (int pk = 0; pk < 2; pk++) {
        keepHit(best, part, boxHit(ro, rd, vec3(0.0, (pk == 0) ? 4.45 : 5.75, 0.0), (pk == 0) ? vec3(2.75, 0.17, 0.11) : vec3(3.3, 0.3, 0.3)), 1.0);
      }
    }
    return;
  }
  float upL = topL + 0.35 * (abs(cutL.x) + abs(cutL.y)) + 0.05;
  float upR = topR + 0.35 * (abs(cutR.x) + abs(cutR.y)) + 0.05;
  bool nearL = meetsBox(ro, rd, vec3(-2.0, 0.5 * (upL - 3.05), 0.0), vec3(0.62, 0.5 * (upL + 3.05), 0.62));
  bool nearR = meetsBox(ro, rd, vec3(2.0, 0.5 * (upR - 3.05), 0.0), vec3(0.62, 0.5 * (upR + 3.05), 0.62));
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

float gateShadowHit(vec3 o, vec3 d, Gate g, float i) {
  vec3 oc = o - vec3(g.x, g.base + 3.0 * g.size, g.z);
  float rr = 5.0 * g.size;
  float bb = dot(oc, d);
  float cc = dot(oc, oc) - rr * rr;
  if (cc > 0.0 && (bb > 0.0 || bb * bb - cc * dot(d, d) < 0.0)) {
    return 1e9;
  }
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
  vec4 best = vec4(1e9, 0.0, 1.0, 0.0);
  float part = -1.0;
  partHits(ro, rd, g, i, best, part);
  return (best.x > 1e8) ? 1e9 : best.x * g.size;
}

float sunlit(vec3 p, vec3 n, float strength, float slot) {
  if (strength <= 0.0 || LIGHT_NIGHT > 0.5 || dot(n, LIGHT_SUN) <= 0.0) {
    return 1.0;
  }
  float i = slot;
  Gate g;
  if (i < 0.0) {
    i = -1.0 - i;
    g = getStray(i);
  } else {
    g = getGate(i);
  }
  float ht = gateShadowHit(p + n * 0.08 + LIGHT_SUN * 0.02, LIGHT_SUN, g, i);
  return 1.0 - strength * (ht < 1e8 ? 1.0 : 0.0);
}
#endif
#endif
