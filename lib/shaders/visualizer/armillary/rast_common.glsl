// Shared camera projection, state macros, and helper math for hardware-rasterized Armillary.

const vec3 CENTRE = vec3(0.0);
const vec4 MISS = vec4(1e9, 0.0, 0.0, 0.0);

const float ARM_Z_NEAR = 0.1;
const float ARM_Z_FAR = 200.0;
const float ARM_PROJ_A = (ARM_Z_FAR + ARM_Z_NEAR) / (ARM_Z_FAR - ARM_Z_NEAR);
const float ARM_PROJ_B = -2.0 * ARM_Z_FAR * ARM_Z_NEAR / (ARM_Z_FAR - ARM_Z_NEAR);

#define CAM_POS uHead[1].xyz
#define CAM_FWD uHead[2].xyz
#define CAM_RIGHT uHead[3].xyz
#define CAM_UP uHead[4].xyz
#define CAM_FOCAL max(uHead[0].z, 0.1)
#define LIGHT_ENERGY mix(0.65, 1.25, rvReadInput(1.0))
#define stPalette(i) uHead[27 + (i)].xyz

#ifdef RV_VERTEX_SHADER
// Exact algebraic inverse of Armillary's camera ray with row 0 = top (ndc.y = -1).
vec4 armProjectWorld(vec3 worldPos) {
  vec3 rel = worldPos - CAM_POS;
  float zCam = dot(rel, CAM_FWD);
  float focal = CAM_FOCAL;
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * focal / aspect) * dot(rel, CAM_RIGHT);
  float clipY = (-2.0 * focal) * dot(rel, CAM_UP);
  float clipZ = ARM_PROJ_A * zCam + ARM_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}

vec4 armProjectScreenPoint(vec2 pxP, float zCam) {
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * pxP.x / aspect) * zCam;
  float clipY = (-2.0 * pxP.y) * zCam;
  float clipZ = ARM_PROJ_A * zCam + ARM_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

#ifndef RV_VERTEX_SHADER
vec2 armFragPxP(out float px1) {
  px1 = 1.0 / max(uSize.y, 1.0);
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  return vec2(uv.x - 0.5, 0.5 - uv.y) * vec2(uSize.x * px1, 1.0);
}

vec3 viewRay(vec2 at) {
  return normalize(CAM_FWD * CAM_FOCAL + CAM_RIGHT * at.x + CAM_UP * at.y);
}
#endif

#ifndef RV_NO_STATE
float roundSpectrum(float u) {
  return rvReadSpectrum(1.0 - abs(2.0 * fract(u) - 1.0));
}
#endif
