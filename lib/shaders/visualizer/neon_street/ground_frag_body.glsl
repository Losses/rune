#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;
#ifndef NS_GROUND_NO_MRT
layout(location = 1) out vec4 fragDepth;
#endif

#if defined(RV_T0)
#define NS_PUDDLE_OCTAVES 2
#define NS_PUDDLE_REM 0.5304
#define NS_SHEEN_ROWS 4
#define NS_SHEEN_STRINGS 2
#elif defined(RV_T1)
#define NS_PUDDLE_OCTAVES 2
#define NS_PUDDLE_REM 0.5304
#define NS_SHEEN_ROWS 5
#define NS_SHEEN_STRINGS 3
#else
#define NS_PUDDLE_OCTAVES 4
#define NS_PUDDLE_REM 0.6630
#define NS_SHEEN_ROWS 12
#define NS_SHEEN_STRINGS 7
#endif

in vec3 vRayDir;
flat in float vPix;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uState;
#include "../state_helpers.glsl"
#include "rast_common.glsl"

float nsPuddleSmoothstep(vec2 p, float lo, float hi) {
  float sum = 0.0;
  float amp = 0.5;
  float rem = NS_PUDDLE_REM;
  vec2 q = p;
  for (int i = 0; i < NS_PUDDLE_OCTAVES; i++) {
    sum += amp * rv_noise(q);
    rem -= amp * 0.7072;
    if (sum + rem <= lo) return 0.0;
    if (sum - rem >= hi) return 1.0;
    q = q * 2.03 + vec2(17.1, 9.3);
    amp *= 0.5;
  }
  return smoothstep(lo, hi, sum);
}

vec3 nsSky(vec3 d, float quality) {
  float up = d.y;
  vec3 c = mix(vec3(0.06, 0.047, 0.038), vec3(0.007, 0.009, 0.016), smoothstep(-0.02, 0.5, up));
  if (up < 0.0 || up >= 0.6) return c;
  vec2 q = d.xz / max(up, 0.05);
  int octaves = (quality < 0.25) ? 2 : ((quality < 0.75) ? 3 : 4);
  float cloud = smoothstep(-0.1, 0.5, rv_fbm(q * 0.25 + vec2(uTimeInfo.z * 0.01, 0.0), octaves));
  c += vec3(0.05, 0.04, 0.032) * cloud * smoothstep(0.6, 0.05, up) * step(0.0, up);
  return c;
}

