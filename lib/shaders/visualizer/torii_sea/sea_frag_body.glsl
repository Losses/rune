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
#include "../state_uniforms.glsl"
#include "../state_finish.glsl"
#include "rast_common.glsl"

#ifdef TS_MARKS_ONLY
// Exact mark SDF using precomputed roll trig & focal length.
float markAtProj(
  vec2 at,
  float z,
  float rx,
  float ry,
  float focal,
  float markSize,
  float cn,
  float sn,
  float px1,
  float key
) {
  if (z < 0.5) {
    return 0.0;
  }
  vec2 q0 = vec2(rx, ry) * (focal / max(z, 1e-3));
  vec2 q = vec2(cn * q0.x - sn * q0.y, sn * q0.x + cn * q0.y);
  float trueRad = focal * markSize / z;
  float rad = max(trueRad, px1 * 0.7);
  float tr = trueRad / rad;
  float dim = min(tr * tr, 1.0);
  vec2 off = at - q;
  float far = smoothstep(60.0, 160.0, z);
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
  float hh = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(off.y)))
           * (1.0 - smoothstep(arm, arm + px1, abs(off.x)));
  float vv = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + px1, abs(off.x)))
           * (1.0 - smoothstep(arm, arm + px1, abs(off.y)));
  return max(hh, vv) * dim;
}

