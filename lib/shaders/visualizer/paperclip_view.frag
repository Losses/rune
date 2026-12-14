#version 460 core
#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/paperclip/{state.wgsl,clip.wgsl,view.wgsl}.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo; // x=time, y=dt, z=songTime, w=seedNorm
uniform vec4 uAudio;    // x=energy, y=bass, z=mid, w=treble
uniform vec4 uBeat;     // x=beat, y=phase, z=bpm, w=onset
uniform vec4 uTierInfo; // x=tier(0..3), y=maxSteps, z=renderScale, w=passIndex
uniform vec4 uAccent;   // xyz=linear accent rgb, w=hasAccent

uniform sampler2D uState;
#include "state_helpers.glsl"

const vec3 LIGHT = vec3(-0.45, 0.8, -0.4);
const vec3 LIGHT_DIR = vec3(-0.44943855, 0.79900187, -0.39950094);
const float WIRE_R = 0.03;
const float EYE_R = 0.082;
const float BROW_R = 0.012;
const float GLANCE = 0.7;
const float COS_GLANCE = 0.76484219;
const float SIN_GLANCE = 0.64421769;
const float CELL = 1.3;
const float FIRST_ROW = 2.0;

const float PEN_FOOT = 0.012;
const float PEN_PER_HEIGHT = 0.08;

vec3 safeNormalize(vec3 v) {
  return v / max(length(v), 1e-6);
}

// Params indices matching paperclip.rs:
// 2: chorus, 3: wave, 16..18: metal, 23..25: background, 26: shadow, 27: fade

// State 0..543 is in uHead (macros: literal or loop-index arguments only).
vec3 stateCam() { return uHead[0].xyz; }
float stateLens() { return uHead[0].w; }
vec3 stateAim() { return uHead[1].xyz; }
float stateRoll() { return uHead[1].w; }
vec3 statePaper() { return uHead[2].xyz; }
vec4 stateBound(int g) {
  if (g == 0) return uHead[3];
  if (g == 1) return uHead[4];
  if (g == 2) return uHead[5];
  if (g == 3) return uHead[6];
  if (g == 4) return uHead[7];
  if (g == 5) return uHead[8];
  if (g == 6) return uHead[9];
  if (g == 7) return uHead[10];
  return uHead[11];
}
vec4 statePt(int g, int i) { return rvReadStateV4Aligned(48 + (g * 32 + i) * 4); }
vec3 pointAt(int g, int i) { return statePt(g, i).xyz; }

float paperHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

int groupOf(vec2 c, float waveParam) {
  float d = clamp(length((c + 0.5) * CELL) * waveParam, 0.0, 0.999);
  return 1 + int(floor(d * 8.0));
}

bool inChorus(vec2 c, float chorusParam) {
  return (c.y + 0.5) * CELL >= FIRST_ROW && chorusParam > 0.0;
}

vec3 cellAt(vec2 c) {
  return vec3((c.x + 0.5) * CELL, 0.0, (c.y + 0.5) * CELL);
}

float capsuleHit(vec3 ro, vec3 rd, vec3 a, vec3 b, float r) {
  vec3 ba = b - a;
  vec3 oa = ro - a;
  float baba = dot(ba, ba);
  float bard = dot(ba, rd);
  float baoa = dot(ba, oa);
  float rdoa = dot(rd, oa);
  float oaoa = dot(oa, oa);
  float qa = max(baba - bard * bard, 1e-8);
  float qb = baba * rdoa - baoa * bard;
  float qc = baba * oaoa - baoa * baoa - r * r * baba;
  float h = qb * qb - qa * qc;
  if (h >= 0.0) {
    float t = (-qb - sqrt(h)) / qa;
    float y = baoa + t * bard;
    if (y > 0.0 && y < baba) {
      return t;
    }
    vec3 oc = (y <= 0.0) ? oa : (ro - b);
    float b2 = dot(rd, oc);
    float h2 = b2 * b2 - dot(oc, oc) + r * r;
    if (h2 > 0.0) {
      return -b2 - sqrt(h2);
    }
  }
  return -1.0;
}

