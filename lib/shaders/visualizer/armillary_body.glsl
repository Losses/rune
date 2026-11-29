#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/armillary/{state.wgsl,world.wgsl,view.wgsl}.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"

const vec3 CENTRE = vec3(0.0);
const vec4 MISS = vec4(1e9, 0.0, 0.0, 0.0);
const float LIT_LINE = 6.0;
const float LIT_DOTS = 7.0;

// Inputs indices matching armillary.rs:
// 1: energy, 15: planet_turn
// Params indices matching armillary.rs:
// 7: core, 13: tick_spec, 14: spec_amp, 15: bead_gap, 16: gap_grow, 17: bead_size,
// 22: planet, 23: text_rows, 24: ring_glow, 27: shape_glow

vec4 stRingX(int i) { return rvReadStateV4(20.0 + float(i) * 4.0); }
vec4 stRingY(int i) { return rvReadStateV4(40.0 + float(i) * 4.0); }
vec4 stRingZ(int i) { return rvReadStateV4(60.0 + float(i) * 4.0); }
vec4 stRingOn(int i) { return rvReadStateV4(80.0 + float(i) * 4.0); }
float stRingSpec(int i) { return rvReadStateF(100.0 + float(i)); }
vec3 stPalette(int i) { return rvReadStateV3(108.0 + float(i) * 4.0); }
vec3 stRingTint(int i) { return rvReadStateV3(140.0 + float(i) * 4.0); }
vec4 stHit(int j) { return rvReadStateV4(160.0 + float(j) * 4.0); }
vec4 stShapePos(int i) { return rvReadStateV4(544.0 + float(i) * 4.0); }
vec4 stShapeN(int i) { return rvReadStateV4(928.0 + float(i) * 4.0); }
vec3 stShapeU(int i) { return rvReadStateV3(1312.0 + float(i) * 4.0); }
float stShapeLit(int i) { return rvReadStateF(1696.0 + float(i) * 4.0 + 1.0); }
float stShapeDepth(int i) { return rvReadStateF(2080.0 + float(i) * 4.0 + 3.0); }
vec3 stShapeTint(int i) { return rvReadStateV3(2464.0 + float(i) * 4.0); }

float armHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 turnVec(vec3 v, vec3 a, float t) {
  float c = cos(t);
  float s = sin(t);
  return v * c + cross(a, v) * s + a * dot(a, v) * (1.0 - c);
}

vec4 sphereHit(vec3 o, vec3 d, vec3 c, float r) {
  vec3 oc = o - c;
  float b = dot(oc, d);
  float disc = b * b - dot(oc, oc) + r * r;
  if (disc < 0.0) {
    return MISS;
  }
  float t = -b - sqrt(disc);
  if (t < 0.0) {
    return MISS;
  }
  return vec4(t, normalize(oc + d * t));
}

vec3 starsLayer(vec3 d, float pixel, float cells, float share, float bright, vec3 tintA, vec3 tintB, float songTime) {
  vec3 a = abs(d);
  float face = 0.0;
  vec2 uv = d.yz / max(a.x, 1e-6);
  if (a.y >= a.x && a.y >= a.z) {
    face = 1.0;
    uv = d.zx / max(a.y, 1e-6);
  } else if (a.z >= a.x) {
    face = 2.0;
    uv = d.xy / max(a.z, 1e-6);
  }
  float major = (face > 1.5) ? d.z : ((face > 0.5) ? d.y : d.x);
  face += (major < 0.0) ? 3.0 : 0.0;
  vec2 q = uv * cells;
  vec2 cell = floor(q);
  vec2 key = cell + vec2(face * 1013.0, cells);
  if (armHash(key) > share) {
    return vec3(0.0);
  }
  vec2 at = cell + 0.2 + 0.6 * vec2(armHash(key + 0.1), armHash(key + 0.2));
  float off = length(q - at) * 2.0 / cells;
  float sz = max(pixel * 1.3, 0.0002);
  if (off > 6.0 * sz) {
    return vec3(0.0);
  }
  float glow = exp(-off * off / (sz * sz)) * 0.3 * pixel * pixel / (sz * sz);
  vec3 tint = mix(tintA, tintB, armHash(key + 0.4));
  float twinkle = 0.92 + 0.08 * sin(songTime * mix(0.3, 0.8, armHash(key + 0.5)) + armHash(key + 0.6) * 6.28);
  return tint * glow * bright * mix(0.25, 1.0, pow(armHash(key + 0.7), 4.0)) * twinkle;
}

