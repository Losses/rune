#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#ifndef TS_MARKS_ONLY
uniform sampler2D uPillars;
uniform vec4 uPillarGrid; // (spacing, i_min, row_count, 0)
#endif
#include "../state_uniforms.glsl"
#include "../state_finish.glsl"
#include "rast_common.glsl"

#ifdef TS_SEA_MESH
in vec3 vWorldPos;
flat in vec3 vFacN;
#endif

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
  // Half-res rendering (uTierInfo.z < 0.75): tighten minimum radius, arm floor,
  // and AA feather so 0.5x sea marks do not double in screen thickness before 2x
  // upscaling while preserving >= 0.5 coverage at half-pixel offsets. Native 1.0x
  // rendering on any tier keeps standard filtering.
  bool halfRes = uTierInfo.z < 0.75;
  float pxAa = halfRes ? (px1 * 0.65) : px1;
  float rad = max(trueRad, px1 * (halfRes ? 0.45 : 0.7));
  float tr = trueRad / rad;
  float dim = min(tr * tr, 1.0);
  vec2 off = at - q;
  float far = smoothstep(60.0, 160.0, z);
  if (far > 0.0) {
    float halfW = rad * mix(1.6, 5.0, far);
    if (abs(off.x) > halfW + pxAa || abs(off.y) > rad * 0.6 + pxAa) {
      return 0.0;
    }
    float cell = floor((off.x + halfW) / (2.0 * halfW) * 4.0);
    bool on = tsHash(vec2(key, cell)) > 0.35;
    float ink = 1.0 - smoothstep(rad * 0.5, rad * 0.5 + pxAa, abs(off.y));
    return ink * (on ? 1.0 : 0.0) * mix(dim, 0.6, far);
  }
  float arm = rad * 1.6;
  float thin = max(rad * 0.4, px1 * (halfRes ? 0.36 : 0.6));
  float hh = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + pxAa, abs(off.y)))
           * (1.0 - smoothstep(arm, arm + pxAa, abs(off.x)));
  float vv = (1.0 - smoothstep(thin * 0.5, thin * 0.5 + pxAa, abs(off.x)))
           * (1.0 - smoothstep(arm, arm + pxAa, abs(off.y)));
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
#ifdef RV_LITE
  // T0/T1 search a 2x2 neighborhood without AABB setup so Bifrost keeps
  // 2-thread occupancy (<= 32 registers) while hoisting roll trig and focal.
  // Keep GAP equal to MARK_GAP (1.6 m) so T0/T1 sea marks align 1:1 with T2/T3.
  const float GAP = MARK_GAP;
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
// Lossless O(1) pillar distance lookup from CPU-precomputed world-space circles
// (`6 x 128` RGBA32F texture, active pillars compacted at the front of each row).
float pillarGap(vec2 xz) {
  int rowIdx = int(floor(xz.y / max(uPillarGrid.x, 1e-4) + 0.5)) - int(uPillarGrid.y);
  if (rowIdx < 0 || rowIdx >= int(uPillarGrid.z)) {
    return 1e9;
  }
  float best = 1e9;
  for (int p = 0; p < 6; p++) {
    vec4 c = texelFetch(uPillars, ivec2(p, rowIdx), 0);
    if (c.z <= 0.0) {
      break;
    }
    vec2 dv = xz - c.xy;
    float d2 = dot(dv, dv);
    float lim = best + c.z;
    if (lim > 0.0 && d2 < lim * lim) {
      best = sqrt(d2) - c.z;
    }
  }
  return best;
}