float sphereHit(vec3 ro, vec3 rd, vec3 c, float r) {
  vec3 oc = ro - c;
  float b = dot(oc, rd);
  float h = b * b - dot(oc, oc) + r * r;
  if (h < 0.0) {
    return -1.0;
  }
  return -b - sqrt(h);
}

struct Hit {
  float t;
  vec3 n;
  int kind;
  int group;
  vec3 at;
  int eye;
};

void dancerHit(vec3 roWorld, vec3 rd, int g, vec3 at, inout Hit hit, bool detail) {
  vec3 ro = roWorld - at;
  vec4 bound = stateBound(g);
  vec3 boundDelta = ro - bound.xyz;
  if (sphereHit(ro, rd, bound.xyz, bound.w) < 0.0 && dot(boundDelta, boundDelta) > bound.w * bound.w) {
    return;
  }
  // Carry only the closest distance and its segment index through the wire
  // loop, then rebuild the hit once. Updating the whole hit struct inside the
  // loop made FXC unroll a six-field conditional update at every segment of
  // every DDA cell (a 28x25 select-tree chain); the argmin scalars keep the
  // unrolled body lean and hold no struct state live across segments.
  float bestT = hit.t;
  int bestI = -1;
  vec3 prev = pointAt(g, 0);
  for (int i = 0; i < 25; i++) {
    vec3 nextPt = pointAt(g, i + 1);
    float t = capsuleHit(ro, rd, prev, nextPt, WIRE_R);
    if (t > 0.0 && t < bestT) {
      bestT = t;
      bestI = i;
    }
    prev = nextPt;
  }
  if (bestI >= 0) {
    vec3 a = pointAt(g, bestI);
    vec3 ba = pointAt(g, bestI + 1) - a;
    vec3 p = ro + rd * bestT;
    float h = clamp(dot(p - a, ba) / max(dot(ba, ba), 1e-8), 0.0, 1.0);
    hit.t = bestT;
    hit.n = safeNormalize(p - a - ba * h);
    hit.kind = 1;
    hit.group = g;
    hit.at = at;
  }
  for (int e = 0; e < 2; e++) {
    vec3 c = pointAt(g, 26 + e);
    float t = sphereHit(ro, rd, c, EYE_R);
    if (t > 0.0 && t < hit.t) {
      hit.t = t;
      hit.n = safeNormalize(ro + rd * t - c);
      hit.kind = 2;
      hit.group = g;
      hit.at = at;
      hit.eye = e;
    }
    if (detail) {
      vec3 a = pointAt(g, 28 + e * 2);
      vec3 b = pointAt(g, 29 + e * 2);
      float tb = capsuleHit(ro, rd, a, b, BROW_R);
      if (tb > 0.0 && tb < hit.t) {
        hit.t = tb;
        hit.n = safeNormalize(ro + rd * tb - 0.5 * (a + b));
        hit.kind = 3;
        hit.group = g;
        hit.at = at;
      }
    }
  }
}

