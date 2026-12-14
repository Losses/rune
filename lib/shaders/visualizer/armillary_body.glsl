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

// State 0..543 is in uHead (macros: literal or loop-index arguments only).
#define CAM_POS uHead[1].xyz
#define CAM_FWD uHead[2].xyz
#define CAM_RIGHT uHead[3].xyz
#define CAM_UP uHead[4].xyz
#define CAM_FOCAL max(uHead[0].z, 0.1)
#define LIGHT_ENERGY mix(0.65, 1.25, rvReadInput(1.0))
#define stRingX(i) uHead[5 + (i)]
#define stRingY(i) uHead[10 + (i)]
#define stRingZ(i) uHead[15 + (i)]
#define stRingOn(i) uHead[20 + (i)]
#define stRingSpec(i) rvHeadF(100 + (i))
#define stPalette(i) uHead[27 + (i)].xyz
#define stRingTint(i) uHead[35 + (i)].xyz
#define stHit(j) uHead[40 + (j)]
vec4 stShapePos(int i) { return rvReadStateV4Aligned(544 + i * 4); }
vec4 stShapeN(int i) { return rvReadStateV4Aligned(928 + i * 4); }
vec3 stShapeU(int i) { return rvReadStateV4Aligned(1312 + i * 4).xyz; }
float stShapeLit(int i) { return rvReadStateV4Aligned(1696 + i * 4).y; }
float stShapeDepth(int i) { return rvReadStateV4Aligned(2080 + i * 4).w; }
vec3 stShapeTint(int i) { return rvReadStateV4Aligned(2464 + i * 4).xyz; }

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

vec3 starsLayer(vec3 d, float pixel, float cells, float share, float bright) {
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
  vec2 diff = q - at;
  float scale = 2.0 / cells;
  float off2 = dot(diff, diff) * (scale * scale);
  float sz = max(pixel * 1.3, 0.0002);
  float sz2 = sz * sz;
  if (off2 > 36.0 * sz2) {
    return vec3(0.0);
  }
  float glow = exp(-off2 / sz2) * 0.3 * pixel * pixel / sz2;
  vec3 tint = mix(stPalette(6), stPalette(7), armHash(key + 0.4));
  float twinkle = 0.92 + 0.08 * sin(uTimeInfo.z * mix(0.3, 0.8, armHash(key + 0.5)) + armHash(key + 0.6) * 6.28);
  float h7 = armHash(key + 0.7);
  float h7_2 = h7 * h7;
  return tint * glow * bright * mix(0.25, 1.0, h7_2 * h7_2) * twinkle;
}

vec3 sky(vec3 d, float pixel) {
  float keep = 0.45;
  vec3 c = stPalette(5);
  c += starsLayer(d, pixel, 90.0, 0.2 * keep, 2.2) * keep;
  c += starsLayer(d, pixel, 260.0, 0.12 * keep, 0.7) * 0.35 * keep;
  return c;
}