vec3 seaInMarks(vec3 d, float t, vec2 at, float px1) {
  if (t >= 600.0) {
    return LIGHT_AMBIENT * 0.25;
  }
  vec2 pXZ = uHead[0].xz + d.xz * t;
  float markSize = rvReadParam(71.0);
  float focal = 1.0 / (max(uHead[1].w, 0.05) * 0.8);
  float nr = -uHead[0].w;
  float cn = cos(nr);
  float sn = sin(nr);
  float keepThresh = smoothstep(30.0, 140.0, t) * 0.85;
  float ink = 0.0;
#ifdef RV_T0
  // T0 searches only a 2x2 neighborhood; skip AABB setup so Bifrost keeps
  // 2-thread occupancy (<= 32 registers) while hoisting roll trig and focal.
  const float GAP = MARK_GAP * 1.5;
  vec2 c0 = floor(pXZ / GAP);
  for (int k = 0; k < 4; k++) {
    vec2 c = c0 + vec2(float(k & 1), float(k >> 1));
    if (tsHash(c + 0.37) <= keepThresh) {
      continue;
    }
    vec2 g = c * GAP;
    float h = seaH(g, uHead[2].w, uHead[3].w);
    vec3 rel = vec3(g.x - uHead[0].x, h - uHead[0].y, g.y - uHead[0].z);
    ink = max(
      ink,
      markAtProj(
        at,
        dot(rel, uHead[1].xyz),
        dot(rel, uHead[2].xyz),
        dot(rel, uHead[3].xyz),
        focal,
        markSize,
        cn,
        sn,
        px1,
        tsHash(c)
      )
    );
  }
#else
  // T1+ searches a 3x3 neighborhood: conservative 2D screen-space AABB
  // rejection across y in [-maxH, +maxH] skips seaH(g) on ~80-90% of cells
  // with zero false negatives.
  vec3 cam = uHead[0].xyz;
  float seaGen = uHead[2].w;
  float seaAmp = uHead[3].w;
  float maxH = abs(seaAmp) * SWELL_MAX * 1.3 + 0.02;
  vec3 u1 = uHead[1].xyz;
  vec3 u2 = uHead[2].xyz;
  vec3 u3 = uHead[3].xyz;
  float dzMax = maxH * abs(u1.y);
  const float GAP = MARK_GAP;
  vec2 c0 = floor(pXZ / GAP + 0.5);
  for (int k = 0; k < 9; k++) {
    int ji = k / 3;
    int ii = k - ji * 3;
    vec2 c = c0 + vec2(float(ii - 1), float(ji - 1));
    if (tsHash(c + 0.37) <= keepThresh) {
      continue;
    }
    vec2 g = c * GAP;
    vec3 rel0 = vec3(g.x - cam.x, -cam.y, g.y - cam.z);
    float z0 = dot(rel0, u1);
    float zMax = z0 + dzMax;
    if (zMax < 0.5) {
      continue;
    }
    float zLo = max(z0 - dzMax, 0.5);
    float zHi = max(zMax, 0.5);
    float rx0 = dot(rel0, u2);
    float ry0 = dot(rel0, u3);
    float invLo = focal / max(z0 - maxH * u1.y, 0.5);
    float invHi = focal / max(z0 + maxH * u1.y, 0.5);
    vec2 qLo0 = vec2(rx0 - maxH * u2.y, ry0 - maxH * u3.y) * invLo;
    vec2 qHi0 = vec2(rx0 + maxH * u2.y, ry0 + maxH * u3.y) * invHi;
    vec2 qLo = vec2(cn * qLo0.x - sn * qLo0.y, sn * qLo0.x + cn * qLo0.y);
    vec2 qHi = vec2(cn * qHi0.x - sn * qHi0.y, sn * qHi0.x + cn * qHi0.y);
    float maxRad = max(focal * markSize / zLo, px1 * 0.7);
    float farHi = smoothstep(60.0, 160.0, zHi);
    float maxHW = maxRad * ((farHi > 0.0) ? mix(1.6, 5.0, farHi) : 1.6) + px1;
    float maxHH = maxRad * ((zLo > 60.0) ? 0.6 : 1.6) + px1;
    if (at.x < min(qLo.x, qHi.x) - maxHW || at.x > max(qLo.x, qHi.x) + maxHW ||
        at.y < min(qLo.y, qHi.y) - maxHH || at.y > max(qLo.y, qHi.y) + maxHH) {
      continue;
    }
    float h = seaH(g, seaGen, seaAmp);
    ink = max(
      ink,
      markAtProj(
        at,
        z0 + h * u1.y,
        rx0 + h * u2.y,
        ry0 + h * u3.y,
        focal,
        markSize,
        cn,
        sn,
        px1,
        tsHash(c)
      )
    );
  }
#endif
  vec3 lightCol = uHead[63].xyz;
  vec3 waterCol = uHead[64].xyz;
  vec3 c = waterCol + lightCol * ink * 0.55 * rvReadParam(72.0) * exp(-t / 90.0);
  return mix(c, LIGHT_AMBIENT * 0.25, smoothstep(120.0, 600.0, t));
}
#else
// Lightweight pillar distance for faceted sea AO — omits unused kind, broken,
// askew, angle, and id fields from getGate/getStray/pillarNear.
float pillarGap(vec2 xz) {
  float spacing = rvReadParam(46.0);
  float jitter = rvReadParam(51.0);
  float scatter = rvReadParam(55.0);
  float through = rvReadParam(41.0);
  float lineCrooked = rvReadParam(53.0);
  float grandEvery = rvReadParam(59.0);
  float missing = rvReadParam(54.0);
  float strayReach = rvReadParam(57.0);
  float strays = rvReadParam(58.0);
  float sunkP = rvReadParam(56.0);

  float i = floor(xz.y / spacing + 0.5);
  float best = 1e9;
  for (int wi = 0; wi < 3; wi++) {
    float gx;
    float gz;
    float gsize;
    float gbase;
    float glean;
    float gturn;
    bool here;
    if (wi == 0) {
      gsize = mix(0.85, 1.5, pow(max(tsHash(vec2(i, 6.6)), 0.0), 1.3));
      gz = (i + (tsHash(vec2(i, 33.1)) - 0.5) * jitter) * spacing;
      gx = pathX(gz) + (tsHash(vec2(i, 2.2)) - 0.5) * 2.0 * scatter;
      gbase = max(-mix(0.3, 1.8, tsHash(vec2(i, 1.3))), through + 1.0 - 4.28 * gsize);
      glean = (tsHash(vec2(i, 4.8)) - 0.5) * 0.04;
      gturn = 0.0;
      if (tsHash(vec2(i, 21.3)) < lineCrooked) {
        glean = (tsHash(vec2(i, 22.1)) - 0.5) * 0.36;
        gturn = (tsHash(vec2(i, 23.4)) - 0.5) * 0.6;
      }
      bool grand = grandEvery > 0.5 && (i - grandEvery * floor(i / grandEvery)) < 0.5;
      if (grand) {
        gsize = 1.8;
        gbase = -0.6;
        gx = pathX(gz);
        glean = 0.0;
        gturn = 0.0;
      }
      here = tsHash(vec2(i, 5.3)) > missing || grand;
    } else {
      float j = 2.0 * i + float(wi) - 1.0;
      float ii = floor(j * 0.5);
      float side = (j - 2.0 * ii > 0.5) ? 1.0 : -1.0;
      float cluster = smoothstep(-0.3, 0.3, sin(ii * 0.23 + side * 2.1) * sin(ii * 0.087 + side * 0.7 + 1.0));
      here = tsHash(vec2(j, 15.3)) < strays * mix(0.15, 1.4, cluster);
      if (here) {
        gsize = mix(0.6, 1.6, tsHash(vec2(j, 16.6)));
        gz = (ii + tsHash(vec2(j, 12.7)) - 0.5) * spacing;
        float rDist = max(tsHash(vec2(j, 12.2)), 0.0);
        gx = pathX(gz) + side * (11.0 + 3.2 * gsize + strayReach * (rDist * sqrt(rDist)));
        if (tsHash(vec2(j, 19.4)) < sunkP) {
          gbase = -mix(0.3, 0.65, tsHash(vec2(j, 11.3))) * 5.6 * gsize;
        } else {
          gbase = -mix(0.2, 1.8, tsHash(vec2(j, 11.3)));
        }
        glean = (tsHash(vec2(j, 14.8)) - 0.5) * 0.6;
        if (tsHash(vec2(j, 14.1)) < 0.15) {
          glean = sign(glean) * mix(0.4, 0.7, tsHash(vec2(j, 14.3)));
        }
        gturn = (tsHash(vec2(j, 26.1)) - 0.5) * 3.2;
      }
    }
    if (!here) {
      continue;
    }
    float ya = rv_atan2(pathDx(gz), 1.0) + gturn;
    float cya = cos(ya);
    float sya = sin(ya);
    vec2 rel = xz - vec2(gx, gz);
    float qx = rel.x * cya - rel.y * sya;
    float qz = rel.x * sya + rel.y * cya;
    float shift = gbase * tan(glean);
    float r = 0.38 * gsize;
    for (int ki = 0; ki < 2; ki++) {
      float k = (ki == 0) ? -1.0 : 1.0;
      float px = (2.0 * k) * gsize - shift;
      vec2 dv = vec2(qx - px, qz);
      float d2 = dot(dv, dv);
      float lim = best + r;
      if (lim > 0.0 && d2 < lim * lim) {
        best = sqrt(d2) - r;
      }
    }
  }
  return best;
}

