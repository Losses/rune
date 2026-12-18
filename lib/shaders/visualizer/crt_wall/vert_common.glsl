// Minimal vertex-stage projection and cabinet screen geometry helpers for CRT Wall.

const float CW_Z_NEAR = 0.05;
const float CW_Z_FAR = 64.0;
const float CW_PROJ_A = (CW_Z_FAR + CW_Z_NEAR) / (CW_Z_FAR - CW_Z_NEAR);
const float CW_PROJ_B = -2.0 * CW_Z_FAR * CW_Z_NEAR / (CW_Z_FAR - CW_Z_NEAR);

#ifdef RV_VERTEX_SHADER
// Exact algebraic inverse of cwCameraRay(pxP) with row 0 = top (ndc.y = -1).
vec4 cwProjectWorld(vec3 worldPos) {
  vec3 v = worldPos - uHead[0].xyz;
  float twoLens = max(uHead[13].w, 1e-4);
  float invTwoLens = 1.0 / twoLens;
  float lens = 0.5 * twoLens;
  float aspect = uSize.x / max(uSize.y, 1.0);

  vec3 F = uHead[13].xyz;
  vec3 R = uHead[14].xyz * invTwoLens;
  vec3 U = uHead[15].xyz * invTwoLens;

  float zCam = dot(v, F);
  float xCam = dot(v, R);
  float yCam = dot(v, U);

  float clipX = xCam / (lens * aspect);
  float clipY = -yCam / lens;
  float clipZ = CW_PROJ_A * zCam + CW_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

vec4 modelScreen(int m) {
  if (m == 0) return vec4(0.03, 0.04, 0.345, 0.36);
  if (m == 1) return vec4(0.04, 0.05, 0.5, 0.49);
  if (m == 2) return vec4(0.05, 0.16, 0.81, 0.62);
  if (m == 3) return vec4(0.025, 0.07, 0.315, 0.3);
  if (m == 4) return vec4(0.3, 0.05, 0.77, 0.51);
  if (m == 5) return vec4(0.04, 0.12, 0.54, 0.47);
  return vec4(0.05, 0.3, 0.47, 0.66);
}

float modelRound(int m) {
  if (m == 3) return 0.08;
  if (m == 4) return 0.2;
  if (m == 5) return 0.06;
  if (m == 6) return 0.3;
  return 0.16;
}