#ifdef RV_LITE
// T1 visual-preserving 3-tap forward difference normal (25% fewer seaH calls on far sea).
vec3 swellNormal(vec2 xz, float e, float seaGen, float seaAmp) {
  float h0 = seaH(xz, seaGen, seaAmp);
  float hx = seaH(xz + vec2(e, 0.0), seaGen, seaAmp) - h0;
  float hz = seaH(xz + vec2(0.0, e), seaGen, seaAmp) - h0;
  return normalize(vec3(-hx / e, 1.0, -hz / e));
}
#else
// T2/T3 lossless 4-tap central difference normal.
vec3 swellNormal(vec2 xz, float e, float seaGen, float seaAmp) {
  float hx = seaH(xz + vec2(e, 0.0), seaGen, seaAmp) - seaH(xz - vec2(e, 0.0), seaGen, seaAmp);
  float hz = seaH(xz + vec2(0.0, e), seaGen, seaAmp) - seaH(xz - vec2(0.0, e), seaGen, seaAmp);
  return normalize(vec3(-hx / (2.0 * e), 1.0, -hz / (2.0 * e)));
}
#endif

vec3 shadeSeaLit(vec2 xz, vec3 n) {
  vec3 albedo = vec3(0.02, 0.08, 0.15);
  float key = max(dot(n, LIGHT_SUN), 0.0);
  vec3 c = albedo * (LIGHT_SUN_COLOUR * key * 0.9 + LIGHT_AMBIENT * (0.55 + 0.45 * n.y));
  c *= mix(0.7, 1.0, smoothstep(0.0, 1.4, pillarGap(xz)));
  return c;
}

#ifdef TS_SEA_MESH
vec3 shadeSea(vec3 p, vec3 d, float dist, float pixel, vec3 facN, float facetSize) {
  float across = dist * pixel / max(-d.y, 0.01);
  float far = smoothstep(0.08, 0.35, across / max(facetSize, 1e-4));
  vec3 n = facN;
  if (far > 0.0) {
    vec3 sn = swellNormal(p.xz, clamp(0.5 * across, 0.05 + dist * 0.002, 40.0), uHead[2].w, uHead[3].w);
    n = (far >= 1.0) ? sn : normalize(mix(facN, sn, far));
  }
  return shadeSeaLit(p.xz, n);
}
#endif
#endif

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  vec3 col;

#ifdef TS_SEA_MESH
  vec3 rel = vWorldPos - uHead[0].xyz;
  float dist = length(rel);
  vec3 d = rel / max(dist, 1e-5);
  float pixel = max(uHead[1].w, 0.05) * 0.8 * invSize.y;
  float facetSize = rvReadParam(67.0);
  col = shadeSea(vWorldPos, d, dist, pixel, vFacN, facetSize);
#else
  vec2 pxP = vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 d = tsViewDir(pxP);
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
#ifdef RV_LITE
    tSea = (camY - seaH((uHead[0].xyz + dSea * tSea).xz, uHead[2].w, uHead[3].w)) / negDy;
#else
    for (int k = 0; k < 3; k++) {
      tSea = (camY - seaH((uHead[0].xyz + dSea * tSea).xz, uHead[2].w, uHead[3].w)) / negDy;
    }
#endif
    col = seaInMarks(dSea, tSea, pxP, invH);
  }
#else
  // Far-sea fallback pass at z_ndc = 1.0 (Early-Z skips all hardware sea mesh pixels).
  // Every pixel reaching this pass is beyond the faceted blend distance (far >= 1.0).
  float facetRough = rvReadParam(68.0);
  float pixel = max(uHead[1].w, 0.05) * 0.8 * invH;
  float camY = uHead[0].y;
  float tSea = camY / negDy;
#ifdef RV_LITE
  tSea = (camY - seaH((uHead[0].xyz + dSea * tSea).xz, uHead[2].w, uHead[3].w)) / negDy;
#else
  for (int k = 0; k < 2; k++) {
    tSea = (camY - seaH((uHead[0].xyz + dSea * tSea).xz, uHead[2].w, uHead[3].w)) / negDy;
  }
#endif
  tSea = max(tSea, max((camY - seaTop(uHead[3].w, facetRough)) / negDy, 0.0));
  vec3 p = uHead[0].xyz + dSea * tSea;
  float across = tSea * pixel / max(negDy, 0.01);
  vec3 sn = swellNormal(p.xz, clamp(0.5 * across, 0.05 + tSea * 0.002, 40.0), uHead[2].w, uHead[3].w);
  col = shadeSeaLit(p.xz, sn);
#endif
#endif

  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(col + keepUniforms, uvInit);
}