struct SeaHit {
  float t;
  vec3 n;
};

vec3 seaFacetNormal(vec3 pa, vec3 pb, vec3 pc) {
  vec3 n = normalize(cross(pc - pa, pb - pa));
  return (n.y < 0.0) ? -n : n;
}

float cornerHAt(vec2 k) {
  return cornerH(cornerAt(k, rvReadParam(67.0)), uHead[2].w, uHead[3].w, rvReadParam(68.0));
}

// Read uniforms directly (rematerializable on Bifrost) and keep only the 4
// scalar corner heights live across the DDA loop to stay at 0:0 register spills.
SeaHit seaHit(vec3 d, float tStop) {
  SeaHit h;
  h.t = 1e9;
  h.n = vec3(0.0, 1.0, 0.0);
  float t0 = max((uHead[0].y - seaTop(uHead[3].w, rvReadParam(68.0))) / -d.y, 0.0);
  float t1 = min((uHead[0].y - seaBottom(uHead[3].w, rvReadParam(68.0))) / -d.y, tStop);
  if (t0 > t1) {
    return h;
  }
  float fs = rvReadParam(67.0);
  vec2 uv0 = gridUv(uHead[0].xz + d.xz * t0, fs);
  float dv = d.z / (fs * ROOT3 * 0.5);
  vec2 duv = vec2(d.x / fs - 0.5 * dv, dv);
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

  float h00 = cornerHAt(cell);
  float h10 = cornerHAt(cell + vec2(1.0, 0.0));
  float h01 = cornerHAt(cell + vec2(0.0, 1.0));
  float h11 = cornerHAt(cell + vec2(1.0, 1.0));

  for (int k = 0; k < WALK; k++) {
    if (k >= walkLimit(rvReadCore(24.0))) break;
    float s = rvReadParam(67.0);
    vec2 a00 = cornerAt(cell, s);
    float e01x = 0.5 * s;
    float e01z = s * ROOT3 * 0.5;
    vec3 c00 = vec3(a00.x, h00, a00.y);
    vec3 c10 = vec3(a00.x + s, h10, a00.y);
    vec3 c01 = vec3(a00.x + e01x, h01, a00.y + e01z);
    vec3 c11 = vec3(a00.x + s + e01x, h11, a00.y + e01z);
    for (int wi = 0; wi < 2; wi++) {
      vec3 pa = (wi > 0) ? c11 : c00;
      vec3 fn = seaFacetNormal(pa, c10, c01);
      float dn = dot(d, fn);
      if (dn < -1e-6) {
        vec3 centre = (pa + c10 + c01) * (1.0 / 3.0);
        float t = dot(centre - uHead[0].xyz, fn) / dn;
        vec2 q = gridUv(uHead[0].xz + d.xz * t, s) - cell;
        float sumQ = q.x + q.y;
        bool inQuad = q.x >= -1e-3 && q.y >= -1e-3 && q.x <= 1.001 && q.y <= 1.001;
        bool inside = inQuad && (wi > 0 ? (sumQ >= 0.999) : (sumQ <= 1.001));
        if (inside && t >= t0 - 0.01 && t < h.t) {
          h.t = t;
          h.n = fn;
        }
      }
    }
    if (h.t < 1e8 || k + 1 >= walkLimit(rvReadCore(24.0)) || min(nextT.x, nextT.y) > t1) {
      break;
    }
    if (nextT.x < nextT.y) {
      cell.x += stepDir.x;
      nextT.x += gap.x;
      if (stepDir.x > 0.0) {
        h00 = h10;
        h01 = h11;
        h10 = cornerHAt(cell + vec2(1.0, 0.0));
        h11 = cornerHAt(cell + vec2(1.0, 1.0));
      } else {
        h10 = h00;
        h11 = h01;
        h00 = cornerHAt(cell);
        h01 = cornerHAt(cell + vec2(0.0, 1.0));
      }
    } else {
      cell.y += stepDir.y;
      nextT.y += gap.y;
      if (stepDir.y > 0.0) {
        h00 = h01;
        h10 = h11;
        h01 = cornerHAt(cell + vec2(0.0, 1.0));
        h11 = cornerHAt(cell + vec2(1.0, 1.0));
      } else {
        h01 = h00;
        h11 = h10;
        h00 = cornerHAt(cell);
        h10 = cornerHAt(cell + vec2(1.0, 0.0));
      }
    }
  }
  return h;
}