vec4 nsPaving(vec3 p, float n, float aa) {
  float ax = abs(p.x);
  float far = smoothstep(0.01, 0.06, aa);
  if (ax > ROAD && ax < ROAD + 0.24) {
    float fr = 1.0 - rv_band(ax, ROAD + 0.025, ROAD + 0.215, aa);
    if (far >= 0.999) {
      return vec4(mix(vec3(0.11, 0.105, 0.1), vec3(0.2, 0.19, 0.18), fr), 0.0);
    }
    float slot = rv_band(fract(p.z / 0.035), 0.25, 0.75, aa / 0.035);
    vec3 steel = mix(vec3(0.11, 0.105, 0.1), vec3(0.012), slot * (1.0 - far) * 0.85);
    return vec4(mix(steel, vec3(0.2, 0.19, 0.18), fr), 0.0);
  }
  if (p.x > 1.55 && p.x < 1.85) {
    if (far >= 0.999) {
      return vec4(vec3(0.62, 0.45, 0.04) * 0.85, 0.0);
    }
    float tile = smoothstep(0.004, 0.01 + aa, min(abs(fract(p.z / 0.3) - 0.5), 0.5 - abs(p.x - 1.7) / 0.3) * 0.3);
    bool warn = nsCrossing(n + 1.0) && p.z > (n + 1.0) * UNIT - 0.9;
    float bump;
    if (warn) {
      vec2 q = fract(vec2(p.x - 1.55, p.z) / 0.06) - 0.5;
      bump = smoothstep(0.32, 0.22, length(q));
    } else {
      bump = rv_band(fract((p.x - 1.55) / 0.075), 0.3, 0.7, aa / 0.075);
    }
    vec3 yellow = vec3(0.62, 0.45, 0.04) * (0.85 + 0.25 * bump * (1.0 - far));
    return vec4(mix(vec3(0.08, 0.06, 0.02), yellow, mix(tile, 1.0, far)), 0.0);
  }
  if (nsH21(vec2(n, 3.3)) < 0.4) {
    vec2 c = vec2((nsH21(vec2(n, 4.4)) - 0.5) * 2.4, n * UNIT + 1.0 + 2.5 * nsH21(vec2(n, 5.5)));
    vec2 dc = p.xz - c;
    float r2 = dot(dc, dc);
    if (r2 < 0.33 * 0.33) {
      float r = sqrt(r2);
      vec2 q = dc / 0.05;
      float grip = step(0.5, fract(q.x + 0.5 * floor(q.y))) * rv_band(r, 0.0, 0.25, aa);
      float ring = rv_band(r, 0.26, 0.3, aa);
      vec3 iron = vec3(0.1, 0.095, 0.09) * (1.0 + 0.6 * grip * (1.0 - far)) + vec3(0.08) * ring;
      return vec4(mix(vec3(0.03), iron, smoothstep(0.33, 0.32 - aa, r)), 0.0);
    }
  }
  float row = floor(p.x / 0.1);
  float shift = 0.5 * step(0.25, fract(row * 0.5));
  float zz = p.z / 0.2 + shift;
  float bi = floor(zz);
  vec2 f = vec2(fract(zz) * 0.2, (p.x / 0.1 - row) * 0.1);
  float joint = smoothstep(0.003, 0.009 + aa, min(min(f.x, 0.2 - f.x), min(f.y, 0.1 - f.y)));
  vec2 c = vec2((row + 0.5) * 0.1, (bi + 0.5 - shift) * 0.2);
  float hv = nsH21(vec2(bi, row));
  vec3 block = vec3(0.24, 0.215, 0.19) * (0.94 + 0.1 * hv);
  if (ax > ROAD) {
    vec2 t = abs(fract(p.xz / 0.3) - 0.5) * 0.3;
    float m = smoothstep(0.0, 0.01 + aa, 0.15 - max(t.x, t.y));
    vec3 tile = vec3(0.15, 0.145, 0.14) * (0.95 + 0.1 * nsH21(floor(p.xz / 0.3)));
    return vec4(mix(mix(vec3(0.05), tile, m), tile * 0.9, far), 0.0);
  }
  float zb = c.y - 2.0 * UNIT * floor(c.y / (2.0 * UNIT));
  if (zb < 1.4) {
    float d = abs(c.x) / 1.3 + abs(zb - 0.7) / 0.7;
    block = vec3(0.4, 0.37, 0.32) * (0.96 + 0.06 * hv);
    if (d < 1.0 && d > 0.55) block = vec3(0.3, 0.14, 0.1);
    else if (d <= 0.3) block = vec3(0.46, 0.34, 0.13);
  }
  vec3 col = mix(vec3(0.05, 0.045, 0.04), block, joint);
  return vec4(mix(col, block * 0.88, far), hv + row * 0.37);
}

vec3 nsShopSpill(vec3 p, float stDistrict, float stRow0) {
  vec3 e = vec3(0.0);
  float n0 = floor(p.z / UNIT);
  for (int ii = -1; ii <= 1; ii++) {
    float n = n0 + float(ii);
    if (nsCrossing(n)) continue;
    float outD = max(max(n * UNIT + 0.3 - p.z, p.z - (n * UNIT + UNIT - 0.3)), 0.0);
    for (int k = 0; k < 2; k++) {
      float s = float(k) * 2.0 - 1.0;
      float maxDx = 5.7 - s * p.x;
      if (maxDx < 0.0 || outD >= 0.2 + 0.6 * maxDx) continue;
      vec4 sw = nsShopWallCached(n, s, stRow0, stDistrict);
      float dx = sw.w - s * p.x;
      if (dx < 0.0) continue;
      float side = 1.0 - smoothstep(0.0, 0.2 + 0.6 * dx, outD);
      if (side > 1e-4) {
        e += sw.rgb * side / (1.0 + 0.3 * dx * dx);
      }
    }
  }
  return e;
}