vec3 viewRay(vec2 at) {
  return normalize(CAM_FWD * CAM_FOCAL + CAM_RIGHT * at.x + CAM_UP * at.y);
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

vec3 asciiPlanet(vec2 at, float px1) {
  vec3 o = CAM_POS;
  vec3 camFwd = CAM_FWD;
  vec3 v = CENTRE - o;
  float zc = dot(v, camFwd);
  if (zc < 0.5) {
    return vec3(0.0);
  }
  float focal = CAM_FOCAL;
  vec2 s0 = floor(focal * vec2(dot(v, CAM_RIGHT), dot(v, CAM_UP)) / zc / px1 + 0.5) * px1;
  float planetParam = rvReadParam(22.0);
  float textRows = max(rvReadParam(23.0), 1.0);
  float big = planetParam * (0.82 + 0.35 * clamp(uHead[0].x - 1.0, 0.0, 0.8));
  float rs = focal * big / zc;
  vec2 cell = vec2(0.6, 1.0) * 2.0 * (focal * planetParam / zc) / textRows;
  vec2 rel = at - s0;
  float maxR = rs + cell.y * 2.0;
  if (dot(rel, rel) > maxR * maxR) {
    return vec3(0.0);
  }
  vec2 relCell = rel / cell;
  vec2 idx = floor(relCell);
  vec2 f = (relCell - idx - vec2(0.12, 0.1)) / vec2(0.76, 0.8);
  if (f.x < 0.0 || f.y < 0.0 || f.x >= 1.0 || f.y >= 1.0) {
    return vec3(0.0);
  }
  vec4 hit = sphereHit(o, viewRay(s0 + (idx + 0.5) * cell), CENTRE, big);
  if (hit.x > 1e8) {
    return vec3(0.0);
  }
  vec3 n = hit.yzw;
  vec3 lightDir = normalize(-CAM_RIGHT * 0.55 + CAM_UP * 0.6 - camFwd * 0.6);
  vec3 nr = turnVec(n, normalize(vec3(0.35, 1.0, 0.2)), -rvReadInput(15.0));
  vec3 w = abs(nr) / max(abs(nr.x) + abs(nr.y) + abs(nr.z), 1e-5);
  float marks = rv_noise(nr.yz * 2.2 + 1.3) * w.x
              + rv_noise(nr.zx * 2.2 + 4.1) * w.y
              + rv_noise(nr.xy * 2.2 + 7.7) * w.z;
  float lit = 0.24 + 0.76 * max(dot(n, lightDir), 0.0);
  float bright = clamp(lit * (0.75 + 0.6 * marks), 0.0, 0.999);
  float glyph = asciiGlyph(int(floor(bright * 10.0)));
  int gx = int(floor(f.x * 3.0));
  int gy = int(floor((1.0 - f.y) * 5.0));
  int bitIdx = 14 - (gy * 3 + gx);
  float bitVal = mod(floor((glyph + 0.1) / exp2(float(bitIdx))), 2.0);
  float on = step(0.5, bitVal);
  return stPalette(0) * on * mix(0.55, 1.0, bright) * 0.5 * rvReadParam(7.0) * LIGHT_ENERGY;
}

vec4 nearestOnCircle(vec3 o, vec3 d, vec3 ax, float r) {
  float tc = max(dot(CENTRE - o, d), 0.0);
  vec3 c = CENTRE;
  for (int it = 0; it < 4; it++) {
    vec3 v = o + d * tc - CENTRE;
    vec3 onplane = v - ax * dot(v, ax);
    c = CENTRE + onplane * (r * inversesqrt(max(dot(onplane, onplane), 1e-8)));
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
  float offX;
  float k;
  vec2 nodes;
};

RingAt offRing2D(vec2 q2, float hx, float amp, RingAt near) {
  RingAt atRing;
  atRing.k = -1.0;
  atRing.nodes = vec2(0.0);
  if (amp < 0.001) {
    atRing.offX = hx;
    return atRing;
  }
  float at = fract(rv_atan2(q2.y, q2.x) / 6.2831853) * 96.0;
  float k = floor(at);
  vec2 nodes = near.nodes;
  if (abs(k - near.k) > 0.5) {
    nodes = vec2(roundSpectrum(k / 96.0), roundSpectrum((k + 1.0) / 96.0));
  }
  float outVal = mix(nodes.x, nodes.y, at - k);
  atRing.offX = hx - amp * outVal;
  atRing.k = k;
  atRing.nodes = nodes;
  return atRing;
}

vec2 lineAt(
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
  float limit
) {
  vec3 o = CAM_POS;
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
  vec3 pr = o + dx * hr.y - CENTRE;
  vec3 pa = o + dy * ha.y - CENTRE;
  float sr = length(pr - p);
  float sa = length(pa - p);
  float inner = length(p) - max(sr, sa);
  if (inner > 1e-3) {
    float steep = (1.0 + pushed * 15.3 / inner) * length(vec2(sr, sa));
    float far = (rvReadCore(24.0) > 0.6 ? 8.0 : 4.0) * (2.0 + 2.0 * lit);
    if (least > far * 1.01 * max(steep, 1e-6)) {
      return vec2(0.0);
    }
  }
  // Project to 2D and compute side before spectrum fetches so 3D vectors can die.
  vec2 qc = vec2(dot(p, rx), dot(p, ry));
  vec2 qr = vec2(dot(pr, rx), dot(pr, ry));
  vec2 qa = vec2(dot(pa, rx), dot(pa, ry));
  float side = clamp(dot(p, -CAM_FWD) / r, -1.0, 1.0);
  RingAt none;
  none.offX = 0.0;
  none.k = -1.0;
  none.nodes = vec2(0.0);
  RingAt here = offRing2D(qc, hc.x, amp, none);
  if (!(abs(here.offX) < 1.0)) {
    return vec2(0.0);
  }
  float rightX = offRing2D(qr, hr.x, amp, here).offX;
  float aboveX = offRing2D(qa, ha.x, amp, here).offX;
  float gap = abs(here.offX) / max(length(vec2(rightX - here.offX, aboveX - here.offX)), 1e-6);
  float w = max(width, 1.0);
  float ink = (1.0 - smoothstep(w * 0.5, w * 0.5 + 1.0, gap)) * width / w + exp(-gap / (2.0 + 2.0 * lit)) * lit * 0.12;
  return vec2(ink, side * 0.5 + 0.5);
}

float drawMark(
  vec2 at,
  vec3 b,
  float size,
  bool plus,
  float px1,
  float limit
) {
  vec3 v = b - CAM_POS;
  float zc = dot(v, CAM_FWD);
  if (zc < 0.3 || dot(v, v) > limit * limit) {
    return 0.0;
  }
  float focal = CAM_FOCAL;
  vec2 s = focal * vec2(dot(v, CAM_RIGHT), dot(v, CAM_UP)) / zc;
  float trueRad = focal * size / zc;
  float rad = min(max(trueRad, px1 * 0.6), 0.02);
  float radRatio = trueRad / max(rad, 1e-6);
  float dim = min(radRatio * radRatio, 1.0);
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
  return ink * dim;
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

void ringMarks(inout vec3 col, vec2 at, float px1, float limit) {
  vec3 d = viewRay(at);

  // The rings' lines, then their marks, in two loops: one loop holding both
  // kept too many values live at once and spilled on Mali.
  {
    vec3 dx = viewRay(at + vec2(px1, 0.0));
    vec3 dy = viewRay(at + vec2(0.0, px1));
    for (int i = 0; i < 5; i++) {
      vec4 rxW = stRingX(i);
      vec4 ryW = stRingY(i);
      float r = rxW.w - ryW.w * 0.5;
      float spec = stRingSpec(i);
      if (spec > 0.01) {
        vec2 line = lineAt(d, dx, dy, rxW.xyz, ryW.xyz, stRingZ(i).xyz, r, spec * rvReadParam(14.0), 1.8, 0.4, limit);
        col += (stPalette(1) * 0.3 + stPalette(2) * stRingOn(i).y * LIT_LINE) * line.x * spec * rvReadParam(24.0) * LIGHT_ENERGY * mix(0.45, 1.0, line.y);
      }
    }
  }

  // Pass 2a: dots for all 5 rings.
  vec3 ring2Best = vec3(0.0);
  for (int i = 0; i < 5; i++) {
    float r = stRingX(i).w - stRingY(i).w * 0.5;
    float gap = max(rvReadParam(15.0), 0.05) * pow(r / 2.2, rvReadParam(16.0));
    float n = max(floor(6.2831853 * r / gap + 0.5), 12.0);
    float amp = stRingSpec(i) * rvReadParam(14.0);

    float lo = r + min(amp, 0.0);
    float hi = r + max(amp, 0.0);
    float biggest = rvReadParam(17.0) * 1.15 * (1.0 + 0.6 * max(stRingOn(i).y, 0.0));
    bool plus = (i == 1 || i == 3);
    float reach = markReach(CAM_POS, hi, biggest, px1 / CAM_FOCAL, plus);
    if (!couldMark(CAM_POS, d, stRingZ(i).xyz, lo, hi, reach)) {
      continue;
    }

    float angleX = -10.0;
    float angleY = -10.0;
    float den = dot(d, stRingZ(i).xyz);
    bool again = true;
    float crossing = 0.0;
    float reachLim = reach * 1.01;
    float reachLim2 = reachLim * reachLim;
    if (abs(den) > 1e-4) {
      float tp = dot(CENTRE - CAM_POS, stRingZ(i).xyz) / den;
      if (tp > 0.0) {
        vec3 q = CAM_POS + d * tp - CENTRE;
        crossing = length(q);
        angleX = rv_atan2(dot(q, stRingY(i).xyz), dot(q, stRingX(i).xyz));
        again = 2.0 * sqrt(crossing * max(lo, 0.0)) * sin(4.712389 / n) * abs(den) < reachLim;
      }
    }
    if (again) {
      vec4 near = nearestOnCircle(CAM_POS, d, stRingZ(i).xyz, r);
      vec3 qn = near.yzw - CENTRE;
      angleY = rv_atan2(dot(qn, stRingY(i).xyz), dot(qn, stRingX(i).xyz));
    }

    float invN = 1.0 / n;
    float invR = 1.0 / r;
    float angleXTurn = angleX / 6.2831853;
    float halfInvN = 0.5 * invN;
    float dotBound = reachLim + max(amp, 0.0) * 1.0001;
    float dotBound2 = dotBound * dotBound;
    vec3 best = vec3(0.0);
    // The angleY candidates skip the three angleX already tried; the cull
    // test's factors are taken out of the loop in the order it multiplies.
    float kcX = (angleX > -9.0) ? floor(angleXTurn * n + 0.5) : 0.0;
    float spanLo = 2.0 * sqrt(crossing * max(lo, 0.0));
    float absDen = abs(den);
    for (int a = 0; a < 2; a++) {
      float angA = (a == 0) ? angleX : angleY;
      if (angA < -9.0) {
        continue;
      }
      float kc = floor(angA / 6.2831853 * n + 0.5);
      for (int dkIdx = 0; dkIdx < 3; dkIdx++) {
        float dk = float(dkIdx - 1);
        float k = mod(kc + dk + n, n);
        if (a == 1 && angleX > -9.0 && mod(k - kcX + 1.0 + n, n) < 2.5) {
          continue;
        }
        float u = k * invN;
        if (angleX > -9.0) {
          float roundOff = abs(fract(u - angleXTurn + 0.5) - 0.5) * 6.2831853;
          if (spanLo * sin(roundOff * 0.5) * absDen >= reachLim) {
            continue;
          }
        }
        float ang = u * 6.2831853;
        vec3 outVec = stRingX(i).xyz * cos(ang) + stRingY(i).xyz * sin(ang);
        vec3 cr = cross(CENTRE + outVec * r - CAM_POS, d);
        if (dot(cr, cr) >= dotBound2) {
          continue;
        }
        float lift = 0.0;
        if (amp >= r * 2.9802322e-8) {
          lift = amp * roundSpectrum(u);
        }
        vec3 b = CENTRE + outVec * (r + lift);
        vec3 cb = cross(b - CAM_POS, d);
        if (dot(cb, cb) < reachLim2) {
          float side = clamp(dot(b - CENTRE, -CAM_FWD) * invR, -1.0, 1.0) * 0.5 + 0.5;
          vec4 on = stRingOn(i);
          float fromStart = min(fract(u - on.x), fract(on.x - u));
          float glow = on.y * ((fromStart <= on.w + halfInvN) ? 1.0 : 0.0);
          float size = rvReadParam(17.0) * mix(0.7, 1.15, side) * (1.0 + 0.6 * glow);
          float m = drawMark(at, b, size, plus, px1, limit) * (1.0 - stRingSpec(i));
          if (m > 0.0) {
            float rest = ((i == 2) ? 0.12 : 0.075) * mix(1.0, 0.3, uHead[0].y) * rvReadParam(24.0) * LIGHT_ENERGY;
            vec3 ink = stRingTint(i) * rest * mix(0.3, 1.0, side) + stPalette(2) * glow * LIT_DOTS * LIGHT_ENERGY;
            best = max(best, ink * m);
          }
        }
      }
    }
    if (i == 2) {
      ring2Best = best;
    } else {
      col += best;
    }
  }

  // Pass 2b: radial ticks for ring 2 only (constant index keeps Pass 2a lean).
  {
    float r = stRingX(2).w - stRingY(2).w * 0.5;
    float gap = max(rvReadParam(15.0), 0.05) * pow(r / 2.2, rvReadParam(16.0));
    float n = max(floor(6.2831853 * r / gap + 0.5), 12.0);
    float loTick = r - 3.6 * gap;
    float hiTick = r - 0.9 * gap;
    float reach = markReach(CAM_POS, r, rvReadParam(17.0) * 0.945, px1 / CAM_FOCAL, false);
    if (couldMark(CAM_POS, d, stRingZ(2).xyz, loTick, hiTick, reach)) {
      float angleX = -10.0;
      float angleY = -10.0;
      float den = dot(d, stRingZ(2).xyz);
      bool again = true;
      float crossing = 0.0;
      float reachLim = reach * 1.01;
      float reachLim2 = reachLim * reachLim;
      if (abs(den) > 1e-4) {
        float tp = dot(CENTRE - CAM_POS, stRingZ(2).xyz) / den;
        if (tp > 0.0) {
          vec3 q = CAM_POS + d * tp - CENTRE;
          crossing = length(q);
          angleX = rv_atan2(dot(q, stRingY(2).xyz), dot(q, stRingX(2).xyz));
          again = 2.0 * sqrt(crossing * max(loTick, 0.0)) * sin(4.712389 / n) * abs(den) < reachLim;
        }
      }
      if (again) {
        vec4 near = nearestOnCircle(CAM_POS, d, stRingZ(2).xyz, r);
        vec3 qn = near.yzw - CENTRE;
        angleY = rv_atan2(dot(qn, stRingY(2).xyz), dot(qn, stRingX(2).xyz));
      }

      float invN = 1.0 / n;
      float invR = 1.0 / r;
      float angleXTurn = angleX / 6.2831853;
      vec3 best = vec3(0.0);
      float kcX = (angleX > -9.0) ? floor(angleXTurn * n + 0.5) : 0.0;
      float spanLowest = 2.0 * sqrt(crossing * max(loTick, 0.0));
      float absDen = abs(den);
      float amp = stRingSpec(2) * rvReadParam(14.0);
      for (int a = 0; a < 2; a++) {
        float angA = (a == 0) ? angleX : angleY;
        if (angA < -9.0) {
          continue;
        }
        float kc = floor(angA / 6.2831853 * n + 0.5);
        for (int dkIdx = 0; dkIdx < 3; dkIdx++) {
          float dk = float(dkIdx - 1);
          float k = mod(kc + dk + n, n);
          if (a == 1 && angleX > -9.0 && mod(k - kcX + 1.0 + n, n) < 2.5) {
            continue;
          }
          float k6 = mod(floor(k + 0.5), 6.0);
          if (!(k6 < 0.5 || k6 > 5.5)) {
            continue;
          }
          float u = k * invN;
          if (angleX > -9.0) {
            float roundOff = abs(fract(u - angleXTurn + 0.5) - 0.5) * 6.2831853;
            if (spanLowest * sin(roundOff * 0.5) * absDen >= reachLim) {
              continue;
            }
          }
          float ang = u * 6.2831853;
          vec3 outVec = stRingX(2).xyz * cos(ang) + stRingY(2).xyz * sin(ang);
          bool nearTicks = false;
          for (int j = 1; j <= 4; j++) {
            vec3 ct = cross(CENTRE + outVec * (r - float(j) * gap * 0.9) - CAM_POS, d);
            if (dot(ct, ct) < reachLim2) {
              nearTicks = true;
            }
          }
          if (!nearTicks) {
            continue;
          }
          float loud = roundSpectrum(u);
          float lift = (amp >= r * 2.9802322e-8) ? (amp * loud) : 0.0;
          float side = clamp(dot(outVec * (r + lift), -CAM_FWD) * invR, -1.0, 1.0) * 0.5 + 0.5;
          float count = floor(1.0 + loud * 4.0 * rvReadParam(13.0) / 0.4);
          float rest = 0.12 * mix(1.0, 0.3, uHead[0].y) * rvReadParam(24.0) * LIGHT_ENERGY;
          vec3 tickCol = stRingTint(2) * rest * mix(0.3, 1.0, side) * (0.6 + loud);
          for (int j = 1; j <= 4; j++) {
            if (float(j) > count) break;
            vec3 bt = CENTRE + outVec * (r - float(j) * gap * 0.9);
            vec3 ct = cross(bt - CAM_POS, d);
            if (dot(ct, ct) >= reachLim2) {
              continue;
            }
            float mt = drawMark(at, bt, rvReadParam(17.0) * 0.7 * mix(0.75, 1.35, side), false, px1, limit);
            best = max(best, tickCol * mt);
          }
        }
      }
      col += max(ring2Best, best);
    } else {
      col += ring2Best;
    }
  }
}

void main() {
  float px1 = 1.0 / max(uSize.y, 1.0);
  vec2 pxP;
  {
    vec2 invSize = 1.0 / max(uSize, vec2(1.0));
    vec2 uv = FlutterFragCoord().xy * invSize;
    pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * px1, 1.0);
  }

  float best;
  vec3 col;
  {
    vec3 d = viewRay(pxP);
    float planetR = rvReadParam(22.0) * (0.82 + 0.35 * clamp(uHead[0].x - 1.0, 0.0, 0.8));
    best = sphereHit(CAM_POS, d, CENTRE, planetR).x;
    float pixel = 1.0 / (CAM_FOCAL * max(uSize.y, 1.0));
    col = (best < 1e8) ? stPalette(5) : sky(d, pixel);
  }

  ringMarks(col, pxP, px1, best);
  col += asciiPlanet(pxP, px1);

  {
    vec3 d = viewRay(pxP);
    float depth = best * dot(d, CAM_FWD);
    float pixel = 1.0 / (CAM_FOCAL * max(uSize.y, 1.0));
    int hitN = int(floor(uHead[0].w + 0.5));
    for (int j = 0; j < 96; j++) {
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
      float tp = dot(pos.xyz - CAM_POS, nn.xyz) / den;
      if (tp <= 0.0) {
        continue;
      }
      vec3 q = CAM_POS + d * tp - pos.xyz;
      vec3 uAxis = stShapeU(i);
      vec3 vAxis = cross(nn.xyz, uAxis);
      vec2 at = vec2(dot(q, uAxis), dot(q, vAxis)) / max(pos.w, 1e-5);
      float sector = 6.2831853 / max(nn.w, 3.0);
      float a = (fract(rv_atan2(at.y, at.x) / sector) - 0.5) * sector;
      vec2 w = length(at) * vec2(cos(a), sin(a));
      float off = length(vec2(w.x - cos(sector * 0.5), max(abs(w.y) - sin(sector * 0.5), 0.0)));
      float gap = off * pos.w / max(tp * pixel, 1e-6) * max(abs(den), 0.3);
      float lit = stShapeLit(i);
      float width = 0.6 + 0.5 * lit;
      float ink = (1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, gap)) * min(width, 1.0) + exp(-gap / 2.0) * 0.06;
      col += stShapeTint(i) * ink * 1.6 * lit * min(lit * 2.5, 1.0) * rvReadParam(27.0) * LIGHT_ENERGY;
    }
  }

  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uv);
}
