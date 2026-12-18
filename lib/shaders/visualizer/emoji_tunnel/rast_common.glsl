// Shared camera projection, state macros, and helper math for hardware-rasterized Emoji Tunnel.

const float ET_Z_NEAR = 0.05;
const float ET_Z_FAR = 140.0;
const float ET_PROJ_A = (ET_Z_FAR + ET_Z_NEAR) / (ET_Z_FAR - ET_Z_NEAR);
const float ET_PROJ_B = -2.0 * ET_Z_FAR * ET_Z_NEAR / (ET_Z_FAR - ET_Z_NEAR);

const float THICK = 0.12;
const float EMOJI_THICK = 0.07;
const vec2 FRAME_OUT = vec2(0.82, 0.885);
const vec2 FRAME_IN = vec2(0.745, 0.765);
const float CREST_R = 0.62;
const vec3 KEY = vec3(-0.42, 0.62, -0.66);
const float LIGHT_CORE = 20.0;
const float LIGHT_GLOW = 0.35;
const float TONE_KEY = 0.2;
const float GREY_DIM = 0.85;
const float GREY_TINT = 0.07;

#define ET_PHASE uHead[0].x
#define ET_TURN uHead[0].y
#define ET_COLOUR uHead[0].z
#define ET_FOCAL max(uHead[0].w, 0.1)
#define CAM_POS uHead[1].xyz
#define CAM_FWD uHead[2].xyz
#define CAM_RIGHT uHead[3].xyz
#define CAM_UP uHead[4].xyz
#define stCol(k) uHead[5 + (k)].xyz
#define stRamp(k) uHead[29 + (k)].xyz
// Spare .w lanes of the camera vec4s (CPU: builtin_states/emoji_tunnel.rs to_state_vec).
#define ET_RING_Z uHead[1].w
#define ET_FOCUS_ZC uHead[2].w
#define ET_RING_S uHead[3].w

#ifdef RV_VERTEX_SHADER
// Exact algebraic inverse of Emoji Tunnel's camera ray with row 0 = top (ndc.y = -1).
vec4 etProjectWorld(vec3 worldPos) {
  vec3 rel = worldPos - CAM_POS;
  float zCam = dot(rel, CAM_FWD);
  float focal = ET_FOCAL;
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * focal / aspect) * dot(rel, CAM_RIGHT);
  float clipY = (-2.0 * focal) * dot(rel, CAM_UP);
  float clipZ = ET_PROJ_A * zCam + ET_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}

vec4 etProjectScreenPoint(vec2 pxP, float zCam) {
  float aspect = uSize.x / max(uSize.y, 1.0);
  float clipX = (2.0 * pxP.x / aspect) * zCam;
  float clipY = (-2.0 * pxP.y) * zCam;
  float clipZ = ET_PROJ_A * zCam + ET_PROJ_B;
  return vec4(clipX, clipY, clipZ, zCam);
}
#endif

#ifndef RV_VERTEX_SHADER
vec2 etFragPxP(out float pixel) {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uvInit = FlutterFragCoord().xy * invSize;
  pixel = 1.0 / (ET_FOCAL * max(uSize.y, 1.0));
  return vec2(uvInit.x - 0.5, 0.5 - uvInit.y) * vec2(uSize.x * invSize.y, 1.0);
}
#endif
