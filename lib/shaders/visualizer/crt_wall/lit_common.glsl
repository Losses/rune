// Shared lighting, pool lookup, and color grading helpers for CRT Wall fragment passes.

const float TONE_KEY = 0.2;
const vec3 KEY_DIR = vec3(-0.42, 0.74, -0.53);

#ifndef CW_HAS_CAMERA_RAY
#define CW_HAS_CAMERA_RAY 1
// Reconstruct world-space primary ray from CPU-precomputed camera basis in uHead[13..15].
vec3 cwCameraRay(vec2 pxP) {
  return normalize(uHead[13].xyz + uHead[14].xyz * pxP.x + uHead[15].xyz * pxP.y);
}
#endif

#ifndef RV_T0
uniform sampler2D uPoolTex;
uniform vec4 uPoolOriginScale;
#endif

float samplePool(vec3 p) {
#ifdef RV_T0
  return 1.0;
#else
  float poolsP = rvReadParam(24.0);
  if (poolsP <= 0.0) {
    return 1.0;
  }
  vec2 uv = (p.xy - uPoolOriginScale.xy) * uPoolOriginScale.zw;
  float sum = textureLod(uPoolTex, uv, 0.0).r * 1.2;
  return mix(1.0, 0.45 + 0.7 * sum, poolsP);
#endif
}

vec3 lit(vec3 albedo, vec3 n, vec3 d, float key, float open, float shine, float sharp, vec3 extra) {
  vec3 stKey = uHead[7].xyz;
  float diffuse = max(dot(n, KEY_DIR), 0.0) * key;
  vec3 h = normalize(KEY_DIR - d);
  float spec = pow(max(dot(n, h), 0.0), sharp) * (sharp + 8.0) / 25.0 * shine * key * (dot(n, KEY_DIR) > 0.0 ? 1.0 : 0.0);
  vec3 fillCol = vec3(0.6, 0.65, 0.75) * rvReadParam(25.0) * (0.4 + 0.6 * max(n.y, 0.0)) * open;
  return albedo * (stKey * diffuse + fillCol + extra) + stKey * spec;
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

vec3 grade(vec3 c) {
  float colour = uHead[5].z;
  float l = rv_luma(c);
  vec3 outCol = vec3(0.0);
  if (colour < 0.999) {
    outCol = uHead[18].xyz * (l * (1.0 - colour));
  }
  if (colour > 0.001) {
    outCol += atLightness(rampCol(l / (l + TONE_KEY), uHead[8].xyz, uHead[9].xyz, uHead[10].xyz, uHead[11].xyz), l) * colour;
  }
  return outCol;
}