Hit traceScene(vec3 ro, vec3 rd, int steps, float chorusParam, float waveParam) {
  Hit hit;
  hit.t = 1e9;
  hit.n = vec3(0.0, 1.0, 0.0);
  hit.kind = 0;
  hit.group = 0;
  hit.at = vec3(0.0);
  hit.eye = 0;

  float top = 2.3;
  float t0 = 0.0;
  float t1 = 1e9;
  if (abs(rd.y) > 1e-5) {
    float ta = (top - ro.y) / rd.y;
    float tb = -ro.y / rd.y;
    t0 = max(min(ta, tb), 0.0);
    t1 = max(ta, tb);
  } else if (ro.y > top || ro.y < 0.0) {
    t1 = -1.0;
  }

  bool marching = t1 > t0;
  vec2 c = vec2(0.0);
  vec2 stp = vec2(0.0);
  vec2 delta = vec2(0.0);
  vec2 next = vec2(0.0);
  if (marching) {
    vec2 d = vec2(abs(rd.x) < 1e-6 ? 1e-6 : rd.x, abs(rd.z) < 1e-6 ? 1e-6 : rd.z);
    vec2 p = ro.xz + d * (t0 + 1e-4);
    c = floor(p / CELL);
    stp = sign(d);
    delta = abs(CELL / d);
    next = ((c + max(stp, vec2(0.0))) * CELL - ro.xz) / d;
  }

  for (int k = -1; k < 28; k++) {
    if (k >= 0 && (k >= steps || !marching)) {
      break;
    }
    if (k < 0 || inChorus(c, chorusParam)) {
      int g = 0;
      vec3 at = vec3(0.0);
      if (k >= 0) {
        g = groupOf(c, waveParam);
        at = cellAt(c);
      }
      dancerHit(ro, rd, g, at, hit, k < 0);
    }
    if (k < 0) {
      continue;
    }
    float tn = min(next.x, next.y);
    if (hit.t < tn || tn > t1) {
      break;
    }
    if (next.x < next.y) {
      c.x += stp.x;
      next.x += delta.x;
    } else {
      c.y += stp.y;
      next.y += delta.y;
    }
  }

  if (hit.kind == 0 && rd.y < 0.0) {
    hit.t = -ro.y / rd.y;
    hit.n = vec3(0.0, 1.0, 0.0);
    hit.kind = 4;
  }
  return hit;
}

vec3 reflectedSky(vec3 r) {
  vec3 sky = mix(vec3(0.35, 0.37, 0.48), vec3(1.0, 1.0, 1.05), smoothstep(0.0, 0.8, r.y));
  return mix(vec3(0.02, 0.022, 0.03), sky, smoothstep(-0.15, 0.1, r.y));
}

vec3 chrome(vec3 n, vec3 d, vec3 metalRgb) {
  vec3 l = LIGHT_DIR;
  vec3 r = reflect(d, n);
  float diffuse = max(dot(n, l), 0.0);
  float sp = max(dot(r, l), 1e-6);
  float sp2 = sp * sp;
  float sp4 = sp2 * sp2;
  float sp8 = sp4 * sp4;
  float sp16 = sp8 * sp8;
  float sp32 = sp16 * sp16;
  float spec = sp32 * sp16 * sp2;
  return metalRgb * (0.12 + 0.6 * diffuse) + reflectedSky(r) * 0.35 + vec3(1.6) * spec;
}

float starSd(vec2 p0, float r) {
  vec2 k1 = vec2(0.809016994375, -0.587785252292);
  vec2 k2 = vec2(-k1.x, k1.y);
  vec2 p = vec2(abs(p0.x), p0.y);
  p -= 2.0 * max(dot(k1, p), 0.0) * k1;
  p -= 2.0 * max(dot(k2, p), 0.0) * k2;
  p = vec2(abs(p.x), p.y - r);
  vec2 ba = 0.45 * vec2(-k1.y, k1.x) - vec2(0.0, 1.0);
  float h = clamp(dot(p, ba) / max(dot(ba, ba), 1e-8), 0.0, r);
  return length(p - ba * h) * sign(p.y * ba.x - p.x * ba.y);
}