vec3 sky(vec3 d, float pixel, vec3 bgSpace, vec3 starA, vec3 starB, float songTime) {
  float keep = 0.45;
  vec3 c = bgSpace;
#ifdef RV_LITE
  c += starsLayer(d, pixel, 90.0, 0.24 * keep, 2.5, starA, starB, songTime) * keep;
#else
  c += starsLayer(d, pixel, 90.0, 0.2 * keep, 2.2, starA, starB, songTime) * keep;
  c += starsLayer(d, pixel, 260.0, 0.12 * keep, 0.7, starA, starB, songTime) * 0.35 * keep;
#endif
  return c;
}

vec3 viewRay(vec2 at, vec3 camFwd, vec3 camRight, vec3 camUp, float focal) {
  return normalize(camFwd * focal + camRight * at.x + camUp * at.y);
}

float roundSpectrum(float u) {
  return rvReadSpectrum(1.0 - abs(2.0 * fract(u) - 1.0));
}

float asciiGlyph(int idx) {
  if (idx <= 0) return 0.0;
  if (idx == 1) return 2.0;
  if (idx == 2) return 1040.0;
  if (idx == 3) return 448.0;
  if (idx == 4) return 1488.0;
  if (idx == 5) return 3640.0;
  if (idx == 6) return 21157.0;
  if (idx == 7) return 21973.0;
  if (idx == 8) return 24445.0;
  return 31719.0;
}

vec3 asciiPlanet(
  vec3 o,
  vec2 at,
  float px1,
  float coreSize,
  vec3 camFwd,
  vec3 camRight,
  vec3 camUp,
  float focal,
  vec3 pal0,
  float lightEnergy
) {
  vec3 c = CENTRE;
  vec3 v = c - o;
  float zc = dot(v, camFwd);
  if (zc < 0.5) {
    return vec3(0.0);
  }
  vec2 s0 = floor(focal * vec2(dot(v, camRight), dot(v, camUp)) / zc / px1 + 0.5) * px1;
  float planetParam = rvReadParam(22.0);
  float textRows = max(rvReadParam(23.0), 1.0);
  float coreParam = rvReadParam(7.0);
  float big = planetParam * (0.82 + 0.35 * clamp(coreSize - 1.0, 0.0, 0.8));
  float rs = focal * big / zc;
  vec2 cell = vec2(0.6, 1.0) * 2.0 * (focal * planetParam / zc) / textRows;
  vec2 rel = at - s0;
  if (length(rel) > rs + cell.y * 2.0) {
    return vec3(0.0);
  }
  vec2 idx = floor(rel / cell);
  vec4 hit = sphereHit(o, viewRay(s0 + (idx + 0.5) * cell, camFwd, camRight, camUp, focal), c, big);
  if (hit.x > 1e8) {
    return vec3(0.0);
  }
  vec3 n = hit.yzw;
  vec3 lightDir = normalize(-camRight * 0.55 + camUp * 0.6 - camFwd * 0.6);
  float planetTurn = rvReadInput(15.0);
  vec3 nr = turnVec(n, normalize(vec3(0.35, 1.0, 0.2)), -planetTurn);
#ifdef RV_LITE
  float marks = rv_noise(nr.xy * 2.2 + 1.3);
#else
  vec3 w = abs(nr) / max(abs(nr.x) + abs(nr.y) + abs(nr.z), 1e-5);
  float marks = rv_noise(nr.yz * 2.2 + 1.3) * w.x
              + rv_noise(nr.zx * 2.2 + 4.1) * w.y
              + rv_noise(nr.xy * 2.2 + 7.7) * w.z;
#endif
  float lit = 0.24 + 0.76 * max(dot(n, lightDir), 0.0);
  float bright = clamp(lit * (0.75 + 0.6 * marks), 0.0, 0.999);
  int rampIdx = int(floor(bright * 10.0));
  float glyph = asciiGlyph(rampIdx);
  vec2 f = (rel / cell - idx - vec2(0.12, 0.1)) / vec2(0.76, 0.8);
  if (f.x < 0.0 || f.y < 0.0 || f.x >= 1.0 || f.y >= 1.0) {
    return vec3(0.0);
  }
  int gx = int(floor(f.x * 3.0));
  int gy = int(floor((1.0 - f.y) * 5.0));
  int bitIdx = 14 - (gy * 3 + gx);
  float bitVal = mod(floor((glyph + 0.1) / exp2(float(bitIdx))), 2.0);
  float on = step(0.5, bitVal);
  return pal0 * on * mix(0.55, 1.0, bright) * 0.5 * coreParam * lightEnergy;
}

