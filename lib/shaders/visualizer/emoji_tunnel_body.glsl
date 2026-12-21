#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/emoji-tunnel/{state.wgsl,badge.wgsl,tunnel.wgsl}.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"
uniform sampler2D uEmoji;
uniform sampler2D uCrests;
uniform sampler2D uNoise;
#include "noise_tex.glsl"

const float BADGE = 0.0;
const float CUBE = 1.0;
const float SPARK = 2.0;
const float EMOJI = 3.0;
const float LIGHT = 4.0;
const vec3 FLAKE_HALF_EXTENTS = vec3(1.0, 1.0, 0.08);
const float THICK = 0.12;
const float EMOJI_THICK = 0.07;
const vec2 FRAME_OUT = vec2(0.82, 0.885);
const vec2 FRAME_IN = vec2(0.745, 0.765);
const float CREST_R = 0.62;
const vec3 KEY = vec3(-0.42, 0.62, -0.66);
const float LIGHT_CORE = 20.0;
const float LIGHT_GLOW = 0.35;
const float TONE_KEY = 0.2;
const float GREY_DIM = 0.85;
const float GREY_TINT = 0.07;

// State 0..543 is in uHead (macros: literal or loop-index arguments only).
#define stCol(k) uHead[5 + (k)].xyz
#define stRamp(k) uHead[29 + (k)].xyz
vec4 stPos(int i) { return rvReadStateV4Aligned(132 + i * 4); }
vec4 stRx(int i) { return rvReadStateV4Aligned(904 + i * 4); }
vec4 stRy(int i) { return rvReadStateV4Aligned(1676 + i * 4); }
vec4 stRz(int i) { return rvReadStateV4Aligned(2448 + i * 4); }
vec4 stScr(int i) { return rvReadStateV4Aligned(3220 + i * 4); }
vec2 stTileMeta(int k) { return rvReadStateV2(3992.0 + float(k) * 2.0); }
int stTileItem(float csrOff, int j) { return int(floor(rvReadStateF(4280.0 + csrOff + float(j)) + 0.5)); }