vec3 nsGroundLight(vec3 p, float stDistrict, vec4 stHero, float stRow0, float stM0Base) {
  return rvReadParam(30.0) * vec3(0.9, 0.95, 1.1) + nsShopSpill(p, stDistrict, stRow0) * rvReadParam(37.0) + nsLanternLight(p, stM0Base) * 0.5 + nsHeroLight(p, stHero);
}

struct Blur {
  vec3 o;
  vec3 r;
  float invAcross;
  float invUp;
  float invRx;
  float invRz;
};

float nsFacingZ(Blur b, float plane, float x0, float x1, float y0, float y1) {
  float t = (plane - b.o.z) * b.invRz;
  if (t <= 0.05) return 0.0;
  float invT = 1.0 / t;
  float hx = b.o.x + b.r.x * t;
  float hy = b.o.y + b.r.y * t;
  float qx = (hx - clamp(hx, min(x0, x1), max(x0, x1))) * invT * b.invAcross;
  float qy = (hy - clamp(hy, y0, y1)) * invT * b.invUp;
  float d2 = qx * qx + qy * qy;
  if (d2 >= 9.210341) return 0.0;
  float cover = min(abs(x1 - x0) * invT * b.invAcross * (1.0 / 1.8), 1.0);
  return exp(-d2) * cover;
}

float nsFacingX(Blur b, float plane, float z0, float z1, float y0, float y1) {
  float t = (plane - b.o.x) * b.invRx;
  if (t <= 0.05) return 0.0;
  float invT = 1.0 / t;
  float hz = b.o.z + b.r.z * t;
  float hy = b.o.y + b.r.y * t;
  float qx = (hz - clamp(hz, z0, z1)) * invT * b.invAcross;
  float qy = (hy - clamp(hy, y0, y1)) * invT * b.invUp;
  float d2 = qx * qx + qy * qy;
  if (d2 >= 9.210341) return 0.0;
  return exp(-d2);
}