vec4 nearestOnCircle(vec3 o, vec3 d, vec3 ax, float r) {
  float tc = max(dot(CENTRE - o, d), 0.0);
  vec3 c = CENTRE;
  for (int it = 0; it < 4; it++) {
    vec3 v = o + d * tc - CENTRE;
    vec3 onplane = v - ax * dot(v, ax);
    c = CENTRE + onplane * (r / max(length(onplane), 1e-4));
    tc = max(dot(c - o, d), 0.0);
  }
  return vec4(tc, c);
}

vec2 offCircle(vec3 o, vec3 d, vec3 ax, float r) {
  float den = dot(d, ax);
  if (abs(den) < 1e-5) {
    return vec2(0.0, -1.0);
  }
  float t = dot(CENTRE - o, ax) / den;
  if (t <= 0.0 || t > 100.0) {
    return vec2(0.0, -1.0);
  }
  return vec2(length(o + d * t - CENTRE) - r, t);
}

struct RingAt {
  vec2 off;
  float k;
  vec2 nodes;
};

RingAt offRing(vec3 o, vec3 d, vec3 rx, vec3 ry, vec3 rz, float r, float amp, RingAt near) {
  RingAt atRing;
  atRing.k = -1.0;
  atRing.nodes = vec2(0.0);
  vec2 h = offCircle(o, d, rz, r);
  if (amp < 0.001 || h.y < 0.0) {
    atRing.off = h;
    return atRing;
  }
  vec3 q = o + d * h.y - CENTRE;
  float at = fract(atan(dot(q, ry), dot(q, rx)) / 6.2831853) * 96.0;
  float k = floor(at);
  vec2 nodes = near.nodes;
  if (abs(k - near.k) > 0.5) {
    nodes = vec2(roundSpectrum(k / 96.0), roundSpectrum((k + 1.0) / 96.0));
  }
  float outVal = mix(nodes.x, nodes.y, at - k);
  atRing.off = vec2(h.x - amp * outVal, h.y);
  atRing.k = k;
  atRing.nodes = nodes;
  return atRing;
}

vec2 lineAt(
  vec3 o,
  vec3 d,
  vec3 dx,
  vec3 dy,
  vec3 rx,
  vec3 ry,
  vec3 rz,
  float r,
  float amp,
  float width,
  float lit,
  float limit,
  vec3 camFwd,
  float quality
) {
#ifdef RV_LITE
  vec2 hc = offCircle(o, d, rz, r);
  if (!(hc.y > 0.5 && hc.y < limit)) {
    return vec2(0.0);
  }
  float pushed = (amp < 0.001) ? 0.0 : amp;
  float least = max(max(hc.x - pushed * 1.0001, -hc.x), 0.0);
  float pxWorld = max(hc.y * length(dx - d), 1e-4);
  if (least > pxWorld * 6.0) {
    return vec2(0.0);
  }
  RingAt none;
  none.off = vec2(0.0);
  none.k = -1.0;
  none.nodes = vec2(0.0);
  RingAt here = offRing(o, d, rx, ry, rz, r, amp, none);
  float gap = abs(here.off.x) / max(pxWorld * (1.0 + pushed * 8.0 / max(r, 0.5)), 1e-6);
  float w = max(width * 1.25, 1.0);
  float ink = (1.0 - smoothstep(w * 0.5, w * 0.5 + 1.0, gap)) + exp(-gap / (2.0 + 2.0 * lit)) * lit * 0.14;
  vec3 q = o + d * here.off.y - CENTRE;
  float side = clamp(dot(q, -camFwd) / r, -1.0, 1.0);
  return vec2(ink, side * 0.5 + 0.5);
#else
  vec2 hc = offCircle(o, d, rz, r);
  vec2 hr = offCircle(o, dx, rz, r);
  vec2 ha = offCircle(o, dy, rz, r);
  if (!(hc.y > 0.5 && hc.y < limit && hr.y > 0.0 && ha.y > 0.0)) {
    return vec2(0.0);
  }
  float pushed = (amp < 0.001) ? 0.0 : amp;
  float least = max(max(hc.x - pushed * 1.0001, -hc.x), 0.0);
  if (least >= 1.0) {
    return vec2(0.0);
  }
  vec3 p = o + d * hc.y - CENTRE;
  float sr = length(o + dx * hr.y - CENTRE - p);
  float sa = length(o + dy * ha.y - CENTRE - p);
  float inner = length(p) - max(sr, sa);
  if (inner > 1e-3) {
    float steep = (1.0 + pushed * 15.3 / inner) * length(vec2(sr, sa));
    float far = (quality > 0.6 ? 8.0 : 4.0) * (2.0 + 2.0 * lit);
    if (least > far * 1.01 * max(steep, 1e-6)) {
      return vec2(0.0);
    }
  }
  RingAt none;
  none.off = vec2(0.0);
  none.k = -1.0;
  none.nodes = vec2(0.0);
  RingAt here = offRing(o, d, rx, ry, rz, r, amp, none);
  if (!(abs(here.off.x) < 1.0)) {
    return vec2(0.0);
  }
  vec2 right = offRing(o, dx, rx, ry, rz, r, amp, here).off;
  vec2 above = offRing(o, dy, rx, ry, rz, r, amp, here).off;
  float gap = abs(here.off.x) / max(length(vec2(right.x - here.off.x, above.x - here.off.x)), 1e-6);
  float w = max(width, 1.0);
  float ink = (1.0 - smoothstep(w * 0.5, w * 0.5 + 1.0, gap)) * width / w + exp(-gap / (2.0 + 2.0 * lit)) * lit * 0.12;
  vec3 q = o + d * here.off.y - CENTRE;
  float side = clamp(dot(q, -camFwd) / r, -1.0, 1.0);
  return vec2(ink, side * 0.5 + 0.5);
#endif
}