vec2 faceInk(int face, int e, vec2 g0, vec2 look, float songTime) {
  float w = 0.17;
  float mirror = (e == 0) ? 1.0 : -1.0;
  vec2 g = g0;
  if (face == 1) {
    g.x *= mirror;
    float d = min(
      rv_sd_segment(g, vec2(-0.5, 0.42), vec2(0.38, 0.0)),
      rv_sd_segment(g, vec2(0.38, 0.0), vec2(-0.5, -0.42))
    );
    return vec2(1.0 - smoothstep(w * 0.7, w, d), 0.0);
  }
  if (face == 2) {
    float d = abs(length(g - vec2(0.0, -0.25)) - 0.55);
    return vec2((1.0 - smoothstep(w * 0.7, w, d)) * step(-0.25, g.y), 0.0);
  }
  if (face == 3) {
    vec2 q = rv_rotate(g, songTime * 2.0 * mirror);
    float pitch = 0.375;
    float a = atan(q.y, q.x) / 6.28318;
    float k = length(q) / pitch - a;
    float turns = floor(k) + 0.5 + a;
    float d = (turns >= 0.5 && turns <= 2.0) ? abs(fract(k) - 0.5) * pitch : 1.0;
    vec2 inner = 0.5 * pitch * vec2(1.0, 0.0);
    vec2 outer = 2.0 * pitch * vec2(-1.0, 0.0);
    d = min(d, min(length(q - inner), length(q - outer)));
    float stroke = 0.11;
    return vec2(1.0 - smoothstep(stroke * 0.7, stroke, d), 0.0);
  }
  if (face == 4) {
    return vec2(1.0 - smoothstep(0.2, 0.24, length(g - look * 0.3)), 0.0);
  }
  if (face == 5) {
    float d = abs(g.y - 0.05);
    return vec2(1.0 - smoothstep(w * 0.5, w * 0.8, d) * step(abs(g.x), 0.85), step(0.05, g.y));
  }
  if (face == 6) {
    return vec2(1.0 - smoothstep(-0.01, 0.03, starSd(g, 0.62)), 0.0);
  }
  if (face == 7) {
    float d = abs(g.y + 0.1);
    return vec2(1.0 - smoothstep(w * 0.5, w * 0.8, d), step(-0.1, g.y));
  }
  return vec2(1.0 - smoothstep(0.38, 0.42, length(g - look * 0.45)), 0.0);
}

vec3 shadeEye(vec3 n, vec3 d, Hit h, vec3 cam, vec3 metalRgb, float songTime) {
  int g = h.group;
  vec3 centre = pointAt(g, 26 + h.eye) + h.at;
  vec2 look = vec2(statePt(g, 26).w, statePt(g, 27).w);
  int face = int(floor(statePt(g, 28).w + 0.5));
  vec3 fwd = vec3(statePt(g, 0).w, statePt(g, 1).w, statePt(g, 2).w);
  vec3 headUp = vec3(statePt(g, 3).w, statePt(g, 4).w, statePt(g, 5).w);
  vec3 toCam = safeNormalize(cam - centre);
  float towards = dot(fwd, toCam);
  vec3 f = toCam;
  if (towards < COS_GLANCE) {
    vec3 across = safeNormalize(toCam - fwd * towards + headUp * 1e-3);
    f = fwd * COS_GLANCE + across * SIN_GLANCE;
  }
  vec3 right = safeNormalize(cross(f, headUp));
  vec3 up = cross(right, f);
  float front = dot(n, f);
  vec2 ink = faceInk(face, h.eye, vec2(dot(n, right), dot(n, up)) / 0.8, look, songTime) * step(0.0, front);
  vec3 l = LIGHT_DIR;
  vec3 r = reflect(d, n);
  float diffuse = max(dot(n, l), 0.0);
  vec3 c = vec3(0.92, 0.92, 0.9) * (0.25 + 0.75 * diffuse);
  c = mix(c, chrome(n, d, metalRgb) * 0.6, ink.y);
  c = mix(c, vec3(0.01), ink.x);
  float sp = max(dot(r, l), 1e-6);
  float sp2 = sp * sp;
  float sp4 = sp2 * sp2;
  float sp8 = sp4 * sp4;
  float sp16 = sp8 * sp8;
  float sp32 = sp16 * sp16;
  float sp64 = sp32 * sp32;
  return c + vec3(1.2) * (sp64 * sp16);
}

bool onPaper(vec2 p, vec2 at, vec2 halfSz, float turn) {
  vec2 q = rv_rotate(p - at, turn);
  return abs(q.x) < halfSz.x && abs(q.y) < halfSz.y;
}