vec3 nsStreetSheen(vec3 p, vec3 v, vec3 n, float rough, float stRow0, float stM0Base, float stDistrict, float stDark, vec4 stHero) {
  vec3 r = reflect(-v, n);
  if (r.y <= 0.0) return vec3(0.0);
  float across = 0.006 + 0.09 * rough;
  float up = 0.02 + 0.7 * rough;
  Blur b;
  b.o = p;
  b.r = r;
  b.invAcross = 1.0 / across;
  b.invUp = 1.0 / up;
  b.invRx = (abs(r.x) > 1e-12) ? (1.0 / r.x) : 0.0;
  b.invRz = (abs(r.z) > 1e-12) ? (1.0 / r.z) : 0.0;

  float f1 = max(1.0 - max(dot(n, v), 0.0), 1e-6);
  float f2 = f1 * f1;
  float fresnel = 0.02 + 0.98 * (f2 * f2 * f1);
  vec3 e = vec3(0.0);

  float z0 = p.z - UNIT;
  float z1 = p.z + r.z / max(r.y, 0.04) * 14.0 + UNIT;
  float zMin = min(z0, z1);
  float zMax = max(z0, z1);
  float cutAcross = 3.035 * across;
#if defined(RV_T0) || defined(RV_T1)
  float first = floor(zMin / UNIT);
  float last = floor(zMax / UNIT);
  if (r.z >= cutAcross) {
    first = max(first, floor(p.z / UNIT));
    last = min(last, first + float(NS_SHEEN_ROWS - 1));
  } else if (r.z <= -cutAcross) {
    last = min(last, floor(p.z / UNIT));
    first = max(first, last - float(NS_SHEEN_ROWS - 1));
  } else {
    last = min(last, first + float(NS_SHEEN_ROWS - 1));
  }
  float zMinFade = max(zMin, first * UNIT);
  float zMaxFade = min(zMax, (last + 1.0) * UNIT);
#else
  float first = floor(zMin / UNIT);
  float last = min(floor(zMax / UNIT), first + 11.0);

  if (r.z >= cutAcross) {
    first = max(first, floor(p.z / UNIT));
  } else if (r.z <= -cutAcross) {
    last = min(last, floor(p.z / UNIT));
  }
  float zMinFade = zMin;
  float zMaxFade = zMax;
#endif

  bool wallL = (b.invRx != 0.0) && (max((-HALF - p.x) * b.invRx, (-5.7 - p.x) * b.invRx) > 0.05);
  bool wallR = (b.invRx != 0.0) && (max((HALF - p.x) * b.invRx, (5.7 - p.x) * b.invRx) > 0.05);
  bool signL = (b.invRz != 0.0) && !((-p.x <= 2.13) && (-r.x <= -cutAcross));
  bool signR = (b.invRz != 0.0) && !((p.x <= 2.13) && (r.x <= -cutAcross));

  if (wallL || wallR || signL || signR) {
    for (int nni = 0; nni < NS_SHEEN_ROWS; nni++) {
      float nn = first + float(nni);
      if (nn > last) break;
      if (nsCrossing(nn)) continue;
      float mid = nn * UNIT + 0.5 * UNIT;
      float fade = sat((mid - zMinFade) / UNIT + 0.5) * sat((zMaxFade - mid) / UNIT + 0.5);
      vec3 row = vec3(0.0);
      for (int k = 0; k < 2; k++) {
        bool doWall = (k == 0) ? wallL : wallR;
        bool doSign = (k == 0) ? signL : signR;
        if (!doWall && !doSign) continue;
        float s = float(k) * 2.0 - 1.0;
        vec4 sw = nsShopWallCached(nn, s, stRow0, stDistrict);
        float w = sw.w;
        if (doWall && (sw.r + sw.g + sw.b) > 0.0) {
          float window = nsFacingX(b, s * w, nn * UNIT + 0.3, nn * UNIT + UNIT - 0.3, 0.2, 2.4);
          if (window > 1e-4) {
            row += sw.rgb * 0.8 * window;
          }
        }
        if (doSign) {
          vec4 sg = nsSignGeomCached(nn, s, stRow0, stHero);
          if (sg.y > 0.0) {
            float x0 = s * (w - 0.12);
            float seen = nsFacingZ(b, sg.x, x0, x0 - s * sg.y, sg.z, sg.w);
            if (seen > 1e-4) {
              row += nsSignColCached(nn, s, stRow0, stDistrict, stDark) * 0.8 * seen;
            }
          }
        }
      }
      e += row * fade;
    }
  }

  if (b.invRz != 0.0) {
    float m0 = floor((zMin - 2.1) / (2.0 * UNIT));
#if defined(RV_T0) || defined(RV_T1)
    if (r.z > 0.0) {
      m0 = max(m0, floor((p.z + 0.05 * r.z - 2.1) / (2.0 * UNIT)) + 1.0);
    }
    float mLast = m0 + float(NS_SHEEN_STRINGS - 1);
#else
    float mLast = m0 + 6.0;
    if (r.z > 0.0) {
      m0 = max(m0, floor((p.z + 0.05 * r.z - 2.1) / (2.0 * UNIT)) + 1.0);
    }
#endif
    for (int mi = 0; mi < NS_SHEEN_STRINGS; mi++) {
      float m = m0 + float(mi);
      if (m > mLast) break;
      float sz = nsStringZ(m);
      if (sz >= zMax + UNIT) break;
      if ((sz - p.z) * b.invRz <= 0.05) continue;
      vec4 st = nsStringCached(m, stM0Base);
      if (st.w >= 0.0) {
        float y = st.w - 0.79;
        float seen = nsFacingZ(b, sz, -HALF, HALF, y - 0.25, y + 0.25);
        if (seen > 1e-4) {
          e += st.rgb * 0.45 * seen;
        }
      }
    }
  }
  return e * fresnel;
}