vec3 swellNormal(vec2 xz, float e, float seaGen, float seaAmp) {
  float hx = seaH(xz + vec2(e, 0.0), seaGen, seaAmp) - seaH(xz - vec2(e, 0.0), seaGen, seaAmp);
  float hz = seaH(xz + vec2(0.0, e), seaGen, seaAmp) - seaH(xz - vec2(0.0, e), seaGen, seaAmp);
  return normalize(vec3(-hx / (2.0 * e), 1.0, -hz / (2.0 * e)));
}

vec3 shadeSea(vec3 p, vec3 d, float dist, float pixel, vec3 facN, float facetSize) {
  float across = dist * pixel / max(-d.y, 0.01);
  float far = smoothstep(0.08, 0.35, across / max(facetSize, 1e-4));
  vec3 n = facN;
  if (far > 0.0) {
    vec3 sn = swellNormal(p.xz, clamp(0.5 * across, 0.05 + dist * 0.002, 40.0), uHead[2].w, uHead[3].w);
    n = (far >= 1.0) ? sn : normalize(mix(facN, sn, far));
  }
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
  float negDy = max(-d.y, 1e-4);
  vec3 dSea = vec3(d.x, -negDy, d.z);
#ifdef TS_MARKS_ONLY
  float camY = uHead[0].y;
  float maxH = abs(uHead[3].w) * SWELL_MAX * 1.3 + 0.02;
  if (camY - maxH >= 600.0 * negDy) {
    col = LIGHT_AMBIENT * 0.25;
  } else {
    float tSea = camY / negDy;
    for (int k = 0; k < 3; k++) {
      tSea = (camY - seaH((uHead[0].xyz + dSea * tSea).xz, uHead[2].w, uHead[3].w)) / negDy;
    }
    col = seaInMarks(dSea, tSea, pxP, invH);
  }
#else
  float facetSize = rvReadParam(67.0);
  float facetRough = rvReadParam(68.0);
  float pixel = max(uHead[1].w, 0.05) * 0.8 * invH;
  SeaHit sh = seaHit(dSea, 0.35 * facetSize * max(negDy, 0.01) / max(pixel, 1e-6));
  float tSea = sh.t;
  vec3 facN = sh.n;
  if (tSea > 1e8) {
    tSea = uHead[0].y / negDy;
    for (int k = 0; k < 3; k++) {
      Facet fac = facetAt((uHead[0].xyz + dSea * tSea).xz, facetSize, uHead[2].w, uHead[3].w, facetRough);
      facN = fac.n;
      float dn = dot(dSea, facN);
      if (dn < -1e-5) {
        tSea = dot(fac.centre - uHead[0].xyz, facN) / dn;
      }
    }
    tSea = max(tSea, max((uHead[0].y - seaTop(uHead[3].w, facetRough)) / negDy, 0.0));
  }
  col = shadeSea(uHead[0].xyz + dSea * tSea, dSea, tSea, pixel, facN, facetSize);
#endif

  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uvInit);
}