vec2 squash(vec2 v) {
  vec3 l = LIGHT;
  float slant = l.y / length(l);
  vec2 u = normalize(l.xz);
  return v - u * (dot(v, u) * (1.0 - slant));
}

vec2 castDown(vec3 q) {
  return squash(q.xz - LIGHT.xz * (q.y / LIGHT.y));
}

float penumbra(float height) {
  return PEN_FOOT + PEN_PER_HEIGHT * max(height, 0.0);
}

float shadowEdge(vec2 p, vec3 a, vec3 b, float r) {
  vec2 sa = castDown(a);
  vec2 ba = castDown(b) - sa;
  vec2 pa = p - sa;
  float h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-8), 0.0, 1.0);
  float w = penumbra(mix(a.y, b.y, h));
  return (length(pa - ba * h) - r) / w - 0.5;
}

float shadeBy(vec2 pf, int g, vec3 at, float quality) {
  vec4 bound = stateBound(g);
  float reach = bound.w + EYE_R + 1.5 * penumbra(bound.y + bound.w);
  vec2 delta = pf - castDown(bound.xyz + at);
  if (dot(delta, delta) > reach * reach) {
    return 0.0;
  }
  float near = 1e9;
  vec3 prev = pointAt(g, 0) + at;
  // Both quality levels share this one loop body: the stride is the only
  // difference, so the high path is the step of 2 and the low path the step of 4.
  // SkSL needs a constant increment, so the stride multiplies the counter.
  int stride = (quality > 0.5) ? 2 : 4;
  for (int i = 0; i < 13; i++) {
    int cur = i * stride;
    if (cur >= 25) {
      break;
    }
    int nextIdx = (cur + stride < 25) ? (cur + stride) : 25;
    vec3 nextPt = pointAt(g, nextIdx) + at;
    near = min(near, shadowEdge(pf, prev, nextPt, WIRE_R));
    prev = nextPt;
  }
  for (int e = 0; e < 2; e++) {
    vec3 c = pointAt(g, 26 + e) + at;
    near = min(near, shadowEdge(pf, c, c, EYE_R));
    if (quality > 0.5) {
      near = min(near, shadowEdge(pf, pointAt(g, 28 + e * 2) + at, pointAt(g, 29 + e * 2) + at, BROW_R));
    }
  }
  return 1.0 - smoothstep(-1.0, 1.0, near);
}

float litAt(vec3 p, vec2 c, float shadowParam, float chorusParam, float waveParam, float quality) {
  vec2 pf = squash(p.xz);
  vec2 up = sign(LIGHT.xz);
  float taken = 0.0;
  // The origin dancer and the four chorus neighbours share one call site. k=0
  // is the origin dancer; the rest are the cell at c plus its three neighbours.
  for (int k = 0; k < 5; k++) {
    vec2 off = (k < 2) ? vec2(0.0)
             : ((k == 2) ? vec2(up.x, 0.0)
             : ((k == 3) ? vec2(0.0, up.y) : up));
    vec2 cc = c + off;
    int g = 0;
    vec3 at = vec3(0.0);
    if (k > 0) {
      if (!inChorus(cc, chorusParam)) {
        continue;
      }
      g = groupOf(cc, waveParam);
      at = cellAt(cc);
    }
    taken = max(taken, shadeBy(pf, g, at, quality));
  }
  return 1.0 - shadowParam * taken;
}

vec3 shadeFloor(
  vec3 p,
  float t,
  vec3 bg,
  vec3 paperCol,
  float shadowParam,
  float fadeParam,
  float chorusParam,
  float waveParam,
  float quality
) {
  vec3 l = LIGHT_DIR;
  vec2 c = floor(p.xz / CELL);
  float lit = max(l.y, 0.0);
  vec3 albedo = vec3(0.03, 0.032, 0.045);
  vec2 tile = floor(p.xz / 0.65);
  albedo *= (fract((tile.x + tile.y) * 0.5) > 0.25) ? 1.0 : 0.75;
  if (onPaper(p.xz, vec2(0.05, 0.05), vec2(0.62, 0.48), 0.5)) {
    albedo = paperCol;
  } else if (inChorus(c, chorusParam) && onPaper(p.xz, cellAt(c).xz, vec2(0.4, 0.3), paperHash(c + 0.7) * 3.14)) {
    albedo = paperCol * 0.9;
  }
  lit *= litAt(p, c, shadowParam, chorusParam, waveParam, quality);
  vec3 col = albedo * (0.12 + 1.04 * lit);
  return mix(bg, col, exp(-max(t - 4.0, 0.0) * fadeParam));
}