float etHash(vec2 p) {
  vec3 p3 = fract(vec3(p.x, p.y, p.x) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 lacquerColour(float k) {
  return (k > 1.5) ? stCol(14) : ((k > 0.5) ? stCol(13) : stCol(12));
}

vec3 leafColour(float k) {
  return (k > 0.5) ? stCol(16) : stCol(15);
}

vec2 sideDir(float k, float n) {
  float a = (k * 2.0 + 1.0) * 3.14159265 / max(n, 1.0);
  return vec2(cos(a), sin(a));
}

vec4 badgeHit(vec3 ro, vec3 rd, float n) {
  vec4 miss = vec4(1e9, 0.0, 0.0, 0.0);
  float t0 = -1e9;
  float t1 = 1e9;
  vec3 nrm = vec3(0.0);
  if (abs(rd.z) < 1e-7) {
    if (abs(ro.z) > THICK) {
      return miss;
    }
  } else {
    float a = (-THICK - ro.z) / rd.z;
    float b = (THICK - ro.z) / rd.z;
    t0 = min(a, b);
    t1 = max(a, b);
    nrm = vec3(0.0, 0.0, -sign(rd.z));
  }
  if (n < 0.5) {
    float aa = dot(rd.xy, rd.xy);
    float bb = dot(ro.xy, rd.xy);
    float cc = dot(ro.xy, ro.xy) - 1.0;
    float disc = bb * bb - aa * cc;
    if (disc < 0.0 || aa < 1e-12) {
      return miss;
    }
    float sq = sqrt(disc);
    float tn = (-bb - sq) / aa;
    if (tn > t0) {
      t0 = tn;
      nrm = vec3(normalize(ro.xy + rd.xy * tn), 0.0);
    }
    t1 = min(t1, (-bb + sq) / aa);
  } else {
    for (int ki = 0; ki < 6; ki++) {
      float k = float(ki);
      if (k >= n * 0.5) break;
      vec2 u = sideDir(k, n);
      float o = dot(ro.xy, u);
      float dd = dot(rd.xy, u);
      if (abs(dd) < 1e-7) {
        if (abs(o) > 1.0) {
          return miss;
        }
        continue;
      }
      float a = (-1.0 - o) / dd;
      float b = (1.0 - o) / dd;
      float tn = min(a, b);
      if (tn > t0) {
        t0 = tn;
        nrm = vec3(-u * sign(dd), 0.0);
      }
      t1 = min(t1, max(a, b));
    }
  }
  if (t0 > t1 || t0 < 0.0) {
    return miss;
  }
  return vec4(t0, nrm);
}

vec4 cubeHit(vec3 ro, vec3 rd) {
  vec3 safeRd = vec3(
    abs(rd.x) < 1e-7 ? 1e-7 : rd.x,
    abs(rd.y) < 1e-7 ? 1e-7 : rd.y,
    abs(rd.z) < 1e-7 ? 1e-7 : rd.z
  );
  vec3 m = 1.0 / safeRd;
  vec3 k = abs(m);
  vec3 n = m * ro;
  vec3 a = -n - k;
  vec3 b = -n + k;
  float tn = max(max(a.x, a.y), a.z);
  float tf = min(min(b.x, b.y), b.z);
  if (tn > tf || tn < 0.0) {
    return vec4(1e9, 0.0, 0.0, 0.0);
  }
  vec3 nrm = -sign(safeRd) * step(a.yzx, a.xyz) * step(a.zxy, a.xyz);
  return vec4(tn, nrm);
}

vec3 faceReach(vec2 q, float n) {
  if (n < 0.5) {
    float r = length(q);
    return vec3(r, q / max(r, 1e-5));
  }
  vec3 best = vec3(0.0);
  for (int ki = 0; ki < 6; ki++) {
    float k = float(ki);
    if (k >= n * 0.5) break;
    vec2 u = sideDir(k, n);
    float o = dot(q, u);
    if (abs(o) > best.x) {
      best = vec3(abs(o), u * sign(o));
    }
  }
  return best;
}

vec3 envMap(vec3 r) {
  float ahead = max(r.z, 0.0);
  float ahead2 = ahead * ahead;
  float ahead4 = ahead2 * ahead2;
  vec3 e = mix(stCol(17), stCol(18), smoothstep(-0.6, 0.8, r.y));
  e += stCol(19) * ((ahead4 * ahead4 * ahead2) * 4.0 + ahead2 * 0.25);
  e += stCol(20) * smoothstep(0.3, 1.0, -r.z) * smoothstep(-0.4, 0.6, r.y) * 0.35;
  float a = dot(r, vec3(0.64, -0.36, 0.68));
  float b = dot(r, vec3(-0.5, -0.66, 0.56));
  e += stCol(21) * exp(-a * a / 0.012) * smoothstep(-0.2, 0.3, r.y) * 3.0;
  e += stCol(22) * exp(-b * b / 0.008) * smoothstep(0.4, -0.3, r.x) * 2.0;
  return e;
}

float fresnel(float cosv, float f0) {
  float u = 1.0 - sat(cosv);
  float u2 = u * u;
  return f0 + (1.0 - f0) * (u2 * u2 * u);
}

// The two materials (lacquer, leaf) share one body: the environment reflection
// and the key-reflection term are evaluated once and `leaf` selects the
// coefficients. That leaves a single envMap call site.
vec3 shadeMaterial(vec3 col, vec3 n, vec3 d, float leaf) {
  vec3 refl = reflect(d, n);
  vec3 env = envMap(refl);
  float keyRefl = max(dot(refl, normalize(KEY)), 0.0);
  float kr2 = keyRefl * keyRefl;
  float kr4 = kr2 * kr2;
  float kr12 = kr4 * kr4 * kr4;
  if (leaf > 0.5) {
    return col * env * 0.9 + col * kr12 * 1.2 + col * 0.3;
  }
  float kr24 = kr12 * kr12;
  float kr48 = kr24 * kr24;
  float kr96 = kr48 * kr48;
  float kr192 = kr96 * kr96;
  float kr300 = (kr192 * kr96) * kr12;
  float cosv = max(dot(n, -d), 0.0);
  float lit = 0.35 + 0.65 * max(dot(n, normalize(KEY)), 0.0);
  return col * lit + env * fresnel(cosv, 0.045) + stCol(23) * kr300 * 1.5;
}

float crestTurn(int k) {
  if (k == 0 || k == 7) return 6.2831853 / 3.0;
  if (k == 1 || k == 4 || k == 11) return 6.2831853 / 4.0;
  if (k == 2 || k == 3) return 6.2831853 / 6.0;
  if (k == 5) return 6.2831853 / 5.0;
  if (k == 6) return 0.0;
  if (k == 8) return 6.2831853 / 8.0;
  return 6.2831853 / 2.0;
}

float bandCov(float r, float a, float b, float f) {
  return smoothstep(a - f * 0.5, a + f * 0.5, r) * (1.0 - smoothstep(b - f * 0.5, b + f * 0.5, r));
}

vec3 shadeBadge(vec4 rx, vec4 ry, vec4 rz, float sz, vec3 d, float t, vec3 nl, vec3 q, float pixel) {
  vec3 body = lacquerColour(mod(ry.w, 8.0));
  mat3 toWorld = mat3(rx.xyz, ry.xyz, rz.xyz);
  if (abs(nl.z) < 0.5) {
    float z = q.z / THICK;
    float bend = sign(z) * smoothstep(0.4, 1.0, abs(z)) * 1.2;
    return shadeMaterial(body, normalize(toWorld * normalize(nl + vec3(0.0, 0.0, bend))), d, 0.0);
  }
  vec3 gold = leafColour(floor(ry.w / 8.0));
  vec3 reach = faceReach(q.xy, 6.0);
  float edge = smoothstep(0.93, 1.0, reach.x);
  vec3 n = normalize(toWorld * normalize(vec3(q.xy * 0.12 + reach.yz * edge * 1.4, nl.z)));
  float f = max(t * pixel / max(sz, 1e-4) / max(abs(dot(n, d)), 0.25), 0.002);
  float cover = max(bandCov(reach.x, FRAME_OUT.x, FRAME_OUT.y, f), bandCov(reach.x, FRAME_IN.x, FRAME_IN.y, f));
  float k = mod(floor(rz.w + 0.5), 16.0);
  int ki = int(clamp(floor(k + 0.1), 0.0, 11.0));
  float way = (rz.w >= 16.0) ? 1.0 : -1.0;
  float a = uHead[0].y * crestTurn(ki) * way;
  vec2 cq = q.xy / CREST_R;
  if (nl.z > 0.0) {
    cq.x = -cq.x;
  }
  cq = vec2(cq.x * cos(a) - cq.y * sin(a), cq.x * sin(a) + cq.y * cos(a));
  if (dot(cq, cq) < 1.3) {
    vec2 cell = vec2(mod(k, 4.0), floor(k / 4.0));
    vec2 uv = clamp(vec2(0.5 + cq.x * 0.43, 0.5 - cq.y * 0.43), vec2(0.002), vec2(0.998));
    float px = max(f / CREST_R * 0.43 * 256.0, 1.0);
    float v = textureLod(uCrests, (cell + uv) / 4.0, 0.0).r;
    cover = max(cover, smoothstep(-0.5 * px, 0.5 * px, (v - 0.5) * 32.0));
  }
  return mix(shadeMaterial(body, n, d, 0.0), shadeMaterial(gold, n, d, 1.0), cover);
}

vec4 flakeHit(vec3 ro, vec3 rd) {
  return cubeHit(ro / FLAKE_HALF_EXTENTS, rd / FLAKE_HALF_EXTENTS);
}

vec3 shadeFlake(vec4 rx, vec4 ry, vec4 rz, vec3 d, vec3 nl) {
  vec3 n = normalize(mat3(rx.xyz, ry.xyz, rz.xyz) * nl);
  return shadeMaterial(leafColour(floor(ry.w / 8.0)), n, d, 1.0);
}

vec4 emojiTexel(vec2 q, float k) {
  vec2 uv = q * 0.5 + 0.5;
  uv.y = 1.0 - uv.y;
  uv = clamp(uv, vec2(0.002), vec2(0.998));
  float kf = floor(k + 0.5);
  vec2 cell = vec2(mod(kf, 8.0), floor(kf / 8.0));
  return textureLod(uEmoji, (cell + uv) / 8.0, 0.0);
}

float emojiFoot(float z, float pixel, float size) {
  return clamp(z * pixel / max(size, 1e-4), 0.0, 0.25);
}

vec4 emojiTexelFiltered(vec2 q, float k, float foot) {
#if defined(RV_T0) || defined(RV_T1)
  // Hardware mipmap 1-tap lookup (uEmoji mip chain is capped at level 3 = 32x32
  // per cell). Half-texel inset at ceil(lod) prevents any cross-cell bleeding.
  float lod = clamp(log2(max(foot * 128.0, 1.0)), 0.0, 3.0);
  float inset = max(0.002, exp2(ceil(lod)) / 512.0);
  vec2 uv = q * 0.5 + 0.5;
  uv.y = 1.0 - uv.y;
  uv = clamp(uv, vec2(inset), vec2(1.0 - inset));
  float kf = floor(k + 0.5);
  vec2 cell = vec2(mod(kf, 8.0), floor(kf / 8.0));
  return textureLod(uEmoji, (cell + uv) / 8.0, lod);
#else
  // One emojiTexel call site serves both paths: the narrow path takes only the
  // zero offset (equal to emojiTexel(q, k)) and the wide path the four rotated
  // taps. The taps are summed pairwise, (a+b)+(c+d), to keep the result
  // bit-identical to the unrolled version.
  bool wide = foot > 0.008;
  vec2 o1 = vec2(0.35, 0.15) * foot;
  vec2 o2 = vec2(-0.15, 0.35) * foot;
  vec4 lo = vec4(0.0);
  vec4 hi = vec4(0.0);
  for (int ti = 0; ti < 4; ti++) {
    if (!wide && ti > 0) {
      break;
    }
    vec2 off = !wide ? vec2(0.0)
             : ((ti == 0) ? o1
             : ((ti == 1) ? -o1
             : ((ti == 2) ? o2 : -o2)));
    vec4 t = emojiTexel(q + off, k);
    if (ti < 2) {
      lo += t;
    } else {
      hi += t;
    }
  }
  return wide ? (lo + hi) * 0.25 : lo;
#endif
}

bool insideEmoji(vec2 q, float k, float foot) {
  return abs(q.x) < 1.0 && abs(q.y) < 1.0 && emojiTexelFiltered(q, k, foot).a > 0.5;
}

vec4 emojiHit(vec3 ro, vec3 rd, float k, float quality, float foot) {
  vec4 miss = vec4(1e9, 0.0, 0.0, 0.0);
  if (abs(rd.z) < 1e-7) {
    return miss;
  }
  float a = (-EMOJI_THICK - ro.z) / rd.z;
  float b = (EMOJI_THICK - ro.z) / rd.z;
  float t0 = min(a, b);
  float t1 = max(a, b);
  if (t1 < 0.0) {
    return miss;
  }
  vec2 q0 = ro.xy + rd.xy * t0;
  if (abs(q0.x) < 1.0 && abs(q0.y) < 1.0 && emojiTexelFiltered(q0, k, foot).a > 0.22) {
    return vec4(t0, 0.0, 0.0, -sign(rd.z));
  }
  float last = t0;
  float hitT = t0;
  bool found = false;
#if defined(RV_T0)
  for (int s = 1; s <= 2; s++) {
    float t = mix(t0, t1, float(s) * 0.5);
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#elif defined(RV_T1)
  for (int s = 1; s <= 3; s++) {
    float t = mix(t0, t1, float(s) * (1.0 / 3.0));
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#else
  int steps = 2 + int(floor(4.0 * quality + 0.5));
  float invSteps = 1.0 / float(steps);
  for (int s = 1; s <= 6; s++) {
    if (s > steps) break;
    float t = mix(t0, t1, float(s) * invSteps);
    if (insideEmoji(ro.xy + rd.xy * t, k, foot * 0.5)) {
      hitT = t;
      found = true;
      break;
    }
    last = t;
  }
#endif
  if (found) {
#if defined(RV_T0)
    float th = hitT;
#else
    float mid = 0.5 * (last + hitT);
    float th = insideEmoji(ro.xy + rd.xy * mid, k, foot * 0.5) ? mid : hitT;
#endif
    vec2 q = ro.xy + rd.xy * th;
    float e = max(0.02, foot * 0.5);
    // The four gradient taps share one emojiTexelFiltered call site, so it is
    // inlined once: +x, -x, +y, -y.
    vec2 g = vec2(0.0);
    for (int ti = 0; ti < 4; ti++) {
      vec2 step = (ti < 2) ? vec2(e, 0.0) : vec2(0.0, e);
      float tap = emojiTexelFiltered(q + ((ti == 0 || ti == 2) ? step : -step), k, foot * 0.5).a;
      if (ti == 0) {
        g.x += tap;
      } else if (ti == 1) {
        g.x -= tap;
      } else if (ti == 2) {
        g.y -= tap;
      } else {
        g.y += tap;
      }
    }
    vec2 n2 = (dot(g, g) > 1e-8) ? -normalize(g) : -normalize(rd.xy);
    return vec4(th, n2, 0.0);
  }
  return miss;
}

vec4 shadeEmoji(vec4 rx, vec4 ry, vec4 rz, vec3 d, vec3 nl, vec3 q, float foot) {
  vec3 n = normalize(mat3(rx.xyz, ry.xyz, rz.xyz) * nl);
  if (abs(nl.z) < 0.5) {
    float stepIn = max(0.02, foot * 0.5);
    vec4 e = emojiTexelFiltered(q.xy - nl.xy * stepIn, rz.w, foot);
    vec3 c = rv_srgb_to_linear(e.rgb / max(e.a, 1e-3));
    float outerA = smoothstep(0.12, 0.55, emojiTexelFiltered(q.xy, rz.w, foot).a);
    return vec4(c * (0.25 + 0.45 * max(dot(n, normalize(KEY)), 0.0)), outerA);
  }
  vec4 e = emojiTexelFiltered(q.xy, rz.w, foot);
  vec3 c = rv_srgb_to_linear(e.rgb / max(e.a, 1e-3)) * (0.65 + 0.15 * abs(dot(n, d)));
  return vec4(c, smoothstep(0.18, 0.78, e.a));
}

vec3 backdrop(vec3 d, float pixel, float focal) {
  vec3 o = uHead[1].xyz;
  float phase = uHead[0].x;
  float ahead = max(d.z, 0.0);
  vec3 c = mix(stCol(0), stCol(1), smoothstep(0.0, 1.0, d.z));
  float inputEnergy = rvReadInput(4.0);
  float pCore = rvReadParam(17.0);
  float pLines = rvReadParam(18.0);
  float pGlints = rvReadParam(20.0);
  float pClouds = rvReadParam(21.0);
  float pFocal = max(rvReadParam(26.0), 0.1);

  float core = pCore * mix(0.75, 1.25, inputEnergy);
  float zf = focal / pFocal;
  float zoom = zf * zf;
  c += stCol(2) * core * (pow(ahead, 1500.0 * zoom) * 8.0 + pow(ahead, 150.0 * zoom) * 1.0 + pow(ahead, 14.0 * zoom) * 0.15);
  c += stCol(3) * core * pow(ahead, 8.0 * zoom) * 0.04;
  vec2 roundDir = normalize(d.xy + vec2(1e-6, 0.0));
  float rBase = 0.5 + 0.5 * rvLiteNoise(roundDir * 5.0 + vec2(phase * 0.05, 0.0));
  float rBase2 = rBase * rBase;
  float rays = rBase2 * rBase2 * rBase2;
  c += stCol(4) * core * rays * pow(ahead, 30.0 * zoom) * 1.5;

  float a = dot(d.xy, d.xy);
  if (a < 1e-8) {
    return c;
  }
  float invA = 1.0 / a;
  float b = dot(o.xy, d.xy);
  float oo = dot(o.xy, o.xy);
  float b2 = b * b;

  float radius = 4.5;
#ifdef RV_T0
  for (int wi = 0; wi < 2; wi++) {
#else
  for (int wi = 0; wi < 3; wi++) {
#endif
    float w = float(wi);
    float lines = 40.0 + 40.0 * w;
    float t = (-b + sqrt(max(b2 - a * (oo - radius * radius), 0.0))) * invA;
    vec3 p = o + d * t;
    float cell = (rv_atan2(p.y, p.x) / 6.2831853 + 0.5) * lines;
    float idx = floor(cell);
    vec2 key = vec2(idx, w * 7.0);
    if (etHash(key + 0.1) < pLines) {
      float shift = (etHash(key + 0.2) - 0.5) * 0.6;
      float across = abs(fract(cell) - 0.5 - shift) * 6.2831853 * radius / lines;
      float foot = max(t * pixel, 1e-5);
      float width = 0.012;
      float wide = max(width, foot);
      float cover = clamp((wide * 0.5 - across) / foot + 0.5, 0.0, 1.0) * width / wide;
      float len = mix(3.0, 25.0, etHash(key + 0.3));
      float seg = fract((p.z + etHash(key + 0.4) * len) / len);
      float dash = smoothstep(0.0, 0.08, seg) * (1.0 - smoothstep(0.55, 0.65, seg));
      float fade = exp(-t * 0.015) * smoothstep(1.0, 5.0, t);
      c += stCol(5) * cover * dash * fade * 0.5;
    }
    radius *= 1.8;
  }

  for (int wi = 0; wi < 2; wi++) {
    float w = float(wi);
    float gRadius = 2.4 + 2.6 * w;
    float t = (-b + sqrt(max(b2 - a * (oo - gRadius * gRadius), 0.0))) * invA;
    vec3 p = o + d * t;
    float around = (rv_atan2(p.y, p.x) / 6.2831853 + 0.5) * 70.0;
    float along = p.z / 1.3;
    vec2 cell = floor(vec2(around, along));
    vec2 key = cell + vec2(w * 131.0, 0.0);
    if (etHash(key + 0.5) < pGlints) {
      vec2 at = cell + 0.5 + (vec2(etHash(key + 0.6), etHash(key + 0.7)) - 0.5) * 0.6;
      vec2 off = (vec2(around, along) - at) * vec2(6.2831853 * gRadius / 70.0, 1.3);
      float foot = t * pixel;
      float sz = 0.035;
      float wide = max(sz, foot);
      float glow = smoothstep(wide, 0.0, length(off)) * (sz / wide) * (sz / wide);
      float hc = etHash(key + 0.8);
      vec3 tint = (hc > 0.85) ? stCol(9) : ((hc > 0.7) ? stCol(8) : ((hc > 0.4) ? stCol(7) : stCol(6)));
      c += tint * glow * 1.8 * smoothstep(12.0, 40.0, t);
    }
  }

  float radiusHaze = 13.0;
  float th = (-b + sqrt(max(b2 - a * (oo - radiusHaze * radiusHaze), 0.0))) * invA;
  vec3 ph = o + d * th;
#ifdef RV_T0
  float nh = rvLiteFbm(vec2(ph.x * 0.07 + ph.z * 0.015, ph.y * 0.07 - ph.z * 0.01), 2);
#else
  float nh = rvLiteFbm(vec2(ph.x * 0.07 + ph.z * 0.015, ph.y * 0.07 - ph.z * 0.01), 3);
#endif
  c += stCol(10) * smoothstep(0.1, 0.5, nh) * 0.22 * pClouds * exp(-th * 0.012);
  return c;
}

vec3 sparkle(int i, vec2 at, vec4 sc) {
  vec2 q = (at - sc.xy) / max(sc.z, 1e-4);
  float rays = exp(-abs(q.y) * 30.0) * max(1.0 - abs(q.x), 0.0) + exp(-abs(q.x) * 30.0) * max(1.0 - abs(q.y), 0.0);
  float core = exp(-dot(q, q) * 40.0);
  float twinkle = 0.6 + 0.4 * sin(uHead[0].x * mix(3.0, 7.0, etHash(vec2(float(i), 3.3))) + float(i));
  float fade = exp(-sc.w * 0.02);
  return stCol(11) * (rays * 1.2 + core * 3.0) * twinkle * fade * 0.9;
}

vec3 drawLight(int i, vec2 at, vec4 sc, float focal) {
  float d = length(at - sc.xy) / max(sc.z, 1e-4);
  float trueGlow = focal * stPos(i).w / max(sc.w, 1e-4);
  float area = min(1.0, trueGlow * trueGlow / max(sc.z * sc.z, 1e-8));
  float core = 1.0 - smoothstep(0.14, 0.22, d);
  float glow = exp(-d * d * 9.0);
  float fade = (1.0 - smoothstep(55.0, 95.0, sc.w)) * smoothstep(3.0, 7.0, sc.w);
  return stCol(11) * (core * LIGHT_CORE + glow * LIGHT_GLOW) * stRy(i).w * area * fade;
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

vec3 grade(vec3 c, float colour) {
  float l = rv_luma(c);
  vec3 outCol = vec3(0.0);
  if (colour < 0.999) {
    vec3 r2 = stRamp(2);
    vec3 tint = r2 / max(rv_luma(r2), 1e-3);
    outCol = atLightness(mix(vec3(1.0), tint, GREY_TINT), l * GREY_DIM) * (1.0 - colour);
  }
  if (colour > 0.001) {
    outCol += atLightness(rampCol(l / (l + TONE_KEY), stRamp(0), stRamp(1), stRamp(2), stRamp(3)), l) * colour;
  }
  return outCol;
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);

  float focal = max(uHead[0].w, 0.1);
  vec3 d = normalize(uHead[2].xyz * focal + uHead[3].xyz * pxP.x + uHead[4].xyz * pxP.y);
  float pixel = 1.0 / (focal * max(uSize.y, 1.0));

  int tx = int(clamp(floor(uvInit.x * 16.0), 0.0, 15.0));
  int ty = int(clamp(floor(uvInit.y * 9.0), 0.0, 8.0));
  vec2 meta = stTileMeta(ty * 16 + tx);
  float csrOff = meta.x;
  int packedCounts = int(floor(meta.y + 0.5));
  int fxCount = clamp(packedCounts / 64, 0, 32);
  int solidCount = clamp(packedCounts - fxCount * 64, 0, 32);

  vec4 best = vec4(1e9, 0.0, 0.0, 0.0);
  int who = 0;
  for (int j = 0; j < 32; j++) {
    if (j >= solidCount) break;
    int i = stTileItem(csrOff, j);
    vec4 sc = stScr(i);
    vec2 off = pxP - sc.xy;
    if (dot(off, off) > sc.z * sc.z) {
      continue;
    }
    vec4 pos = stPos(i);
    vec3 rel = uHead[1].xyz - pos.xyz;
    float projT = -dot(rel, d);
    float bound = pos.w * 1.5;
    if (projT - bound >= best.x || projT + bound < 0.0) {
      continue;
    }
    if (dot(rel, rel) - projT * projT > bound * bound) {
      continue;
    }
    vec4 rx = stRx(i);
    float kind = floor(rx.w / 10.0);
    vec4 ry = stRy(i);
    vec4 rz = stRz(i);
    float invW = 1.0 / max(pos.w, 1e-4);
    vec3 ro = vec3(dot(rel, rx.xyz), dot(rel, ry.xyz), dot(rel, rz.xyz)) * invW;
    vec3 rd = vec3(dot(d, rx.xyz), dot(d, ry.xyz), dot(d, rz.xyz)) * invW;
    vec4 h;
    if (kind == BADGE) {
      h = badgeHit(ro, rd, rx.w - BADGE * 10.0);
    } else if (kind == EMOJI) {
      h = emojiHit(ro, rd, rz.w, rvReadCore(24.0), emojiFoot(sc.w, pixel, pos.w));
    } else {
      h = flakeHit(ro, rd);
    }
    if (h.x < best.x) {
      best = h;
      who = i;
    }
  }

  vec3 rest = vec3(0.0);
  vec3 emojiCol = vec3(0.0);
  float bgWeight = 1.0;
  if (best.x < 1e8) {
    vec4 rx = stRx(who);
    float kind = floor(rx.w / 10.0);
    vec4 pos = stPos(who);
    vec4 ry = stRy(who);
    vec4 rz = stRz(who);
    float invW = 1.0 / max(pos.w, 1e-4);
    vec3 rel = uHead[1].xyz + d * best.x - pos.xyz;
    vec3 q = vec3(dot(rel, rx.xyz), dot(rel, ry.xyz), dot(rel, rz.xyz)) * invW;
    float far = smoothstep(55.0, 95.0, best.x);
    if (kind == EMOJI) {
      vec4 e = shadeEmoji(rx, ry, rz, d, best.yzw, q, emojiFoot(stScr(who).w, pixel, pos.w));
      float k = e.a * (1.0 - far);
      emojiCol = e.rgb * k;
      bgWeight = 1.0 - k;
    } else {
      vec3 c = (kind == BADGE)
        ? shadeBadge(rx, ry, rz, pos.w, d, best.x, best.yzw, q, pixel)
        : shadeFlake(rx, ry, rz, d, best.yzw);
      rest = c * (1.0 - far);
      bgWeight = far;
    }
  }
  if (bgWeight > 0.0) {
    rest += backdrop(d, pixel, focal) * bgWeight;
  }

  float depth = best.x * dot(d, uHead[2].xyz);
  float fxOff = csrOff + float(solidCount);
  for (int j = 0; j < 32; j++) {
    if (j >= fxCount) break;
    int i = stTileItem(fxOff, j);
    vec4 sc = stScr(i);
    if (sc.w < depth) {
      vec2 off = pxP - sc.xy;
      if (dot(off, off) < sc.z * sc.z) {
        float what = floor(stRx(i).w / 10.0);
        if (what == LIGHT) {
          rest += drawLight(i, pxP, sc, focal);
        } else {
          rest += sparkle(i, pxP, sc);
        }
      }
    }
  }

  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  fragColor = rvFinishScene(grade(rest, uHead[0].z) + emojiCol + keepUniforms, uv);
}
