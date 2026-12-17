// Minimal vertex-stage camera projection helpers for Torii Sea passes.

const float TS_Z_NEAR = 0.1;
const float TS_Z_FAR = 1500.0;
const float TS_PROJ_A = (TS_Z_FAR + TS_Z_NEAR) / (TS_Z_FAR - TS_Z_NEAR);
const float TS_PROJ_B = -2.0 * TS_Z_FAR * TS_Z_NEAR / (TS_Z_FAR - TS_Z_NEAR);

// Exact algebraic inverse of Torii Sea's camera ray with row 0 = top (ndc.y = -1).
vec4 tsProjectWorld(vec3 worldPos) {
  vec3 rel = worldPos - uHead[0].xyz;
  vec3 fwd = normalize(uHead[1].xyz);
  vec3 right = normalize(cross(vec3(0.0, 1.0, 0.0), fwd));
  vec3 up = cross(fwd, right);
  float lens = max(uHead[1].w, 0.05);
  float roll = uHead[0].w;
  float aspect = uSize.x / max(uSize.y, 1.0);

  float zCam = dot(rel, fwd);
  vec2 q = vec2(dot(rel, right), dot(rel, up)) / (lens * 0.8);
  vec2 pxUnscaled = rv_rotate(q, -roll);

  float clipX = 2.0 * pxUnscaled.x / aspect;
  float clipY = -2.0 * pxUnscaled.y;
  float clipZ = TS_PROJ_A * zCam + TS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}

vec4 tsProjectScreenPoint(vec2 pxP, float zCam) {
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * pxP.x / aspect) * zCam;
  float clipY = (-2.0 * pxP.y) * zCam;
  float clipZ = TS_PROJ_A * zCam + TS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
