// Shared projection, camera, haze, rod glow, dust, and log-depth helpers for
// hardware-rasterized Growth passes.
// Included by growth/*.vert and growth/*.frag after `prelude.glsl` and `state_helpers.glsl`.

const vec3 CELL = vec3(1.6, 0.9, 1.6);
const float GR_Z_NEAR = 0.2;
const float GR_Z_FAR = 512.0;
const float GR_PROJ_A = (GR_Z_FAR + GR_Z_NEAR) / (GR_Z_FAR - GR_Z_NEAR);
const float GR_PROJ_B = -2.0 * GR_Z_FAR * GR_Z_NEAR / (GR_Z_FAR - GR_Z_NEAR);

vec3 grCamPos() { return uHead[0].xyz; }
float grRoll() { return uHead[0].w; }
vec3 grLook() { return uHead[1].xyz; }
float grLens() { return uHead[1].w; }
float grDeep() { return uHead[2].y; }
float grTop() { return uHead[2].w; }
float grAzimuth() { return uHead[3].z; }
float grRod() { return uHead[4].x; }

#define grThemeV3(k) uHead[5 + (k)].xyz

#ifdef RV_VERTEX_SHADER
uniform vec4 uProjRowX;
uniform vec4 uProjRowY;
uniform vec4 uProjRowW;

// Exact algebraic inverse of grViewDir() with row 0 = top (ndc.y = -1),
// precomputed on CPU as three dot-product rows.
vec4 grProjectWorld(vec3 worldPos) {
  vec4 wp = vec4(worldPos, 1.0);
  float zCam = dot(wp, uProjRowW);
  float clipX = dot(wp, uProjRowX);
  float clipY = dot(wp, uProjRowY);
  float clipZ = GR_PROJ_A * zCam + GR_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

#ifndef RV_VERTEX_SHADER
float grHash3(vec3 p) {
  vec3 p3 = fract(p * 0.1031);
  p3 += dot(p3, p3.zyx + 31.32);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 grViewDir() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv0 = FlutterFragCoord().xy * invSize;
  vec2 pxP = vec2(uv0.x - 0.5, 0.5 - uv0.y) * vec2(uSize.x * invSize.y, 1.0);
  vec3 f = normalize(grLook() - grCamPos());
  float azimuth = grAzimuth();
  vec3 right = vec3(-sin(azimuth), 0.0, cos(azimuth));
  vec3 up = normalize(cross(f, right));
  vec2 p2 = rv_rotate(pxP, grRoll()) * grLens() * 0.9;
  return normalize(f + right * p2.x + up * p2.y);
}

vec3 grHaze(vec3 d, vec3 hazeUp, vec3 hazeDown, vec3 glowCol, vec3 sun) {
  float toward = max(dot(d, sun), 0.0);
  float t2 = toward * toward;
  float t4 = t2 * t2;
  float t8 = t4 * t4;
  float t16 = t8 * t8;
  float t40 = (t16 * t16) * t8;
  vec3 base = mix(hazeDown, hazeUp, smoothstep(-0.6, 0.4, d.y));
  return base + glowCol * (t4 * 0.7 + t40 * 0.9);
}

#ifdef RV_T0
#define GR_DUST_STEPS 3
#define GR_DUST_PROB 0.24
#elif defined(RV_T1)
#define GR_DUST_STEPS 4
#define GR_DUST_PROB 0.18
#else
#define GR_DUST_STEPS 6
#define GR_DUST_PROB 0.12
#endif

vec3 grApplyRodGlowAndDust(vec3 col, vec3 o, vec3 d, float depth) {
  float rodGlow = rvReadParam(28.0);
  if (rodGlow > 0.0) {
    float a = dot(d.xz, d.xz);
    if (a > 1e-6) {
      float b = dot(o.xz, d.xz);
      float tc = max(-b / a, 0.0);
      if (tc < depth) {
        vec2 closest = o.xz + d.xz * tc;
        float gap2 = dot(closest, closest);
        if (gap2 < 16.0) {
          vec3 rodCol = grThemeV3(10);
          float rodVal = grRod();
          col += rodCol * 0.8 * rodGlow * (0.03 + 0.15 * rodVal) * exp(-sqrt(gap2) * 2.5);
        }
      }
    }
  }

  float pDust = rvReadParam(29.0);
  if (pDust > 0.0 && depth >= 2.4) {
    vec3 dustCol = grThemeV3(11);
    float dustThresh = GR_DUST_PROB * pDust;
    for (int ki = 1; ki <= GR_DUST_STEPS; ki++) {
      float k = float(ki);
      float t = k * k * 0.9 + 1.5;
      if (t > depth) break;
      vec3 q = o + d * t;
      vec3 cell = floor(q * 0.625);
      if (grHash3(cell + 4.3) >= dustThresh) {
        continue;
      }
      vec3 at = (cell + vec3(grHash3(cell + 0.3), grHash3(cell + 1.3), grHash3(cell + 2.3))) * 1.6;
      vec3 cr = cross(at - o, d);
      float sz = 0.012 + 0.02 * grHash3(cell + 3.3);
      if (dot(cr, cr) < sz * sz) {
        col = mix(col, dustCol, 0.75);
        depth = t;
      }
    }
  }
  return col;
}

#ifdef RV_GROWTH_MRT
float grEncodeLogDepth(float depth) {
  return max(sat((log(clamp(depth, 0.5, 1024.0)) - (-0.6931472)) / 7.6246190), 0.005);
}
#endif
#endif
