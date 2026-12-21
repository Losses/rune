// Minimal vertex-stage constants and camera projection for Neon Street passes.

const float HALF = 3.6;
const float UNIT = 4.5;

const float NS_Z_NEAR = 0.05;
const float NS_Z_FAR = 180.0;
const float NS_PROJ_A = (NS_Z_FAR + NS_Z_NEAR) / (NS_Z_FAR - NS_Z_NEAR);
const float NS_PROJ_B = -2.0 * NS_Z_FAR * NS_Z_NEAR / (NS_Z_FAR - NS_Z_NEAR);

// Exact algebraic inverse of nsCameraRay(pxP) with row 0 = top (ndc.y = -1).
vec4 nsProjectWorld(vec3 worldPos) {
  vec3 v = worldPos - uHead[0].xyz;
  float yaw = uHead[0].w;
  float pitch = uHead[1].x;
  float roll = uHead[1].y;
  float lens = max(uHead[1].z, 1e-4);

  vec2 vxz = rv_rotate(v.xz, -yaw);
  v = vec3(vxz.x, v.y, vxz.y);
  vec2 vyz = rv_rotate(v.yz, pitch);
  v = vec3(v.x, vyz.x, vyz.y);

  float zCam = v.z;
  vec2 q = rv_rotate(v.xy, -roll);

  float scale = lens * 0.72;
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = 2.0 * q.x / (scale * aspect);
  float clipY = -2.0 * q.y / scale;
  float clipZ = NS_PROJ_A * zCam + NS_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
