#define RV_NO_STATE 1
#ifndef TS_MARKS_ONLY
#define TS_NEEDS_GATES 1
#endif
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

vec3 sky(vec3 d) {
  float quality = rvReadCore(24.0);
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
    int dropOct = int(clamp(floor((1.0 - quality) * 4.0 + 0.5), 0.0, 3.0));
    float n = rv_fbm(uv * 1.3, 5 - dropOct);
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

#ifdef TS_MARKS_ONLY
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
#else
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
    float r = 0.38 * g.size;
    for (int ki = 0; ki < 2; ki++) {
      float k = (ki == 0) ? -1.0 : 1.0;
      float px = (2.0 * k) * g.size - shift;
      vec2 dv = vec2(qx - px, qz);
      float d2 = dot(dv, dv);
      float lim = best.x + r;
      if (lim > 0.0 && d2 < lim * lim) {
        float gap = sqrt(d2) - r;
        best = vec3(gap, atan(dv.y, dv.x), i * 2.0 + k + w * 0.33);
      }
    }
  }
  return best;
}

float pillarGap(vec2 xz) {
  return pillarNear(xz).x;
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
#endif

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 d = tsViewDir(pxP);

  vec3 col;
  float invH = invSize.y;
#ifdef TS_MARKS_ONLY
  if (d.y < -1e-4) {
    float tSea = -uHead[0].y / d.y;
    for (int k = 0; k < 3; k++) {
      tSea = (uHead[0].y - seaH((uHead[0].xyz + d * tSea).xz, uHead[2].w, uHead[3].w)) / -d.y;
    }
    col = seaInMarks(d, tSea, pxP, invH);
  } else {
    col = sky(d);
  }
#else
  if (d.y < -1e-4) {
    float facetSize = rvReadParam(67.0);
    float facetRough = rvReadParam(68.0);
    float pixel = max(uHead[1].w, 0.05) * 0.8 * invH;
    SeaHit sh = seaHit(uHead[0].xyz, d, 0.35 * facetSize * max(-d.y, 0.01) / max(pixel, 1e-6), facetSize, uHead[2].w, uHead[3].w, facetRough, rvReadCore(24.0));
    float tSea = sh.t;
    Facet fac = sh.fac;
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
    col = shadeSea(uHead[0].xyz + d * tSea, d, tSea, pixel, fac);
  } else {
    col = sky(d);
  }
#endif

  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uvInit);
}