vec2 drawMark(
  vec2 at,
  vec3 b,
  vec3 o,
  float size,
  bool plus,
  float px1,
  float limit,
  vec3 camFwd,
  vec3 camRight,
  vec3 camUp,
  float focal
) {
  vec3 v = b - o;
  float zc = dot(v, camFwd);
  if (zc < 0.3 || length(v) > limit) {
    return vec2(0.0);
  }
  vec2 s = focal * vec2(dot(v, camRight), dot(v, camUp)) / zc;
  float trueRad = focal * size / zc;
  float rad = min(max(trueRad, px1 * 0.6), 0.02);
  float dim = min(pow(trueRad / max(rad, 1e-6), 2.0), 1.0);
  vec2 q = at - s;
  float ink;
  if (plus) {
    float arm = rad * 1.7;
    float thin = max(rad * 0.45, px1 * 0.5);
    float h = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(q.y))) * (1.0 - smoothstep(arm, arm + px1, abs(q.x)));
    float w = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(q.x))) * (1.0 - smoothstep(arm, arm + px1, abs(q.y)));
    ink = max(h, w) * 0.8;
  } else {
    ink = 1.0 - smoothstep(rad - px1 * 0.5, rad + px1 * 0.5, length(q));
  }
  return vec2(ink * dim, zc);
}

float markReach(vec3 o, float hi, float size, float pixel, bool plus) {
  float foot = pixel * (length(o - CENTRE) + hi);
  float rad = max(size, 0.6 * foot);
  return plus ? (2.0 * rad + 2.5 * foot) : (1.02 * (rad + 0.5 * foot) + 1e-5);
}

bool couldMark(vec3 o, vec3 d, vec3 ax, float lo, float hi, float reach) {
  vec3 w = o - CENTRE;
  float den = dot(d, ax);
  float height = dot(w, ax);
  float wd = dot(w, d);
  float ww = dot(w, w);
  if (abs(den) < 1e-6) {
    return abs(height) <= reach && ww - wd * wd <= (hi + reach) * (hi + reach);
  }
  float tp = -height / den;
  float halfSpan = reach / abs(den);
  float t0 = tp - halfSpan;
  float t1 = tp + halfSpan;
  float tn = clamp(-wd, t0, t1);
  float nearest = ww + tn * (2.0 * wd + tn);
  if (nearest > (hi + reach) * (hi + reach)) {
    return false;
  }
  float low = max(lo - reach, 0.0);
  float f0 = ww + t0 * (2.0 * wd + t0);
  float f1 = ww + t1 * (2.0 * wd + t1);
  return max(f0, f1) >= low * low;
}