float bayer4x4(int ix, int iy) {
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

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * invSize.y, 1.0);

  // Keep all standard uniform declarations active for cross-backend slot stability.
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  float chorusParam = rvReadParam(2.0);
  float waveParam = rvReadParam(3.0);
  vec3 metalRgb = vec3(rvReadParam(16.0), rvReadParam(17.0), rvReadParam(18.0));
  vec3 bgRgb = vec3(rvReadParam(23.0), rvReadParam(24.0), rvReadParam(25.0));
  float shadowParam = rvReadParam(26.0);
  float fadeParam = rvReadParam(27.0);
  float levelsParam = rvReadParam(28.0);
  float exposureParam = rvReadParam(29.0);

  float quality = rvReadCore(24.0);
  float songTime = uTimeInfo.z;
  int steps = int(floor(mix(14.0, 28.0, quality) + 0.5));

  vec3 cam = stateCam();
  float lens = stateLens();
  vec3 aim = stateAim();
  float roll = stateRoll();
  vec3 paperCol = statePaper();

  vec3 fwd = safeNormalize(aim - cam);
  vec3 right0 = safeNormalize(cross(vec3(0.0, 1.0, 0.0), fwd));
  vec3 up0 = cross(fwd, right0);
  float cr = cos(roll);
  float sr = sin(roll);
  vec3 right = right0 * cr + up0 * sr;
  vec3 up = up0 * cr - right0 * sr;
  vec3 rd = safeNormalize(fwd + (right * pxP.x + up * pxP.y) * 2.0 * lens);

  Hit h = traceScene(cam, rd, steps, chorusParam, waveParam);
  vec3 c = bgRgb;
  if (h.kind != 0) {
    vec3 hitPos = cam + rd * h.t;
    if (h.kind == 1) {
      c = chrome(h.n, rd, metalRgb);
    } else if (h.kind == 2) {
      c = shadeEye(h.n, rd, h, cam, metalRgb, songTime);
    } else if (h.kind == 3) {
      float sp = max(dot(reflect(rd, h.n), LIGHT_DIR), 1e-6);
      float sp2 = sp * sp;
      float sp4 = sp2 * sp2;
      float sp8 = sp4 * sp4;
      float sp16 = sp8 * sp8;
      c = vec3(0.02) + vec3(0.3) * (sp16 * sp8 * sp4 * sp2);
    } else {
      c = shadeFloor(hitPos, h.t, bgRgb, paperCol, shadowParam, fadeParam, chorusParam, waveParam, quality);
    }
    if (h.kind != 4) {
      c = mix(bgRgb, c, exp(-max(h.t - 4.0, 0.0) * fadeParam));
    }
  }

  // Inline pixel-art exposure, sRGB conversion, and 4x4 Bayer ordered dithering.
  vec2 cell = floor(FlutterFragCoord().xy);
  int ix = int(floor(mod(cell.x + 0.1, 4.0)));
  int iy = int(floor(mod(cell.y + 0.1, 4.0)));
  float threshold = (bayer4x4(ix, iy) + 0.5) / 16.0;
  float qSteps = max(levelsParam - 1.0, 1.0);
  vec3 srgb = rv_linear_to_srgb(sat3(c * exp2(exposureParam)));
  vec3 q = floor(srgb * qSteps + threshold) / qSteps;

  fragColor = vec4(sat3(q + keepUniforms), 1.0);
}
