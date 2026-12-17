#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"

layout(location = 0) in vec3 aLocalPos;
layout(location = 1) in vec3 aLocalNormal;
layout(location = 2) in vec4 aInstCenterPlinth;
layout(location = 3) in vec4 aInstHalfModel;
layout(location = 4) in vec2 aInstId;
#ifndef RV_LITE
layout(location = 5) in vec4 aInstSlot;
#endif

out vec3 vWorldPos;
out vec3 vQ;
flat out vec3 vNormal;
flat out vec4 vHalfSzAge;
flat out vec4 vFinAlbedoShine;
flat out vec4 vFinSharpWoodId;
#ifndef RV_LITE
flat out vec4 vSlot;
#endif

void main() {
  vec3 centre = aInstCenterPlinth.xyz;
  vec3 halfSz = aInstHalfModel.xyz;
  int model = int(floor(aInstHalfModel.w + 0.5));
  vec2 id = aInstId;

  vec3 q = aLocalPos * halfSz;
  vec3 worldPos = centre + q;
  gl_Position = cwProjectWorld(worldPos);

  float wearP = rvReadParam(17.0);
  Finish fin = finishOfFor(model, id, wearP);

  vWorldPos = worldPos;
  vQ = q;
  vNormal = aLocalNormal;
  vHalfSzAge = vec4(halfSz, fin.age);
  vFinAlbedoShine = vec4(fin.albedo, fin.shine);
  vFinSharpWoodId = vec4(fin.sharp, fin.wood ? 1.0 : 0.0, id.x, id.y);
#ifndef RV_LITE
  vSlot = aInstSlot;
#endif
}