vec3 ringMarks(
  vec3 o,
  vec2 at,
  float px1,
  float limit,
  float layerMix,
  vec3 camFwd,
  vec3 camRight,
  vec3 camUp,
  float focal,
  vec3 pal1,
  vec3 pal2,
  float lightEnergy,
  float quality
) {
  vec3 col = vec3(0.0);
  vec3 d = viewRay(at, camFwd, camRight, camUp, focal);
  vec3 dx = viewRay(at + vec2(px1, 0.0), camFwd, camRight, camUp, focal);
  vec3 dy = viewRay(at + vec2(0.0, px1), camFwd, camRight, camUp, focal);
  vec3 c0 = CENTRE;

  float tickSpec = rvReadParam(13.0);
  float specAmp = rvReadParam(14.0);
  float beadGap = max(rvReadParam(15.0), 0.05);
  float gapGrow = rvReadParam(16.0);
  float beadSize = rvReadParam(17.0);
  float ringGlow = rvReadParam(24.0);

#ifdef RV_LITE
  for (int i = 0; i < 3; i++) {
#else
  for (int i = 0; i < 5; i++) {
#endif
    vec4 rxW = stRingX(i);
    vec4 ryW = stRingY(i);
    vec4 rzW = stRingZ(i);
    vec3 rx = rxW.xyz;
    vec3 ry = ryW.xyz;
    vec3 rz = rzW.xyz;
    float r = rxW.w - ryW.w * 0.5;
    bool isMain = (i == 2);
    float gap = beadGap * pow(r / 2.2, gapGrow);
    float n = max(floor(6.2831853 * r / gap + 0.5), 12.0);
    float spec = stRingSpec(i);
    float amp = spec * specAmp;
    vec4 on = stRingOn(i);
    vec3 ringTint = stRingTint(i);
    float rest = (isMain ? 0.12 : 0.075) * mix(1.0, 0.3, layerMix) * ringGlow * lightEnergy;

    if (spec > 0.01) {
      vec2 line = lineAt(o, d, dx, dy, rx, ry, rz, r, amp, 1.8, 0.4, limit, camFwd, quality);
      col += (pal1 * 0.3 + pal2 * on.y * LIT_LINE) * line.x * spec * ringGlow * lightEnergy * mix(0.45, 1.0, line.y);
    }

    float lo = r + min(amp, 0.0);
    float hi = r + max(amp, 0.0);
    float biggest = beadSize * 1.15 * (1.0 + 0.6 * max(on.y, 0.0));
    bool plus = (i == 1 || i == 3);
    float reach = markReach(o, hi, biggest, px1 / focal, plus);
    bool dots = couldMark(o, d, rz, lo, hi, reach);
    bool ticks = false;
    if (isMain) {
      ticks = couldMark(o, d, rz, r - 3.6 * gap, r - 0.9 * gap, markReach(o, r, beadSize * 0.945, px1 / focal, false));
    }
    if (!dots && !ticks) {
      continue;
    }

    float lowest = ticks ? min(lo, r - 3.6 * gap) : lo;
    float angleX = -10.0;
    float angleY = -10.0;
    float den = dot(d, rz);
    bool again = true;
    float crossing = 0.0;
    if (abs(den) > 1e-4) {
      float tp = dot(c0 - o, rz) / den;
      if (tp > 0.0) {
        vec3 q = o + d * tp - c0;
        crossing = length(q);
        angleX = atan(dot(q, ry), dot(q, rx));
        again = 2.0 * sqrt(crossing * max(lowest, 0.0)) * sin(4.712389 / n) * abs(den) < reach * 1.01;
      }
    }
#ifdef RV_LITE
    vec3 best = vec3(0.0);
    if (dots && angleX > -9.0) {
      float k = mod(floor(angleX / 6.2831853 * n + 0.5) + n, n);
      float u = k / n;
      float ang = u * 6.2831853;
      vec3 outVec = rx * cos(ang) + ry * sin(ang);
      float lift = (amp >= r * 2.9802322e-8) ? amp * roundSpectrum(u) : 0.0;
      vec3 b = c0 + outVec * (r + lift);
      float fromStart = min(fract(u - on.x), fract(on.x - u));
      float glow = on.y * ((fromStart <= on.w + 0.5 / n) ? 1.0 : 0.0);
      float side = clamp(dot(b - c0, -camFwd) / r, -1.0, 1.0) * 0.5 + 0.5;
      float size = beadSize * 1.25 * mix(0.7, 1.15, side) * (1.0 + 0.6 * glow);
      if (length(cross(b - o, d)) < reach * 1.25) {
        vec2 m = drawMark(at, b, o, size, plus, px1, limit, camFwd, camRight, camUp, focal);
        m.x *= 1.0 - spec;
        if (m.x > 0.0) {
          best = (ringTint * rest * mix(0.3, 1.0, side) + pal2 * glow * LIT_DOTS * lightEnergy) * m.x;
        }
      }
    }
    col += best;
    continue;
#else
    if (again) {
      vec4 near = nearestOnCircle(o, d, rz, r);
      vec3 qn = near.yzw - c0;
      angleY = atan(dot(qn, ry), dot(qn, rx));
    }

    vec3 best = vec3(0.0);
    float tried0 = -1e9;
    float tried1 = -1e9;
    float tried2 = -1e9;
    for (int a = 0; a < 2; a++) {
      float angA = (a == 0) ? angleX : angleY;
      if (angA < -9.0) {
        continue;
      }
      float kc = floor(angA / 6.2831853 * n + 0.5);
      for (int dkIdx = 0; dkIdx < 3; dkIdx++) {
        float dk = float(dkIdx - 1);
        float k = mod(kc + dk + n, n);
        if (abs(tried0 - k) < 0.5 || abs(tried1 - k) < 0.5 || abs(tried2 - k) < 0.5) {
          continue;
        }
        if (a == 0) {
          if (dkIdx == 0) tried0 = k;
          else if (dkIdx == 1) tried1 = k;
          else tried2 = k;
        }
        float k6 = mod(floor(k + 0.5), 6.0);
        bool hasTicks = isMain && (k6 < 0.5 || k6 > 5.5);
        if (!dots && !(ticks && hasTicks)) {
          continue;
        }
        if (angleX > -9.0) {
          float roundOff = abs(fract(k / n - angleX / 6.2831853 + 0.5) - 0.5) * 6.2831853;
          float inmost = hasTicks ? lowest : lo;
          if (2.0 * sqrt(crossing * max(inmost, 0.0)) * sin(roundOff * 0.5) * abs(den) >= reach * 1.01) {
            continue;
          }
        }
        float u = k / n;
        float ang = u * 6.2831853;
        vec3 outVec = rx * cos(ang) + ry * sin(ang);
        bool nearDot = dots && length(cross(c0 + outVec * r - o, d)) - max(amp, 0.0) * 1.0001 < reach * 1.01;
        bool nearTicks = false;
        if (ticks && hasTicks) {
          for (int j = 1; j <= 4; j++) {
            if (length(cross(c0 + outVec * (r - float(j) * gap * 0.9) - o, d)) < reach * 1.01) {
              nearTicks = true;
            }
          }
        }
        if (!nearDot && !nearTicks) {
          continue;
        }
        float lift = 0.0;
        float loud = -1.0;
        if (amp >= r * 2.9802322e-8) {
          loud = roundSpectrum(u);
          lift = amp * loud;
        }
        vec3 b = c0 + outVec * (r + lift);
        float fromStart = min(fract(u - on.x), fract(on.x - u));
        float glow = on.y * ((fromStart <= on.w + 0.5 / n) ? 1.0 : 0.0);
        float side = clamp(dot(b - c0, -camFwd) / r, -1.0, 1.0) * 0.5 + 0.5;
        float size = beadSize * mix(0.7, 1.15, side) * (1.0 + 0.6 * glow);
        vec2 m = vec2(0.0);
        if (nearDot && length(cross(b - o, d)) < reach * 1.01) {
          m = drawMark(at, b, o, size, plus, px1, limit, camFwd, camRight, camUp, focal);
        }
        m.x *= 1.0 - spec;
        if (m.x > 0.0) {
          vec3 ink = ringTint * rest * mix(0.3, 1.0, side) + pal2 * glow * LIT_DOTS * lightEnergy;
          best = max(best, ink * m.x);
        }
        if (nearTicks) {
          if (loud < 0.0) {
            loud = roundSpectrum(u);
          }
          float count = floor(1.0 + loud * 4.0 * tickSpec / 0.4);
          for (int j = 1; j <= 4; j++) {
            if (float(j) > count) break;
            vec3 bt = c0 + outVec * (r - float(j) * gap * 0.9);
            if (length(cross(bt - o, d)) >= reach * 1.01) {
              continue;
            }
            vec2 mt = drawMark(at, bt, o, beadSize * 0.7 * mix(0.75, 1.35, side), false, px1, limit, camFwd, camRight, camUp, focal);
            best = max(best, ringTint * rest * mix(0.3, 1.0, side) * (0.6 + loud) * mt.x);
          }
        }
      }
    }
    col += best;
#endif
  }
  return col;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  float coreSize = rvReadStateF(0.0);
  float layerMix = rvReadStateF(1.0);
  float focal = max(rvReadStateF(2.0), 0.1);
  int hitN = int(floor(rvReadStateF(3.0) + 0.5));

  vec3 camPos = rvReadStateV3(4.0);
  vec3 camFwd = rvReadStateV3(8.0);
  vec3 camRight = rvReadStateV3(12.0);
  vec3 camUp = rvReadStateV3(16.0);

  vec3 pal0 = stPalette(0);
  vec3 pal1 = stPalette(1);
  vec3 pal2 = stPalette(2);
  vec3 pal5 = stPalette(5);
  vec3 pal6 = stPalette(6);
  vec3 pal7 = stPalette(7);

  float inputEnergy = rvReadInput(1.0);
  float lightEnergy = mix(0.65, 1.25, inputEnergy);
  float quality = rvReadCore(24.0);
  float songTime = uTimeInfo.z;

  float planetParam = rvReadParam(22.0);
  float planetR = planetParam * (0.82 + 0.35 * clamp(coreSize - 1.0, 0.0, 0.8));
  float shapeGlow = rvReadParam(27.0);

  vec3 o = camPos;
  vec3 d = viewRay(pxP, camFwd, camRight, camUp, focal);
  float pixel = 1.0 / (focal * max(uSize.y, 1.0));

  float best = sphereHit(o, d, CENTRE, planetR).x;
  vec3 col = (best < 1e8) ? pal5 : sky(d, pixel, pal5, pal6, pal7, songTime);
  col += ringMarks(o, pxP, invSize.y, best, layerMix, camFwd, camRight, camUp, focal, pal1, pal2, lightEnergy, quality);
  col += asciiPlanet(o, pxP, invSize.y, coreSize, camFwd, camRight, camUp, focal, pal0, lightEnergy);

  float depth = best * dot(d, camFwd);
#ifdef RV_LITE
  for (int j = 0; j < 20; j++) {
#else
  for (int j = 0; j < 96; j++) {
#endif
    if (j >= hitN) break;
    vec4 h = stHit(j);
    vec2 apart = abs(pxP - h.xy);
    if (max(apart.x, apart.y) > h.z) {
      continue;
    }
    int i = int(floor(h.w + 0.5));
    float sDepth = stShapeDepth(i);
    if (sDepth > depth) {
      continue;
    }
    vec4 pos = stShapePos(i);
    vec4 nn = stShapeN(i);
    float den = dot(d, nn.xyz);
    if (abs(den) < 1e-3) {
      continue;
    }
    float tp = dot(pos.xyz - o, nn.xyz) / den;
    if (tp <= 0.0) {
      continue;
    }
    vec3 q = o + d * tp - pos.xyz;
    vec3 uAxis = stShapeU(i);
    vec3 vAxis = cross(nn.xyz, uAxis);
    vec2 at = vec2(dot(q, uAxis), dot(q, vAxis)) / max(pos.w, 1e-5);
    float sector = 6.2831853 / max(nn.w, 3.0);
    float a = (fract(atan(at.y, at.x) / sector) - 0.5) * sector;
    vec2 w = length(at) * vec2(cos(a), sin(a));
    float off = length(vec2(w.x - cos(sector * 0.5), max(abs(w.y) - sin(sector * 0.5), 0.0)));
    float gap = off * pos.w / max(tp * pixel, 1e-6) * max(abs(den), 0.3);
    float lit = stShapeLit(i);
    float width = 0.6 + 0.5 * lit;
    float ink = (1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, gap)) * min(width, 1.0) + exp(-gap / 2.0) * 0.06;
    col += stShapeTint(i) * ink * 1.6 * lit * min(lit * 2.5, 1.0) * shapeGlow * lightEnergy;
  }

  fragColor = rvFinishScene(col + keepUniforms, uv);
}