void nsGround(vec3 p, float aa, vec4 stHero, out vec3 albedoOut, out vec3 infoOut) {
  float ax = abs(p.x);
  float n = floor(p.z / UNIT);
  vec3 albedo;
  float bw = 0.0;
  if (!nsCrossing(n) && ax < nsWallX(n, (p.x > 0.0) ? 1.0 : -1.0)) {
    vec4 b = nsPaving(p, n, aa);
    albedo = b.rgb;
    bw = b.w;
    if (nsHeroRow(n, stHero) && stHero.x == HERO_SIGNAL && ax < ROAD) {
      albedo = mix(albedo, vec3(0.55), rv_band(fract(p.x / 0.9), 0.0, 0.5, aa / 0.9) * rv_band(p.z - n * UNIT, 1.7, 4.1, aa));
    }
  } else {
    albedo = vec3(0.045, 0.045, 0.05);
    float zl = p.z - n * UNIT;
    if (ax < HALF) {
      float stripe = rv_band(fract(p.x / 0.9), 0.0, 0.5, aa / 0.9) * rv_band(zl, 0.7, 3.8, aa);
      albedo = mix(albedo, vec3(0.55), stripe);
    } else {
      albedo = mix(albedo, vec3(0.5, 0.42, 0.1), rv_band(zl, 2.2, 2.3, aa) * step(0.5, fract(p.x / 3.0)));
    }
  }
  float puddlesP = rvReadParam(35.0);
  float puddle = 0.0;
  if (puddlesP > 0.0) {
    float bias = puddlesP * 0.25 - 0.2;
    puddle = nsPuddleSmoothstep(p.xz * 0.3 + vec2(3.1, 7.7), 0.08 - bias, 0.2 - bias);
  }
  albedo *= 1.0 - 0.6 * puddle;
  float wet = mix(0.35 * rvReadParam(34.0), 0.8, puddle);
  vec2 tilt = vec2(0.0);
  if (wet > 0.4) {
    if (puddle < 1.0 && bw >= 0.001) {
      tilt = (vec2(nsH21(vec2(bw, 1.3)), nsH21(vec2(bw, 7.1))) - 0.5) * 0.06 * (1.0 - smoothstep(0.01, 0.05, aa));
    }
#ifdef RV_T0
    tilt *= (1.0 - puddle);
#else
    if (puddle > 0.0) {
      vec2 ripple = vec2(rv_noise(p.xz * 6.0 + uTimeInfo.z * 0.7), rv_noise(p.zx * 6.0 - uTimeInfo.z * 0.6)) * 0.008;
      tilt = (puddle < 1.0) ? mix(tilt, ripple, puddle) : ripple;
    }
#endif
  }
  albedoOut = albedo;
  infoOut = vec3(tilt, wet);
}

void main() {
  vec3 o = uHead[0].xyz;
  vec3 d = vRayDir;
  float len = length(d);
  vec3 dn = d / len;

  float tg = (d.y < 0.0) ? (-o.y / d.y) : FAR;
  vec3 col;
  float tmax;
  if (d.y < 0.0 && tg <= FAR) {
    tmax = tg;
    vec3 p = o + d * tg;
    float dist = tg * len;
    vec3 gAlb;
    vec3 gInfo;
    nsGround(p, dist * vPix / max(-dn.y, 0.04), uHead[5], gAlb, gInfo);
    col = gAlb * nsGroundLight(p, uHead[3].w, uHead[5], uHead[4].z, uHead[4].w) * (1.0 - rvReadParam(38.0) * gInfo.z);
    float puddle = smoothstep(0.4, 0.8, gInfo.z);
    if (puddle > 0.0) {
      float rough = rvReadParam(39.0) * (1.0 - 0.6 * puddle);
      vec3 normal = normalize(vec3(gInfo.x, 1.0, gInfo.y));
      col += nsStreetSheen(p, -dn, normal, rough, uHead[4].z, uHead[4].w, uHead[3].w, uHead[3].y, uHead[5]) * (puddle * gInfo.z * rvReadParam(36.0));
    }
    col = nsFogged(col, dist, dn);
  } else {
    tmax = FAR;
    col = nsSky(dn, rvReadCore(24.0));
  }

  float keepUniforms = (uSize.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvEncodeHdr(col + keepUniforms);
#ifndef NS_GROUND_NO_MRT
  fragDepth = vec4(nsEncodeLogDepth(tmax * len), 0.0, 0.0, 1.0);
#endif
}
